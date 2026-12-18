//! 目录遍历（架构 §3.3 `library/walker.rs`、§2.6、§6.5）。
//!
//! - 只产出受支持扩展名的音频文件；
//! - 跳过系统/隐藏目录与临时文件（`*.tmp` / `~$*` / `*.part`）；
//! - 不跟随符号链接（避免环路与跨盘扫描）；
//! - 通过回调流式产出，调用方可随时中断（取消扫描）。
//!
//! 架构 §11.8「扫描/解析热路径禁止 `String::clone` 整块路径」：这里全部用 `&Path`。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{AppError, AppResult};

/// 默认支持的扩展名（小写，不含点；架构 §4.3 `AppSettings::supported_extensions`）。
pub const DEFAULT_EXTENSIONS: [&str; 6] = ["mp3", "flac", "wav", "ogg", "m4a", "ape"];

/// 需要跳过的目录名（小写比较）。
const EXCLUDED_DIRS: [&str; 7] = [
    "$recycle.bin",
    "system volume information",
    "windows",
    "program files",
    "program files (x86)",
    "node_modules",
    ".git",
];

/// 遍历产出的单个文件。
#[derive(Debug, Clone)]
pub struct FileEntry {
    /// 文件路径。
    pub path: PathBuf,
    /// 字节数。
    pub file_size: u64,
    /// 修改时间（Unix 毫秒）。
    pub mtime: i64,
    /// 创建时间（Unix 毫秒；不可用时回退为 `mtime`）。
    pub ctime: i64,
}

/// 取小写扩展名（不含点）。
pub fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
}

/// 判断扩展名是否受支持。
pub fn is_supported(path: &Path, extensions: &[String]) -> bool {
    match extension_of(path) {
        Some(ext) => extensions.iter().any(|allowed| *allowed == ext),
        None => false,
    }
}

/// 判断目录名是否应被跳过（系统目录 / 隐藏目录）。
pub fn is_excluded_dir(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with('.') {
        return true;
    }
    EXCLUDED_DIRS.iter().any(|excluded| *excluded == lower)
}

/// 判断是否为写入中的临时文件（架构 §6.5）。
pub fn is_temp_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("~$")
        || lower.ends_with(".tmp")
        || lower.ends_with(".part")
        || lower.ends_with(".crdownload")
}

/// 把 `SystemTime` 转为 Unix 毫秒；早于 epoch 返回 0。
fn to_unix_ms(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(delta) => i64::try_from(delta.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

/// 由 `std::fs::Metadata` 构造 [`FileEntry`]（单文件分支用）。
pub fn entry_from_metadata(path: PathBuf, metadata: &std::fs::Metadata) -> FileEntry {
    let mtime = metadata.modified().map(to_unix_ms).unwrap_or(0);
    let ctime = metadata.created().map(to_unix_ms).unwrap_or(mtime);
    FileEntry {
        path,
        file_size: metadata.len(),
        mtime,
        ctime,
    }
}

/// 由 `walkdir::Metadata` 构造 [`FileEntry`]（目录遍历分支用）。
///
/// walkdir 3 的 `Metadata` 是 `std::fs::Metadata` 的**独立副本类型**（不互通），
/// 但 `len` / `modified` / `created` 三个方法语义一致，因此单独包一层，
/// 避免为了类型统一而对每个文件多发一次 `stat` 系统调用。
fn entry_from_walkdir(path: PathBuf, metadata: &walkdir::Metadata) -> FileEntry {
    let mtime = metadata.modified().map(to_unix_ms).unwrap_or(0);
    let ctime = metadata.created().map(to_unix_ms).unwrap_or(mtime);
    FileEntry {
        path,
        file_size: metadata.len(),
        mtime,
        ctime,
    }
}

/// 遍历 `root`，对每个受支持的音频文件调用 `on_entry`。
///
/// `on_entry` 返回 `false` 时立即停止遍历（用于取消扫描）。
/// 返回已发现的文件数。
///
/// `root` 可以是单个文件（此时只检查该文件）。
pub fn walk<F>(root: &Path, extensions: &[String], mut on_entry: F) -> AppResult<u64>
where
    F: FnMut(FileEntry) -> bool,
{
    if !root.exists() {
        return Err(AppError::FileNotFound(root.display().to_string()));
    }

    // 单文件：直接处理，不走 walkdir。
    if root.is_file() {
        if !is_supported(root, extensions) || is_temp_file(&file_name_of(root)) {
            return Ok(0);
        }
        let metadata = std::fs::metadata(root)?;
        let keep_going = on_entry(entry_from_metadata(root.to_path_buf(), &metadata));
        return Ok(u64::from(keep_going));
    }

    let mut discovered: u64 = 0;
    let walker = walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|entry| {
            // 根目录本身永远保留，其余目录按排除规则过滤。
            if entry.depth() == 0 {
                return true;
            }
            if !entry.file_type().is_dir() {
                return true;
            }
            match entry.file_name().to_str() {
                Some(name) => !is_excluded_dir(name),
                None => true,
            }
        });

    for item in walker {
        let entry = match item {
            Ok(entry) => entry,
            // 单个目录读失败（权限 / 已被删除）不应中断整次扫描。
            Err(err) => {
                tracing::warn!(error = %err, "遍历目录时跳过一项");
                continue;
            }
        };

        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.path();
        if !is_supported(path, extensions) {
            continue;
        }
        if is_temp_file(&file_name_of(path)) {
            continue;
        }

        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(err) => {
                tracing::warn!(error = %err, "读取文件元数据失败，已跳过");
                continue;
            }
        };

        discovered += 1;
        if !on_entry(entry_from_walkdir(path.to_path_buf(), &metadata)) {
            break;
        }
    }

    Ok(discovered)
}

/// 取文件名（无法解码时返回空串）。
fn file_name_of(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn extensions() -> Vec<String> {
        DEFAULT_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_string())
            .collect()
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        assert_eq!(extension_of(Path::new("a.MP3")).as_deref(), Some("mp3"));
        assert!(is_supported(Path::new("a.MP3"), &extensions()));
        assert!(is_supported(Path::new("b.flac"), &extensions()));
        assert!(!is_supported(Path::new("c.txt"), &extensions()));
        assert!(!is_supported(Path::new("noext"), &extensions()));
    }

    #[test]
    fn excluded_dirs_cover_system_and_hidden() {
        assert!(is_excluded_dir("$RECYCLE.BIN"));
        assert!(is_excluded_dir("System Volume Information"));
        assert!(is_excluded_dir(".git"));
        assert!(!is_excluded_dir("Music"));
        assert!(!is_excluded_dir("周杰伦"));
    }

    #[test]
    fn temp_files_are_detected() {
        assert!(is_temp_file("~$song.mp3"));
        assert!(is_temp_file("song.mp3.tmp"));
        assert!(is_temp_file("song.part"));
        assert!(!is_temp_file("song.mp3"));
    }

    #[test]
    fn walk_collects_supported_files_and_skips_excluded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Album")).unwrap();
        std::fs::create_dir_all(root.join(".hidden")).unwrap();
        std::fs::write(root.join("Album").join("a.mp3"), b"x").unwrap();
        std::fs::write(root.join("Album").join("b.flac"), b"x").unwrap();
        std::fs::write(root.join("Album").join("readme.txt"), b"x").unwrap();
        std::fs::write(root.join(".hidden").join("c.mp3"), b"x").unwrap();
        std::fs::write(root.join("Album").join("d.mp3.tmp"), b"x").unwrap();

        let mut found = Vec::new();
        let count = walk(root, &extensions(), |entry| {
            found.push(entry.path.clone());
            true
        })
        .unwrap();

        assert_eq!(count, 2);
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|p| p.extension().is_some()));
    }

    #[test]
    fn walk_stops_when_callback_returns_false() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["a.mp3", "b.mp3", "c.mp3"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }

        let mut seen = 0;
        let count = walk(dir.path(), &extensions(), |_entry| {
            seen += 1;
            false
        })
        .unwrap();

        assert_eq!(seen, 1);
        assert_eq!(count, 1);
    }

    #[test]
    fn walk_handles_single_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("song.mp3");
        std::fs::write(&file, b"x").unwrap();

        let mut found = Vec::new();
        let count = walk(&file, &extensions(), |entry| {
            found.push(entry);
            true
        })
        .unwrap();

        assert_eq!(count, 1);
        assert_eq!(found[0].file_size, 1);
    }

    #[test]
    fn walk_rejects_missing_root() {
        let err = walk(Path::new("Z:\\definitely\\missing"), &extensions(), |_| {
            true
        })
        .unwrap_err();
        assert_eq!(err.code(), "file_not_found");
    }

    #[test]
    fn walk_skips_unsupported_single_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(walk(&file, &extensions(), |_| true).unwrap(), 0);
    }
}

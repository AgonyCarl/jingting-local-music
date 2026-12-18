//! 封面提取、缩放、磁盘缓存与 LRU（架构 §3.3 `library/cover_store.rs`、§11.3）。
//!
//! ## 硬约束
//!
//! - **封面只落盘，不入库**（架构红线 4）：SQLite 里只存 [`cover_key`]（TEXT）；
//! - **扫描期不解析内嵌封面**（架构红线 6）：本模块只在扫描"完成"之后的后台任务里被调用；
//! - 内存占用由 moka LRU 硬上限控制（架构 §14.2 R2）。
//!
//! ## 磁盘布局
//!
//! `covers/<key[0..2]>/<key>_<size>.jpg`，`key` = `blake3(封面字节)` 的 hex 前 32 字符，
//! `size ∈ {180, 320, 640}`，JPEG 质量 85（架构 §11.3）。
//!
//! 用**内容哈希**做 key 的好处：同一张专辑封面在多首曲目间天然去重，
//! 10 万首库能显著减少磁盘占用与缩放开销。
//!
//! ## 与架构 §4.3 的偏差
//!
//! - `thumb` 返回 `Vec<u8>` 而非 `Bytes`（依赖清单 §10.1 未声明 `bytes` crate）；
//! - `extract_for_album` 额外接收 `&Db`（封面库本身不持有数据库句柄，避免循环依赖）。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use image::imageops::FilterType;
use image::{ExtendedColorType, ImageEncoder};
use moka::sync::Cache;

use crate::db::{album_repo, Db};
use crate::error::{AppError, AppResult};
use crate::library::tagger;

/// 允许的缩略图尺寸（架构 §11.3）。
pub const ALLOWED_SIZES: [u32; 3] = [180, 320, 640];

/// JPEG 编码质量（架构 §11.3）。
pub const JPEG_QUALITY: u8 = 85;

/// 同目录封面文件名候选（按优先级）。
const FOLDER_COVER_NAMES: [&str; 6] = [
    "cover.jpg",
    "cover.jpeg",
    "cover.png",
    "folder.jpg",
    "folder.jpeg",
    "folder.png",
];

/// 封面来源标识（写入 `track.cover_source` / `album.cover_source`）。
pub const SOURCE_EMBEDDED: &str = "embedded";
/// 来源：同目录封面文件。
pub const SOURCE_FOLDER: &str = "folder";
/// 来源：程序生成的占位图。
pub const SOURCE_GENERATED: &str = "generated";

/// 封面库。
pub struct CoverStore {
    dir: PathBuf,
    /// 内存 LRU：`<key>_<size>` → JPEG 字节。
    cache: Cache<String, Arc<Vec<u8>>>,
}

impl CoverStore {
    /// 以封面目录与内存上限（字节）构造封面库。
    pub fn new(dir: PathBuf, mem_cap_bytes: u64) -> AppResult<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        let cache = Cache::builder()
            .max_capacity(mem_cap_bytes.max(1))
            .weigher(|_key: &String, value: &Arc<Vec<u8>>| {
                u32::try_from(value.len()).unwrap_or(u32::MAX)
            })
            .build();
        Ok(Arc::new(Self { dir, cache }))
    }

    /// 封面根目录。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 某个尺寸的磁盘缓存路径。
    pub fn file_path(&self, key: &str, size: u32) -> PathBuf {
        let shard = key.get(..2).unwrap_or("00");
        self.dir.join(shard).join(format!("{key}_{size}.jpg"))
    }

    /// 为单个音频文件提取封面。
    ///
    /// 顺序：内嵌封面 → 同目录 `cover.*` / `folder.*`。
    /// 两者都没有时返回 `None`（不生成占位图，避免给无封面的曲目制造磁盘垃圾）。
    ///
    /// 内嵌封面读取失败（文件不是音频 / 已损坏）**不**报错，
    /// 而是继续回退到同目录封面——封面提取是后台任务，不能因单个坏文件中断。
    ///
    /// 返回 `(cover_key, cover_source)`。
    pub fn extract_for_track(&self, path: &Path) -> AppResult<Option<(String, &'static str)>> {
        if let Ok(Some(bytes)) = tagger::extract_embedded_cover(path) {
            let key = self.store(&bytes)?;
            return Ok(Some((key, SOURCE_EMBEDDED)));
        }

        if let Some(folder_cover) = find_folder_cover(path) {
            let bytes = std::fs::read(&folder_cover)?;
            let key = self.store(&bytes)?;
            return Ok(Some((key, SOURCE_FOLDER)));
        }

        Ok(None)
    }

    /// 为专辑提取封面：取专辑第一首曲目的封面。
    ///
    /// `db` 由调用方传入（封面库不持有数据库句柄）。
    pub fn extract_for_album(
        &self,
        db: &Db,
        album_id: i64,
    ) -> AppResult<Option<(String, &'static str)>> {
        let first_path = db.read(|conn| album_repo::first_track_path(conn, album_id))?;
        let Some(raw) = first_path else {
            return Ok(None);
        };
        self.extract_for_track(Path::new(&raw))
    }

    /// 把原始图片字节缩放为三档尺寸并落盘，返回 `cover_key`。
    ///
    /// 图片无法解码时返回 `Err`，调用方应跳过（不中断后台任务）。
    pub fn store(&self, raw: &[u8]) -> AppResult<String> {
        let key = cover_key(raw);
        if self.file_path(&key, ALLOWED_SIZES[0]).is_file() {
            // 已缓存过，无需重复解码缩放。
            return Ok(key);
        }

        let image = image::load_from_memory(raw)
            .map_err(|err| AppError::Internal(format!("封面解码失败: {err}")))?;

        for size in ALLOWED_SIZES {
            let resized = image.resize(size, size, FilterType::Lanczos3);
            let rgb = resized.to_rgb8();
            let bytes = encode_jpeg(rgb.as_raw(), rgb.width(), rgb.height())?;
            let target = self.file_path(&key, size);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&target, &bytes)?;
            self.cache.insert(cache_key(&key, size), Arc::new(bytes));
        }

        Ok(key)
    }

    /// 取缩略图字节。
    ///
    /// 优先内存 LRU，未命中则读磁盘；都没有时返回 `AppError::NotFound`。
    pub fn thumb(&self, key: &str, size: u32) -> AppResult<Vec<u8>> {
        if !ALLOWED_SIZES.contains(&size) {
            return Err(AppError::InvalidArgument(format!(
                "不支持的封面尺寸 {size}（允许 {:?}）",
                ALLOWED_SIZES
            )));
        }

        let cache_id = cache_key(key, size);
        if let Some(hit) = self.cache.get(&cache_id) {
            return Ok(hit.as_ref().clone());
        }

        let path = self.file_path(key, size);
        let bytes = std::fs::read(&path)
            .map_err(|_| AppError::NotFound(format!("封面缓存不存在: {key}_{size}")))?;
        self.cache.insert(cache_id, Arc::new(bytes.clone()));
        Ok(bytes)
    }

    /// 丢弃某个 key 的内存缓存与磁盘文件。
    pub fn evict(&self, key: &str) -> AppResult<()> {
        for size in ALLOWED_SIZES {
            self.cache.invalidate(&cache_key(key, size));
            let path = self.file_path(key, size);
            if path.is_file() {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }

    /// 清理超过 `keep_days` 天未访问的封面文件，返回删除数量。
    ///
    /// 架构 §14.2 R2：封面缓存需要定期回收，避免数据目录无限膨胀。
    pub fn purge_orphans(&self, keep_days: u32) -> AppResult<u64> {
        let cutoff = SystemTime::now()
            .checked_sub(Duration::from_secs(u64::from(keep_days) * 86_400))
            .unwrap_or(SystemTime::UNIX_EPOCH);

        let mut removed: u64 = 0;
        if !self.dir.is_dir() {
            return Ok(0);
        }

        for entry in walkdir::WalkDir::new(&self.dir)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            let accessed = metadata.accessed().or_else(|_| metadata.modified());
            let Ok(accessed) = accessed else {
                continue;
            };
            if accessed < cutoff && std::fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }

        self.cache.invalidate_all();
        Ok(removed)
    }

    /// 当前内存缓存占用（字节，估算值）。
    pub fn memory_usage(&self) -> u64 {
        self.cache.weighted_size()
    }
}

/// 内存缓存键。
fn cache_key(key: &str, size: u32) -> String {
    format!("{key}_{size}")
}

/// 计算 `cover_key` = `blake3(封面字节)` 的 hex 前 32 字符（架构 §11.3）。
pub fn cover_key(raw: &[u8]) -> String {
    let digest = blake3::hash(raw);
    let hex = digest.to_hex();
    hex[..32].to_string()
}

/// 把 RGB8 原始像素编码为 JPEG。
fn encode_jpeg(rgb: &[u8], width: u32, height: u32) -> AppResult<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(rgb.len() / 4 + 1_024);
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY);
    encoder
        .write_image(rgb, width, height, ExtendedColorType::Rgb8)
        .map_err(|err| AppError::Internal(format!("封面编码失败: {err}")))?;
    Ok(out)
}

/// 在音频文件所在目录里找封面图片。
fn find_folder_cover(track_path: &Path) -> Option<PathBuf> {
    let dir = track_path.parent()?;
    for name in FOLDER_COVER_NAMES {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 生成一张纯色 PNG 作为测试封面。
    fn sample_png() -> Vec<u8> {
        let image = image::DynamicImage::ImageRgb8(image::RgbImage::new(64, 64));
        let mut out: Vec<u8> = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn cover_key_is_32_hex_chars_and_stable() {
        let key = cover_key(b"hello");
        assert_eq!(key.len(), 32);
        assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(cover_key(b"hello"), key);
        assert_ne!(cover_key(b"world"), key);
    }

    #[test]
    fn file_path_uses_two_char_shard() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let path = store.file_path("abcdef0123456789", 320);
        assert_eq!(
            path.file_name().unwrap().to_string_lossy(),
            "abcdef0123456789_320.jpg"
        );
        assert_eq!(
            path.parent()
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy(),
            "ab"
        );
    }

    #[test]
    fn store_writes_all_sizes_and_thumb_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 4 << 20).unwrap();

        let key = store.store(&sample_png()).unwrap();
        for size in ALLOWED_SIZES {
            assert!(store.file_path(&key, size).is_file(), "缺少尺寸 {size}");
            let bytes = store.thumb(&key, size).unwrap();
            assert!(!bytes.is_empty());
            // JPEG SOI 标记。
            assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        }
    }

    #[test]
    fn store_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let png = sample_png();
        let first = store.store(&png).unwrap();
        let second = store.store(&png).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn thumb_rejects_unknown_size() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let err = store.thumb("k", 999).unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
    }

    #[test]
    fn thumb_reports_missing_cache() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let err = store
            .thumb("00000000000000000000000000000000", 180)
            .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn store_rejects_undecodable_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let err = store.store(b"not an image").unwrap_err();
        assert_eq!(err.code(), "internal");
    }

    #[test]
    fn evict_removes_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        let key = store.store(&sample_png()).unwrap();
        store.evict(&key).unwrap();
        for size in ALLOWED_SIZES {
            assert!(!store.file_path(&key, size).is_file());
        }
    }

    #[test]
    fn extract_for_track_falls_back_to_folder_cover() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().join("covers"), 1 << 20).unwrap();

        let album_dir = dir.path().join("Album");
        std::fs::create_dir_all(&album_dir).unwrap();
        let track = album_dir.join("a.mp3");
        std::fs::write(&track, b"not audio").unwrap();
        std::fs::write(album_dir.join("cover.jpg"), sample_png()).unwrap();

        let result = store.extract_for_track(&track).unwrap();
        let (key, source) = result.unwrap();
        assert_eq!(source, SOURCE_FOLDER);
        assert_eq!(key.len(), 32);
    }

    #[test]
    fn extract_for_track_returns_none_without_any_cover() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().join("covers"), 1 << 20).unwrap();
        let track = dir.path().join("a.mp3");
        std::fs::write(&track, b"not audio").unwrap();
        // 内嵌封面读取会因文件不是音频而失败（`extract_for_track` 内部已吞掉该错误），
        // 同目录也没有封面文件，因此必须返回 `None`。
        let folder = find_folder_cover(&track);
        assert!(folder.is_none());
        assert!(store.extract_for_track(&track).unwrap().is_none());
    }

    #[test]
    fn purge_orphans_keeps_recent_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = CoverStore::new(dir.path().to_path_buf(), 1 << 20).unwrap();
        store.store(&sample_png()).unwrap();
        assert_eq!(store.purge_orphans(30).unwrap(), 0);
    }
}

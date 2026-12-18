//! 路径解析与便携模式检测（架构 §4.3 / §11.3，决策 D-04）。
//!
//! | 项 | 默认路径 | 便携模式 |
//! | --- | --- | --- |
//! | 数据库 | `%APPDATA%\LocalMusicPlayer\library.db` | `<exe_dir>\data\library.db` |
//! | 封面缓存 | `%APPDATA%\LocalMusicPlayer\covers\` | `<exe_dir>\data\covers\` |
//! | 日志 | `%APPDATA%\LocalMusicPlayer\logs\` | `<exe_dir>\data\logs\` |
//! | 窗口状态 | `%APPDATA%\LocalMusicPlayer\.window-state.json` | `<exe_dir>\data\.window-state.json` |
//!
//! 便携模式判定：exe 同目录存在 `portable.flag` 文件（内容任意）。

use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};

/// 数据目录名（同时也是 Tauri `identifier`，因此 Tauri 自身路径与本模块一致）。
pub const APP_DIR_NAME: &str = "LocalMusicPlayer";

/// 便携模式标记文件名。
pub const PORTABLE_FLAG_FILE: &str = "portable.flag";

/// 便携模式下的数据目录名（相对 exe 所在目录）。
pub const PORTABLE_DATA_DIR_NAME: &str = "data";

/// 数据库文件名。
pub const DB_FILE_NAME: &str = "library.db";

/// 封面缓存目录名。
pub const COVER_DIR_NAME: &str = "covers";

/// 日志目录名。
pub const LOG_DIR_NAME: &str = "logs";

/// 窗口状态文件名。
pub const WINDOW_STATE_FILE_NAME: &str = ".window-state.json";

/// 应用运行期用到的全部路径。
#[derive(Debug, Clone)]
pub struct AppPaths {
    /// 数据根目录。
    pub data_dir: PathBuf,
    /// 数据库文件。
    pub db_file: PathBuf,
    /// 封面缓存目录。
    pub cover_dir: PathBuf,
    /// 日志目录。
    pub log_dir: PathBuf,
    /// 可执行文件所在目录。
    pub exe_dir: PathBuf,
    /// 是否便携模式。
    pub portable: bool,
}

impl AppPaths {
    /// 按当前进程的可执行文件位置解析路径。
    pub fn resolve() -> AppResult<Self> {
        let exe = std::env::current_exe()?;
        let exe_dir = exe
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| AppError::Internal("无法解析可执行文件所在目录".to_string()))?;
        Self::resolve_for(&exe_dir)
    }

    /// 按给定的 exe 目录解析路径（便于测试）。
    pub fn resolve_for(exe_dir: &Path) -> AppResult<Self> {
        let portable = exe_dir.join(PORTABLE_FLAG_FILE).is_file();
        let data_dir = if portable {
            exe_dir.join(PORTABLE_DATA_DIR_NAME)
        } else {
            roaming_app_data_dir()?.join(APP_DIR_NAME)
        };

        Ok(Self {
            db_file: data_dir.join(DB_FILE_NAME),
            cover_dir: data_dir.join(COVER_DIR_NAME),
            log_dir: data_dir.join(LOG_DIR_NAME),
            data_dir,
            exe_dir: exe_dir.to_path_buf(),
            portable,
        })
    }

    /// 窗口状态文件路径（架构 §11.3）。
    pub fn window_state_file(&self) -> PathBuf {
        self.data_dir.join(WINDOW_STATE_FILE_NAME)
    }

    /// 确保数据目录、封面目录、日志目录存在。
    pub fn ensure_dirs(&self) -> AppResult<()> {
        for dir in [&self.data_dir, &self.cover_dir, &self.log_dir] {
            std::fs::create_dir_all(dir)?;
        }
        Ok(())
    }
}

/// Windows 下即 `%APPDATA%`（Roaming）。`dirs::data_dir()` 不可用时退回环境变量。
fn roaming_app_data_dir() -> AppResult<PathBuf> {
    if let Some(dir) = dirs::data_dir() {
        return Ok(dir);
    }
    if let Ok(raw) = std::env::var("APPDATA") {
        if !raw.is_empty() {
            return Ok(PathBuf::from(raw));
        }
    }
    Err(AppError::Internal(
        "无法定位用户数据目录（%APPDATA% 缺失）".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn portable_flag_switches_data_dir() {
        let dir = tempfile::tempdir().unwrap();
        let exe_dir = dir.path();
        std::fs::write(exe_dir.join(PORTABLE_FLAG_FILE), b"").unwrap();

        let paths = AppPaths::resolve_for(exe_dir).unwrap();
        assert!(paths.portable);
        assert_eq!(paths.data_dir, exe_dir.join(PORTABLE_DATA_DIR_NAME));
        assert_eq!(paths.db_file, paths.data_dir.join(DB_FILE_NAME));
        assert_eq!(paths.cover_dir, paths.data_dir.join(COVER_DIR_NAME));
        assert_eq!(paths.log_dir, paths.data_dir.join(LOG_DIR_NAME));
        assert_eq!(
            paths.window_state_file(),
            paths.data_dir.join(WINDOW_STATE_FILE_NAME)
        );
    }

    #[test]
    fn without_flag_uses_roaming_app_data() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::resolve_for(dir.path()).unwrap();
        assert!(!paths.portable);
        assert!(paths.data_dir.ends_with(APP_DIR_NAME));
        assert!(!paths.data_dir.starts_with(dir.path()));
    }

    #[test]
    fn ensure_dirs_creates_all_directories() {
        let dir = tempfile::tempdir().unwrap();
        let exe_dir = dir.path();
        std::fs::write(exe_dir.join(PORTABLE_FLAG_FILE), b"").unwrap();
        let paths = AppPaths::resolve_for(exe_dir).unwrap();

        paths.ensure_dirs().unwrap();
        assert!(paths.data_dir.is_dir());
        assert!(paths.cover_dir.is_dir());
        assert!(paths.log_dir.is_dir());

        // 幂等
        paths.ensure_dirs().unwrap();
    }
}

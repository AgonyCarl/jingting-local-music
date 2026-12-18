//! 应用全局状态（架构 §4.3 `AppState`）。
//!
//! T01 阶段只有路径与 `AppHandle`；数据库、播放引擎、扫描器、封面库、
//! 热键、设置等字段由 T02 / T03 / T05 追加。

use std::sync::Arc;

use tauri::AppHandle;

use crate::config::AppPaths;

/// 通过 `tauri::Manager::manage` 注入，供命令层用 `State<'_, AppState>` 取用。
pub struct AppState {
    /// 路径与便携模式信息。
    pub paths: Arc<AppPaths>,
    /// 应用句柄（发事件、取窗口、退出等）。
    pub handle: AppHandle,
}

impl AppState {
    /// 构造应用状态。
    pub fn new(paths: Arc<AppPaths>, handle: AppHandle) -> Self {
        Self { paths, handle }
    }
}

//! Tauri Builder 组装（架构 §3.3 `app.rs`）：插件、状态、命令、窗口。
//!
//! T01 只注册已核实 API 的最小插件集：
//! - `dialog`（选择音乐文件夹，T02/T04 使用）；
//! - `opener`（在资源管理器中显示文件）；
//! - `window-state`（窗口位置/大小记忆）。
//!
//! `single-instance`（T05）、`global-shortcut` / `autostart`（P1）、
//! `tauri-plugin-log`（与 tracing 冲突，改用 `logging.rs`）暂不注册。

use std::sync::Arc;

use tauri::Manager;

use crate::config::AppPaths;
use crate::state::AppState;

/// 组装并运行应用。
///
/// 启动顺序（架构 §8「冷启动 < 2s」）：
/// 1. 解析路径（便携模式检测）→ 2. 建目录 → 3. 初始化日志 → 4. 交给 Tauri 事件循环。
///
/// 数据库打开、扫描器、文件监控等重活由后续任务在首屏渲染后延迟启动。
// `generate_context!` / `generate_handler!` 由外部 crate 的宏展开，其中可能包含
// `unwrap()`（例如 tauri-codegen 生成的 `package_info.version.parse().unwrap()`）。
// 这里对宏展开点定向放行，手写代码仍然受 `[lints.clippy]` 的 deny 约束。
#[allow(clippy::unwrap_used, clippy::expect_used)]
pub fn run() -> Result<(), Box<dyn std::error::Error>> {
    let paths = AppPaths::resolve()?;
    paths.ensure_dirs()?;
    crate::logging::init(&paths.log_dir);

    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        portable = paths.portable,
        data_dir = %paths.data_dir.display(),
        "静听启动"
    );

    let shared_paths = Arc::new(paths);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init::<tauri::Wry>())
        .plugin(tauri_plugin_opener::init::<tauri::Wry>())
        .plugin(tauri_plugin_window_state::Builder::new().build::<tauri::Wry>())
        .setup(move |app| {
            let handle = app.handle().clone();
            app.manage(AppState::new(Arc::clone(&shared_paths), handle));
            tracing::info!("Tauri setup 完成，主窗口已创建");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![crate::commands::get_version])
        .run(tauri::generate_context!())?;

    Ok(())
}

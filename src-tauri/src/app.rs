//! Tauri Builder 组装（架构 §3.3 `app.rs`）：插件、状态、命令、窗口。
//!
//! T01 只注册已核实 API 的最小插件集：
//! - `dialog`（选择音乐文件夹，T02/T04 使用）；
//! - `opener`（在资源管理器中显示文件）；
//! - `window-state`（窗口位置/大小记忆）。
//!
//! `single-instance`（T05）、`global-shortcut` / `autostart`（P1）、
//! `tauri-plugin-log`（与 tracing 冲突，改用 `logging.rs`）暂不注册。
//!
//! ## 启动顺序（架构 §8「冷启动 < 2s」）
//!
//! 1. 解析路径（便携模式检测）→ 2. 建目录 → 3. 初始化日志；
//! 4. `setup`：打开数据库 + 跑迁移 + 建封面库 + 建扫描器（约 20~50ms）；
//! 5. **首屏之后 500ms** 才让 watcher 真正 `watch` 目录（延后，避免拖慢冷启动）。

use std::sync::Arc;
use std::time::Duration;

use tauri::Manager;

use crate::config::AppPaths;
use crate::state::AppState;

/// 首屏渲染后延迟多久再启动文件监控（架构 §8）。
const BACKGROUND_START_DELAY: Duration = Duration::from_millis(500);

/// 组装并运行应用。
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
            let state = AppState::new(Arc::clone(&shared_paths), handle)?;
            state.push_launch_files(collect_launch_files());
            app.manage(state);

            // 文件监控延后启动：先让首屏渲染出来。
            let delayed = app.handle().clone();
            std::thread::Builder::new()
                .name("lmp-bg-start".to_string())
                .spawn(move || {
                    std::thread::sleep(BACKGROUND_START_DELAY);
                    if let Some(state) = delayed.try_state::<AppState>() {
                        state.start_background_services();
                        tracing::info!("后台服务（文件监控）已启动");
                    }
                })?;

            tracing::info!("Tauri setup 完成，主窗口已创建");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            crate::commands::get_version,
            // ---- 库管理（T02，27 个）----
            crate::commands::library_cmds::get_app_info,
            crate::commands::library_cmds::list_source_folders,
            crate::commands::library_cmds::add_source_folders,
            crate::commands::library_cmds::remove_source_folder,
            crate::commands::library_cmds::start_scan,
            crate::commands::library_cmds::cancel_scan,
            crate::commands::library_cmds::get_scan_progress,
            crate::commands::library_cmds::open_view,
            crate::commands::library_cmds::close_view,
            crate::commands::library_cmds::view_count,
            crate::commands::library_cmds::query_view,
            crate::commands::library_cmds::query_view_albums,
            crate::commands::library_cmds::query_view_artists,
            crate::commands::library_cmds::get_tracks,
            crate::commands::library_cmds::get_album,
            crate::commands::library_cmds::get_artist,
            crate::commands::library_cmds::set_favorite,
            crate::commands::library_cmds::set_rating,
            crate::commands::library_cmds::update_track_tags,
            crate::commands::library_cmds::batch_update_tags,
            crate::commands::library_cmds::rebuild_search_index,
            crate::commands::library_cmds::find_duplicates,
            crate::commands::library_cmds::mark_missing_files,
            crate::commands::library_cmds::purge_missing_files,
            crate::commands::library_cmds::get_lyrics,
            crate::commands::library_cmds::save_manual_lyrics,
            crate::commands::library_cmds::reveal_in_explorer,
            // ---- 搜索（T02，1 个）----
            crate::commands::search_cmds::search,
            // ---- 播放（T03，26 个）----
            crate::commands::playback_cmds::play_track,
            crate::commands::playback_cmds::play_pause,
            crate::commands::playback_cmds::pause,
            crate::commands::playback_cmds::resume,
            crate::commands::playback_cmds::stop,
            crate::commands::playback_cmds::playback_seek,
            crate::commands::playback_cmds::playback_next,
            crate::commands::playback_cmds::playback_prev,
            crate::commands::playback_cmds::set_volume,
            crate::commands::playback_cmds::set_muted,
            crate::commands::playback_cmds::set_play_mode,
            crate::commands::playback_cmds::get_playback_snapshot,
            crate::commands::playback_cmds::set_queue,
            crate::commands::playback_cmds::enqueue_next,
            crate::commands::playback_cmds::append_queue,
            crate::commands::playback_cmds::remove_from_queue,
            crate::commands::playback_cmds::move_queue_item,
            crate::commands::playback_cmds::clear_queue,
            crate::commands::playback_cmds::get_queue,
            crate::commands::playback_cmds::set_equalizer,
            crate::commands::playback_cmds::set_tempo,
            crate::commands::playback_cmds::set_normalize,
            crate::commands::playback_cmds::list_audio_devices,
            crate::commands::playback_cmds::set_audio_device,
            crate::commands::playback_cmds::get_play_history,
            crate::commands::playback_cmds::clear_play_history,
        ])
        .run(tauri::generate_context!())?;

    Ok(())
}

/// 收集命令行 / 文件关联传入的路径（架构 §3.3 `desktop/cli.rs` 的最小实现）。
///
/// T05 会在 `desktop/cli.rs` 里补上单实例转发；这里只做「能用的最小版本」：
/// 跳过以 `-` 开头的开关参数与 Tauri 注入的内部参数，只保留真实存在的路径。
fn collect_launch_files() -> Vec<String> {
    std::env::args()
        .skip(1)
        .filter(|arg| !arg.starts_with('-'))
        .filter(|arg| std::path::Path::new(arg).exists())
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn background_delay_is_half_a_second() {
        assert_eq!(BACKGROUND_START_DELAY.as_millis(), 500);
    }

    #[test]
    fn collect_launch_files_never_panics() {
        // 测试进程自身没有音频参数，函数必须安全返回（可能为空）。
        let files = collect_launch_files();
        assert!(files.iter().all(|file| !file.starts_with('-')));
    }
}

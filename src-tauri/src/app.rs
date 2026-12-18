//! Tauri Builder 组装（架构 §3.3 `app.rs`）：插件、状态、命令、协议、窗口。
//!
//! ## 插件
//!
//! | 插件 | 用途 |
//! | --- | --- |
//! | `single-instance` | 文件关联双击时把路径转发给已在运行的实例（T05） |
//! | `dialog` | 选择音乐文件夹；关闭行为询问 |
//! | `opener` | 在资源管理器中显示文件 / 用默认程序打开 |
//! | `window-state` | 窗口位置 / 大小记忆 |
//! | `autostart` | 开机自启 `[P1]` |
//!
//! `global-shortcut`（全局热键 `[P1]`）与 `tauri-plugin-log`（与 tracing 冲突，
//! 改用 `logging.rs`）暂不注册。
//!
//! ## 桌面集成
//!
//! - `cover://` 自定义协议：`register_uri_scheme_protocol`（封面不经过 IPC）；
//! - 系统托盘：`desktop::tray::init`；
//! - 关闭行为：`on_window_event` 里拦 `CloseRequested`。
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
use crate::desktop::{cli, cover_protocol, tray, window as desktop_window};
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
        // 单实例必须第一个注册：第二个进程在其它插件初始化之前就要把 argv 交出去。
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            cli::handle_second_instance(app, argv);
        }))
        .plugin(tauri_plugin_dialog::init::<tauri::Wry>())
        .plugin(tauri_plugin_opener::init::<tauri::Wry>())
        .plugin(tauri_plugin_window_state::Builder::new().build::<tauri::Wry>())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .register_uri_scheme_protocol(cover_protocol::SCHEME, cover_protocol::handle)
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                desktop_window::on_close_requested(window, api);
            }
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let state = AppState::new(Arc::clone(&shared_paths), handle)?;
            let launch = cli::parse(std::env::args_os());
            state.push_launch_files(launch.files);
            app.manage(state);

            tray::init(app.handle())?;
            if launch.mini {
                desktop_window::apply_mini_mode(app.handle(), true);
            }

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
            // ---- 歌单（T05，9 个）----
            crate::commands::playlist_cmds::list_playlists,
            crate::commands::playlist_cmds::create_playlist,
            crate::commands::playlist_cmds::rename_playlist,
            crate::commands::playlist_cmds::delete_playlist,
            crate::commands::playlist_cmds::add_tracks_to_playlist,
            crate::commands::playlist_cmds::remove_track_from_playlist,
            crate::commands::playlist_cmds::reorder_playlist_track,
            crate::commands::playlist_cmds::export_playlist_m3u,
            crate::commands::playlist_cmds::import_playlist_m3u,
            // ---- 设置（T05，7 个）----
            crate::commands::settings_cmds::get_settings,
            crate::commands::settings_cmds::set_setting,
            crate::commands::settings_cmds::set_theme,
            crate::commands::settings_cmds::get_shortcuts,
            crate::commands::settings_cmds::set_shortcut,
            crate::commands::settings_cmds::set_autostart,
            crate::commands::settings_cmds::set_close_behavior,
            // ---- 系统（T05，7 个；`get_version` 已在上面注册）----
            crate::commands::system_cmds::open_path_externally,
            crate::commands::system_cmds::import_dropped_paths,
            crate::commands::system_cmds::take_launch_files,
            crate::commands::system_cmds::set_mini_mode,
            crate::commands::system_cmds::set_fullscreen,
            crate::commands::system_cmds::quit_app,
            crate::commands::system_cmds::check_webview2,
        ])
        .run(tauri::generate_context!())?;

    Ok(())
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
    fn cli_parse_never_panics_on_real_argv() {
        // 测试进程自身没有音频参数，解析必须安全返回（可能为空）。
        let parsed = cli::parse(std::env::args_os());
        assert!(parsed.files.iter().all(|file| !file.starts_with('-')));
    }
}

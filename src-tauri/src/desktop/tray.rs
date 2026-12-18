//! 系统托盘（架构 §3.3 `desktop/tray.rs`，PRD P0-15）。
//!
//! ## 菜单（4 个必需项 + 显示主窗口）
//!
//! | 菜单项 | 行为 |
//! | --- | --- |
//! | 播放 / 暂停 | `PlaybackEngine::play_pause` |
//! | 上一首 | `PlaybackEngine::prev` |
//! | 下一首 | `PlaybackEngine::next` |
//! | 显示主窗口 | 唤起窗口 |
//! | 退出 | `AppHandle::exit` |
//!
//! 每次点击都会额外发出 `tray://action` 事件（架构 §5.4），前端可以按需订阅。
//!
//! ## 为什么在 Rust 侧直接执行
//!
//! T04 前端**没有**订阅 `tray://action`；如果托盘只发事件，菜单点了没反应。
//! 因此这里「既执行又发事件」，前端将来订阅时不会重复触发副作用。

use tauri::menu::{MenuBuilder, MenuEvent};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

use crate::audio::engine::PlaybackEngine;
use crate::error::AppResult;
use crate::state::AppState;

/// `tray://action` 事件名（架构 §5.4）。
pub const EVT_TRAY_ACTION: &str = "tray://action";

/// 菜单项 id：播放 / 暂停。
pub const ID_PLAY_PAUSE: &str = "tray.playPause";
/// 菜单项 id：上一首。
pub const ID_PREVIOUS: &str = "tray.previous";
/// 菜单项 id：下一首。
pub const ID_NEXT: &str = "tray.next";
/// 菜单项 id：显示主窗口。
pub const ID_SHOW: &str = "tray.show";
/// 菜单项 id：退出。
pub const ID_QUIT: &str = "tray.quit";

/// 托盘图标提示文字。
const TOOLTIP: &str = "静听";

/// `tray://action` 的载荷（与前端 `EventPayloadMap` 对齐）。
#[derive(Clone, serde::Serialize)]
struct TrayActionPayload {
    action: String,
}

/// 创建托盘图标与菜单。应在 `setup` 里调用一次。
pub fn init(app: &AppHandle) -> tauri::Result<()> {
    let menu = MenuBuilder::new(app)
        .text(ID_PLAY_PAUSE, "播放 / 暂停")
        .text(ID_PREVIOUS, "上一首")
        .text(ID_NEXT, "下一首")
        .separator()
        .text(ID_SHOW, "显示主窗口")
        .separator()
        .text(ID_QUIT, "退出静听")
        .build()?;

    TrayIconBuilder::new()
        .icon(tauri::include_image!("icons/32x32.png"))
        .tooltip(TOOLTIP)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| handle_menu_event(app, &event))
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::desktop::window::show_main(tray.app_handle());
            }
        })
        .build(app)?;

    tracing::info!("系统托盘已创建");
    Ok(())
}

/// 处理托盘菜单点击。
fn handle_menu_event(app: &AppHandle, event: &MenuEvent) {
    let id = event.id().0.as_str();
    match id {
        ID_PLAY_PAUSE => {
            emit_action(app, "playPause");
            with_engine(app, |engine| engine.play_pause());
        }
        ID_PREVIOUS => {
            emit_action(app, "previous");
            with_engine(app, |engine| engine.prev());
        }
        ID_NEXT => {
            emit_action(app, "next");
            with_engine(app, |engine| engine.next());
        }
        ID_SHOW => {
            emit_action(app, "show");
            crate::desktop::window::show_main(app);
        }
        ID_QUIT => {
            emit_action(app, "quit");
            tracing::info!("托盘菜单请求退出");
            app.exit(0);
        }
        _ => {}
    }
}

/// 对播放引擎执行一个动作（引擎不可用时只记日志）。
fn with_engine(app: &AppHandle, action: impl FnOnce(&PlaybackEngine) -> AppResult<()>) {
    let Some(state) = app.try_state::<AppState>() else {
        tracing::warn!("应用状态尚未初始化，忽略托盘播放控制");
        return;
    };
    if let Err(err) = action(&state.engine) {
        tracing::warn!(error = %err, "托盘播放控制失败");
    }
}

/// 发出 `tray://action`。
fn emit_action(app: &AppHandle, action: &str) {
    let payload = TrayActionPayload {
        action: action.to_string(),
    };
    if let Err(err) = app.emit(EVT_TRAY_ACTION, payload) {
        tracing::debug!(error = %err, "发送 tray://action 失败");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn menu_ids_are_namespaced() {
        for id in [ID_PLAY_PAUSE, ID_PREVIOUS, ID_NEXT, ID_SHOW, ID_QUIT] {
            assert!(id.starts_with("tray."), "菜单 id 应带命名空间: {id}");
        }
    }

    #[test]
    fn tray_action_payload_uses_action_field() {
        let payload = TrayActionPayload {
            action: "playPause".to_string(),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["action"], "playPause");
    }

    #[test]
    fn event_name_matches_contract() {
        assert_eq!(EVT_TRAY_ACTION, "tray://action");
    }
}

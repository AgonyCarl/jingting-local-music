//! 窗口行为（架构 §3.3 `desktop/window.rs`）。
//!
//! | 职责 | 说明 |
//! | --- | --- |
//! | 关闭按钮 | 读 `closeBehavior`：`tray` 隐藏到托盘 / `quit` 退出 / `ask` 询问一次并记住 |
//! | 迷你模式 | `[P1]` 无边框 + 置顶 + 固定尺寸 |
//! | 全屏 | `set_fullscreen` |
//!
//! ## 为什么在 Rust 侧处理关闭
//!
//! 前端 `src/api/events.ts` 虽然声明了 `window://close-requested` 事件，但 T04
//! 并没有订阅它；关闭行为必须由本模块在 `WindowEvent::CloseRequested` 里直接落地，
//! 否则点关闭按钮会直接杀掉进程、丢失播放状态。事件仍然照发，契约不变。

use std::collections::BTreeMap;

use tauri::{AppHandle, CloseRequestApi, Emitter, LogicalSize, Manager, WebviewWindow, Window};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};

use crate::commands::settings_cmds;
use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// 主窗口 label（与 `tauri.conf.json` 一致）。
pub const MAIN_WINDOW_LABEL: &str = "main";

/// `window://close-requested` 事件名（架构 §5.4）。
pub const EVT_CLOSE_REQUESTED: &str = "window://close-requested";

/// 关闭行为：最小化到托盘。
pub const CLOSE_TRAY: &str = "tray";
/// 关闭行为：直接退出。
pub const CLOSE_QUIT: &str = "quit";
/// 关闭行为：询问。
pub const CLOSE_ASK: &str = "ask";

/// 设置键：`closeBehavior`。
const KEY_CLOSE_BEHAVIOR: &str = "closeBehavior";

/// 普通模式窗口尺寸（与 `tauri.conf.json` 一致）。
const NORMAL_SIZE: (f64, f64) = (1200.0, 800.0);
/// 普通模式最小尺寸。
const NORMAL_MIN_SIZE: (f64, f64) = (960.0, 600.0);
/// 迷你模式窗口尺寸。
const MINI_SIZE: (f64, f64) = (360.0, 72.0);

/// 取主窗口。
pub fn main_window(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(MAIN_WINDOW_LABEL)
}

/// 显示并聚焦主窗口（托盘左键 / 第二个实例唤起时用）。
pub fn show_main(app: &AppHandle) {
    let Some(window) = main_window(app) else {
        return;
    };
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

/// 隐藏主窗口到托盘。
pub fn hide_main(app: &AppHandle) {
    if let Some(window) = main_window(app) {
        let _ = window.hide();
    }
}

/// 切换迷你模式 `[P1]`。
pub fn apply_mini_mode(app: &AppHandle, enabled: bool) {
    let Some(window) = main_window(app) else {
        return;
    };

    if enabled {
        let _ = window.set_decorations(false);
        let _ = window.set_always_on_top(true);
        let _ = window.set_resizable(false);
        let _ = window.set_min_size(Some(LogicalSize::new(MINI_SIZE.0, MINI_SIZE.1)));
        let _ = window.set_size(LogicalSize::new(MINI_SIZE.0, MINI_SIZE.1));
    } else {
        let _ = window.set_decorations(true);
        let _ = window.set_always_on_top(false);
        let _ = window.set_resizable(true);
        let _ = window.set_min_size(Some(LogicalSize::new(
            NORMAL_MIN_SIZE.0,
            NORMAL_MIN_SIZE.1,
        )));
        let _ = window.set_size(LogicalSize::new(NORMAL_SIZE.0, NORMAL_SIZE.1));
        let _ = window.center();
    }

    tracing::info!(enabled, "迷你模式已切换");
}

/// 切换全屏。
pub fn set_fullscreen(app: &AppHandle, enabled: bool) -> AppResult<()> {
    let window = main_window(app)
        .ok_or_else(|| AppError::Internal("主窗口不存在".to_string()))?;
    window
        .set_fullscreen(enabled)
        .map_err(|err| AppError::Internal(format!("切换全屏失败: {err}")))
}

/// 处理 `WindowEvent::CloseRequested`。
///
/// - `tray`（默认）：阻止关闭并隐藏窗口；
/// - `quit`：放行，进程随之退出；
/// - `ask`：阻止关闭，弹原生对话框询问，选择会被写回 `closeBehavior` 记住。
pub fn on_close_requested(window: &Window, api: &CloseRequestApi) {
    let app = window.app_handle();
    emit_close_requested(app);

    let Some(state) = app.try_state::<AppState>() else {
        return;
    };

    let behavior = settings_cmds::read_string_setting(&state, KEY_CLOSE_BEHAVIOR)
        .unwrap_or_else(|| CLOSE_TRAY.to_string());

    match behavior.as_str() {
        CLOSE_QUIT => {}
        CLOSE_ASK => {
            api.prevent_close();
            ask_close_behavior(app);
        }
        _ => {
            api.prevent_close();
            let _ = window.hide();
        }
    }
}

/// 询问关闭行为（原生对话框，不依赖前端）。
fn ask_close_behavior(app: &AppHandle) {
    let handle = app.clone();
    app.dialog()
        .message(
            "关闭主窗口时，是最小化到系统托盘，还是直接退出静听？\n\n\
             你的选择会被记住，随时可以在「设置 → 通用」里重新修改。",
        )
        .title("静听")
        .buttons(MessageDialogButtons::OkCancelCustom(
            "最小化到托盘".to_string(),
            "退出".to_string(),
        ))
        .show(move |to_tray| apply_remembered_choice(&handle, to_tray));
}

/// 记住用户的选择并执行。
fn apply_remembered_choice(app: &AppHandle, to_tray: bool) {
    let value = if to_tray { CLOSE_TRAY } else { CLOSE_QUIT };
    if let Err(err) = settings_cmds::persist_setting(
        app,
        KEY_CLOSE_BEHAVIOR,
        serde_json::Value::String(value.to_string()),
    ) {
        tracing::warn!(error = %err, "记住关闭行为失败");
    }

    if to_tray {
        hide_main(app);
    } else {
        app.exit(0);
    }
}

/// 发出 `window://close-requested`（载荷为空对象，与前端契约一致）。
fn emit_close_requested(app: &AppHandle) {
    let payload: BTreeMap<String, String> = BTreeMap::new();
    if let Err(err) = app.emit(EVT_CLOSE_REQUESTED, payload) {
        tracing::debug!(error = %err, "发送 window://close-requested 失败");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn close_behavior_values_match_frontend_union() {
        assert_eq!(CLOSE_TRAY, "tray");
        assert_eq!(CLOSE_QUIT, "quit");
        assert_eq!(CLOSE_ASK, "ask");
        assert_eq!(KEY_CLOSE_BEHAVIOR, "closeBehavior");
    }

    #[test]
    fn mini_mode_is_smaller_than_normal() {
        assert!(MINI_SIZE.0 < NORMAL_MIN_SIZE.0);
        assert!(MINI_SIZE.1 < NORMAL_MIN_SIZE.1);
    }

    #[test]
    fn close_requested_payload_is_empty_object() {
        let payload: BTreeMap<String, String> = BTreeMap::new();
        let json = serde_json::to_value(&payload).unwrap();
        assert!(json.as_object().unwrap().is_empty());
    }
}

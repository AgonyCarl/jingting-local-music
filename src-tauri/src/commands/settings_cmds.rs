//! 设置命令（架构 §3.3 `commands/settings_cmds.rs`、§5.3）——共 7 个。
//!
//! ## 与 T04 前端的契约（不可改动）
//!
//! - `get_settings` 返回自由 KV，键名 **camelCase**：
//!   `theme` / `closeBehavior` / `autostart` / `minimizeToTray` / `scanOnStartup` /
//!   `watchFolders` / `resumeOnStartup` / `supportedExtensions` / `fontSize` /
//!   `coverRadius` / `language` / `outputDevice` / `eq` / `normalize`；
//!   默认值与键集合由 [`crate::db::settings_repo::defaults`] 单一来源给出。
//! - `set_setting` 只接受上述键，未知键返回 `invalid_argument`；
//! - 任何设置变更都会发出 `settings://changed`（载荷 `{ key, value }`）。
//!
//! ## 副作用
//!
//! 写入数据库之后会**立即生效**（而不是等下次启动）：
//! `watchFolders` → 同步文件监控目录、`eq` / `normalize` / `outputDevice` → 播放引擎、
//! `autostart` → 开机自启注册表项。

use std::path::PathBuf;

use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::AutoLaunchManager;

use crate::db::settings_repo;
use crate::dto::{EqConfig, ShortcutBinding};
use crate::error::{AppError, AppResult};
use crate::library::now_ms;
use crate::state::{AppState, EVT_SETTINGS_CHANGED};

/// 设置键：`theme`。
pub const KEY_THEME: &str = "theme";
/// 设置键：`closeBehavior`。
pub const KEY_CLOSE_BEHAVIOR: &str = "closeBehavior";
/// 设置键：`autostart`。
pub const KEY_AUTOSTART: &str = "autostart";
/// 设置键：`watchFolders`。
pub const KEY_WATCH_FOLDERS: &str = "watchFolders";
/// 设置键：`eq`。
pub const KEY_EQ: &str = "eq";
/// 设置键：`normalize`。
pub const KEY_NORMALIZE: &str = "normalize";
/// 设置键：`outputDevice`。
pub const KEY_OUTPUT_DEVICE: &str = "outputDevice";
/// 设置键：`supportedExtensions`。
pub const KEY_SUPPORTED_EXTENSIONS: &str = "supportedExtensions";

/// 合法主题值（与前端 `Theme` 联合类型一致）。
pub const THEMES: [&str; 3] = ["dark", "light", "system"];

/// 合法关闭行为值（与前端 `CloseBehavior` 联合类型一致）。
pub const CLOSE_BEHAVIORS: [&str; 3] = ["tray", "quit", "ask"];

/// `settings://changed` 的载荷（与前端 `EventPayloadMap` 对齐）。
#[derive(Clone, serde::Serialize)]
struct SettingsChangedPayload {
    key: String,
    value: Value,
}

/// 键是否属于 `get_settings` 的返回集合。
fn is_known_key(key: &str) -> bool {
    settings_repo::defaults()
        .iter()
        .any(|(name, _)| *name == key)
}

/// 写入单项设置并立即生效，同时发出 `settings://changed`。
///
/// 供命令层与桌面集成（托盘 / 关闭行为记忆）共用。
pub(crate) fn persist_setting(app: &AppHandle, key: &str, value: Value) -> AppResult<()> {
    if !is_known_key(key) {
        return Err(AppError::InvalidArgument(format!("未知设置键: {key}")));
    }

    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| AppError::Internal("应用状态尚未初始化".to_string()))?;

    let now = now_ms();
    let owned_key = key.to_string();
    let stored = value.clone();
    state
        .db
        .write_tx(move |tx| settings_repo::set(tx, &owned_key, &stored, now))?;

    apply_side_effects(app, &state, key, &value);
    emit_changed(app, key, &value);
    Ok(())
}

/// 读一个字符串型设置（不存在 / 类型不符时返回 `None`）。
pub(crate) fn read_string_setting(state: &AppState, key: &str) -> Option<String> {
    let stored = state.db.read(|conn| settings_repo::get(conn, key)).ok()??;
    match stored {
        Value::String(text) => Some(text),
        _ => None,
    }
}

/// 读参与扫描的扩展名（小写、不含点）；设置缺失时回退到 walker 默认值。
pub(crate) fn read_supported_extensions(state: &AppState) -> Vec<String> {
    let stored = state
        .db
        .read(|conn| settings_repo::get(conn, KEY_SUPPORTED_EXTENSIONS))
        .ok()
        .flatten();

    if let Some(Value::Array(items)) = stored {
        let list: Vec<String> = items
            .iter()
            .filter_map(|item| item.as_str())
            .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
            .filter(|ext| !ext.is_empty())
            .collect();
        if !list.is_empty() {
            return list;
        }
    }

    crate::library::walker::DEFAULT_EXTENSIONS
        .iter()
        .map(|ext| (*ext).to_string())
        .collect()
}

/// 把设置变更立刻作用到运行时（失败只记日志，不回滚已写入的设置）。
fn apply_side_effects(app: &AppHandle, state: &AppState, key: &str, value: &Value) {
    match key {
        KEY_WATCH_FOLDERS => apply_watch_folders(state, value.as_bool().unwrap_or(true)),
        KEY_EQ => match serde_json::from_value::<EqConfig>(value.clone()) {
            Ok(config) => {
                if let Err(err) = state.engine.set_eq(config) {
                    tracing::warn!(error = %err, "应用均衡器设置失败");
                }
            }
            Err(err) => tracing::warn!(error = %err, "均衡器设置格式非法，已忽略"),
        },
        KEY_NORMALIZE => {
            if let Err(err) = state.engine.set_normalize(value.as_bool().unwrap_or(false)) {
                tracing::warn!(error = %err, "应用响度归一化设置失败");
            }
        }
        KEY_OUTPUT_DEVICE => {
            let device = match value {
                Value::String(text) if !text.trim().is_empty() => Some(text.clone()),
                _ => None,
            };
            if let Err(err) = state.engine.set_output_device(device) {
                tracing::warn!(error = %err, "应用输出设备设置失败");
            }
        }
        KEY_AUTOSTART => apply_autostart(app, value.as_bool().unwrap_or(false)),
        _ => {}
    }
}

/// 同步文件监控目录（关闭时清空监控列表）。
fn apply_watch_folders(state: &AppState, enabled: bool) {
    if enabled {
        state.refresh_watch_folders();
        return;
    }
    let Some(watcher) = state.watcher.as_ref() else {
        return;
    };
    let empty: Vec<PathBuf> = Vec::new();
    if let Err(err) = watcher.sync(&empty) {
        tracing::warn!(error = %err, "关闭文件监控失败");
    }
}

/// 应用开机自启（插件未注册时只记日志）。
fn apply_autostart(app: &AppHandle, enabled: bool) {
    let Some(manager) = app.try_state::<AutoLaunchManager>() else {
        tracing::warn!(enabled, "开机自启插件未注册，已忽略本次设置");
        return;
    };
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    if let Err(err) = result {
        tracing::warn!(error = ?err, enabled, "设置开机自启失败");
    }
}

/// 发出 `settings://changed`。
fn emit_changed(app: &AppHandle, key: &str, value: &Value) {
    let payload = SettingsChangedPayload {
        key: key.to_string(),
        value: value.clone(),
    };
    if let Err(err) = app.emit(EVT_SETTINGS_CHANGED, payload) {
        tracing::debug!(error = %err, "发送 settings://changed 失败");
    }
}

/* ===================== 命令 ===================== */

/// 读取全部设置（默认值 + 用户覆盖，快捷键不在其中）。
#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> AppResult<Map<String, Value>> {
    state.db.read(settings_repo::merged)
}

/// 写入单项设置。
#[tauri::command]
pub fn set_setting(app: AppHandle, key: String, value: Value) -> AppResult<()> {
    persist_setting(&app, &key, value)
}

/// 切换主题（`dark` / `light` / `system`）。
#[tauri::command]
pub fn set_theme(app: AppHandle, theme: String) -> AppResult<()> {
    if !THEMES.contains(&theme.as_str()) {
        return Err(AppError::InvalidArgument(format!(
            "未知主题 \"{theme}\"（应为 dark / light / system）"
        )));
    }
    persist_setting(&app, KEY_THEME, Value::String(theme))
}

/// 读取全部快捷键绑定（默认值 + 用户覆盖）。
#[tauri::command]
pub fn get_shortcuts(state: State<'_, AppState>) -> AppResult<Vec<ShortcutBinding>> {
    state.db.read(settings_repo::shortcuts)
}

/// 自定义快捷键 `[P1]`；`accelerator = null` 表示解除绑定。
#[tauri::command]
pub fn set_shortcut(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    accelerator: Option<String>,
) -> AppResult<()> {
    let now = now_ms();
    let value = match accelerator.as_deref() {
        Some(text) if !text.trim().is_empty() => Value::String(text.trim().to_string()),
        _ => Value::Null,
    };

    let owned_action = action.clone();
    state.db.write_tx(move |tx| {
        settings_repo::set_shortcut(tx, &owned_action, accelerator.as_deref(), now)
    })?;

    // 快捷键不进 `get_settings`，但仍通知前端（键带 `shortcut.` 前缀，前端会忽略）。
    let event_key = format!("{}{action}", settings_repo::SHORTCUT_KEY_PREFIX);
    emit_changed(&app, &event_key, &value);
    Ok(())
}

/// 开关开机自启。
#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> AppResult<()> {
    persist_setting(&app, KEY_AUTOSTART, Value::Bool(enabled))
}

/// 设置关闭按钮行为（`tray` / `quit` / `ask`）。
#[tauri::command]
pub fn set_close_behavior(app: AppHandle, behavior: String) -> AppResult<()> {
    if !CLOSE_BEHAVIORS.contains(&behavior.as_str()) {
        return Err(AppError::InvalidArgument(format!(
            "未知关闭行为 \"{behavior}\"（应为 tray / quit / ask）"
        )));
    }
    persist_setting(&app, KEY_CLOSE_BEHAVIOR, Value::String(behavior))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn every_frontend_key_is_known() {
        for key in [
            "theme",
            "closeBehavior",
            "autostart",
            "minimizeToTray",
            "scanOnStartup",
            "watchFolders",
            "resumeOnStartup",
            "supportedExtensions",
            "fontSize",
            "coverRadius",
            "language",
            "outputDevice",
            "eq",
            "normalize",
        ] {
            assert!(is_known_key(key), "缺少设置键 {key}");
        }
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(!is_known_key("nope"));
        assert!(!is_known_key("shortcut.mute"));
        assert!(!is_known_key(""));
    }

    #[test]
    fn enum_values_match_frontend_unions() {
        assert_eq!(THEMES, ["dark", "light", "system"]);
        assert_eq!(CLOSE_BEHAVIORS, ["tray", "quit", "ask"]);
    }

    #[test]
    fn settings_changed_payload_uses_key_and_value() {
        let payload = SettingsChangedPayload {
            key: "theme".to_string(),
            value: Value::String("light".to_string()),
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["key"], "theme");
        assert_eq!(json["value"], "light");
    }
}

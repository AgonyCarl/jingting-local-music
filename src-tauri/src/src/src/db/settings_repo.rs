//! 设置 KV repo（架构 §3.3 `db/settings_repo.rs`、§4.1 `setting`）。
//!
//! `setting.value` 一律存 **JSON 文本**，读取时反序列化为
//! [`serde_json::Value`]，因此 `get_settings` 可以直接返回自由 KV。
//!
//! 默认值集中定义在 [`defaults`]，与 T04 前端 `src/stores/settings.ts`
//! 的 `defaultSettings()` **键名与取值必须完全一致**（T04 接口约定 2）。

use std::collections::BTreeMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::dto::ShortcutBinding;
use crate::error::{AppError, AppResult};

/// 快捷键键前缀（`setting.key = shortcut.<action>`）。
pub const SHORTCUT_KEY_PREFIX: &str = "shortcut.";

/// 默认快捷键表：`(action, accelerator, 描述)`。
///
/// action 名与 T04 `src/composables/useShortcuts.ts` 的 `ShortcutAction` 逐字一致，
/// accelerator 采用 `Ctrl+Shift+K` 风格（T04 接口约定 4）。
pub const DEFAULT_SHORTCUTS: [(&str, &str, &str); 14] = [
    ("playPause", "Space", "播放 / 暂停"),
    ("seekBackward", "Left", "快退 5 秒"),
    ("seekForward", "Right", "快进 5 秒"),
    ("previous", "Ctrl+Left", "上一首"),
    ("next", "Ctrl+Right", "下一首"),
    ("volumeUp", "Up", "音量 +5%"),
    ("volumeDown", "Down", "音量 -5%"),
    ("mute", "M", "静音"),
    ("focusSearch", "Ctrl+F", "聚焦搜索框"),
    ("toggleLyrics", "Ctrl+L", "打开 / 关闭歌词面板"),
    ("toggleQueue", "Ctrl+Q", "打开 / 关闭队列"),
    ("newPlaylist", "Ctrl+N", "新建歌单"),
    ("fullscreen", "F11", "全屏"),
    ("escape", "Escape", "关闭弹层 / 退出全屏"),
];

/// 全部设置项默认值（键名为 camelCase，与前端 `UiSettings` 对齐）。
pub fn defaults() -> Vec<(&'static str, serde_json::Value)> {
    vec![
        ("theme", serde_json::json!("dark")),
        ("closeBehavior", serde_json::json!("tray")),
        ("autostart", serde_json::json!(false)),
        ("minimizeToTray", serde_json::json!(true)),
        ("scanOnStartup", serde_json::json!(false)),
        ("watchFolders", serde_json::json!(true)),
        ("resumeOnStartup", serde_json::json!(true)),
        (
            "supportedExtensions",
            serde_json::json!(["mp3", "flac", "wav", "ogg", "m4a"]),
        ),
        ("fontSize", serde_json::json!(14)),
        ("coverRadius", serde_json::json!(4)),
        ("language", serde_json::json!("zh-CN")),
        ("outputDevice", serde_json::Value::Null),
        (
            "eq",
            serde_json::json!({
                "enabled": false,
                "preset": "flat",
                "bands": [0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
            }),
        ),
        ("normalize", serde_json::json!(false)),
    ]
}

/// 读单个设置项的原始 JSON 文本。
pub fn get_raw(conn: &Connection, key: &str) -> AppResult<Option<String>> {
    let value = conn
        .query_row(
            "SELECT value FROM setting WHERE key = ?1",
            params![key],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(value)
}

/// 读单个设置项（已解析）。不存在时返回 `None`。
pub fn get(conn: &Connection, key: &str) -> AppResult<Option<serde_json::Value>> {
    let Some(raw) = get_raw(conn, key)? else {
        return Ok(None);
    };
    let parsed = serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(serde_json::Value::Null);
    Ok(Some(parsed))
}

/// 写入单个设置项（值序列化为 JSON 文本）。
pub fn set(conn: &Connection, key: &str, value: &serde_json::Value, now: i64) -> AppResult<()> {
    if key.trim().is_empty() {
        return Err(AppError::InvalidArgument("设置键为空".to_string()));
    }
    let text = serde_json::to_string(value)
        .map_err(|err| AppError::Internal(format!("设置值序列化失败: {err}")))?;
    conn.execute(
        "INSERT INTO setting (key, value, updated_at) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![key, text, now],
    )?;
    Ok(())
}

/// 删除单个设置项。
pub fn delete(conn: &Connection, key: &str) -> AppResult<()> {
    conn.execute("DELETE FROM setting WHERE key = ?1", params![key])?;
    Ok(())
}

/// 读出全部设置项（原始 JSON 文本）。
pub fn all_raw(conn: &Connection) -> AppResult<BTreeMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, value FROM setting ORDER BY key")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = BTreeMap::new();
    for row in rows {
        let (key, value) = row?;
        out.insert(key, value);
    }
    Ok(out)
}

/// 合并默认值与已存值，得到 `get_settings` 的返回体。
///
/// 快捷键（`shortcut.*`）不在返回体里，由 `get_shortcuts` 单独给出。
pub fn merged(conn: &Connection) -> AppResult<serde_json::Map<String, serde_json::Value>> {
    let mut out = serde_json::Map::new();
    for (key, value) in defaults() {
        out.insert(key.to_string(), value);
    }
    for (key, raw) in all_raw(conn)? {
        if key.starts_with(SHORTCUT_KEY_PREFIX) {
            continue;
        }
        let parsed =
            serde_json::from_str::<serde_json::Value>(&raw).unwrap_or(serde_json::Value::Null);
        out.insert(key, parsed);
    }
    Ok(out)
}

/// 读出全部快捷键绑定（默认值 + 用户覆盖）。
pub fn shortcuts(conn: &Connection) -> AppResult<Vec<ShortcutBinding>> {
    let stored = all_raw(conn)?;
    let mut out = Vec::with_capacity(DEFAULT_SHORTCUTS.len());
    for (action, default_accel, description) in DEFAULT_SHORTCUTS {
        let key = format!("{SHORTCUT_KEY_PREFIX}{action}");
        let accelerator = match stored.get(&key) {
            Some(raw) => serde_json::from_str::<serde_json::Value>(raw)
                .ok()
                .and_then(|value| match value {
                    serde_json::Value::String(text) => Some(Some(text)),
                    serde_json::Value::Null => Some(None),
                    _ => None,
                })
                .unwrap_or_else(|| Some(default_accel.to_string())),
            None => Some(default_accel.to_string()),
        };
        out.push(ShortcutBinding {
            action: action.to_string(),
            accelerator,
            default_accelerator: Some(default_accel.to_string()),
            description: description.to_string(),
            global: false,
        });
    }
    Ok(out)
}

/// 写入单个快捷键绑定。`accelerator = None` 表示解除绑定。
pub fn set_shortcut(
    conn: &Connection,
    action: &str,
    accelerator: Option<&str>,
    now: i64,
) -> AppResult<()> {
    if !DEFAULT_SHORTCUTS.iter().any(|(name, _, _)| *name == action) {
        return Err(AppError::InvalidArgument(format!(
            "未知快捷键动作: {action}"
        )));
    }
    let key = format!("{SHORTCUT_KEY_PREFIX}{action}");
    let value = match accelerator {
        Some(text) if !text.trim().is_empty() => serde_json::Value::String(text.trim().to_string()),
        _ => serde_json::Value::Null,
    };
    set(conn, &key, &value, now)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::db::migrations;
    use crate::db::pool::init_pragmas;

    fn migrated() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_pragmas(&conn).unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    #[test]
    fn merged_contains_every_frontend_key() {
        let conn = migrated();
        let map = merged(&conn).unwrap();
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
            assert!(map.contains_key(key), "缺少设置键 {key}");
        }
        assert_eq!(map["theme"], serde_json::json!("dark"));
        assert_eq!(map["fontSize"], serde_json::json!(14));
        assert!(map["outputDevice"].is_null());
        assert_eq!(map["eq"]["bands"].as_array().unwrap().len(), 10);
    }

    #[test]
    fn set_overrides_default_and_round_trips() {
        let conn = migrated();
        set(&conn, "theme", &serde_json::json!("light"), 1).unwrap();
        set(&conn, "fontSize", &serde_json::json!(16), 1).unwrap();
        let map = merged(&conn).unwrap();
        assert_eq!(map["theme"], serde_json::json!("light"));
        assert_eq!(map["fontSize"], serde_json::json!(16));
        assert_eq!(
            get(&conn, "theme").unwrap(),
            Some(serde_json::json!("light"))
        );
        assert!(get(&conn, "nope").unwrap().is_none());
    }

    #[test]
    fn set_rejects_blank_key() {
        let conn = migrated();
        assert!(set(&conn, "  ", &serde_json::json!(1), 0).is_err());
    }

    #[test]
    fn shortcuts_default_to_frontend_table() {
        let conn = migrated();
        let list = shortcuts(&conn).unwrap();
        assert_eq!(list.len(), 14);
        let play_pause = list.iter().find(|s| s.action == "playPause").unwrap();
        assert_eq!(play_pause.accelerator.as_deref(), Some("Space"));
        assert_eq!(play_pause.default_accelerator.as_deref(), Some("Space"));
        assert!(!play_pause.global);
    }

    #[test]
    fn shortcut_override_and_unbind() {
        let conn = migrated();
        set_shortcut(&conn, "focusSearch", Some("Ctrl+Shift+K"), 1).unwrap();
        let list = shortcuts(&conn).unwrap();
        let item = list.iter().find(|s| s.action == "focusSearch").unwrap();
        assert_eq!(item.accelerator.as_deref(), Some("Ctrl+Shift+K"));
        assert_eq!(item.default_accelerator.as_deref(), Some("Ctrl+F"));

        set_shortcut(&conn, "focusSearch", None, 2).unwrap();
        let list = shortcuts(&conn).unwrap();
        let item = list.iter().find(|s| s.action == "focusSearch").unwrap();
        assert!(item.accelerator.is_none());
    }

    #[test]
    fn shortcut_keys_never_leak_into_settings() {
        let conn = migrated();
        set_shortcut(&conn, "mute", Some("Ctrl+M"), 1).unwrap();
        let map = merged(&conn).unwrap();
        assert!(!map.contains_key("shortcut.mute"));
    }

    #[test]
    fn unknown_shortcut_action_is_rejected() {
        let conn = migrated();
        let err = set_shortcut(&conn, "nope", Some("Ctrl+X"), 0).unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
    }
}

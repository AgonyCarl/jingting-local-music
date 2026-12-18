//! 设置与系统信息 DTO（架构 §4.3 / §5.3）。
//!
//! 说明：`get_settings` 命令返回的是自由 KV（`Map<String, Value>`），
//! [`AppSettings`] 是前端使用的"强类型视图"，由 T05 负责与 KV 互转。

use serde::{Deserialize, Serialize};

use crate::dto::playback::{EqConfig, PlayMode};

/// 主题。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    System,
}

/// 关闭按钮行为。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CloseBehavior {
    /// 最小化到托盘。
    Tray,
    /// 直接退出。
    Quit,
    /// 每次询问。
    Ask,
}

/// 应用设置（强类型视图）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: Theme,
    pub close_behavior: CloseBehavior,
    pub autostart: bool,
    pub minimize_to_tray: bool,
    pub scan_on_startup: bool,
    pub watch_folders: bool,
    pub resume_on_startup: bool,
    pub volume: f32,
    pub muted: bool,
    pub play_mode: PlayMode,
    pub normalize: bool,
    pub tempo: f32,
    pub eq: EqConfig,
    pub output_device: Option<String>,
    /// 参与扫描的扩展名（小写，不含点）。
    pub supported_extensions: Vec<String>,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: Theme::Dark,
            close_behavior: CloseBehavior::Tray,
            autostart: false,
            minimize_to_tray: true,
            scan_on_startup: true,
            watch_folders: true,
            resume_on_startup: true,
            volume: 0.8,
            muted: false,
            play_mode: PlayMode::Sequence,
            normalize: false,
            tempo: 1.0,
            eq: EqConfig::default(),
            output_device: None,
            supported_extensions: vec![
                "mp3".to_string(),
                "flac".to_string(),
                "wav".to_string(),
                "ogg".to_string(),
                "m4a".to_string(),
            ],
        }
    }
}

/// 持久化的播放状态（用于重启后恢复队列与进度）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlayerState {
    pub track_id: Option<i64>,
    pub queue: Vec<i64>,
    pub cursor: u32,
    pub position_ms: u64,
    pub volume: f32,
    pub muted: bool,
    pub mode: PlayMode,
}

/// 快捷键绑定（`get_shortcuts`）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutBinding {
    /// 动作标识，如 `play_pause` / `next` / `prev`。
    pub action: String,
    /// 当前绑定；`None` 表示未绑定。
    pub accelerator: Option<String>,
    /// 默认绑定，用于"恢复默认"。
    pub default_accelerator: Option<String>,
    pub description: String,
    /// true = 系统级全局热键；false = 仅应用内生效。
    pub global: bool,
}

/// 应用信息（`get_app_info`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    pub log_dir: String,
    pub cover_dir: String,
    pub exe_path: String,
    pub portable: bool,
    /// 数据库文件字节数；数据库尚未创建时为 0。
    pub db_size_bytes: u64,
}

/// WebView2 运行时状态（`check_webview2`，纯本地诊断，不联网）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WebView2Status {
    pub installed: bool,
    pub version: Option<String>,
    pub path: Option<String>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn enums_are_lowercase() {
        assert_eq!(serde_json::to_value(Theme::System).unwrap(), "system");
        assert_eq!(serde_json::to_value(CloseBehavior::Tray).unwrap(), "tray");
    }

    #[test]
    fn default_settings_serialize_with_camel_case() {
        let json = serde_json::to_value(AppSettings::default()).unwrap();
        assert_eq!(json["closeBehavior"], "tray");
        assert!(json["minimizeToTray"].as_bool().unwrap());
        assert!(json["scanOnStartup"].as_bool().unwrap());
        assert_eq!(json["playMode"], "sequence");
        assert_eq!(json["outputDevice"], serde_json::Value::Null);
        assert_eq!(json["supportedExtensions"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn app_info_uses_camel_case_keys() {
        let info = AppInfo {
            version: "0.1.0".to_string(),
            data_dir: "C:\\Users\\***\\AppData\\Roaming\\LocalMusicPlayer".to_string(),
            log_dir: "logs".to_string(),
            cover_dir: "covers".to_string(),
            exe_path: "C:\\app\\LocalMusicPlayer.exe".to_string(),
            portable: false,
            db_size_bytes: 0,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["dataDir"], info.data_dir);
        assert_eq!(json["exePath"], info.exe_path);
        assert_eq!(json["dbSizeBytes"], 0);
    }
}

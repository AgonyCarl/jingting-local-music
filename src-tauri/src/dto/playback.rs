//! 播放相关 DTO（架构 §4.3 `dto/playback.rs`）。

use serde::{Deserialize, Serialize};

use crate::dto::track::Track;

/// 播放模式。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PlayMode {
    /// 顺序播放（播完队列末尾即停）。
    Sequence,
    /// 列表循环。
    LoopAll,
    /// 单曲循环。
    LoopOne,
    /// 随机播放。
    Shuffle,
}

/// 播放状态快照（`get_playback_snapshot` 与 `playback://state` 事件共用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackSnapshot {
    pub track_id: Option<i64>,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub playing: bool,
    pub volume: f32,
    pub muted: bool,
    pub mode: PlayMode,
    pub queue_len: u32,
    pub queue_cursor: u32,
    pub tempo: f32,
    pub eq_enabled: bool,
    pub normalize: bool,
}

/// 10 段均衡器配置（`set_equalizer`）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct EqConfig {
    pub enabled: bool,
    pub preset: String,
    /// 10 段增益（dB），顺序对应 31/62/125/250/500/1k/2k/4k/8k/16k Hz。
    pub bands: [f32; 10],
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            preset: "flat".to_string(),
            bands: [0.0; 10],
        }
    }
}

/// 播放队列（`get_queue`）。曲目列表按 `offset` 分页，单页上限 500。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct QueuePayload {
    pub track_ids: Vec<i64>,
    pub tracks: Vec<Track>,
    pub cursor: u32,
    pub total: u32,
    pub offset: u32,
    pub mode: PlayMode,
}

/// 音频输出设备（`list_audio_devices`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn play_mode_is_lowercase() {
        assert_eq!(
            serde_json::to_value(PlayMode::LoopAll).unwrap(),
            "loopall"
        );
        assert_eq!(
            serde_json::to_value(PlayMode::LoopOne).unwrap(),
            "loopone"
        );
        let parsed: PlayMode = serde_json::from_str("\"shuffle\"").unwrap();
        assert_eq!(parsed, PlayMode::Shuffle);
    }

    #[test]
    fn snapshot_uses_camel_case_keys() {
        let snapshot = PlaybackSnapshot {
            track_id: Some(7),
            position_ms: 1_000,
            duration_ms: 2_000,
            playing: true,
            volume: 0.8,
            muted: false,
            mode: PlayMode::Sequence,
            queue_len: 10,
            queue_cursor: 3,
            tempo: 1.0,
            eq_enabled: false,
            normalize: false,
        };
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(json["trackId"], 7);
        assert_eq!(json["positionMs"], 1_000);
        assert_eq!(json["durationMs"], 2_000);
        assert_eq!(json["queueLen"], 10);
        assert_eq!(json["queueCursor"], 3);
        assert!(!json["eqEnabled"].as_bool().unwrap());
        assert_eq!(json["mode"], "sequence");
    }

    #[test]
    fn eq_config_accepts_ten_bands() {
        let cfg: EqConfig =
            serde_json::from_str(r#"{"enabled":true,"preset":"rock","bands":[0,1,2,3,4,5,6,7,8,9]}"#)
                .unwrap();
        assert!(cfg.enabled);
        assert_eq!(cfg.bands.len(), 10);
        assert_eq!(cfg.bands[9], 9.0);
        assert_eq!(EqConfig::default().bands.len(), 10);
    }
}

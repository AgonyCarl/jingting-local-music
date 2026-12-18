//! 曲目相关 DTO（架构 §4.3 `dto/track.rs`）。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// 曲目（前端列表 / 详情展示用）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: String,
    pub title_sort: String,
    pub artist_id: i64,
    pub artist_name: String,
    pub album_id: i64,
    pub album_title: String,
    pub genre: String,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: u64,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub format: String,
    pub cover_key: Option<String>,
    pub favorite: bool,
    pub play_count: u32,
    /// 0 = 正常，1 = 文件缺失。
    pub status: u8,
}

/// 扫描产出、写库用的行对象（不出 Rust 边界，故不实现 `Serialize`）。
#[derive(Debug, Clone)]
pub struct TrackRow {
    pub source_id: Option<i64>,
    pub path: PathBuf,
    pub path_hash: [u8; 16],
    pub file_size: u64,
    pub mtime: i64,
    pub ctime: i64,
    pub format: String,
    pub codec: String,
    pub duration_ms: u64,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u16>,
    pub bits_per_sample: Option<u16>,
    pub title: String,
    pub title_sort: String,
    pub artist_name: String,
    pub album_title: String,
    pub album_artist_name: String,
    pub genre: String,
    pub year: Option<i32>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub composer: String,
    pub comment: String,
    pub lyrics_embedded: Option<String>,
    pub lrc_path: Option<PathBuf>,
    pub cover_key: Option<String>,
    pub cover_source: Option<String>,
    pub loudness_lufs: Option<f32>,
    pub tag_encoding: String,
}

/// 标签补丁：缺省字段表示不改。
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct TagPatch {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track_no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disc_no: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub composer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lyrics: Option<String>,
    /// false = 仅改库；true = 同时写回文件标签。
    #[serde(default)]
    pub write_to_file: bool,
}

/// 重复曲目分组（`find_duplicates`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    /// 判定依据的签名（内容哈希或标签组合）。
    pub signature: String,
    /// 判定原因：`content_hash` / `tag` / `path`。
    pub reason: String,
    pub track_ids: Vec<i64>,
    pub tracks: Vec<Track>,
}

/// 歌词来源。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LyricsSource {
    /// 外挂 `.lrc` 文件。
    Lrc,
    /// 文件内嵌歌词标签。
    Embedded,
    /// 用户手工录入。
    Manual,
}

/// 歌词载荷（`get_lyrics`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LyricsPayload {
    pub source: LyricsSource,
    /// 原始歌词文本（LRC 或纯文本）。
    pub text: String,
    /// 歌词时间偏移（毫秒，可为负）。
    pub offset_ms: i64,
    /// 外挂 LRC 文件路径（仅 `source = lrc` 时有值）。
    pub lrc_path: Option<String>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn sample_track() -> Track {
        Track {
            id: 1,
            path: "D:\\Music\\a.flac".to_string(),
            title: "示例".to_string(),
            title_sort: "示例".to_string(),
            artist_id: 2,
            artist_name: "歌手".to_string(),
            album_id: 3,
            album_title: "专辑".to_string(),
            genre: "Pop".to_string(),
            year: Some(2020),
            track_no: Some(7),
            disc_no: None,
            duration_ms: 210_000,
            bitrate: Some(900_000),
            sample_rate: Some(44_100),
            channels: Some(2),
            format: "flac".to_string(),
            cover_key: None,
            favorite: false,
            play_count: 0,
            status: 0,
        }
    }

    #[test]
    fn track_uses_camel_case_keys() {
        let json = serde_json::to_value(sample_track()).unwrap();
        for key in [
            "id",
            "path",
            "title",
            "titleSort",
            "artistId",
            "artistName",
            "albumId",
            "albumTitle",
            "genre",
            "year",
            "trackNo",
            "discNo",
            "durationMs",
            "bitrate",
            "sampleRate",
            "channels",
            "format",
            "coverKey",
            "favorite",
            "playCount",
            "status",
        ] {
            assert!(json.get(key).is_some(), "缺少字段 {key}");
        }
        assert!(json.get("title_sort").is_none());
        assert!(json.get("duration_ms").is_none());
        assert_eq!(json["durationMs"], 210_000);
        assert!(json["discNo"].is_null());
    }

    #[test]
    fn track_round_trips() {
        let track = sample_track();
        let text = serde_json::to_string(&track).unwrap();
        let back: Track = serde_json::from_str(&text).unwrap();
        assert_eq!(back.title, track.title);
        assert_eq!(back.track_no, Some(7));
        assert_eq!(back.duration_ms, 210_000);
    }

    #[test]
    fn tag_patch_accepts_missing_fields() {
        let patch: TagPatch = serde_json::from_str(r#"{"title":"新标题"}"#).unwrap();
        assert_eq!(patch.title.as_deref(), Some("新标题"));
        assert!(patch.artist.is_none());
        assert!(!patch.write_to_file);
    }

    #[test]
    fn lyrics_source_is_lowercase() {
        assert_eq!(
            serde_json::to_value(LyricsSource::Embedded).unwrap(),
            "embedded"
        );
    }
}

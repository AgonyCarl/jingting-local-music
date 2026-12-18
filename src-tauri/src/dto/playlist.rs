//! 歌单相关 DTO（架构 §4.3 `dto/playlist.rs`）。

use serde::Serialize;

use crate::dto::track::Track;
use crate::dto::view::ViewId;

/// 歌单（列表展示用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Playlist {
    pub id: i64,
    pub name: String,
    pub description: String,
    pub cover_key: Option<String>,
    pub track_count: u32,
    pub duration_ms: u64,
    pub sort_order: u32,
}

/// 歌单详情。曲目只带首屏，其余通过 `view_id` 走 `query_view` 分页。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct PlaylistDetail {
    pub playlist: Playlist,
    pub view_id: ViewId,
    pub total: u64,
    pub tracks: Vec<Track>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn playlist_uses_camel_case_keys() {
        let playlist = Playlist {
            id: 9,
            name: "我的歌单".to_string(),
            description: String::new(),
            cover_key: None,
            track_count: 0,
            duration_ms: 0,
            sort_order: 1,
        };
        let json = serde_json::to_value(&playlist).unwrap();
        assert_eq!(json["coverKey"], serde_json::Value::Null);
        assert_eq!(json["trackCount"], 0);
        assert_eq!(json["durationMs"], 0);
        assert_eq!(json["sortOrder"], 1);
    }
}

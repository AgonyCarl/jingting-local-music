//! 搜索相关 DTO（架构 §4.3 `dto/search.rs`）。

use serde::Serialize;

use crate::dto::album::Album;
use crate::dto::artist::Artist;
use crate::dto::playlist::Playlist;
use crate::dto::track::Track;

/// 搜索结果（`search`）。
///
/// `tracks` 受 `limit` 约束（默认上限 200），不会把全量曲库传给前端。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SearchResult {
    pub tracks: Vec<Track>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    pub playlists: Vec<Playlist>,
    pub total_tracks: u64,
    pub elapsed_ms: u64,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn empty_result_uses_camel_case_keys() {
        let result = SearchResult {
            tracks: Vec::new(),
            artists: Vec::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            total_tracks: 0,
            elapsed_ms: 3,
        };
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["totalTracks"], 0);
        assert_eq!(json["elapsedMs"], 3);
        assert!(json["tracks"].as_array().unwrap().is_empty());
    }
}

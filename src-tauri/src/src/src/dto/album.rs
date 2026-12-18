//! 专辑相关 DTO（架构 §4.3 `dto/album.rs`）。

use serde::Serialize;

use crate::dto::track::Track;
use crate::dto::view::ViewId;

/// 专辑（网格 / 列表展示用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Album {
    pub id: i64,
    pub title: String,
    pub title_sort: String,
    pub artist_id: i64,
    pub artist_name: String,
    pub year: Option<i32>,
    pub genre: String,
    pub cover_key: Option<String>,
    pub track_count: u32,
    pub duration_ms: u64,
}

/// 专辑详情（`get_album`）。
///
/// 曲目**只带首屏**，其余通过 `view_id` 走 `query_view` 分页，
/// 严禁一次性把全量曲目传给前端（架构红线 1）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AlbumDetail {
    pub album: Album,
    /// 服务端视图句柄。
    pub view_id: ViewId,
    /// 视图总行数。
    pub total: u64,
    /// 首屏曲目。
    pub tracks: Vec<Track>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn album_uses_camel_case_keys() {
        let album = Album {
            id: 1,
            title: "专辑".to_string(),
            title_sort: "专辑".to_string(),
            artist_id: 2,
            artist_name: "歌手".to_string(),
            year: None,
            genre: String::new(),
            cover_key: None,
            track_count: 12,
            duration_ms: 3_600_000,
        };
        let json = serde_json::to_value(&album).unwrap();
        assert_eq!(json["titleSort"], "专辑");
        assert_eq!(json["artistId"], 2);
        assert_eq!(json["trackCount"], 12);
        assert_eq!(json["durationMs"], 3_600_000);
        assert!(json["year"].is_null());
    }
}

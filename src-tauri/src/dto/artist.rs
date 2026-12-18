//! 艺术家相关 DTO（架构 §4.3 `dto/artist.rs`）。

use serde::Serialize;

use crate::dto::album::Album;
use crate::dto::track::Track;
use crate::dto::view::ViewId;

/// 艺术家（字母索引列表用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Artist {
    pub id: i64,
    pub name: String,
    pub name_sort: String,
    pub name_pinyin: String,
    pub cover_key: Option<String>,
    pub track_count: u32,
    pub album_count: u32,
}

/// 艺术家详情（`get_artist`）。曲目同样只带首屏，其余走 `view_id` 分页。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ArtistDetail {
    pub artist: Artist,
    pub albums: Vec<Album>,
    pub view_id: ViewId,
    pub total: u64,
    pub tracks: Vec<Track>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn artist_uses_camel_case_keys() {
        let artist = Artist {
            id: 1,
            name: "歌手".to_string(),
            name_sort: "歌手".to_string(),
            name_pinyin: "gs".to_string(),
            cover_key: Some("abc".to_string()),
            track_count: 3,
            album_count: 1,
        };
        let json = serde_json::to_value(&artist).unwrap();
        assert_eq!(json["nameSort"], "歌手");
        assert_eq!(json["namePinyin"], "gs");
        assert_eq!(json["coverKey"], "abc");
        assert_eq!(json["trackCount"], 3);
        assert_eq!(json["albumCount"], 1);
    }
}

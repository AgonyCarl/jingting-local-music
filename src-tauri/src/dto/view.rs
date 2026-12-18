//! 视图与分页 DTO（架构 §4.3 `dto/view.rs`）。
//!
//! 视图 = 服务端持有的一个"排序/筛选后的曲目集合"句柄，前端通过 `view_id`
//! 用 keyset 游标分页拉取。**禁止 OFFSET 分页**（架构红线 7）。

use serde::{Deserialize, Serialize};

/// 视图种类。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ViewKind {
    /// 全部歌曲。
    Songs,
    /// 专辑列表。
    Albums,
    /// 艺术家列表。
    Artists,
    /// 某专辑的曲目（`owner_id` = album id）。
    AlbumDetail,
    /// 某艺术家的曲目（`owner_id` = artist id）。
    ArtistDetail,
    /// 某歌单的曲目（`owner_id` = playlist id）。
    PlaylistDetail,
    /// 我喜欢的音乐。
    Favorites,
    /// 播放历史。
    History,
}

/// 排序键。
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SortKey {
    Title,
    Artist,
    Album,
    Duration,
    AddedAt,
    PlayCount,
    Year,
    TrackNo,
}

/// 视图规格（`open_view` 入参）。
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ViewSpec {
    pub kind: ViewKind,
    /// 详情类视图的归属 id；列表类视图为 `None`。
    pub owner_id: Option<i64>,
    pub sort: SortKey,
    pub desc: bool,
    /// 仅显示文件缺失的曲目。
    pub only_missing: bool,
}

/// 服务端分配的视图句柄（带 TTL，闲置 10 分钟回收）。
pub type ViewId = u64;

/// keyset 分页游标 = `(sort_key, id)`。
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Cursor {
    pub sort_key: String,
    pub id: i64,
}

/// 分页结果。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Page<T> {
    pub total: u64,
    pub next_cursor: Option<Cursor>,
    pub rows: Vec<T>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn view_kind_uses_camel_case() {
        assert_eq!(
            serde_json::to_value(ViewKind::AlbumDetail).unwrap(),
            "albumDetail"
        );
        assert_eq!(serde_json::to_value(ViewKind::Songs).unwrap(), "songs");
        let parsed: ViewKind = serde_json::from_str("\"playlistDetail\"").unwrap();
        assert_eq!(parsed, ViewKind::PlaylistDetail);
    }

    #[test]
    fn sort_key_uses_camel_case() {
        assert_eq!(serde_json::to_value(SortKey::AddedAt).unwrap(), "addedAt");
        assert_eq!(serde_json::to_value(SortKey::TrackNo).unwrap(), "trackNo");
        assert_eq!(
            serde_json::to_value(SortKey::PlayCount).unwrap(),
            "playCount"
        );
    }

    #[test]
    fn view_spec_deserializes_from_camel_case() {
        let spec: ViewSpec = serde_json::from_str(
            r#"{"kind":"albumDetail","ownerId":12,"sort":"trackNo","desc":false,"onlyMissing":false}"#,
        )
        .unwrap();
        assert_eq!(spec.kind, ViewKind::AlbumDetail);
        assert_eq!(spec.owner_id, Some(12));
        assert_eq!(spec.sort, SortKey::TrackNo);
        assert!(!spec.desc);
    }

    #[test]
    fn page_serializes_next_cursor() {
        let page: Page<i64> = Page {
            total: 2,
            next_cursor: Some(Cursor {
                sort_key: "abc".to_string(),
                id: 42,
            }),
            rows: vec![1, 2],
        };
        let json = serde_json::to_value(&page).unwrap();
        assert_eq!(json["total"], 2);
        assert_eq!(json["nextCursor"]["sortKey"], "abc");
        assert_eq!(json["nextCursor"]["id"], 42);
        assert_eq!(json["rows"].as_array().unwrap().len(), 2);
    }
}

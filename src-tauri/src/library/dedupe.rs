//! 重复曲目检测（架构 §3.3 `library/dedupe.rs`）。
//!
//! 两条判定依据（按优先级）：
//!
//! 1. `content_hash`：`track.file_hash` 相同（仅在做过内容哈希时才有数据）；
//! 2. `tag`：规范化后的 `标题 | 艺术家 | 专辑 | 时长` 完全相同。
//!
//! 已出现在 `content_hash` 分组里的曲目不会再次出现在 `tag` 分组里，
//! 避免同一批文件被报两次。
//!
//! 扫描管线**不做**内容哈希（10 万首全量哈希会远超 3 分钟预算），
//! 因此实际运行中主要命中的是 `tag` 规则。

use std::collections::{BTreeMap, HashSet};

use crate::db::{track_repo, Db};
use crate::dto::DuplicateGroup;
use crate::error::AppResult;

/// 最多返回的分组数。
pub const MAX_GROUPS: usize = 500;

/// 每个分组最多保留的成员数。
pub const MAX_MEMBERS: usize = 50;

/// 内容哈希分组 SQL。
const CONTENT_HASH_SQL: &str = "SELECT hex(t.file_hash) AS sig, t.id
     FROM track t
     WHERE t.status = 0 AND t.file_hash IS NOT NULL
     ORDER BY sig, t.id";

/// 标签签名分组 SQL。
const TAG_SQL: &str = "SELECT LOWER(TRIM(t.title)) || '|'
            || LOWER(TRIM(ar.name)) || '|'
            || LOWER(TRIM(al.title)) || '|'
            || t.duration_ms AS sig, t.id
     FROM track t
     JOIN artist ar ON ar.id = t.artist_id
     JOIN album al ON al.id = t.album_id
     WHERE t.status = 0
     ORDER BY sig, t.id";

/// 扫描全库，返回重复分组。
pub fn find_duplicates(db: &Db) -> AppResult<Vec<DuplicateGroup>> {
    // (reason, signature) → 成员 id（保持 id 升序）。
    let mut groups: BTreeMap<(String, String), Vec<i64>> = BTreeMap::new();

    let hash_rows: Vec<(String, i64)> = db.read(|conn| {
        let mut stmt = conn.prepare(CONTENT_HASH_SQL)?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut acc = Vec::new();
        for row in rows {
            acc.push(row?);
        }
        Ok(acc)
    })?;

    let mut used: HashSet<i64> = HashSet::new();
    for (signature, id) in hash_rows {
        used.insert(id);
        groups
            .entry(("content_hash".to_string(), signature))
            .or_default()
            .push(id);
    }

    let tag_rows: Vec<(String, i64)> = db.read(|conn| {
        let mut stmt = conn.prepare(TAG_SQL)?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        let mut acc = Vec::new();
        for row in rows {
            acc.push(row?);
        }
        Ok(acc)
    })?;

    for (signature, id) in tag_rows {
        if used.contains(&id) {
            continue;
        }
        groups
            .entry(("tag".to_string(), signature))
            .or_default()
            .push(id);
    }

    let mut selected: Vec<(String, String, Vec<i64>)> = groups
        .into_iter()
        .filter(|(_, members)| members.len() > 1)
        .map(|((reason, signature), mut members)| {
            members.truncate(MAX_MEMBERS);
            (reason, signature, members)
        })
        .collect();
    selected.truncate(MAX_GROUPS);

    if selected.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::with_capacity(selected.len());
    for (reason, signature, members) in selected {
        let tracks = db.read(|conn| track_repo::get_many(conn, &members))?;
        out.push(DuplicateGroup {
            signature,
            reason,
            track_ids: members,
            tracks,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::path::Path;

    fn temp_db() -> (tempfile::TempDir, std::sync::Arc<Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("library.db")).unwrap();
        (dir, db)
    }

    fn insert(
        db: &Db,
        path: &str,
        title: &str,
        artist: &str,
        album: &str,
        duration_ms: u64,
    ) -> i64 {
        let mut row = track_repo::blank_row(Path::new(path));
        row.title = title.to_string();
        row.title_sort = crate::db::sort_key(title);
        row.artist_name = artist.to_string();
        row.album_title = album.to_string();
        row.duration_ms = duration_ms;
        db.write_tx(move |tx| track_repo::upsert_batch(&**tx, &[row], 1))
            .unwrap()
            .added[0]
    }

    #[test]
    fn no_duplicates_returns_empty() {
        let (_dir, db) = temp_db();
        insert(&db, "d:\\a.mp3", "A", "X", "Y", 1_000);
        insert(&db, "d:\\b.mp3", "B", "X", "Y", 2_000);
        assert!(find_duplicates(&db).unwrap().is_empty());
    }

    #[test]
    fn same_tags_and_duration_form_a_group() {
        let (_dir, db) = temp_db();
        insert(&db, "d:\\a.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        insert(&db, "d:\\b.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        insert(&db, "d:\\c.mp3", "稻香", "周杰伦", "魔杰座", 200_000);

        let groups = find_duplicates(&db).unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].reason, "tag");
        assert_eq!(groups[0].track_ids.len(), 2);
        assert_eq!(groups[0].tracks.len(), 2);
        assert!(groups[0].signature.contains("晴天"));
    }

    #[test]
    fn tag_signature_is_case_and_space_insensitive() {
        let (_dir, db) = temp_db();
        insert(&db, "d:\\a.mp3", "Yellow", "Coldplay", "Parachutes", 1_000);
        insert(
            &db,
            "d:\\b.mp3",
            "  yellow  ",
            "COLDPLAY",
            "parachutes",
            1_000,
        );
        let groups = find_duplicates(&db).unwrap();
        assert_eq!(groups.len(), 1);
    }

    #[test]
    fn different_duration_is_not_a_duplicate() {
        let (_dir, db) = temp_db();
        insert(&db, "d:\\a.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        insert(&db, "d:\\b.mp3", "晴天", "周杰伦", "叶惠美", 241_000);
        assert!(find_duplicates(&db).unwrap().is_empty());
    }

    #[test]
    fn content_hash_group_wins_over_tag_group() {
        let (_dir, db) = temp_db();
        let a = insert(&db, "d:\\a.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        let b = insert(&db, "d:\\b.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        db.write_tx(move |tx| {
            tx.execute(
                "UPDATE track SET file_hash = x'AA' WHERE id IN (?1, ?2)",
                rusqlite::params![a, b],
            )?;
            Ok(())
        })
        .unwrap();

        let groups = find_duplicates(&db).unwrap();
        assert_eq!(groups.len(), 1, "同一批曲目不应被报两次");
        assert_eq!(groups[0].reason, "content_hash");
    }

    #[test]
    fn missing_files_are_excluded() {
        let (_dir, db) = temp_db();
        let a = insert(&db, "d:\\a.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        let b = insert(&db, "d:\\b.mp3", "晴天", "周杰伦", "叶惠美", 240_000);
        db.write_tx(move |tx| {
            tx.execute(
                "UPDATE track SET status = 1 WHERE id = ?1",
                rusqlite::params![b],
            )?;
            Ok(())
        })
        .unwrap();
        let groups = find_duplicates(&db).unwrap();
        assert!(groups.is_empty(), "status<>0 的曲目不参与去重");
        let _ = a;
    }
}

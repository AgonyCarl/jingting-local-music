//! 艺术家 repo（架构 §3.3 `db/artist_repo.rs`）。
//!
//! - `id = 1` 是哨兵行「未知艺术家」（架构 §4.1），标签缺失时回退到它；
//! - `track_count` / `album_count` 是**反范式冗余计数**（架构 §2.5），
//!   由扫描结束后的批量 recount 维护，避免列表页 `COUNT(*)` 全表扫描。

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::sort_key;
use crate::dto::Artist;
use crate::error::AppResult;
use crate::library::tag_normalizer::TagNormalizer;

/// 哨兵艺术家 id（「未知艺术家」）。
pub const UNKNOWN_ARTIST_ID: i64 = 1;

/// 「未知艺术家」显示名。
pub const UNKNOWN_ARTIST_NAME: &str = "未知艺术家";

const SELECT_COLUMNS: &str = "id, name, name_sort, name_pinyin, cover_key, track_count, album_count";

/// 把一行映射为 [`Artist`]。
pub fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Artist> {
    Ok(Artist {
        id: row.get(0)?,
        name: row.get(1)?,
        name_sort: row.get(2)?,
        name_pinyin: row.get(3)?,
        cover_key: row.get(4)?,
        track_count: row.get::<_, i64>(5)?.max(0) as u32,
        album_count: row.get::<_, i64>(6)?.max(0) as u32,
    })
}

/// 按名字取艺术家 id，不存在则创建。
///
/// 空名字回退到哨兵行（架构 §2.4「标签缺失回退」）。
pub fn ensure(conn: &Connection, name: &str) -> AppResult<i64> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Ok(UNKNOWN_ARTIST_ID);
    }

    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM artist WHERE name = ?1",
            params![trimmed],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }

    conn.execute(
        "INSERT INTO artist (name, name_sort, name_pinyin) VALUES (?1, ?2, ?3)",
        params![
            trimmed,
            sort_key(trimmed),
            TagNormalizer::pinyin_initials(trimmed),
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 按 id 取艺术家。
pub fn get(conn: &Connection, id: i64) -> AppResult<Option<Artist>> {
    let sql = format!("SELECT {SELECT_COLUMNS} FROM artist WHERE id = ?1");
    let artist = conn
        .query_row(&sql, params![id], map_row)
        .optional()?;
    Ok(artist)
}

/// 按 id 列表批量取艺术家（保持入参顺序）。
pub fn get_many(conn: &Connection, ids: &[i64]) -> AppResult<Vec<Artist>> {
    let mut out = Vec::with_capacity(ids.len());
    let sql = format!("SELECT {SELECT_COLUMNS} FROM artist WHERE id = ?1");
    let mut stmt = conn.prepare_cached(&sql)?;
    for id in ids {
        if let Some(artist) = stmt.query_row(params![id], map_row).optional()? {
            out.push(artist);
        }
    }
    Ok(out)
}

/// 按名字模糊查找（搜索用，`<3` 字符时走 `LIKE 'x%'` 回退）。
pub fn search(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<Artist>> {
    let pattern = format!("{}%", query.to_lowercase());
    let sql = format!(
        "SELECT {SELECT_COLUMNS} FROM artist
         WHERE track_count > 0 AND (LOWER(name) LIKE ?1 OR name_pinyin LIKE ?1)
         ORDER BY name_sort, id LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![pattern, limit], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 重新计算指定艺术家的冗余计数。
pub fn recount_ids(conn: &Connection, ids: &BTreeSet<i64>) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "UPDATE artist SET
            track_count = (SELECT COUNT(*) FROM track WHERE artist_id = artist.id AND status = 0),
            album_count = (SELECT COUNT(*) FROM album WHERE artist_id = artist.id AND track_count > 0)
         WHERE id = ?1",
    )?;
    for id in ids {
        stmt.execute(params![id])?;
    }
    Ok(())
}

/// 全量重算所有艺术家的冗余计数（扫描结束后调用一次）。
pub fn recount_all(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "UPDATE artist SET
            track_count = (SELECT COUNT(*) FROM track WHERE artist_id = artist.id AND status = 0),
            album_count = (SELECT COUNT(*) FROM album WHERE artist_id = artist.id AND track_count > 0)",
        [],
    )?;
    Ok(())
}

/// 更新艺术家的封面 key。
pub fn set_cover_key(conn: &Connection, id: i64, cover_key: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE artist SET cover_key = ?2 WHERE id = ?1",
        params![id, cover_key],
    )?;
    Ok(())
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
    fn ensure_returns_sentinel_for_blank_name() {
        let conn = migrated();
        assert_eq!(ensure(&conn, "").unwrap(), UNKNOWN_ARTIST_ID);
        assert_eq!(ensure(&conn, "   ").unwrap(), UNKNOWN_ARTIST_ID);
    }

    #[test]
    fn ensure_is_idempotent() {
        let conn = migrated();
        let first = ensure(&conn, "周杰伦").unwrap();
        let second = ensure(&conn, "周杰伦").unwrap();
        assert_eq!(first, second);
        let artist = get(&conn, first).unwrap().unwrap();
        assert_eq!(artist.name, "周杰伦");
        assert_eq!(artist.name_pinyin, "ZJL");
    }

    #[test]
    fn sort_key_strips_leading_article() {
        let conn = migrated();
        let id = ensure(&conn, "The Beatles").unwrap();
        let artist = get(&conn, id).unwrap().unwrap();
        assert_eq!(artist.name_sort, "beatles");
    }

    #[test]
    fn recount_reflects_track_and_album_counts() {
        let conn = migrated();
        let artist_id = ensure(&conn, "歌手").unwrap();
        conn.execute(
            "INSERT INTO album (title, title_sort, artist_id, track_count) VALUES ('A', 'a', ?1, 1)",
            params![artist_id],
        )
        .unwrap();
        let album_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                artist_id, album_id, added_at, updated_at)
             VALUES ('p', x'00', 1, 0, 0, 'mp3', ?1, ?2, 0, 0)",
            params![artist_id, album_id],
        )
        .unwrap();

        let mut ids = BTreeSet::new();
        ids.insert(artist_id);
        recount_ids(&conn, &ids).unwrap();

        let artist = get(&conn, artist_id).unwrap().unwrap();
        assert_eq!(artist.track_count, 1);
        assert_eq!(artist.album_count, 1);
    }

    #[test]
    fn get_many_preserves_order_and_skips_missing() {
        let conn = migrated();
        let a = ensure(&conn, "A").unwrap();
        let b = ensure(&conn, "B").unwrap();
        let list = get_many(&conn, &[b, 9999, a]).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, b);
        assert_eq!(list[1].id, a);
    }

    #[test]
    fn search_matches_name_and_pinyin() {
        let conn = migrated();
        let id = ensure(&conn, "周杰伦").unwrap();
        conn.execute(
            "UPDATE artist SET track_count = 1 WHERE id = ?1",
            params![id],
        )
        .unwrap();

        let by_name = search(&conn, "周杰", 10).unwrap();
        assert_eq!(by_name.len(), 1);
        let by_pinyin = search(&conn, "zjl", 10).unwrap();
        assert_eq!(by_pinyin.len(), 1);
    }
}

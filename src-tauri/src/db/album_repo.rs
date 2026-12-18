//! 专辑 repo（架构 §3.3 `db/album_repo.rs`）。
//!
//! `track_count` / `duration_ms` 是反范式冗余（架构 §2.5），由 recount 维护。
//! `UNIQUE (title, artist_id, year)` 在 `year IS NULL` 时**不生效**
//! （SQLite 视 NULL 互不相等），因此 `ensure` 必须先 `SELECT ... WHERE year IS ?`
//! 再决定是否 INSERT，否则会不断产生重复专辑。

use std::collections::BTreeSet;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::sort_key;
use crate::dto::Album;
use crate::error::AppResult;

/// 哨兵专辑 id（「未知专辑」，由 `schema::SEED_V1` 建入）。
pub const UNKNOWN_ALBUM_ID: i64 = 1;

/// 「未知专辑」显示名。
pub const UNKNOWN_ALBUM_TITLE: &str = "未知专辑";

const SELECT_COLUMNS: &str = "al.id, al.title, al.title_sort, al.artist_id, ar.name, al.year,
     al.genre, al.cover_key, al.track_count, al.duration_ms";

const SELECT_FROM: &str = "FROM album al JOIN artist ar ON ar.id = al.artist_id";

/// 把一行映射为 [`Album`]。
pub fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Album> {
    Ok(Album {
        id: row.get(0)?,
        title: row.get(1)?,
        title_sort: row.get(2)?,
        artist_id: row.get(3)?,
        artist_name: row.get(4)?,
        year: row.get(5)?,
        genre: row.get(6)?,
        cover_key: row.get(7)?,
        track_count: row.get::<_, i64>(8)?.max(0) as u32,
        duration_ms: row.get::<_, i64>(9)?.max(0) as u64,
    })
}

/// 按 (title, artist_id, year) 取专辑 id，不存在则创建。
///
/// 空标题回退到哨兵行。`year` 为 `None` 时用 `IS NULL` 比较，避免 UNIQUE 失效导致重复。
pub fn ensure(
    conn: &Connection,
    title: &str,
    artist_id: i64,
    year: Option<i32>,
    genre: &str,
) -> AppResult<i64> {
    let trimmed = title.trim();
    if trimmed.is_empty() {
        return Ok(UNKNOWN_ALBUM_ID);
    }

    let existing: Option<i64> = conn
        .query_row(
            "SELECT id FROM album WHERE title = ?1 AND artist_id = ?2 AND year IS ?3",
            params![trimmed, artist_id, year],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }

    conn.execute(
        "INSERT INTO album (title, title_sort, artist_id, year, genre)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![trimmed, sort_key(trimmed), artist_id, year, genre],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 按 id 取专辑。
pub fn get(conn: &Connection, id: i64) -> AppResult<Option<Album>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} WHERE al.id = ?1");
    let album = conn.query_row(&sql, params![id], map_row).optional()?;
    Ok(album)
}

/// 取某艺术家的全部专辑（按 `title_sort` 排序）。
pub fn list_by_artist(conn: &Connection, artist_id: i64) -> AppResult<Vec<Album>> {
    let sql = format!(
        "SELECT {SELECT_COLUMNS} {SELECT_FROM}
         WHERE al.artist_id = ?1 ORDER BY al.title_sort, al.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![artist_id], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 按标题模糊查找（搜索用）。
pub fn search(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<Album>> {
    let pattern = format!("{}%", query.to_lowercase());
    let sql = format!(
        "SELECT {SELECT_COLUMNS} {SELECT_FROM}
         WHERE al.track_count > 0 AND LOWER(al.title) LIKE ?1
         ORDER BY al.title_sort, al.id LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![pattern, limit], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 重新计算指定专辑的冗余计数与总时长。
pub fn recount_ids(conn: &Connection, ids: &BTreeSet<i64>) -> AppResult<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let mut stmt = conn.prepare_cached(
        "UPDATE album SET
            track_count = (SELECT COUNT(*) FROM track WHERE album_id = album.id AND status = 0),
            duration_ms = (SELECT COALESCE(SUM(duration_ms), 0) FROM track
                           WHERE album_id = album.id AND status = 0)
         WHERE id = ?1",
    )?;
    for id in ids {
        stmt.execute(params![id])?;
    }
    Ok(())
}

/// 全量重算所有专辑的冗余计数（扫描结束后调用一次）。
pub fn recount_all(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "UPDATE album SET
            track_count = (SELECT COUNT(*) FROM track WHERE album_id = album.id AND status = 0),
            duration_ms = (SELECT COALESCE(SUM(duration_ms), 0) FROM track
                           WHERE album_id = album.id AND status = 0)",
        [],
    )?;
    Ok(())
}

/// 更新专辑封面 key 与来源（封面只存 key，图片落盘，见架构红线 4）。
pub fn set_cover(
    conn: &Connection,
    id: i64,
    cover_key: Option<&str>,
    cover_source: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        "UPDATE album SET cover_key = ?2, cover_source = ?3 WHERE id = ?1",
        params![id, cover_key, cover_source],
    )?;
    Ok(())
}

/// 找出还没有封面 key 的专辑 id（供扫描完成后的后台封面提取使用）。
pub fn ids_without_cover(conn: &Connection, limit: u32) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM album WHERE cover_key IS NULL AND track_count > 0 ORDER BY id LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], |row| row.get::<_, i64>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 取专辑的第一首曲目路径（封面提取入口）。
pub fn first_track_path(conn: &Connection, album_id: i64) -> AppResult<Option<String>> {
    let path = conn
        .query_row(
            "SELECT path FROM track WHERE album_id = ?1 AND status = 0
             ORDER BY disc_no, track_no, id LIMIT 1",
            params![album_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::db::artist_repo;
    use crate::db::migrations;
    use crate::db::pool::init_pragmas;

    fn migrated() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_pragmas(&conn).unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    #[test]
    fn ensure_returns_sentinel_for_blank_title() {
        let conn = migrated();
        assert_eq!(ensure(&conn, "", 1, None, "").unwrap(), UNKNOWN_ALBUM_ID);
    }

    #[test]
    fn ensure_dedupes_even_when_year_is_null() {
        let conn = migrated();
        let artist = artist_repo::ensure(&conn, "歌手").unwrap();
        let a = ensure(&conn, "专辑", artist, None, "Pop").unwrap();
        let b = ensure(&conn, "专辑", artist, None, "Pop").unwrap();
        assert_eq!(a, b, "year 为 NULL 时 UNIQUE 失效，ensure 必须手动去重");
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM album WHERE title = '专辑'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 1);
    }

    #[test]
    fn ensure_distinguishes_years() {
        let conn = migrated();
        let artist = artist_repo::ensure(&conn, "歌手").unwrap();
        let a = ensure(&conn, "专辑", artist, Some(2001), "Pop").unwrap();
        let b = ensure(&conn, "专辑", artist, Some(2002), "Pop").unwrap();
        assert_ne!(a, b);
    }

    #[test]
    fn recount_updates_track_count_and_duration() {
        let conn = migrated();
        let artist = artist_repo::ensure(&conn, "歌手").unwrap();
        let album = ensure(&conn, "专辑", artist, None, "").unwrap();
        for (i, dur) in [(1, 1000i64), (2, 2000i64)] {
            conn.execute(
                "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                    duration_ms, artist_id, album_id, added_at, updated_at)
                 VALUES (?1, x'00', 1, 0, 0, 'mp3', ?2, ?3, ?4, 0, 0)",
                params![format!("p{i}"), dur, artist, album],
            )
            .unwrap();
        }

        let mut ids = BTreeSet::new();
        ids.insert(album);
        recount_ids(&conn, &ids).unwrap();

        let row = get(&conn, album).unwrap().unwrap();
        assert_eq!(row.track_count, 2);
        assert_eq!(row.duration_ms, 3000);
    }

    #[test]
    fn ids_without_cover_skips_empty_albums() {
        let conn = migrated();
        let artist = artist_repo::ensure(&conn, "歌手").unwrap();
        let album = ensure(&conn, "专辑", artist, None, "").unwrap();
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                artist_id, album_id, added_at, updated_at)
             VALUES ('p', x'00', 1, 0, 0, 'mp3', ?1, ?2, 0, 0)",
            params![artist, album],
        )
        .unwrap();
        let mut ids = BTreeSet::new();
        ids.insert(album);
        recount_ids(&conn, &ids).unwrap();

        let pending = ids_without_cover(&conn, 10).unwrap();
        assert!(pending.contains(&album));
        // 哨兵专辑没有曲目，不应出现在待提取列表里。
        assert!(!pending.contains(&UNKNOWN_ALBUM_ID));
    }

    #[test]
    fn first_track_path_follows_disc_and_track_order() {
        let conn = migrated();
        let artist = artist_repo::ensure(&conn, "歌手").unwrap();
        let album = ensure(&conn, "专辑", artist, None, "").unwrap();
        for (path, disc, no) in [("b.mp3", 1, 2), ("a.mp3", 1, 1), ("c.mp3", 2, 1)] {
            conn.execute(
                "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                    disc_no, track_no, artist_id, album_id, added_at, updated_at)
                 VALUES (?1, x'00', 1, 0, 0, 'mp3', ?2, ?3, ?4, ?5, 0, 0)",
                params![path, disc, no, artist, album],
            )
            .unwrap();
        }
        assert_eq!(
            first_track_path(&conn, album).unwrap().as_deref(),
            Some("a.mp3")
        );
    }
}

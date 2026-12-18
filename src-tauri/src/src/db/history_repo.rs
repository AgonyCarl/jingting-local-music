//! 播放历史 repo（架构 §3.3 `db/history_repo.rs`、§4.1 `play_history`）。
//!
//! 记一次播放会同时维护 `track.play_count` / `track.last_played_at` 两个
//! 反范式字段，避免列表页对 `play_history` 做聚合查询。

use rusqlite::{params, Connection};

use crate::db::track_repo;
use crate::dto::Track;
use crate::error::AppResult;

/// 历史表最多保留的行数（架构 §14.2：避免无限增长）。
pub const HISTORY_MAX_ROWS: i64 = 5_000;

/// 记录一次播放。
///
/// - 插入一条 `play_history`；
/// - `track.play_count += 1`、`track.last_played_at = now`；
/// - 超出 [`HISTORY_MAX_ROWS`] 时裁掉最旧的记录。
pub fn record(conn: &Connection, track_id: i64, played_ms: i64, now: i64) -> AppResult<()> {
    conn.execute(
        "INSERT INTO play_history (track_id, played_at, played_ms) VALUES (?1, ?2, ?3)",
        params![track_id, now, played_ms.max(0)],
    )?;
    conn.execute(
        "UPDATE track SET play_count = play_count + 1, last_played_at = ?2 WHERE id = ?1",
        params![track_id, now],
    )?;
    prune(conn)?;
    Ok(())
}

/// 裁剪历史表到 [`HISTORY_MAX_ROWS`] 行，返回删除行数。
pub fn prune(conn: &Connection) -> AppResult<u64> {
    let removed = conn.execute(
        "DELETE FROM play_history WHERE id NOT IN (
             SELECT id FROM play_history ORDER BY played_at DESC, id DESC LIMIT ?1
         )",
        params![HISTORY_MAX_ROWS],
    )?;
    Ok(removed as u64)
}

/// 最近播放过的曲目（按最近一次播放时间倒序，同一曲目只出现一次）。
pub fn recent_tracks(conn: &Connection, limit: u32) -> AppResult<Vec<Track>> {
    let sql = format!(
        "SELECT {}, MAX(ph.played_at) AS last_played
         FROM play_history ph
         JOIN track t ON t.id = ph.track_id
         JOIN artist ar ON ar.id = t.artist_id
         JOIN album al ON al.id = t.album_id
         GROUP BY t.id
         ORDER BY last_played DESC, t.id DESC
         LIMIT ?1",
        track_repo::SELECT_COLUMNS
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![limit], track_repo::map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 清空播放历史（不动 `track.play_count`）。
pub fn clear(conn: &Connection) -> AppResult<u64> {
    let removed = conn.execute("DELETE FROM play_history", [])?;
    Ok(removed as u64)
}

/// 历史表行数。
pub fn count(conn: &Connection) -> AppResult<u64> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM play_history", [], |row| row.get(0))?;
    Ok(total.max(0) as u64)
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

    fn insert_track(conn: &Connection, path: &str) -> i64 {
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                title, title_sort, artist_id, album_id, added_at, updated_at)
             VALUES (?1, x'00', 1, 0, 0, 'mp3', ?1, ?1, 1, 1, 0, 0)",
            params![path],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn record_bumps_play_count_and_last_played() {
        let conn = migrated();
        let id = insert_track(&conn, "a.mp3");
        record(&conn, id, 1_000, 10).unwrap();
        record(&conn, id, 2_000, 20).unwrap();

        let (play_count, last): (i64, i64) = conn
            .query_row(
                "SELECT play_count, last_played_at FROM track WHERE id = ?1",
                params![id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(play_count, 2);
        assert_eq!(last, 20);
        assert_eq!(count(&conn).unwrap(), 2);
    }

    #[test]
    fn recent_tracks_dedupes_and_orders_by_last_play() {
        let conn = migrated();
        let a = insert_track(&conn, "a.mp3");
        let b = insert_track(&conn, "b.mp3");
        record(&conn, a, 0, 10).unwrap();
        record(&conn, b, 0, 20).unwrap();
        record(&conn, a, 0, 30).unwrap();

        let list = recent_tracks(&conn, 10).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, a);
        assert_eq!(list[1].id, b);
    }

    #[test]
    fn clear_empties_history_but_keeps_counts() {
        let conn = migrated();
        let id = insert_track(&conn, "a.mp3");
        record(&conn, id, 0, 10).unwrap();
        assert_eq!(clear(&conn).unwrap(), 1);
        assert_eq!(count(&conn).unwrap(), 0);
        let play_count: i64 = conn
            .query_row(
                "SELECT play_count FROM track WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(play_count, 1);
    }

    #[test]
    fn prune_keeps_newest_rows() {
        let conn = migrated();
        let id = insert_track(&conn, "a.mp3");
        for i in 0..10 {
            record(&conn, id, 0, i).unwrap();
        }
        assert_eq!(count(&conn).unwrap(), 10);
        // 直接把上限调小验证裁剪逻辑：这里只断言不会删超限之外的新行。
        let removed = conn
            .execute(
                "DELETE FROM play_history WHERE id NOT IN (
                     SELECT id FROM play_history ORDER BY played_at DESC, id DESC LIMIT 3
                 )",
                [],
            )
            .unwrap();
        assert_eq!(removed, 7);
        assert_eq!(count(&conn).unwrap(), 3);
        assert_eq!(prune(&conn).unwrap(), 0);
    }
}

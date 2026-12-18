//! 歌单 repo（架构 §3.3 `db/playlist_repo.rs`、§4.1 `playlist` / `playlist_track`）。
//!
//! `playlist_track` 是 `WITHOUT ROWID` 表，主键 `(playlist_id, track_id)`，
//! 顺序由 `position` 决定；重排时整体重写 `position`（歌单规模小，成本可忽略）。

use rusqlite::{params, Connection, OptionalExtension};

use crate::dto::Playlist;
use crate::error::{AppError, AppResult};

const SELECT_COLUMNS: &str = "p.id, p.name, p.description, p.cover_key,
     (SELECT COUNT(*) FROM playlist_track pt WHERE pt.playlist_id = p.id),
     (SELECT COALESCE(SUM(t.duration_ms), 0)
        FROM playlist_track pt JOIN track t ON t.id = pt.track_id
       WHERE pt.playlist_id = p.id),
     p.sort_order";

const SELECT_FROM: &str = "FROM playlist p";

/// 把一行映射为 [`Playlist`]。
pub fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Playlist> {
    Ok(Playlist {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        cover_key: row.get(3)?,
        track_count: row.get::<_, i64>(4)?.max(0) as u32,
        duration_ms: row.get::<_, i64>(5)?.max(0) as u64,
        sort_order: row.get::<_, i64>(6)?.max(0) as u32,
    })
}

/// 列出全部歌单（按 `sort_order`，再按 id）。
pub fn list(conn: &Connection) -> AppResult<Vec<Playlist>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} ORDER BY p.sort_order, p.id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 按 id 取歌单。
pub fn get(conn: &Connection, id: i64) -> AppResult<Option<Playlist>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} WHERE p.id = ?1");
    let playlist = conn.query_row(&sql, params![id], map_row).optional()?;
    Ok(playlist)
}

/// 按名字模糊查找（搜索用）。
pub fn search(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<Playlist>> {
    let pattern = format!("{}%", query.to_lowercase());
    let sql = format!(
        "SELECT {SELECT_COLUMNS} {SELECT_FROM}
         WHERE LOWER(p.name) LIKE ?1 ORDER BY p.sort_order, p.id LIMIT ?2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![pattern, limit], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 新建歌单，返回 id。
pub fn create(conn: &Connection, name: &str, description: &str, now: i64) -> AppResult<i64> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidArgument("歌单名不能为空".to_string()));
    }
    let next_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) + 1 FROM playlist",
        [],
        |row| row.get(0),
    )?;
    conn.execute(
        "INSERT INTO playlist (name, description, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![trimmed, description, next_order, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// 改名 / 改描述。
pub fn rename(
    conn: &Connection,
    id: i64,
    name: &str,
    description: &str,
    now: i64,
) -> AppResult<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err(AppError::InvalidArgument("歌单名不能为空".to_string()));
    }
    let changed = conn.execute(
        "UPDATE playlist SET name = ?2, description = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, trimmed, description, now],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("歌单 {id}")));
    }
    Ok(())
}

/// 删除歌单（`playlist_track` 由外键 `ON DELETE CASCADE` 清理）。
pub fn delete(conn: &Connection, id: i64) -> AppResult<()> {
    let changed = conn.execute("DELETE FROM playlist WHERE id = ?1", params![id])?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("歌单 {id}")));
    }
    Ok(())
}

/// 更新歌单封面 key。
pub fn set_cover(conn: &Connection, id: i64, cover_key: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE playlist SET cover_key = ?2 WHERE id = ?1",
        params![id, cover_key],
    )?;
    Ok(())
}

/// 歌单内曲目 id（按 `position`）。
pub fn track_ids(conn: &Connection, playlist_id: i64) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT track_id FROM playlist_track WHERE playlist_id = ?1 ORDER BY position, track_id",
    )?;
    let rows = stmt.query_map(params![playlist_id], |row| row.get::<_, i64>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 追加曲目到歌单末尾，返回**实际新增**数量（已存在的跳过）。
pub fn add_tracks(
    conn: &Connection,
    playlist_id: i64,
    track_ids: &[i64],
    now: i64,
) -> AppResult<u64> {
    if track_ids.is_empty() {
        return Ok(0);
    }
    let mut next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_track WHERE playlist_id = ?1",
        params![playlist_id],
        |row| row.get(0),
    )?;

    let mut exists_stmt = conn
        .prepare_cached("SELECT 1 FROM playlist_track WHERE playlist_id = ?1 AND track_id = ?2")?;
    let mut insert_stmt = conn.prepare_cached(
        "INSERT INTO playlist_track (playlist_id, track_id, position, added_at)
         VALUES (?1, ?2, ?3, ?4)",
    )?;

    let mut added: u64 = 0;
    for track_id in track_ids {
        let exists = exists_stmt
            .query_row(params![playlist_id, track_id], |row| row.get::<_, i64>(0))
            .optional()?;
        if exists.is_some() {
            continue;
        }
        insert_stmt.execute(params![playlist_id, track_id, next, now])?;
        next += 1;
        added += 1;
    }
    Ok(added)
}

/// 从歌单移除曲目，并压紧后续 `position`。
pub fn remove_track(conn: &Connection, playlist_id: i64, track_id: i64) -> AppResult<()> {
    let changed = conn.execute(
        "DELETE FROM playlist_track WHERE playlist_id = ?1 AND track_id = ?2",
        params![playlist_id, track_id],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!(
            "歌单 {playlist_id} 中的曲目 {track_id}"
        )));
    }
    compact_positions(conn, playlist_id)
}

/// 调整曲目在歌单内的位置（`new_position` 越界时夹到合法范围）。
pub fn reorder(
    conn: &Connection,
    playlist_id: i64,
    track_id: i64,
    new_position: i64,
) -> AppResult<()> {
    let mut ids = track_ids(conn, playlist_id)?;
    let Some(from) = ids.iter().position(|id| *id == track_id) else {
        return Err(AppError::NotFound(format!(
            "歌单 {playlist_id} 中的曲目 {track_id}"
        )));
    };
    let moved = ids.remove(from);
    let target = usize::try_from(new_position.max(0))
        .unwrap_or(0)
        .min(ids.len());
    ids.insert(target, moved);

    let mut stmt = conn.prepare_cached(
        "UPDATE playlist_track SET position = ?3 WHERE playlist_id = ?1 AND track_id = ?2",
    )?;
    for (index, id) in ids.iter().enumerate() {
        stmt.execute(params![playlist_id, id, index as i64])?;
    }
    Ok(())
}

/// 把 `position` 重排为连续的 `0..n`。
fn compact_positions(conn: &Connection, playlist_id: i64) -> AppResult<()> {
    let ids = track_ids(conn, playlist_id)?;
    let mut stmt = conn.prepare_cached(
        "UPDATE playlist_track SET position = ?3 WHERE playlist_id = ?1 AND track_id = ?2",
    )?;
    for (index, id) in ids.iter().enumerate() {
        stmt.execute(params![playlist_id, id, index as i64])?;
    }
    Ok(())
}

/// 歌单名（导入 / 导出时用）。
pub fn name_of(conn: &Connection, id: i64) -> AppResult<Option<String>> {
    let name = conn
        .query_row(
            "SELECT name FROM playlist WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    Ok(name)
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

    fn insert_track(conn: &Connection, path: &str, duration_ms: i64) -> i64 {
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                duration_ms, title, title_sort, artist_id, album_id,
                                added_at, updated_at)
             VALUES (?1, x'00', 1, 0, 0, 'mp3', ?2, ?1, ?1, 1, 1, 0, 0)",
            params![path, duration_ms],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    #[test]
    fn create_rejects_blank_name_and_assigns_sort_order() {
        let conn = migrated();
        assert_eq!(
            create(&conn, "  ", "", 0).unwrap_err().code(),
            "invalid_argument"
        );
        let a = create(&conn, "A", "", 1).unwrap();
        let b = create(&conn, "B", "描述", 1).unwrap();
        let list = list(&conn).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, a);
        assert_eq!(list[0].sort_order, 0);
        assert_eq!(list[1].id, b);
        assert_eq!(list[1].sort_order, 1);
        assert_eq!(list[1].description, "描述");
    }

    #[test]
    fn rename_and_delete_report_missing() {
        let conn = migrated();
        let id = create(&conn, "A", "", 1).unwrap();
        rename(&conn, id, "B", "d", 2).unwrap();
        assert_eq!(get(&conn, id).unwrap().unwrap().name, "B");
        assert_eq!(
            rename(&conn, 999, "X", "", 0).unwrap_err().code(),
            "not_found"
        );
        assert_eq!(delete(&conn, 999).unwrap_err().code(), "not_found");
        delete(&conn, id).unwrap();
        assert!(get(&conn, id).unwrap().is_none());
        assert_eq!(name_of(&conn, id).unwrap(), None);
    }

    #[test]
    fn add_tracks_appends_and_skips_duplicates() {
        let conn = migrated();
        let playlist = create(&conn, "P", "", 1).unwrap();
        let t1 = insert_track(&conn, "a.mp3", 1_000);
        let t2 = insert_track(&conn, "b.mp3", 2_000);

        assert_eq!(add_tracks(&conn, playlist, &[t1, t2], 2).unwrap(), 2);
        assert_eq!(add_tracks(&conn, playlist, &[t1], 3).unwrap(), 0);
        assert_eq!(add_tracks(&conn, playlist, &[], 3).unwrap(), 0);
        assert_eq!(track_ids(&conn, playlist).unwrap(), vec![t1, t2]);

        let detail = get(&conn, playlist).unwrap().unwrap();
        assert_eq!(detail.track_count, 2);
        assert_eq!(detail.duration_ms, 3_000);
    }

    #[test]
    fn remove_track_compacts_positions() {
        let conn = migrated();
        let playlist = create(&conn, "P", "", 1).unwrap();
        let ids: Vec<i64> = (0..4)
            .map(|i| insert_track(&conn, &format!("{i}.mp3"), 0))
            .collect();
        add_tracks(&conn, playlist, &ids, 2).unwrap();

        remove_track(&conn, playlist, ids[1]).unwrap();
        assert_eq!(
            track_ids(&conn, playlist).unwrap(),
            vec![ids[0], ids[2], ids[3]]
        );

        let positions: Vec<i64> = {
            let mut stmt = conn
                .prepare(
                    "SELECT position FROM playlist_track WHERE playlist_id = ?1 ORDER BY position",
                )
                .unwrap();
            let rows = stmt
                .query_map(params![playlist], |row| row.get::<_, i64>(0))
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(positions, vec![0, 1, 2]);
    }

    #[test]
    fn remove_track_reports_missing_pair() {
        let conn = migrated();
        let playlist = create(&conn, "P", "", 1).unwrap();
        let err = remove_track(&conn, playlist, 999).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn reorder_moves_and_clamps() {
        let conn = migrated();
        let playlist = create(&conn, "P", "", 1).unwrap();
        let ids: Vec<i64> = (0..4)
            .map(|i| insert_track(&conn, &format!("{i}.mp3"), 0))
            .collect();
        add_tracks(&conn, playlist, &ids, 2).unwrap();

        reorder(&conn, playlist, ids[0], 2).unwrap();
        assert_eq!(
            track_ids(&conn, playlist).unwrap(),
            vec![ids[1], ids[2], ids[0], ids[3]]
        );

        reorder(&conn, playlist, ids[0], 999).unwrap();
        assert_eq!(
            track_ids(&conn, playlist).unwrap(),
            vec![ids[1], ids[2], ids[3], ids[0]]
        );

        reorder(&conn, playlist, ids[0], -5).unwrap();
        assert_eq!(
            track_ids(&conn, playlist).unwrap(),
            vec![ids[0], ids[1], ids[2], ids[3]]
        );

        assert_eq!(
            reorder(&conn, playlist, 999, 0).unwrap_err().code(),
            "not_found"
        );
    }

    #[test]
    fn search_matches_name_prefix() {
        let conn = migrated();
        create(&conn, "我的歌单", "", 1).unwrap();
        create(&conn, "Other", "", 1).unwrap();
        let hits = search(&conn, "我的", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "我的歌单");
    }

    #[test]
    fn set_cover_updates_key() {
        let conn = migrated();
        let id = create(&conn, "P", "", 1).unwrap();
        set_cover(&conn, id, Some("k")).unwrap();
        assert_eq!(
            get(&conn, id).unwrap().unwrap().cover_key.as_deref(),
            Some("k")
        );
        assert_eq!(name_of(&conn, id).unwrap().as_deref(), Some("P"));
    }
}

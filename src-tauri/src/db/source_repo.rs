//! 音乐源文件夹 repo（架构 §3.3 `db/source_repo.rs`、§4.1 `source_folder`）。
//!
//! 路径入库前统一过 [`normalize_path`]（架构 §11.4），保证同一目录不会因为
//! 分隔符 / 盘符大小写不同而重复入库。

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::normalize_path;
use crate::dto::SourceFolder;
use crate::error::{AppError, AppResult};

const SELECT_COLUMNS: &str = "s.id, s.path, s.enabled, s.added_at, s.last_scan_at,
     (SELECT COUNT(*) FROM track t WHERE t.source_id = s.id AND t.status = 0)";

const SELECT_FROM: &str = "FROM source_folder s";

/// 把一行映射为 [`SourceFolder`]。
pub fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SourceFolder> {
    Ok(SourceFolder {
        id: row.get(0)?,
        path: row.get(1)?,
        enabled: row.get::<_, i64>(2)? != 0,
        added_at: row.get(3)?,
        last_scan_at: row.get(4)?,
        track_count: row.get::<_, i64>(5)?.max(0) as u32,
    })
}

/// 列出全部音乐源（按加入顺序）。
pub fn list(conn: &Connection) -> AppResult<Vec<SourceFolder>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} ORDER BY s.id");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], map_row)?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 按 id 取音乐源。
pub fn get(conn: &Connection, id: i64) -> AppResult<Option<SourceFolder>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} WHERE s.id = ?1");
    let folder = conn.query_row(&sql, params![id], map_row).optional()?;
    Ok(folder)
}

/// 按规范化路径查 id。
pub fn find_by_path(conn: &Connection, path: &str) -> AppResult<Option<i64>> {
    let normalized = normalize_path(Path::new(path));
    let id = conn
        .query_row(
            "SELECT id FROM source_folder WHERE path = ?1",
            params![normalized],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    Ok(id)
}

/// 加入一个音乐源；已存在时返回 `None`（不报错，由调用方归入 `skipped`）。
pub fn add(conn: &Connection, path: &str, now: i64) -> AppResult<Option<i64>> {
    let normalized = normalize_path(Path::new(path));
    if normalized.trim().is_empty() {
        return Err(AppError::InvalidArgument("音乐源路径为空".to_string()));
    }
    if find_by_path(conn, &normalized)?.is_some() {
        return Ok(None);
    }
    conn.execute(
        "INSERT INTO source_folder (path, added_at, enabled) VALUES (?1, ?2, 1)",
        params![normalized, now],
    )?;
    Ok(Some(conn.last_insert_rowid()))
}

/// 移除音乐源。曲目是否一并删除由调用方决定（架构 §14.2 R16：默认不删）。
pub fn remove(conn: &Connection, id: i64) -> AppResult<()> {
    conn.execute("DELETE FROM source_folder WHERE id = ?1", params![id])?;
    Ok(())
}

/// 启用 / 禁用某个音乐源。
pub fn set_enabled(conn: &Connection, id: i64, enabled: bool) -> AppResult<()> {
    conn.execute(
        "UPDATE source_folder SET enabled = ?2 WHERE id = ?1",
        params![id, i64::from(enabled)],
    )?;
    Ok(())
}

/// 记录最近一次扫描完成时间。
pub fn touch_scanned(conn: &Connection, id: i64, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE source_folder SET last_scan_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    Ok(())
}

/// 取全部启用的音乐源 `(id, path)`。
pub fn enabled_ids_and_paths(conn: &Connection) -> AppResult<Vec<(i64, String)>> {
    let mut stmt =
        conn.prepare("SELECT id, path FROM source_folder WHERE enabled = 1 ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 取全部音乐源 `(id, path)`（含已禁用）。
pub fn all_ids_and_paths(conn: &Connection) -> AppResult<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM source_folder ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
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
    fn add_normalizes_and_dedupes() {
        let conn = migrated();
        let first = add(&conn, "D:/Music", 1).unwrap();
        assert!(first.is_some());
        // 同一目录的另一种写法不应重复入库。
        let again = add(&conn, r"d:\Music", 2).unwrap();
        assert!(again.is_none());
        assert_eq!(list(&conn).unwrap().len(), 1);
    }

    #[test]
    fn add_rejects_blank_path() {
        let conn = migrated();
        assert!(add(&conn, "   ", 0).is_err());
    }

    #[test]
    fn enabled_filter_and_scan_timestamp() {
        let conn = migrated();
        let a = add(&conn, "D:/A", 1).unwrap().unwrap();
        let b = add(&conn, "D:/B", 1).unwrap().unwrap();
        set_enabled(&conn, b, false).unwrap();
        touch_scanned(&conn, a, 42).unwrap();

        let enabled = enabled_ids_and_paths(&conn).unwrap();
        assert_eq!(enabled.len(), 1);
        assert_eq!(enabled[0].0, a);
        assert_eq!(all_ids_and_paths(&conn).unwrap().len(), 2);

        let folder = get(&conn, a).unwrap().unwrap();
        assert_eq!(folder.last_scan_at, Some(42));
        assert!(folder.enabled);
    }

    #[test]
    fn remove_deletes_row() {
        let conn = migrated();
        let id = add(&conn, "D:/A", 1).unwrap().unwrap();
        remove(&conn, id).unwrap();
        assert!(get(&conn, id).unwrap().is_none());
    }
}

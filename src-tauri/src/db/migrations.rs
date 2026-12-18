//! `PRAGMA user_version` 驱动的迁移（架构 §3.3 `db/migrations.rs`、§4.1）。
//!
//! 规则：
//! - 库文件 `user_version` 小于 [`CURRENT_VERSION`] → 依次执行缺失的迁移；
//! - 等于 → 什么都不做；
//! - 大于 → 说明库来自更新的版本，拒绝打开（避免写坏用户数据）。
//!
//! 所有 DDL 逐字来自架构 §4.1（见 `super::schema`），不在代码里另造表结构。

use rusqlite::Connection;

use crate::db::schema;
use crate::error::{AppError, AppResult};

/// 当前 schema 版本。
pub const CURRENT_VERSION: i32 = 1;

/// 读取 `PRAGMA user_version`。
pub fn user_version(conn: &Connection) -> AppResult<i32> {
    let version: i32 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    Ok(version)
}

/// 写入 `PRAGMA user_version`。
pub fn set_user_version(conn: &Connection, version: i32) -> AppResult<()> {
    // PRAGMA 不接受绑定参数，只能拼字面量；version 是 i32，无注入风险。
    conn.execute_batch(&format!("PRAGMA user_version = {version};"))?;
    Ok(())
}

/// 在给定连接上执行迁移到 [`CURRENT_VERSION`]。
pub fn run(conn: &Connection) -> AppResult<()> {
    let current = user_version(conn)?;
    if current > CURRENT_VERSION {
        return Err(AppError::Internal(format!(
            "数据库版本 {current} 高于本程序支持的 {CURRENT_VERSION}，请升级应用"
        )));
    }

    if current < 1 {
        // v0 → v1：首次建库。DDL 全部是 IF NOT EXISTS，可重复执行。
        conn.execute_batch(schema::DDL_V1)?;
        conn.execute_batch(schema::SEED_V1)?;
        set_user_version(conn, 1)?;
    }

    // 未来版本在此追加 `if current < 2 { ...; set_user_version(conn, 2)?; }`。

    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn open_memory() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::pool::init_pragmas(&conn).unwrap();
        conn
    }

    #[test]
    fn fresh_database_migrates_to_current_version() {
        let conn = open_memory();
        assert_eq!(user_version(&conn).unwrap(), 0);
        run(&conn).unwrap();
        assert_eq!(user_version(&conn).unwrap(), CURRENT_VERSION);
    }

    #[test]
    fn migration_is_idempotent() {
        let conn = open_memory();
        run(&conn).unwrap();
        run(&conn).unwrap();
        run(&conn).unwrap();
        assert_eq!(user_version(&conn).unwrap(), CURRENT_VERSION);
    }

    #[test]
    fn migration_seeds_sentinel_rows() {
        let conn = open_memory();
        run(&conn).unwrap();
        let artist: String = conn
            .query_row("SELECT name FROM artist WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(artist, "未知艺术家");
        let album: String = conn
            .query_row("SELECT title FROM album WHERE id = 1", [], |r| r.get(0))
            .unwrap();
        assert_eq!(album, "未知专辑");
        let state_rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM player_state", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state_rows, 1);
    }

    #[test]
    fn newer_database_is_rejected() {
        let conn = open_memory();
        set_user_version(&conn, CURRENT_VERSION + 1).unwrap();
        let err = run(&conn).unwrap_err();
        assert_eq!(err.code(), "internal");
    }

    #[test]
    fn fts5_trigram_table_is_created() {
        let conn = open_memory();
        run(&conn).unwrap();
        conn.execute(
            "INSERT INTO track_fts (track_id, title, artist, album, file_name)
             VALUES (1, '周杰伦', '周杰伦', '范特西', 'a.mp3')",
            [],
        )
        .unwrap();

        // trigram 分词器按 3 字符滑窗建索引：≥3 字符的子串必须命中。
        let mut stmt = conn
            .prepare("SELECT track_id FROM track_fts WHERE track_fts MATCH '\"周杰伦\"'")
            .unwrap();
        let rows: Vec<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(rows, vec![1]);

        // <3 字符无法切词，必然落空——这正是 `search_repo::MIN_TRIGRAM_LEN`
        // 存在的原因（短查询必须回退到 `LIKE 'x%'` 前缀匹配）。
        let mut stmt = conn
            .prepare("SELECT track_id FROM track_fts WHERE track_fts MATCH '\"杰伦\"'")
            .unwrap();
        let short: Vec<i64> = stmt
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(short.is_empty(), "trigram 不应匹配 <3 字符的短语");
    }

    #[test]
    fn foreign_keys_are_enforced() {
        let conn = open_memory();
        run(&conn).unwrap();
        // album_id = 999 不存在 → 外键约束必须报错。
        let result = conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                artist_id, album_id, added_at, updated_at)
             VALUES ('x', x'00', 1, 0, 0, 'mp3', 1, 999, 0, 0)",
            [],
        );
        assert!(result.is_err());
    }
}

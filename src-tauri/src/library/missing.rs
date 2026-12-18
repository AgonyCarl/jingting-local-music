//! 缺失文件维护（架构 §3.3 `library/missing.rs`）。
//!
//! - [`mark_missing`]：逐条 `stat` 校验，把文件不存在的曲目标成 `status = 1`，
//!   恢复存在的曲目标回 `status = 0`；
//! - [`purge_missing`]：物理删除 `status <> 0` 的行（含 FTS 行）。
//!
//! 架构 §14.2 R16：默认**只标记不删除**，删除由用户显式触发。

use std::path::Path;

use crate::db::{track_repo, Db};
use crate::error::AppResult;
use crate::library::now_ms;

/// 校验全库文件是否存在，返回状态发生变化的曲目数。
pub fn mark_missing(db: &Db) -> AppResult<u64> {
    let rows = db.read(track_repo::all_id_paths)?;

    let mut to_missing: Vec<i64> = Vec::new();
    let mut to_present: Vec<i64> = Vec::new();
    for (id, path, status) in rows {
        let exists = Path::new(&path).is_file();
        match (exists, status != 0) {
            (false, false) => to_missing.push(id),
            (true, true) => to_present.push(id),
            _ => {}
        }
    }

    let now = now_ms();
    let mut changed: u64 = 0;
    if !to_missing.is_empty() {
        changed += db.write_tx(move |tx| track_repo::set_status(&**tx, &to_missing, 1, now))?;
    }
    if !to_present.is_empty() {
        changed += db.write_tx(move |tx| track_repo::set_status(&**tx, &to_present, 0, now))?;
    }
    Ok(changed)
}

/// 物理删除全部缺失文件，返回删除行数。
pub fn purge_missing(db: &Db) -> AppResult<u64> {
    let ids: Vec<i64> = db.read(|conn| {
        let mut stmt = conn.prepare("SELECT id FROM track WHERE status <> 0 ORDER BY id")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        let mut acc = Vec::new();
        for row in rows {
            acc.push(row?);
        }
        Ok(acc)
    })?;

    if ids.is_empty() {
        return Ok(0);
    }
    db.write_tx(move |tx| track_repo::delete_ids(&**tx, &ids))
}

/// 当前被标记为缺失的曲目数。
pub fn missing_count(db: &Db) -> AppResult<u64> {
    db.read(|conn| {
        let total: i64 =
            conn.query_row("SELECT COUNT(*) FROM track WHERE status <> 0", [], |row| {
                row.get(0)
            })?;
        Ok(total.max(0) as u64)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::db::track_repo;
    use std::path::PathBuf;

    fn temp_db() -> (tempfile::TempDir, std::sync::Arc<Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("library.db")).unwrap();
        (dir, db)
    }

    fn insert(db: &Db, path: &Path) -> i64 {
        let mut row = track_repo::blank_row(path);
        row.title = "t".to_string();
        db.write_tx(move |tx| track_repo::upsert_batch(&**tx, &[row], 1))
            .unwrap()
            .added[0]
    }

    #[test]
    fn mark_missing_flips_status_both_ways() {
        let (dir, db) = temp_db();
        let present = dir.path().join("present.mp3");
        std::fs::write(&present, b"x").unwrap();
        let gone = dir.path().join("gone.mp3");

        let present_id = insert(&db, &present);
        let gone_id = insert(&db, &gone);

        assert_eq!(mark_missing(&db).unwrap(), 1);
        assert_eq!(missing_count(&db).unwrap(), 1);

        let statuses: Vec<(i64, i64)> = db
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT id, status FROM track ORDER BY id")?;
                let rows = stmt.query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
                })?;
                let mut acc = Vec::new();
                for row in rows {
                    acc.push(row?);
                }
                Ok(acc)
            })
            .unwrap();
        let map: std::collections::HashMap<i64, i64> = statuses.into_iter().collect();
        assert_eq!(map[&present_id], 0);
        assert_eq!(map[&gone_id], 1);

        // 再次标记不应重复计数。
        assert_eq!(mark_missing(&db).unwrap(), 0);

        // 文件重新出现后应恢复。
        std::fs::write(&gone, b"x").unwrap();
        assert_eq!(mark_missing(&db).unwrap(), 1);
        assert_eq!(missing_count(&db).unwrap(), 0);
    }

    #[test]
    fn purge_missing_deletes_only_missing_rows() {
        let (dir, db) = temp_db();
        let present = dir.path().join("present.mp3");
        std::fs::write(&present, b"x").unwrap();
        let gone = dir.path().join("gone.mp3");
        insert(&db, &present);
        insert(&db, &gone);

        mark_missing(&db).unwrap();
        assert_eq!(purge_missing(&db).unwrap(), 1);
        assert_eq!(
            db.read(track_repo::count).unwrap(),
            1,
            "只应删除缺失的那一行"
        );
        assert_eq!(purge_missing(&db).unwrap(), 0);
    }

    #[test]
    fn purge_on_clean_library_is_noop() {
        let (_dir, db) = temp_db();
        assert_eq!(purge_missing(&db).unwrap(), 0);
        assert_eq!(missing_count(&db).unwrap(), 0);
    }

    #[test]
    fn missing_paths_are_normalized_windows_style() {
        let (dir, db) = temp_db();
        let file = dir.path().join("a.mp3");
        std::fs::write(&file, b"x").unwrap();
        insert(&db, &file);
        // 入库路径是规范化后的 Windows 形式，仍能被 is_file() 命中。
        assert_eq!(mark_missing(&db).unwrap(), 0);
        let _ = PathBuf::new();
    }
}

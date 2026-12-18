//! FTS5 全文索引 repo（架构 §3.3 `db/search_repo.rs`、§4.1 `track_fts`）。
//!
//! ## 关键设计
//!
//! - 索引表用 `tokenize = 'trigram'`，**任何 ≥3 字符的子串都能命中**
//!   （架构 §2.6：10 万首搜索 < 300ms）；
//! - `< 3` 字符时 trigram 无法切词，回退到 `LIKE 'x%'` 前缀匹配；
//! - FTS 行的 `rowid` **直接绑定 `track.id`**，因此同步 / 删除都是
//!   `O(log n)` 的按 rowid 操作，而不是对 UNINDEXED 列做全表扫描；
//! - 索引只覆盖 4 个字段（架构 §14.2 R11：控制索引体积）。
//!
//! ## 搜索路径
//!
//! `search_track_ids` 先在 FTS 上取有序 id，再由调用方用
//! [`crate::db::track_repo::get_many`] 批量取完整行——避免在 FTS 虚拟表上
//! 直接 JOIN 带来的排序与列解析风险。

use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};

use crate::db::track_repo;
use crate::dto::Track;
use crate::error::AppResult;

/// trigram 分词器能处理的最小查询长度。
pub const MIN_TRIGRAM_LEN: usize = 3;

/// 单次搜索默认上限（架构 §5.3：`limit ≤ 200`）。
pub const MAX_SEARCH_LIMIT: u32 = 200;

/// 写入 / 覆盖一条 FTS 行（`rowid = track_id`）。
pub fn upsert_row(
    conn: &Connection,
    track_id: i64,
    title: &str,
    artist: &str,
    album: &str,
    file_name: &str,
) -> AppResult<()> {
    {
        let mut stmt = conn.prepare_cached("DELETE FROM track_fts WHERE rowid = ?1")?;
        stmt.execute(params![track_id])?;
    }
    {
        let mut stmt = conn.prepare_cached(
            "INSERT INTO track_fts (rowid, track_id, title, artist, album, file_name)
             VALUES (?1, ?1, ?2, ?3, ?4, ?5)",
        )?;
        stmt.execute(params![track_id, title, artist, album, file_name])?;
    }
    Ok(())
}

/// 删除一条 FTS 行。
pub fn remove_row(conn: &Connection, track_id: i64) -> AppResult<()> {
    let mut stmt = conn.prepare_cached("DELETE FROM track_fts WHERE rowid = ?1")?;
    stmt.execute(params![track_id])?;
    Ok(())
}

/// 按 `track.id` 重新同步一条 FTS 行（标签编辑后调用）。
///
/// 曲目已不存在时等价于 [`remove_row`]。
pub fn sync_track(conn: &Connection, track_id: i64) -> AppResult<()> {
    let row: Option<(String, String, String, String)> = conn
        .query_row(
            "SELECT t.title, ar.name, al.title, t.path
             FROM track t
             JOIN artist ar ON ar.id = t.artist_id
             JOIN album al ON al.id = t.album_id
             WHERE t.id = ?1",
            params![track_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;

    let Some((title, artist, album, path)) = row else {
        return remove_row(conn, track_id);
    };

    let file_name = Path::new(&path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    upsert_row(conn, track_id, &title, &artist, &album, file_name)
}

/// 全量重建索引，返回写入行数。
pub fn rebuild(conn: &Connection) -> AppResult<u64> {
    conn.execute("DELETE FROM track_fts", [])?;

    let rows: Vec<(i64, String, String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, ar.name, al.title, t.path
             FROM track t
             JOIN artist ar ON ar.id = t.artist_id
             JOIN album al ON al.id = t.album_id
             WHERE t.status = 0",
        )?;
        let mapped = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
            ))
        })?;
        let mut acc = Vec::new();
        for row in mapped {
            acc.push(row?);
        }
        acc
    };

    let mut written: u64 = 0;
    for (id, title, artist, album, path) in rows {
        let file_name = Path::new(&path)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        upsert_row(conn, id, &title, &artist, &album, file_name)?;
        written += 1;
    }
    Ok(written)
}

/// 索引行数。
pub fn indexed_count(conn: &Connection) -> AppResult<u64> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM track_fts", [], |row| row.get(0))?;
    Ok(total.max(0) as u64)
}

/// 构造 FTS5 MATCH 表达式：把整串当作一个短语（trigram 下即子串匹配）。
fn fts_match_expr(query: &str) -> String {
    let escaped = query.replace('"', "\"\"");
    format!("\"{escaped}\"")
}

/// 构造 `LIKE 'x%'` 的转义模式。
fn like_prefix(query: &str) -> String {
    let mut out = String::with_capacity(query.len() + 2);
    for ch in query.to_lowercase().chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('%');
    out
}

/// 搜索命中的曲目 id（按相关度 / 标题序）。
///
/// `limit` 会被截断到 [`MAX_SEARCH_LIMIT`]。
pub fn search_track_ids(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<i64>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let capped = limit.clamp(1, MAX_SEARCH_LIMIT);

    if trimmed.chars().count() >= MIN_TRIGRAM_LEN {
        let expr = fts_match_expr(trimmed);
        let mut stmt = conn.prepare_cached(
            "SELECT rowid FROM track_fts WHERE track_fts MATCH ?1 ORDER BY rank LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![expr, capped], |row| row.get::<_, i64>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        return Ok(out);
    }

    // < 3 字符：trigram 无法切词，回退到前缀匹配。
    let pattern = like_prefix(trimmed);
    let mut stmt = conn.prepare_cached(
        "SELECT t.id
         FROM track t
         JOIN artist ar ON ar.id = t.artist_id
         JOIN album al ON al.id = t.album_id
         WHERE t.status = 0
           AND (LOWER(t.title) LIKE ?1 ESCAPE '\\'
                OR LOWER(ar.name) LIKE ?1 ESCAPE '\\'
                OR LOWER(al.title) LIKE ?1 ESCAPE '\\')
         ORDER BY t.title_sort, t.id
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![pattern, capped], |row| row.get::<_, i64>(0))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 搜索命中的曲目完整行（顺序与 [`search_track_ids`] 一致）。
pub fn search_tracks(conn: &Connection, query: &str, limit: u32) -> AppResult<Vec<Track>> {
    let ids = search_track_ids(conn, query, limit)?;
    track_repo::get_many(conn, &ids)
}

/// 搜索命中总数（用于 `SearchResult::total_tracks`）。
///
/// FTS 路径下用 `COUNT(*)`；短查询回退路径不做全表计数，直接返回
/// [`search_track_ids`] 的条数（避免 10 万行 `LIKE` 全表扫描拖慢搜索）。
pub fn count_matches(conn: &Connection, query: &str) -> AppResult<u64> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(0);
    }
    if trimmed.chars().count() < MIN_TRIGRAM_LEN {
        return Ok(search_track_ids(conn, trimmed, MAX_SEARCH_LIMIT)?.len() as u64);
    }
    let expr = fts_match_expr(trimmed);
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM track_fts WHERE track_fts MATCH ?1",
        params![expr],
        |row| row.get(0),
    )?;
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

    /// 同时写入 `track` / `artist` / `album` 与 FTS 行，
    /// 这样短查询的 `LIKE` 回退路径（要 JOIN 真实表）也有数据可用。
    fn seed(conn: &Connection) {
        let rows = [
            (1i64, "晴天", "周杰伦", "叶惠美", "d:\\1.mp3"),
            (2i64, "稻香", "周杰伦", "魔杰座", "d:\\2.mp3"),
            (3i64, "Yellow", "Coldplay", "Parachutes", "d:\\3.mp3"),
        ];
        for (id, title, artist, album, path) in rows {
            let artist_id = crate::db::artist_repo::ensure(conn, artist).unwrap();
            let album_id = crate::db::album_repo::ensure(conn, album, artist_id, None, "").unwrap();
            conn.execute(
                "INSERT INTO track (id, path, path_hash, file_size, mtime, ctime, format,
                                    title, title_sort, artist_id, album_id, added_at, updated_at)
                 VALUES (?1, ?2, x'00', 1, 0, 0, 'mp3', ?3, ?3, ?4, ?5, 0, 0)",
                params![id, path, title, artist_id, album_id],
            )
            .unwrap();
            upsert_row(conn, id, title, artist, album, "x.mp3").unwrap();
        }
    }

    #[test]
    fn match_expr_escapes_double_quotes() {
        assert_eq!(fts_match_expr("abc"), "\"abc\"");
        assert_eq!(fts_match_expr("a\"b"), "\"a\"\"b\"");
    }

    #[test]
    fn like_prefix_escapes_wildcards() {
        assert_eq!(like_prefix("Ab"), "ab%");
        assert_eq!(like_prefix("100%"), "100\\%%");
        assert_eq!(like_prefix("a_b"), "a\\_b%");
    }

    #[test]
    fn trigram_matches_substring_of_three_or_more_chars() {
        let conn = migrated();
        seed(&conn);
        assert_eq!(search_track_ids(&conn, "周杰伦", 10).unwrap().len(), 2);
        assert_eq!(search_track_ids(&conn, "叶惠美", 10).unwrap(), vec![1]);
        assert_eq!(search_track_ids(&conn, "Coldplay", 10).unwrap(), vec![3]);
        assert!(search_track_ids(&conn, "不存在的东西", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn short_query_falls_back_to_prefix_like() {
        let conn = migrated();
        seed(&conn);
        // "Yellow" 的前两个字符走 LIKE 回退。
        let hits = search_track_ids(&conn, "ye", 10).unwrap();
        assert_eq!(hits, vec![3]);
        // 中文两字前缀。
        let hits = search_track_ids(&conn, "稻香", 10).unwrap();
        assert_eq!(hits, vec![2]);
    }

    #[test]
    fn blank_query_returns_nothing() {
        let conn = migrated();
        seed(&conn);
        assert!(search_track_ids(&conn, "   ", 10).unwrap().is_empty());
        assert_eq!(count_matches(&conn, "").unwrap(), 0);
    }

    #[test]
    fn limit_is_capped() {
        let conn = migrated();
        for id in 1..=300 {
            upsert_row(&conn, id, "同名歌曲", "歌手", "专辑", "a.mp3").unwrap();
        }
        assert_eq!(
            search_track_ids(&conn, "同名歌曲", 1_000).unwrap().len(),
            200
        );
        assert_eq!(search_track_ids(&conn, "同名歌曲", 5).unwrap().len(), 5);
    }

    #[test]
    fn count_matches_uses_fts_for_long_queries() {
        let conn = migrated();
        seed(&conn);
        assert_eq!(count_matches(&conn, "周杰伦").unwrap(), 2);
        assert_eq!(count_matches(&conn, "ye").unwrap(), 1);
    }

    #[test]
    fn upsert_row_replaces_previous_entry() {
        let conn = migrated();
        upsert_row(&conn, 1, "旧标题", "歌手", "专辑", "a.mp3").unwrap();
        upsert_row(&conn, 1, "新标题", "歌手", "专辑", "a.mp3").unwrap();
        assert_eq!(indexed_count(&conn).unwrap(), 1);
        assert_eq!(search_track_ids(&conn, "旧标题", 10).unwrap().len(), 0);
        assert_eq!(search_track_ids(&conn, "新标题", 10).unwrap(), vec![1]);
    }

    #[test]
    fn remove_row_deletes_entry() {
        let conn = migrated();
        seed(&conn);
        remove_row(&conn, 2).unwrap();
        assert_eq!(indexed_count(&conn).unwrap(), 2);
        // 必须用 ≥3 字符的词验证：2 字符走的是 `LIKE` 回退路径，查的是
        // `track` 真实表而非 FTS，无法反映 FTS 行是否被删。
        assert!(search_track_ids(&conn, "魔杰座", 10).unwrap().is_empty());
        assert_eq!(search_track_ids(&conn, "周杰伦", 10).unwrap(), vec![1]);
    }

    #[test]
    fn sync_track_reads_from_tables() {
        let conn = migrated();
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                title, title_sort, artist_id, album_id, added_at, updated_at)
             VALUES ('d:\\sync.mp3', x'00', 1, 0, 0, 'mp3', '同步标题', '同步标题', 1, 1, 0, 0)",
            [],
        )
        .unwrap();
        let id = conn.last_insert_rowid();
        sync_track(&conn, id).unwrap();
        assert_eq!(search_track_ids(&conn, "同步标题", 10).unwrap(), vec![id]);

        // 曲目被删后 sync 等价于 remove。
        conn.execute("DELETE FROM track WHERE id = ?1", params![id])
            .unwrap();
        sync_track(&conn, id).unwrap();
        assert_eq!(indexed_count(&conn).unwrap(), 0);
    }

    #[test]
    fn rebuild_reindexes_all_normal_tracks() {
        let conn = migrated();
        for (i, title) in ["甲乙丙", "丁戊己", "庚辛壬"].iter().enumerate() {
            conn.execute(
                "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                    title, title_sort, artist_id, album_id, added_at, updated_at)
                 VALUES (?1, x'00', 1, 0, 0, 'mp3', ?2, ?2, 1, 1, 0, 0)",
                params![format!("d:\\{i}.mp3"), title],
            )
            .unwrap();
        }
        // 一条 status = 1（缺失）的曲目不应进索引。
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                title, title_sort, artist_id, album_id, status, added_at, updated_at)
             VALUES ('d:\\missing.mp3', x'00', 1, 0, 0, 'mp3', '缺失曲目', '缺失曲目', 1, 1, 1, 0, 0)",
            [],
        )
        .unwrap();

        assert_eq!(rebuild(&conn).unwrap(), 3);
        assert_eq!(indexed_count(&conn).unwrap(), 3);
        assert!(search_track_ids(&conn, "缺失曲目", 10).unwrap().is_empty());
        assert_eq!(search_track_ids(&conn, "甲乙丙", 10).unwrap().len(), 1);
    }
}

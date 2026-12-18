//! 曲目 repo（架构 §3.3 `db/track_repo.rs`）——本任务最核心的 repo。
//!
//! ## 约定
//!
//! - 与 `album_repo` / `artist_repo` 一致：**无状态自由函数，首参是 `&Connection`**；
//! - 批量写入统一走 [`upsert_batch`]，扫描期每 500 行一个事务（架构 §2.5）；
//! - **封面只存 `cover_key`**（架构红线 4），图片字节由
//!   [`crate::library::cover_store`] 落盘；
//! - 全文索引同步委托给 [`crate::db::search_repo`]。
//!
//! ## 关于 `cover_key` 的保留策略
//!
//! [`upsert_batch`] 的 UPDATE **不会**清空 `cover_key` / `cover_source`。
//! 全量扫描会重写全部行，若顺带清空封面键，每次全量扫描都会让 10 万张封面
//! 重新提取，得不偿失。封面缺失由 `ids_without_cover` + 后台封面任务补齐。

use std::collections::HashMap;
use std::path::Path;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use crate::db::{album_repo, artist_repo, search_repo};
use crate::dto::{TagPatch, Track, TrackRow};
use crate::error::{AppError, AppResult};

/// 曲目列表 SELECT 的列（顺序与 [`map_row`] 的下标一一对应）。
pub const SELECT_COLUMNS: &str = "t.id, t.path, t.title, t.title_sort, t.artist_id, ar.name,
     t.album_id, al.title, t.genre, t.year, t.track_no, t.disc_no, t.duration_ms,
     t.bitrate, t.sample_rate, t.channels, t.format, t.cover_key, t.favorite,
     t.play_count, t.status";

/// 曲目列表 SELECT 的 FROM / JOIN 子句。
pub const SELECT_FROM: &str =
    "FROM track t JOIN artist ar ON ar.id = t.artist_id JOIN album al ON al.id = t.album_id";

/// 插入曲目的 SQL（31 个参数）。
const INSERT_SQL: &str = "INSERT INTO track (
        source_id, path, path_hash, file_size, mtime, ctime, format, codec,
        duration_ms, bitrate, sample_rate, channels, bits_per_sample,
        title, title_sort, artist_id, album_id, genre, year, track_no, disc_no,
        composer, comment, lyrics_embedded, lrc_path, cover_key, cover_source,
        loudness_lufs, tag_encoding, added_at, updated_at
    ) VALUES (
        ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
        ?9, ?10, ?11, ?12, ?13,
        ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
        ?22, ?23, ?24, ?25, ?26, ?27,
        ?28, ?29, ?30, ?31
    )";

/// 更新曲目的 SQL（26 个参数，`?1` 是 id）。
///
/// 刻意**不**更新 `path` / `path_hash`（它们是唯一键）、`favorite` / `rating` /
/// `play_count` / `added_at` / `file_hash` / `loudness_lufs` / `cover_key` /
/// `cover_source`（用户数据与封面缓存必须跨扫描保留）。
const UPDATE_SQL: &str = "UPDATE track SET
        source_id = ?2, file_size = ?3, mtime = ?4, ctime = ?5, format = ?6, codec = ?7,
        duration_ms = ?8, bitrate = ?9, sample_rate = ?10, channels = ?11, bits_per_sample = ?12,
        title = ?13, title_sort = ?14, artist_id = ?15, album_id = ?16, genre = ?17, year = ?18,
        track_no = ?19, disc_no = ?20, composer = ?21, comment = ?22, lyrics_embedded = ?23,
        lrc_path = ?24, tag_encoding = ?25, updated_at = ?26, status = 0
    WHERE id = ?1";

/// 把一行映射为 [`Track`]（读取前 21 列）。
pub fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Track> {
    Ok(Track {
        id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        title_sort: row.get(3)?,
        artist_id: row.get(4)?,
        artist_name: row.get(5)?,
        album_id: row.get(6)?,
        album_title: row.get(7)?,
        genre: row.get(8)?,
        year: row.get(9)?,
        track_no: row.get::<_, Option<i64>>(10)?.map(|v| v.max(0) as u32),
        disc_no: row.get::<_, Option<i64>>(11)?.map(|v| v.max(0) as u32),
        duration_ms: row.get::<_, i64>(12)?.max(0) as u64,
        bitrate: row.get::<_, Option<i64>>(13)?.map(|v| v.max(0) as u32),
        sample_rate: row.get::<_, Option<i64>>(14)?.map(|v| v.max(0) as u32),
        channels: row.get::<_, Option<i64>>(15)?.map(|v| v.max(0) as u16),
        format: row.get(16)?,
        cover_key: row.get(17)?,
        favorite: row.get::<_, i64>(18)? != 0,
        play_count: row.get::<_, i64>(19)?.max(0) as u32,
        status: row.get::<_, i64>(20)?.clamp(0, 255) as u8,
    })
}

/// 库中已有曲目在扫描 diff 阶段需要的最小信息。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExistingTrack {
    pub id: i64,
    pub mtime: i64,
    pub file_size: i64,
}

/// [`upsert_batch`] 的结果：新增 / 更新的曲目 id。
#[derive(Debug, Clone, Default)]
pub struct UpsertOutcome {
    pub added: Vec<i64>,
    pub updated: Vec<i64>,
}

/// 曲目在歌词 / 导入场景需要的原始字段。
#[derive(Debug, Clone)]
pub struct TrackSource {
    pub path: String,
    pub lyrics_embedded: Option<String>,
    pub lrc_path: Option<String>,
}

/// 按 id 取曲目。
pub fn get(conn: &Connection, id: i64) -> AppResult<Option<Track>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} WHERE t.id = ?1");
    let track = conn.query_row(&sql, params![id], map_row).optional()?;
    Ok(track)
}

/// 按 id 列表批量取曲目（保持入参顺序，跳过不存在的 id）。
pub fn get_many(conn: &Connection, ids: &[i64]) -> AppResult<Vec<Track>> {
    let sql = format!("SELECT {SELECT_COLUMNS} {SELECT_FROM} WHERE t.id = ?1");
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(track) = stmt.query_row(params![id], map_row).optional()? {
            out.push(track);
        }
    }
    Ok(out)
}

/// 按规范化路径查曲目 id。
pub fn id_by_path(conn: &Connection, path: &str) -> AppResult<Option<i64>> {
    let id = conn
        .query_row(
            "SELECT id FROM track WHERE path = ?1",
            params![path],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    Ok(id)
}

/// 取某些音乐源下全部已有曲目的 `(path → ExistingTrack)` 快照。
///
/// `source_ids = None` 表示全库；`Some(&[])` 表示不取任何行。
pub fn existing_snapshot(
    conn: &Connection,
    source_ids: Option<&[i64]>,
) -> AppResult<HashMap<String, ExistingTrack>> {
    let mut out = HashMap::new();
    match source_ids {
        None => {
            let mut stmt = conn.prepare("SELECT id, path, mtime, file_size FROM track")?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    ExistingTrack {
                        id: row.get(0)?,
                        mtime: row.get(2)?,
                        file_size: row.get(3)?,
                    },
                ))
            })?;
            for row in rows {
                let (path, existing) = row?;
                out.insert(path, existing);
            }
        }
        Some(ids) => {
            if ids.is_empty() {
                return Ok(out);
            }
            let placeholders = vec!["?"; ids.len()].join(",");
            let sql = format!(
                "SELECT id, path, mtime, file_size FROM track WHERE source_id IN ({placeholders})"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(ids.iter().copied()), |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    ExistingTrack {
                        id: row.get(0)?,
                        mtime: row.get(2)?,
                        file_size: row.get(3)?,
                    },
                ))
            })?;
            for row in rows {
                let (path, existing) = row?;
                out.insert(path, existing);
            }
        }
    }
    Ok(out)
}

/// 按路径列表查已有曲目（watcher / 拖入导入用，数量小）。
pub fn existing_by_paths(
    conn: &Connection,
    paths: &[String],
) -> AppResult<HashMap<String, ExistingTrack>> {
    let mut out = HashMap::new();
    let mut stmt =
        conn.prepare_cached("SELECT id, path, mtime, file_size FROM track WHERE path = ?1")?;
    for path in paths {
        let found = stmt
            .query_row(params![path], |row| {
                Ok(ExistingTrack {
                    id: row.get(0)?,
                    mtime: row.get(2)?,
                    file_size: row.get(3)?,
                })
            })
            .optional()?;
        if let Some(existing) = found {
            out.insert(path.clone(), existing);
        }
    }
    Ok(out)
}

/// 批量 upsert 扫描产出的行。
///
/// 艺术家 / 专辑 id 通过 `album_repo::ensure` / `artist_repo::ensure` 解析，
/// 并在本批次内用 HashMap 缓存，避免 10 万行时重复查询。
///
/// 每行都会同步一次 FTS5 索引（[`search_repo::upsert_row`]）。
pub fn upsert_batch(conn: &Connection, rows: &[TrackRow], now: i64) -> AppResult<UpsertOutcome> {
    let mut artist_cache: HashMap<String, i64> = HashMap::new();
    let mut album_cache: HashMap<(String, i64, Option<i32>), i64> = HashMap::new();
    let mut outcome = UpsertOutcome::default();

    let mut exists_stmt = conn.prepare_cached("SELECT id FROM track WHERE path = ?1")?;
    let mut insert_stmt = conn.prepare_cached(INSERT_SQL)?;
    let mut update_stmt = conn.prepare_cached(UPDATE_SQL)?;

    for row in rows {
        let path_str = row.path.to_string_lossy().to_string();
        let artist_id = cached_artist(conn, &mut artist_cache, &row.artist_name)?;
        let album_artist_name = if row.album_artist_name.trim().is_empty() {
            row.artist_name.as_str()
        } else {
            row.album_artist_name.as_str()
        };
        let album_artist_id = cached_artist(conn, &mut artist_cache, album_artist_name)?;
        let album_id = cached_album(
            conn,
            &mut album_cache,
            &row.album_title,
            album_artist_id,
            row.year,
            &row.genre,
        )?;

        let file_size = i64::try_from(row.file_size).unwrap_or(i64::MAX);
        let duration_ms = i64::try_from(row.duration_ms).unwrap_or(i64::MAX);
        let bitrate = row.bitrate.map(i64::from);
        let sample_rate = row.sample_rate.map(i64::from);
        let channels = row.channels.map(i64::from);
        let bits_per_sample = row.bits_per_sample.map(i64::from);
        let track_no = row.track_no.map(i64::from);
        let disc_no = row.disc_no.map(i64::from);
        let loudness = row.loudness_lufs.map(f64::from);
        let lrc_path = row
            .lrc_path
            .as_ref()
            .map(|path| path.to_string_lossy().to_string());
        let lyrics = row.lyrics_embedded.as_deref();
        let cover_key = row.cover_key.as_deref();
        let cover_source = row.cover_source.as_deref();

        let existing: Option<i64> = exists_stmt
            .query_row(params![path_str.as_str()], |r| r.get(0))
            .optional()?;

        let id = match existing {
            Some(id) => {
                update_stmt.execute(params![
                    id,
                    row.source_id,
                    file_size,
                    row.mtime,
                    row.ctime,
                    row.format.as_str(),
                    row.codec.as_str(),
                    duration_ms,
                    bitrate,
                    sample_rate,
                    channels,
                    bits_per_sample,
                    row.title.as_str(),
                    row.title_sort.as_str(),
                    artist_id,
                    album_id,
                    row.genre.as_str(),
                    row.year,
                    track_no,
                    disc_no,
                    row.composer.as_str(),
                    row.comment.as_str(),
                    lyrics,
                    lrc_path.as_deref(),
                    row.tag_encoding.as_str(),
                    now,
                ])?;
                outcome.updated.push(id);
                id
            }
            None => {
                insert_stmt.execute(params![
                    row.source_id,
                    path_str.as_str(),
                    &row.path_hash[..],
                    file_size,
                    row.mtime,
                    row.ctime,
                    row.format.as_str(),
                    row.codec.as_str(),
                    duration_ms,
                    bitrate,
                    sample_rate,
                    channels,
                    bits_per_sample,
                    row.title.as_str(),
                    row.title_sort.as_str(),
                    artist_id,
                    album_id,
                    row.genre.as_str(),
                    row.year,
                    track_no,
                    disc_no,
                    row.composer.as_str(),
                    row.comment.as_str(),
                    lyrics,
                    lrc_path.as_deref(),
                    cover_key,
                    cover_source,
                    loudness,
                    row.tag_encoding.as_str(),
                    now,
                    now,
                ])?;
                let id = conn.last_insert_rowid();
                outcome.added.push(id);
                id
            }
        };

        let file_name = Path::new(&path_str)
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let artist_text = if row.artist_name.trim().is_empty() {
            artist_repo::UNKNOWN_ARTIST_NAME
        } else {
            row.artist_name.as_str()
        };
        let album_text = if row.album_title.trim().is_empty() {
            album_repo::UNKNOWN_ALBUM_TITLE
        } else {
            row.album_title.as_str()
        };
        search_repo::upsert_row(
            conn,
            id,
            row.title.as_str(),
            artist_text,
            album_text,
            file_name,
        )?;
    }

    Ok(outcome)
}

/// 带缓存的艺术家解析。
fn cached_artist(
    conn: &Connection,
    cache: &mut HashMap<String, i64>,
    name: &str,
) -> AppResult<i64> {
    if let Some(id) = cache.get(name) {
        return Ok(*id);
    }
    let id = artist_repo::ensure(conn, name)?;
    cache.insert(name.to_string(), id);
    Ok(id)
}

/// 带缓存的专辑解析。
fn cached_album(
    conn: &Connection,
    cache: &mut HashMap<(String, i64, Option<i32>), i64>,
    title: &str,
    artist_id: i64,
    year: Option<i32>,
    genre: &str,
) -> AppResult<i64> {
    let key = (title.to_string(), artist_id, year);
    if let Some(id) = cache.get(&key) {
        return Ok(*id);
    }
    let id = album_repo::ensure(conn, title, artist_id, year, genre)?;
    cache.insert(key, id);
    Ok(id)
}

/// 设置收藏。
pub fn set_favorite(conn: &Connection, id: i64, favorite: bool, now: i64) -> AppResult<()> {
    let changed = conn.execute(
        "UPDATE track SET favorite = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, i64::from(favorite), now],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("曲目 {id}")));
    }
    Ok(())
}

/// 设置评分（0~5，越界会被截断）。
pub fn set_rating(conn: &Connection, id: i64, rating: u8, now: i64) -> AppResult<()> {
    let clamped = i64::from(rating.min(5));
    let changed = conn.execute(
        "UPDATE track SET rating = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, clamped, now],
    )?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("曲目 {id}")));
    }
    Ok(())
}

/// 把标签补丁应用到库（**不**写文件，文件写入由 `tagger::write_tags` 负责）。
///
/// 未出现在补丁里的字段保持原值；`title` 变化时同步重算 `title_sort`。
pub fn apply_tag_patch(conn: &Connection, id: i64, patch: &TagPatch, now: i64) -> AppResult<()> {
    let current: Option<(i64, i64, Option<i32>)> = conn
        .query_row(
            "SELECT artist_id, album_id, year FROM track WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((mut artist_id, mut album_id, mut year)) = current else {
        return Err(AppError::NotFound(format!("曲目 {id}")));
    };

    if let Some(name) = patch.artist.as_deref() {
        artist_id = artist_repo::ensure(conn, name)?;
    }
    if let Some(value) = patch.year {
        year = Some(value);
    }
    if let Some(title) = patch.album.as_deref() {
        let album_artist_id = match patch.album_artist.as_deref() {
            Some(name) => artist_repo::ensure(conn, name)?,
            None => artist_id,
        };
        album_id = album_repo::ensure(
            conn,
            title,
            album_artist_id,
            year,
            patch.genre.as_deref().unwrap_or_default(),
        )?;
    }

    let title_sort = patch.title.as_deref().map(crate::db::sort_key);

    conn.execute(
        "UPDATE track SET
            title = COALESCE(?2, title),
            title_sort = COALESCE(?3, title_sort),
            artist_id = ?4,
            album_id = ?5,
            genre = COALESCE(?6, genre),
            year = COALESCE(?7, year),
            track_no = COALESCE(?8, track_no),
            disc_no = COALESCE(?9, disc_no),
            composer = COALESCE(?10, composer),
            comment = COALESCE(?11, comment),
            lyrics_embedded = COALESCE(?12, lyrics_embedded),
            updated_at = ?13
         WHERE id = ?1",
        params![
            id,
            patch.title.as_deref(),
            title_sort.as_deref(),
            artist_id,
            album_id,
            patch.genre.as_deref(),
            patch.year,
            patch.track_no.map(i64::from),
            patch.disc_no.map(i64::from),
            patch.composer.as_deref(),
            patch.comment.as_deref(),
            patch.lyrics.as_deref(),
            now,
        ],
    )?;

    search_repo::sync_track(conn, id)?;
    Ok(())
}

/// 更新封面 key 与来源（封面字节只在磁盘上，架构红线 4）。
pub fn set_cover(
    conn: &Connection,
    id: i64,
    cover_key: Option<&str>,
    cover_source: Option<&str>,
) -> AppResult<()> {
    conn.execute(
        "UPDATE track SET cover_key = ?2, cover_source = ?3 WHERE id = ?1",
        params![id, cover_key, cover_source],
    )?;
    Ok(())
}

/// 找出还没有封面 key 的曲目 `(id, path)`（供扫描完成后的后台封面任务使用）。
pub fn ids_without_cover(conn: &Connection, limit: u32) -> AppResult<Vec<(i64, String)>> {
    let mut stmt = conn.prepare(
        "SELECT id, path FROM track WHERE cover_key IS NULL AND status = 0 ORDER BY id LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 取歌词 / 导入所需的原始字段。
pub fn source_info(conn: &Connection, id: i64) -> AppResult<Option<TrackSource>> {
    let source = conn
        .query_row(
            "SELECT path, lyrics_embedded, lrc_path FROM track WHERE id = ?1",
            params![id],
            |row| {
                Ok(TrackSource {
                    path: row.get(0)?,
                    lyrics_embedded: row.get(1)?,
                    lrc_path: row.get(2)?,
                })
            },
        )
        .optional()?;
    Ok(source)
}

/// 写回外挂歌词路径。
pub fn set_lrc_path(conn: &Connection, id: i64, lrc_path: Option<&str>, now: i64) -> AppResult<()> {
    conn.execute(
        "UPDATE track SET lrc_path = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, lrc_path, now],
    )?;
    Ok(())
}

/// 取全库 `(id, path, status)`（缺失文件检测用）。
pub fn all_id_paths(conn: &Connection) -> AppResult<Vec<(i64, String, i64)>> {
    let mut stmt = conn.prepare("SELECT id, path, status FROM track ORDER BY id")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 取某音乐源下全部曲目的 `(id, path)`。
pub fn id_paths_by_source(conn: &Connection, source_id: i64) -> AppResult<Vec<(i64, String)>> {
    let mut stmt = conn.prepare("SELECT id, path FROM track WHERE source_id = ?1 ORDER BY id")?;
    let rows = stmt.query_map(params![source_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// 批量设置 `status`（0 = 正常，1 = 文件缺失）。
pub fn set_status(conn: &Connection, ids: &[i64], status: i64, now: i64) -> AppResult<u64> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut stmt = conn.prepare_cached(
        "UPDATE track SET status = ?2, updated_at = ?3 WHERE id = ?1 AND status <> ?2",
    )?;
    let mut changed: u64 = 0;
    for id in ids {
        changed += stmt.execute(params![id, status, now])? as u64;
    }
    Ok(changed)
}

/// 按 id 批量删除曲目（同时清理 FTS 行）。
pub fn delete_ids(conn: &Connection, ids: &[i64]) -> AppResult<u64> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut stmt = conn.prepare_cached("DELETE FROM track WHERE id = ?1")?;
    let mut removed: u64 = 0;
    for id in ids {
        removed += stmt.execute(params![id])? as u64;
        search_repo::remove_row(conn, *id)?;
    }
    Ok(removed)
}

/// 删除某音乐源下的全部曲目。
pub fn delete_by_source(conn: &Connection, source_id: i64) -> AppResult<u64> {
    let ids: Vec<i64> = {
        let mut stmt = conn.prepare("SELECT id FROM track WHERE source_id = ?1")?;
        let rows = stmt.query_map(params![source_id], |row| row.get::<_, i64>(0))?;
        let mut acc = Vec::new();
        for row in rows {
            acc.push(row?);
        }
        acc
    };
    delete_ids(conn, &ids)
}

/// 曲库总行数。
pub fn count(conn: &Connection) -> AppResult<u64> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM track", [], |row| row.get(0))?;
    Ok(total.max(0) as u64)
}

/// 构造一个用于测试 / 导入的 [`TrackRow`]（其余字段取默认值）。
pub fn blank_row(path: &Path) -> TrackRow {
    let normalized = crate::db::normalize_path(path);
    TrackRow {
        source_id: None,
        path: Path::new(&normalized).to_path_buf(),
        path_hash: crate::db::path_hash(&normalized),
        file_size: 0,
        mtime: 0,
        ctime: 0,
        format: "mp3".to_string(),
        codec: "mp3".to_string(),
        duration_ms: 0,
        bitrate: None,
        sample_rate: None,
        channels: None,
        bits_per_sample: None,
        title: String::new(),
        title_sort: String::new(),
        artist_name: String::new(),
        album_title: String::new(),
        album_artist_name: String::new(),
        genre: String::new(),
        year: None,
        track_no: None,
        disc_no: None,
        composer: String::new(),
        comment: String::new(),
        lyrics_embedded: None,
        lrc_path: None,
        cover_key: None,
        cover_source: None,
        loudness_lufs: None,
        tag_encoding: "utf8".to_string(),
    }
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

    fn sample_row(path: &str, title: &str, artist: &str, album: &str) -> TrackRow {
        let mut row = blank_row(Path::new(path));
        row.title = title.to_string();
        row.title_sort = crate::db::sort_key(title);
        row.artist_name = artist.to_string();
        row.album_title = album.to_string();
        row.file_size = 1_024;
        row.duration_ms = 210_000;
        row
    }

    /// 插入一个音乐源。
    ///
    /// `track.source_id` 带外键约束（`REFERENCES source_folder(id)`），测试里
    /// 手工指定 `source_id` 之前必须先有对应的源行，否则 `foreign_keys = ON`
    /// 会直接报 `SQLITE_CONSTRAINT_FOREIGNKEY`。
    fn add_source(conn: &Connection, id: i64, path: &str) {
        conn.execute(
            "INSERT INTO source_folder (id, path, added_at, enabled) VALUES (?1, ?2, 0, 1)",
            params![id, path],
        )
        .unwrap();
    }

    #[test]
    fn upsert_inserts_then_updates_same_path() {
        let conn = migrated();
        let first = upsert_batch(
            &conn,
            &[sample_row("d:\\a.mp3", "晴天", "周杰伦", "叶惠美")],
            100,
        )
        .unwrap();
        assert_eq!(first.added.len(), 1);
        assert!(first.updated.is_empty());

        let mut changed = sample_row("d:\\a.mp3", "稻香", "周杰伦", "魔杰座");
        changed.mtime = 999;
        let second = upsert_batch(&conn, &[changed], 200).unwrap();
        assert!(second.added.is_empty());
        assert_eq!(second.updated, first.added);

        let track = get(&conn, first.added[0]).unwrap().unwrap();
        assert_eq!(track.title, "稻香");
        assert_eq!(track.album_title, "魔杰座");
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn upsert_preserves_user_data_and_cover() {
        let conn = migrated();
        let id = upsert_batch(
            &conn,
            &[sample_row("d:\\a.mp3", "晴天", "周杰伦", "叶惠美")],
            100,
        )
        .unwrap()
        .added[0];
        set_favorite(&conn, id, true, 110).unwrap();
        set_rating(&conn, id, 4, 110).unwrap();
        set_cover(&conn, id, Some("abc"), Some("embedded")).unwrap();

        upsert_batch(
            &conn,
            &[sample_row("d:\\a.mp3", "晴天", "周杰伦", "叶惠美")],
            200,
        )
        .unwrap();

        let track = get(&conn, id).unwrap().unwrap();
        assert!(track.favorite);
        assert_eq!(track.cover_key.as_deref(), Some("abc"));
        let rating: i64 = conn
            .query_row("SELECT rating FROM track WHERE id = ?1", params![id], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(rating, 4);
    }

    #[test]
    fn upsert_falls_back_to_sentinel_rows() {
        let conn = migrated();
        let id = upsert_batch(&conn, &[sample_row("d:\\x.mp3", "", "", "")], 1)
            .unwrap()
            .added[0];
        let track = get(&conn, id).unwrap().unwrap();
        assert_eq!(track.artist_id, artist_repo::UNKNOWN_ARTIST_ID);
        assert_eq!(track.album_id, album_repo::UNKNOWN_ALBUM_ID);
        assert_eq!(track.artist_name, artist_repo::UNKNOWN_ARTIST_NAME);
    }

    #[test]
    fn upsert_syncs_fts_index() {
        let conn = migrated();
        upsert_batch(
            &conn,
            &[sample_row("d:\\a.mp3", "晴天", "周杰伦", "叶惠美")],
            1,
        )
        .unwrap();
        let hits = search_repo::search_track_ids(&conn, "周杰伦", 10).unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn existing_snapshot_filters_by_source() {
        let conn = migrated();
        add_source(&conn, 7, "d:\\music");
        let mut row = sample_row("d:\\a.mp3", "A", "X", "Y");
        row.source_id = Some(7);
        upsert_batch(&conn, &[row], 1).unwrap();
        upsert_batch(&conn, &[sample_row("d:\\b.mp3", "B", "X", "Y")], 1).unwrap();

        let all = existing_snapshot(&conn, None).unwrap();
        assert_eq!(all.len(), 2);
        let scoped = existing_snapshot(&conn, Some(&[7])).unwrap();
        assert_eq!(scoped.len(), 1);
        assert!(scoped.contains_key("d:\\a.mp3"));
        let empty = existing_snapshot(&conn, Some(&[])).unwrap();
        assert!(empty.is_empty());
    }

    #[test]
    fn existing_by_paths_returns_only_known_paths() {
        let conn = migrated();
        upsert_batch(&conn, &[sample_row("d:\\a.mp3", "A", "X", "Y")], 1).unwrap();
        let map =
            existing_by_paths(&conn, &["d:\\a.mp3".to_string(), "d:\\zz.mp3".to_string()]).unwrap();
        assert_eq!(map.len(), 1);
        assert_eq!(map["d:\\a.mp3"].file_size, 1_024);
    }

    #[test]
    fn get_many_preserves_order_and_skips_missing() {
        let conn = migrated();
        let a = upsert_batch(&conn, &[sample_row("d:\\a.mp3", "A", "X", "Y")], 1)
            .unwrap()
            .added[0];
        let b = upsert_batch(&conn, &[sample_row("d:\\b.mp3", "B", "X", "Y")], 1)
            .unwrap()
            .added[0];
        let list = get_many(&conn, &[b, 9_999, a]).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, b);
        assert_eq!(list[1].id, a);
    }

    #[test]
    fn set_favorite_and_rating_report_missing_track() {
        let conn = migrated();
        assert_eq!(
            set_favorite(&conn, 999, true, 0).unwrap_err().code(),
            "not_found"
        );
        assert_eq!(
            set_rating(&conn, 999, 3, 0).unwrap_err().code(),
            "not_found"
        );
    }

    #[test]
    fn apply_tag_patch_updates_fields_and_reindexes() {
        let conn = migrated();
        let id = upsert_batch(
            &conn,
            &[sample_row("d:\\a.mp3", "旧标题", "旧歌手", "旧专辑")],
            1,
        )
        .unwrap()
        .added[0];

        let patch = TagPatch {
            title: Some("新标题".to_string()),
            artist: Some("新歌手".to_string()),
            album: Some("新专辑".to_string()),
            genre: Some("Rock".to_string()),
            year: Some(2021),
            track_no: Some(3),
            ..TagPatch::default()
        };
        apply_tag_patch(&conn, id, &patch, 2).unwrap();

        let track = get(&conn, id).unwrap().unwrap();
        assert_eq!(track.title, "新标题");
        assert_eq!(track.title_sort, crate::db::sort_key("新标题"));
        assert_eq!(track.artist_name, "新歌手");
        assert_eq!(track.album_title, "新专辑");
        assert_eq!(track.genre, "Rock");
        assert_eq!(track.year, Some(2021));
        assert_eq!(track.track_no, Some(3));

        let hits = search_repo::search_track_ids(&conn, "新标题", 10).unwrap();
        assert_eq!(hits, vec![id]);
    }

    #[test]
    fn apply_tag_patch_keeps_untouched_fields() {
        let conn = migrated();
        let mut row = sample_row("d:\\a.mp3", "标题", "歌手", "专辑");
        row.comment = "备注".to_string();
        let id = upsert_batch(&conn, &[row], 1).unwrap().added[0];

        let patch = TagPatch {
            title: Some("改过的标题".to_string()),
            ..TagPatch::default()
        };
        apply_tag_patch(&conn, id, &patch, 2).unwrap();

        let comment: String = conn
            .query_row(
                "SELECT comment FROM track WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(comment, "备注");
    }

    #[test]
    fn apply_tag_patch_reports_missing_track() {
        let conn = migrated();
        let err = apply_tag_patch(&conn, 999, &TagPatch::default(), 0).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn status_and_delete_helpers() {
        let conn = migrated();
        let id = upsert_batch(&conn, &[sample_row("d:\\a.mp3", "A", "X", "Y")], 1)
            .unwrap()
            .added[0];

        assert_eq!(set_status(&conn, &[id], 1, 2).unwrap(), 1);
        // 已经是 1，重复设置不应再计数。
        assert_eq!(set_status(&conn, &[id], 1, 3).unwrap(), 0);
        assert_eq!(set_status(&conn, &[], 0, 3).unwrap(), 0);

        assert_eq!(delete_ids(&conn, &[id]).unwrap(), 1);
        assert_eq!(count(&conn).unwrap(), 0);
        assert!(search_repo::search_track_ids(&conn, "A", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn ids_without_cover_lists_pending_tracks() {
        let conn = migrated();
        let id = upsert_batch(&conn, &[sample_row("d:\\a.mp3", "A", "X", "Y")], 1)
            .unwrap()
            .added[0];
        let pending = ids_without_cover(&conn, 10).unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].0, id);

        set_cover(&conn, id, Some("k"), Some("embedded")).unwrap();
        assert!(ids_without_cover(&conn, 10).unwrap().is_empty());
    }

    #[test]
    fn source_info_and_lrc_path_round_trip() {
        let conn = migrated();
        let mut row = sample_row("d:\\a.mp3", "A", "X", "Y");
        row.lyrics_embedded = Some("内嵌歌词".to_string());
        let id = upsert_batch(&conn, &[row], 1).unwrap().added[0];

        let info = source_info(&conn, id).unwrap().unwrap();
        assert_eq!(info.lyrics_embedded.as_deref(), Some("内嵌歌词"));
        assert!(info.lrc_path.is_none());

        set_lrc_path(&conn, id, Some("d:\\a.lrc"), 2).unwrap();
        let info = source_info(&conn, id).unwrap().unwrap();
        assert_eq!(info.lrc_path.as_deref(), Some("d:\\a.lrc"));
        assert!(source_info(&conn, 999).unwrap().is_none());
    }

    #[test]
    fn delete_by_source_removes_only_that_source() {
        let conn = migrated();
        add_source(&conn, 3, "d:\\music");
        let mut a = sample_row("d:\\a.mp3", "A", "X", "Y");
        a.source_id = Some(3);
        upsert_batch(&conn, &[a], 1).unwrap();
        upsert_batch(&conn, &[sample_row("d:\\b.mp3", "B", "X", "Y")], 1).unwrap();

        assert_eq!(delete_by_source(&conn, 3).unwrap(), 1);
        assert_eq!(count(&conn).unwrap(), 1);
    }

    #[test]
    fn blank_row_normalizes_path_and_hash() {
        let row = blank_row(Path::new("D:/Music/A.mp3"));
        assert_eq!(row.path.to_string_lossy(), "d:\\Music\\A.mp3");
        assert_eq!(row.path_hash.len(), 16);
    }
}

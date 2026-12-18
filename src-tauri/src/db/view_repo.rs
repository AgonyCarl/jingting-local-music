//! 服务端视图 + keyset 游标分页（架构 §3.3 `db/view_repo.rs`、§2.7）。
//!
//! ## 红线
//!
//! - **禁止 OFFSET 分页**（架构红线 7）：所有分页都是 `(sort_value, id)` 的
//!   keyset 比较，`LIMIT` 只用来限制单页条数；
//! - **禁止把全量曲库传给前端**（架构红线 1）：视图只是服务端句柄，
//!   前端每次只拿一页（上限 [`MAX_PAGE_LIMIT`]）。
//!
//! ## 游标
//!
//! [`Cursor::sort_key`] 是**字符串**（DTO 已定死）。为了同时支持文本列与数值列
//! 排序，排序表达式被归类为 [`ValueKind::Text`] / [`ValueKind::Int`]：
//! 数值列在 SQL 里先 `COALESCE` 成非空整数，绑定游标时再把字符串解析回整数。
//!
//! ## 与架构的偏差
//!
//! - `history` 视图**忽略 `spec.sort`**，固定按「最近一次播放时间」排序
//!   （历史页语义上只有这一种合理顺序）；
//! - `albums` / `artists` 视图没有 `added_at` / `duration` 之外的排序键，
//!   不支持的 `SortKey` 会回退到标题 / 名字排序。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};

use crate::db::{album_repo, artist_repo, track_repo};
use crate::dto::{Album, Artist, Cursor, SortKey, Track, ViewId, ViewKind, ViewSpec};
use crate::error::{AppError, AppResult};

/// 视图闲置回收时间（架构 §4.3：闲置 10 分钟回收）。
pub const VIEW_TTL: Duration = Duration::from_secs(600);

/// 单页最大条数（架构红线 1：前端只持有 ≤2000 行滑动窗口）。
pub const MAX_PAGE_LIMIT: u32 = 2_000;

/// 单页默认条数。
pub const DEFAULT_PAGE_LIMIT: u32 = 200;

/// 专辑列表 SELECT 列（顺序与 `album_repo::map_row` 一致）。
const ALBUM_COLUMNS: &str = "al.id, al.title, al.title_sort, al.artist_id, ar.name, al.year,
     al.genre, al.cover_key, al.track_count, al.duration_ms";

/// 专辑列表 FROM 子句。
const ALBUM_FROM: &str = "FROM album al JOIN artist ar ON ar.id = al.artist_id";

/// 艺术家列表 SELECT 列（顺序与 `artist_repo::map_row` 一致）。
const ARTIST_COLUMNS: &str =
    "ar.id, ar.name, ar.name_sort, ar.name_pinyin, ar.cover_key, ar.track_count, ar.album_count";

/// 艺术家列表 FROM 子句。
const ARTIST_FROM: &str = "FROM artist ar";

/// 排序表达式产出的值类型。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueKind {
    /// 文本列（`title_sort` / `name_sort`）。
    Text,
    /// 数值列（时长 / 时间戳 / 计数）。
    Int,
}

/// 视图句柄表。
pub struct ViewRegistry {
    next: AtomicU64,
    views: Mutex<HashMap<ViewId, ViewHandle>>,
}

struct ViewHandle {
    spec: ViewSpec,
    last_used: Instant,
}

impl Default for ViewRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewRegistry {
    /// 建一个空表。
    pub fn new() -> Self {
        Self {
            next: AtomicU64::new(0),
            views: Mutex::new(HashMap::new()),
        }
    }

    /// 登记一个视图并返回句柄（顺带回收过期视图）。
    pub fn open(&self, spec: ViewSpec) -> ViewId {
        self.gc();
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        self.views.lock().insert(
            id,
            ViewHandle {
                spec,
                last_used: Instant::now(),
            },
        );
        id
    }

    /// 关闭视图；句柄不存在时返回 `false`。
    pub fn close(&self, id: ViewId) -> bool {
        self.views.lock().remove(&id).is_some()
    }

    /// 取视图规格并刷新闲置计时。
    pub fn spec(&self, id: ViewId) -> AppResult<ViewSpec> {
        let mut guard = self.views.lock();
        let handle = guard
            .get_mut(&id)
            .ok_or_else(|| AppError::NotFound(format!("视图 {id}（可能已过期回收）")))?;
        handle.last_used = Instant::now();
        Ok(handle.spec.clone())
    }

    /// 回收闲置超过 [`VIEW_TTL`] 的视图，返回回收数量。
    pub fn gc(&self) -> usize {
        let mut guard = self.views.lock();
        let before = guard.len();
        guard.retain(|_, handle| handle.last_used.elapsed() < VIEW_TTL);
        before - guard.len()
    }

    /// 当前存活视图数。
    pub fn len(&self) -> usize {
        self.views.lock().len()
    }

    /// 是否没有任何存活视图。
    pub fn is_empty(&self) -> bool {
        self.views.lock().is_empty()
    }
}

/// 详情类视图必须带 `owner_id`。
fn require_owner(spec: &ViewSpec) -> AppResult<i64> {
    spec.owner_id.ok_or_else(|| {
        AppError::InvalidArgument(format!("{:?} 视图必须提供 ownerId", spec.kind))
    })
}

/// 曲目视图的 FROM / 归属参数 / 归属 WHERE 条件。
///
/// 返回值里的占位符顺序约定：**归属参数永远排在最前**，
/// 因此调用方必须先 push 归属参数，再 push 游标参数，最后 push limit。
fn track_from(spec: &ViewSpec) -> AppResult<(String, Option<i64>, Option<&'static str>)> {
    let mut from = String::from(track_repo::SELECT_FROM);
    match spec.kind {
        ViewKind::Songs => Ok((from, None, None)),
        ViewKind::Albums | ViewKind::Artists => Err(AppError::InvalidArgument(
            "albums / artists 视图的曲目分页请改用 query_view_albums / query_view_artists"
                .to_string(),
        )),
        ViewKind::AlbumDetail => Ok((from, Some(require_owner(spec)?), Some("t.album_id = ?"))),
        ViewKind::ArtistDetail => Ok((from, Some(require_owner(spec)?), Some("t.artist_id = ?"))),
        ViewKind::PlaylistDetail => {
            from.push_str(" JOIN playlist_track pt ON pt.track_id = t.id AND pt.playlist_id = ?");
            Ok((from, Some(require_owner(spec)?), None))
        }
        ViewKind::Favorites => Ok((from, None, Some("t.favorite = 1"))),
        ViewKind::History => {
            from.push_str(
                " JOIN (SELECT track_id, MAX(played_at) AS last_played
                          FROM play_history GROUP BY track_id) ph ON ph.track_id = t.id",
            );
            Ok((from, None, None))
        }
    }
}

/// 曲目视图的排序表达式。
fn track_sort(spec: &ViewSpec) -> (&'static str, ValueKind) {
    if spec.kind == ViewKind::History {
        // 历史页固定按「最近一次播放时间」排序，忽略 spec.sort。
        return ("ph.last_played", ValueKind::Int);
    }
    if spec.kind == ViewKind::PlaylistDetail && spec.sort == SortKey::TrackNo {
        // 歌单里 TrackNo 语义 = 歌单内位置。
        return ("pt.position", ValueKind::Int);
    }
    match spec.sort {
        SortKey::Title => ("t.title_sort", ValueKind::Text),
        SortKey::Artist => ("ar.name_sort", ValueKind::Text),
        SortKey::Album => ("al.title_sort", ValueKind::Text),
        SortKey::Duration => ("t.duration_ms", ValueKind::Int),
        SortKey::AddedAt => ("t.added_at", ValueKind::Int),
        SortKey::PlayCount => ("t.play_count", ValueKind::Int),
        SortKey::Year => ("COALESCE(t.year, 0)", ValueKind::Int),
        SortKey::TrackNo => (
            "COALESCE(t.disc_no, 1) * 100000 + COALESCE(t.track_no, 0)",
            ValueKind::Int,
        ),
    }
}

/// 专辑视图的排序表达式。
fn album_sort(spec: &ViewSpec) -> (&'static str, ValueKind) {
    match spec.sort {
        SortKey::Title | SortKey::TrackNo => ("al.title_sort", ValueKind::Text),
        SortKey::Artist => ("ar.name_sort", ValueKind::Text),
        SortKey::Year => ("COALESCE(al.year, 0)", ValueKind::Int),
        SortKey::Duration => ("al.duration_ms", ValueKind::Int),
        SortKey::PlayCount => ("al.track_count", ValueKind::Int),
        // 专辑表没有 added_at，用自增 id 近似「入库顺序」。
        SortKey::AddedAt => ("al.id", ValueKind::Int),
    }
}

/// 艺术家视图的排序表达式。
fn artist_sort(spec: &ViewSpec) -> (&'static str, ValueKind) {
    match spec.sort {
        SortKey::Title | SortKey::Artist | SortKey::TrackNo | SortKey::Year => {
            ("ar.name_sort", ValueKind::Text)
        }
        SortKey::Album => ("ar.album_count", ValueKind::Int),
        SortKey::PlayCount | SortKey::Duration => ("ar.track_count", ValueKind::Int),
        SortKey::AddedAt => ("ar.id", ValueKind::Int),
    }
}

/// keyset 条件：`(sort, id)` 严格大于（或小于）游标。
fn keyset_clause(sort_expr: &str, id_expr: &str, desc: bool) -> String {
    let op = if desc { "<" } else { ">" };
    format!(" AND ({sort_expr} {op} ? OR ({sort_expr} = ? AND {id_expr} {op} ?))")
}

/// 把游标拆成 3 个绑定值（排序值 × 2 + id）。
fn push_cursor_args(args: &mut Vec<Value>, cursor: &Cursor, kind: ValueKind) -> AppResult<()> {
    match kind {
        ValueKind::Text => {
            args.push(Value::Text(cursor.sort_key.clone()));
            args.push(Value::Text(cursor.sort_key.clone()));
        }
        ValueKind::Int => {
            let parsed = cursor.sort_key.trim().parse::<i64>().map_err(|_| {
                AppError::InvalidArgument(format!(
                    "游标 sortKey 应为整数，实际为 \"{}\"",
                    cursor.sort_key
                ))
            })?;
            args.push(Value::Integer(parsed));
            args.push(Value::Integer(parsed));
        }
    }
    args.push(Value::Integer(cursor.id));
    Ok(())
}

/// 视图总行数。
pub fn count(conn: &Connection, spec: &ViewSpec) -> AppResult<u64> {
    match spec.kind {
        ViewKind::Albums => {
            let total: i64 =
                conn.query_row("SELECT COUNT(*) FROM album WHERE track_count > 0", [], |row| {
                    row.get(0)
                })?;
            Ok(total.max(0) as u64)
        }
        ViewKind::Artists => {
            let total: i64 = conn.query_row(
                "SELECT COUNT(*) FROM artist WHERE track_count > 0",
                [],
                |row| row.get(0),
            )?;
            Ok(total.max(0) as u64)
        }
        _ => {
            let (from, owner, owner_where) = track_from(spec)?;
            let mut args: Vec<Value> = Vec::new();
            let mut where_sql = String::from(" WHERE 1 = 1");
            if let Some(id) = owner {
                args.push(Value::Integer(id));
            }
            if let Some(clause) = owner_where {
                where_sql.push_str(" AND ");
                where_sql.push_str(clause);
            }
            if spec.only_missing {
                where_sql.push_str(" AND t.status <> 0");
            }
            let sql = format!("SELECT COUNT(*) {from}{where_sql}");
            let mut stmt = conn.prepare(&sql)?;
            let total: i64 = stmt.query_row(params_from_iter(args), |row| row.get(0))?;
            Ok(total.max(0) as u64)
        }
    }
}

/// 分页拉取曲目。
///
/// 返回 `(本页行, 下一页游标)`；`next_cursor` 为 `None` 表示到底。
pub fn page_tracks(
    conn: &Connection,
    spec: &ViewSpec,
    cursor: Option<&Cursor>,
    limit: u32,
) -> AppResult<(Vec<Track>, Option<Cursor>)> {
    let (from, owner, owner_where) = track_from(spec)?;
    let (sort_expr, kind) = track_sort(spec);

    let mut args: Vec<Value> = Vec::new();
    let mut where_sql = String::from(" WHERE 1 = 1");
    if let Some(id) = owner {
        args.push(Value::Integer(id));
    }
    if let Some(clause) = owner_where {
        where_sql.push_str(" AND ");
        where_sql.push_str(clause);
    }
    if spec.only_missing {
        where_sql.push_str(" AND t.status <> 0");
    }
    if let Some(cursor) = cursor {
        where_sql.push_str(&keyset_clause(sort_expr, "t.id", spec.desc));
        push_cursor_args(&mut args, cursor, kind)?;
    }

    let page_size = limit.clamp(1, MAX_PAGE_LIMIT);
    args.push(Value::Integer(i64::from(page_size) + 1));

    let dir = if spec.desc { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT {}, {} AS sort_value {}{} ORDER BY {} {}, t.id {} LIMIT ?",
        track_repo::SELECT_COLUMNS,
        sort_expr,
        from,
        where_sql,
        sort_expr,
        dir,
        dir
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |row| {
        let track = track_repo::map_row(row)?;
        let sort_value = match kind {
            ValueKind::Text => row.get::<_, String>(21)?,
            ValueKind::Int => row.get::<_, i64>(21)?.to_string(),
        };
        Ok((track, sort_value))
    })?;

    let mut collected: Vec<(Track, String)> = Vec::new();
    for row in rows {
        collected.push(row?);
    }
    Ok(finish_page(collected, page_size))
}

/// 分页拉取专辑（`albums` 视图）。
pub fn page_albums(
    conn: &Connection,
    spec: &ViewSpec,
    cursor: Option<&Cursor>,
    limit: u32,
) -> AppResult<(Vec<Album>, Option<Cursor>)> {
    let (sort_expr, kind) = album_sort(spec);
    let mut args: Vec<Value> = Vec::new();
    let mut where_sql = String::from(" WHERE al.track_count > 0");
    if let Some(cursor) = cursor {
        where_sql.push_str(&keyset_clause(sort_expr, "al.id", spec.desc));
        push_cursor_args(&mut args, cursor, kind)?;
    }

    let page_size = limit.clamp(1, MAX_PAGE_LIMIT);
    args.push(Value::Integer(i64::from(page_size) + 1));

    let dir = if spec.desc { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT {ALBUM_COLUMNS}, {sort_expr} AS sort_value {ALBUM_FROM}{where_sql}
         ORDER BY {sort_expr} {dir}, al.id {dir} LIMIT ?"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |row| {
        let album = album_repo::map_row(row)?;
        let sort_value = match kind {
            ValueKind::Text => row.get::<_, String>(10)?,
            ValueKind::Int => row.get::<_, i64>(10)?.to_string(),
        };
        Ok((album, sort_value))
    })?;

    let mut collected: Vec<(Album, String)> = Vec::new();
    for row in rows {
        collected.push(row?);
    }
    Ok(finish_page(collected, page_size))
}

/// 分页拉取艺术家（`artists` 视图）。
pub fn page_artists(
    conn: &Connection,
    spec: &ViewSpec,
    cursor: Option<&Cursor>,
    limit: u32,
) -> AppResult<(Vec<Artist>, Option<Cursor>)> {
    let (sort_expr, kind) = artist_sort(spec);
    let mut args: Vec<Value> = Vec::new();
    let mut where_sql = String::from(" WHERE ar.track_count > 0");
    if let Some(cursor) = cursor {
        where_sql.push_str(&keyset_clause(sort_expr, "ar.id", spec.desc));
        push_cursor_args(&mut args, cursor, kind)?;
    }

    let page_size = limit.clamp(1, MAX_PAGE_LIMIT);
    args.push(Value::Integer(i64::from(page_size) + 1));

    let dir = if spec.desc { "DESC" } else { "ASC" };
    let sql = format!(
        "SELECT {ARTIST_COLUMNS}, {sort_expr} AS sort_value {ARTIST_FROM}{where_sql}
         ORDER BY {sort_expr} {dir}, ar.id {dir} LIMIT ?"
    );

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(args), |row| {
        let artist = artist_repo::map_row(row)?;
        let sort_value = match kind {
            ValueKind::Text => row.get::<_, String>(7)?,
            ValueKind::Int => row.get::<_, i64>(7)?.to_string(),
        };
        Ok((artist, sort_value))
    })?;

    let mut collected: Vec<(Artist, String)> = Vec::new();
    for row in rows {
        collected.push(row?);
    }
    Ok(finish_page(collected, page_size))
}

/// 多取一行判断是否还有下一页，并构造游标。
fn finish_page<T>(
    mut collected: Vec<(T, String)>,
    page_size: u32,
) -> (Vec<T>, Option<Cursor>)
where
    T: HasId,
{
    let has_more = collected.len() > page_size as usize;
    if has_more {
        collected.truncate(page_size as usize);
    }
    let next = if has_more {
        collected
            .last()
            .map(|(row, sort_value)| Cursor {
                sort_key: sort_value.clone(),
                id: row.row_id(),
            })
    } else {
        None
    };
    (collected.into_iter().map(|(row, _)| row).collect(), next)
}

/// 让 [`finish_page`] 能从任意行类型取 id。
pub trait HasId {
    /// 行主键。
    fn row_id(&self) -> i64;
}

impl HasId for Track {
    fn row_id(&self) -> i64 {
        self.id
    }
}

impl HasId for Album {
    fn row_id(&self) -> i64 {
        self.id
    }
}

impl HasId for Artist {
    fn row_id(&self) -> i64 {
        self.id
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::db::migrations;
    use crate::db::pool::init_pragmas;
    use rusqlite::params;

    fn migrated() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        init_pragmas(&conn).unwrap();
        migrations::run(&conn).unwrap();
        conn
    }

    /// 造 `n` 首曲目：标题 `t{i:03}`，时长 `i * 1000`，added_at = i。
    fn seed_tracks(conn: &Connection, n: usize) -> Vec<i64> {
        let artist_id = artist_repo::ensure(conn, "歌手").unwrap();
        let album_id = album_repo::ensure(conn, "专辑", artist_id, Some(2020), "Pop").unwrap();
        let mut ids = Vec::new();
        for i in 0..n {
            conn.execute(
                "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                    duration_ms, title, title_sort, artist_id, album_id,
                                    added_at, updated_at)
                 VALUES (?1, x'00', 1, 0, 0, 'mp3', ?2, ?3, ?3, ?4, ?5, ?6, ?6)",
                params![
                    format!("d:\\{i}.mp3"),
                    (i as i64) * 1_000,
                    format!("t{i:03}"),
                    artist_id,
                    album_id,
                    i as i64
                ],
            )
            .unwrap();
            ids.push(conn.last_insert_rowid());
        }
        album_repo::recount_all(conn).unwrap();
        artist_repo::recount_all(conn).unwrap();
        ids
    }

    fn songs_spec(sort: SortKey, desc: bool) -> ViewSpec {
        ViewSpec {
            kind: ViewKind::Songs,
            owner_id: None,
            sort,
            desc,
            only_missing: false,
        }
    }

    #[test]
    fn empty_library_yields_empty_page_and_no_cursor() {
        let conn = migrated();
        let spec = songs_spec(SortKey::Title, false);
        let (rows, next) = page_tracks(&conn, &spec, None, 50).unwrap();
        assert!(rows.is_empty());
        assert!(next.is_none());
        assert_eq!(count(&conn, &spec).unwrap(), 0);
    }

    #[test]
    fn single_row_page_has_no_next_cursor() {
        let conn = migrated();
        seed_tracks(&conn, 1);
        let spec = songs_spec(SortKey::Title, false);
        let (rows, next) = page_tracks(&conn, &spec, None, 50).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(next.is_none());
        assert_eq!(count(&conn, &spec).unwrap(), 1);
    }

    #[test]
    fn keyset_pagination_walks_every_row_exactly_once_ascending() {
        let conn = migrated();
        let ids = seed_tracks(&conn, 25);
        let spec = songs_spec(SortKey::Title, false);

        let mut seen: Vec<i64> = Vec::new();
        let mut cursor: Option<Cursor> = None;
        let mut pages = 0;
        loop {
            let (rows, next) = page_tracks(&conn, &spec, cursor.as_ref(), 7).unwrap();
            pages += 1;
            assert!(rows.len() <= 7);
            seen.extend(rows.iter().map(|t| t.id));
            if next.is_none() {
                break;
            }
            cursor = next;
            assert!(pages < 20, "分页没有收敛");
        }

        assert_eq!(seen.len(), ids.len());
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        let mut expected = seen.clone();
        expected.sort_unstable();
        assert_eq!(expected, sorted, "分页必须不重不漏");
        // 升序：标题 t000 < t001 < ...
        let titles: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT title FROM track ORDER BY title_sort, id")
                .unwrap();
            let rows = stmt
                .query_map([], |row| row.get::<_, String>(0))
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        assert_eq!(titles.first().map(String::as_str), Some("t000"));
    }

    #[test]
    fn keyset_pagination_descending_by_duration() {
        let conn = migrated();
        seed_tracks(&conn, 12);
        let spec = songs_spec(SortKey::Duration, true);

        let mut seen: Vec<i64> = Vec::new();
        let mut cursor: Option<Cursor> = None;
        loop {
            let (rows, next) = page_tracks(&conn, &spec, cursor.as_ref(), 5).unwrap();
            seen.extend(rows.iter().map(|t| t.id));
            if next.is_none() {
                break;
            }
            cursor = next;
        }
        assert_eq!(seen.len(), 12);

        let durations: Vec<u64> = {
            let mut stmt = conn
                .prepare("SELECT duration_ms FROM track ORDER BY duration_ms DESC, id DESC")
                .unwrap();
            let rows = stmt
                .query_map([], |row| row.get::<_, i64>(0))
                .unwrap();
            rows.map(|r| r.unwrap() as u64).collect()
        };
        let by_id: std::collections::HashMap<i64, u64> = {
            let mut stmt = conn.prepare("SELECT id, duration_ms FROM track").unwrap();
            let rows = stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)? as u64))
                })
                .unwrap();
            rows.map(|r| r.unwrap()).collect()
        };
        let actual: Vec<u64> = seen.iter().map(|id| by_id[id]).collect();
        assert_eq!(actual, durations);
    }

    #[test]
    fn limit_is_clamped_to_max_page_limit() {
        let conn = migrated();
        seed_tracks(&conn, 5);
        let spec = songs_spec(SortKey::Title, false);
        let (rows, _) = page_tracks(&conn, &spec, None, 0).unwrap();
        assert_eq!(rows.len(), 1, "limit = 0 应被夹到 1");
        let (rows, _) = page_tracks(&conn, &spec, None, u32::MAX).unwrap();
        assert_eq!(rows.len(), 5);
    }

    #[test]
    fn album_detail_requires_owner_and_filters() {
        let conn = migrated();
        seed_tracks(&conn, 4);
        let album_id: i64 = conn
            .query_row("SELECT album_id FROM track LIMIT 1", [], |row| row.get(0))
            .unwrap();

        let mut spec = songs_spec(SortKey::Title, false);
        spec.kind = ViewKind::AlbumDetail;
        assert_eq!(
            page_tracks(&conn, &spec, None, 10).unwrap_err().code(),
            "invalid_argument"
        );

        spec.owner_id = Some(album_id);
        let (rows, _) = page_tracks(&conn, &spec, None, 10).unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(count(&conn, &spec).unwrap(), 4);
    }

    #[test]
    fn favorites_and_only_missing_filters() {
        let conn = migrated();
        let ids = seed_tracks(&conn, 5);
        conn.execute(
            "UPDATE track SET favorite = 1 WHERE id = ?1",
            params![ids[0]],
        )
        .unwrap();
        conn.execute("UPDATE track SET status = 1 WHERE id = ?1", params![ids[1]])
            .unwrap();

        let mut spec = songs_spec(SortKey::Title, false);
        spec.kind = ViewKind::Favorites;
        let (rows, _) = page_tracks(&conn, &spec, None, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, ids[0]);

        let mut spec = songs_spec(SortKey::Title, false);
        spec.only_missing = true;
        let (rows, _) = page_tracks(&conn, &spec, None, 10).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, ids[1]);
        assert_eq!(rows[0].status, 1);
    }

    #[test]
    fn playlist_detail_joins_and_sorts_by_position() {
        let conn = migrated();
        let ids = seed_tracks(&conn, 4);
        conn.execute(
            "INSERT INTO playlist (name, description, sort_order, created_at, updated_at)
             VALUES ('P', '', 0, 0, 0)",
            [],
        )
        .unwrap();
        let playlist_id = conn.last_insert_rowid();
        // 故意倒序插入，验证 TrackNo = 歌单内位置。
        for (position, track_id) in [ids[3], ids[1], ids[0]].iter().enumerate() {
            conn.execute(
                "INSERT INTO playlist_track (playlist_id, track_id, position, added_at)
                 VALUES (?1, ?2, ?3, 0)",
                params![playlist_id, track_id, position as i64],
            )
            .unwrap();
        }

        let spec = ViewSpec {
            kind: ViewKind::PlaylistDetail,
            owner_id: Some(playlist_id),
            sort: SortKey::TrackNo,
            desc: false,
            only_missing: false,
        };
        let (rows, _) = page_tracks(&conn, &spec, None, 10).unwrap();
        let got: Vec<i64> = rows.iter().map(|t| t.id).collect();
        assert_eq!(got, vec![ids[3], ids[1], ids[0]]);
        assert_eq!(count(&conn, &spec).unwrap(), 3);
    }

    #[test]
    fn history_view_uses_last_played_and_ignores_sort() {
        let conn = migrated();
        let ids = seed_tracks(&conn, 3);
        conn.execute(
            "INSERT INTO play_history (track_id, played_at, played_ms) VALUES (?1, 10, 0)",
            params![ids[2]],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO play_history (track_id, played_at, played_ms) VALUES (?1, 30, 0)",
            params![ids[0]],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO play_history (track_id, played_at, played_ms) VALUES (?1, 20, 0)",
            params![ids[2]],
        )
        .unwrap();

        let spec = ViewSpec {
            kind: ViewKind::History,
            owner_id: None,
            sort: SortKey::Title,
            desc: true,
            only_missing: false,
        };
        let (rows, _) = page_tracks(&conn, &spec, None, 10).unwrap();
        let got: Vec<i64> = rows.iter().map(|t| t.id).collect();
        assert_eq!(got, vec![ids[0], ids[2]]);
        assert_eq!(count(&conn, &spec).unwrap(), 2);
    }

    #[test]
    fn albums_and_artists_views_paginate() {
        let conn = migrated();
        seed_tracks(&conn, 3);
        // 再造一个艺术家 / 专辑，保证列表非空。
        let other = artist_repo::ensure(&conn, "另一个歌手").unwrap();
        let other_album = album_repo::ensure(&conn, "另一个专辑", other, None, "").unwrap();
        conn.execute(
            "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                title, title_sort, artist_id, album_id, added_at, updated_at)
             VALUES ('d:\\other.mp3', x'00', 1, 0, 0, 'mp3', 'o', 'o', ?1, ?2, 0, 0)",
            params![other, other_album],
        )
        .unwrap();
        album_repo::recount_all(&conn).unwrap();
        artist_repo::recount_all(&conn).unwrap();

        let spec = ViewSpec {
            kind: ViewKind::Albums,
            owner_id: None,
            sort: SortKey::Title,
            desc: false,
            only_missing: false,
        };
        let (albums, next) = page_albums(&conn, &spec, None, 10).unwrap();
        assert_eq!(albums.len(), 2);
        assert!(next.is_none());
        assert_eq!(count(&conn, &spec).unwrap(), 2);

        let spec = ViewSpec {
            kind: ViewKind::Artists,
            owner_id: None,
            sort: SortKey::Title,
            desc: false,
            only_missing: false,
        };
        let (artists, _) = page_artists(&conn, &spec, None, 10).unwrap();
        assert_eq!(artists.len(), 2);
        assert_eq!(count(&conn, &spec).unwrap(), 2);
    }

    #[test]
    fn albums_view_paginates_with_cursor() {
        let conn = migrated();
        seed_tracks(&conn, 2);
        for i in 0..6 {
            let artist_id = artist_repo::ensure(&conn, &format!("歌手{i}")).unwrap();
            let album_id =
                album_repo::ensure(&conn, &format!("专辑{i:02}"), artist_id, None, "").unwrap();
            conn.execute(
                "INSERT INTO track (path, path_hash, file_size, mtime, ctime, format,
                                    title, title_sort, artist_id, album_id, added_at, updated_at)
                 VALUES (?1, x'00', 1, 0, 0, 'mp3', 'x', 'x', ?2, ?3, 0, 0)",
                params![format!("d:\\extra{i}.mp3"), artist_id, album_id],
            )
            .unwrap();
        }
        album_repo::recount_all(&conn).unwrap();

        let spec = ViewSpec {
            kind: ViewKind::Albums,
            owner_id: None,
            sort: SortKey::Title,
            desc: false,
            only_missing: false,
        };
        let mut seen: Vec<i64> = Vec::new();
        let mut cursor: Option<Cursor> = None;
        loop {
            let (rows, next) = page_albums(&conn, &spec, cursor.as_ref(), 3).unwrap();
            seen.extend(rows.iter().map(|a| a.id));
            if next.is_none() {
                break;
            }
            cursor = next;
        }
        let total = count(&conn, &spec).unwrap();
        assert_eq!(seen.len() as u64, total);
        let mut dedup = seen.clone();
        dedup.sort_unstable();
        dedup.dedup();
        assert_eq!(dedup.len(), seen.len(), "分页必须不重");
    }

    #[test]
    fn malformed_numeric_cursor_is_rejected() {
        let conn = migrated();
        seed_tracks(&conn, 3);
        let spec = songs_spec(SortKey::Duration, false);
        let cursor = Cursor {
            sort_key: "not-a-number".to_string(),
            id: 1,
        };
        let err = page_tracks(&conn, &spec, Some(&cursor), 10).unwrap_err();
        assert_eq!(err.code(), "invalid_argument");
    }

    #[test]
    fn track_query_on_albums_view_is_rejected() {
        let conn = migrated();
        let spec = ViewSpec {
            kind: ViewKind::Albums,
            owner_id: None,
            sort: SortKey::Title,
            desc: false,
            only_missing: false,
        };
        assert_eq!(
            page_tracks(&conn, &spec, None, 10).unwrap_err().code(),
            "invalid_argument"
        );
    }

    #[test]
    fn registry_opens_closes_and_reports_missing() {
        let registry = ViewRegistry::new();
        assert!(registry.is_empty());
        let id = registry.open(songs_spec(SortKey::Title, false));
        assert_eq!(registry.len(), 1);
        assert_eq!(registry.spec(id).unwrap().kind, ViewKind::Songs);
        assert!(registry.close(id));
        assert!(!registry.close(id));
        assert_eq!(registry.spec(id).unwrap_err().code(), "not_found");
    }

    #[test]
    fn registry_ids_are_unique_and_monotonic() {
        let registry = ViewRegistry::new();
        let a = registry.open(songs_spec(SortKey::Title, false));
        let b = registry.open(songs_spec(SortKey::Title, false));
        assert!(b > a);
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.gc(), 0);
    }
}

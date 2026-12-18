//! 搜索命令（架构 §3.3 `commands/search_cmds.rs`、§5.3）——共 1 个。
//!
//! 走 FTS5 trigram 索引（架构 §2.6：10 万首搜索 < 300ms）；
//! `< 3` 字符时由 [`search_repo`] 自动回退到 `LIKE 'x%'`。
//!
//! `seq` 是前端去抖 / 取消防用的请求序号：后端只把它写进日志，
//! **不做**服务端取消（前端收到响应后自行丢弃过期序号）。

use std::time::Instant;

use tauri::State;

use crate::db::{album_repo, artist_repo, playlist_repo, search_repo};
use crate::dto::SearchResult;
use crate::error::AppResult;
use crate::state::AppState;

/// 搜索上限（架构 §5.3：`limit ≤ 200`）。
pub const SEARCH_MAX_LIMIT: u32 = 200;

/// 全文搜索（曲目 + 艺术家 + 专辑 + 歌单）。
///
/// `tracks` 受 `limit` 约束（上限 [`SEARCH_MAX_LIMIT`]），
/// 不会把全量曲库传给前端（架构红线 1）。
#[tauri::command]
pub fn search(
    state: State<'_, AppState>,
    query: String,
    limit: u32,
    seq: u64,
) -> AppResult<SearchResult> {
    let started = Instant::now();
    let trimmed = query.trim().to_string();
    tracing::debug!(seq, query = %trimmed, limit, "收到搜索请求");

    if trimmed.is_empty() {
        return Ok(SearchResult {
            tracks: Vec::new(),
            artists: Vec::new(),
            albums: Vec::new(),
            playlists: Vec::new(),
            total_tracks: 0,
            elapsed_ms: elapsed_ms(started),
        });
    }

    let capped = limit.clamp(1, SEARCH_MAX_LIMIT);
    let side_limit = capped.min(50);

    let result = state.db.read(|conn| {
        let tracks = search_repo::search_tracks(conn, &trimmed, capped)?;
        let total_tracks = search_repo::count_matches(conn, &trimmed)?;
        let artists = artist_repo::search(conn, &trimmed, side_limit)?;
        let albums = album_repo::search(conn, &trimmed, side_limit)?;
        let playlists = playlist_repo::search(conn, &trimmed, side_limit)?;
        Ok(SearchResult {
            tracks,
            artists,
            albums,
            playlists,
            total_tracks,
            elapsed_ms: 0,
        })
    })?;

    let elapsed = elapsed_ms(started);
    tracing::debug!(seq, elapsed_ms = elapsed, "搜索完成");
    Ok(SearchResult {
        elapsed_ms: elapsed,
        ..result
    })
}

/// 已经过的毫秒数。
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn elapsed_ms_is_monotonic() {
        let started = Instant::now();
        let first = elapsed_ms(started);
        let second = elapsed_ms(started);
        assert!(second >= first);
    }

    #[test]
    fn search_limit_is_capped() {
        assert_eq!(SEARCH_MAX_LIMIT, 200);
        assert_eq!(u32::MAX.clamp(1, SEARCH_MAX_LIMIT), SEARCH_MAX_LIMIT);
        assert_eq!(0u32.clamp(1, SEARCH_MAX_LIMIT), 1);
    }
}

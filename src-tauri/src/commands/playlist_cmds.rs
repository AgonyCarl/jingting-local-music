//! 歌单命令（架构 §3.3 `commands/playlist_cmds.rs`、§5.3）——共 9 个。
//!
//! 底层由 [`crate::db::playlist_repo`] 提供；M3U 导入 / 导出在命令层实现
//! （架构 §3.3 未给 M3U 单独分配 repo，且 `db/**` 已冻结）。
//!
//! ## 红线
//!
//! 没有任何「取歌单全部曲目」的命令：详情页走 `open_view({kind:'playlistDetail'})`
//! 配合 `query_view` 分页（架构红线 1）；`export_playlist_m3u` 在 Rust 侧流式
//! 写文件，不经过 IPC。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::Connection;
use tauri::State;

use crate::commands::settings_cmds::read_supported_extensions;
use crate::commands::system_cmds::attach_to_playlist_when_scanned;
use crate::db::{normalize_path, playlist_repo, track_repo};
use crate::dto::Playlist;
use crate::error::{AppError, AppResult};
use crate::library::now_ms;
use crate::library::scanner::ScanJob;
use crate::library::walker;
use crate::state::AppState;

/// 歌单不存在时返回 `not_found`。
fn ensure_playlist(conn: &Connection, id: i64) -> AppResult<()> {
    if playlist_repo::get(conn, id)?.is_some() {
        Ok(())
    } else {
        Err(AppError::NotFound(format!("歌单 {id}")))
    }
}

/* ===================== CRUD ===================== */

/// 列出全部歌单（按 `sort_order`）。
#[tauri::command]
pub fn list_playlists(state: State<'_, AppState>) -> AppResult<Vec<Playlist>> {
    state.db.read(playlist_repo::list)
}

/// 新建歌单。
#[tauri::command]
pub fn create_playlist(
    state: State<'_, AppState>,
    name: String,
    description: String,
) -> AppResult<Playlist> {
    let now = now_ms();
    let id = state
        .db
        .write_tx(move |tx| playlist_repo::create(tx, &name, &description, now))?;
    load_playlist(&state, id)
}

/// 改名 / 改描述。
#[tauri::command]
pub fn rename_playlist(
    state: State<'_, AppState>,
    id: i64,
    name: String,
    description: String,
) -> AppResult<()> {
    let now = now_ms();
    state
        .db
        .write_tx(move |tx| playlist_repo::rename(tx, id, &name, &description, now))
}

/// 删除歌单（`playlist_track` 由外键级联清理）。
#[tauri::command]
pub fn delete_playlist(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.db.write_tx(move |tx| playlist_repo::delete(tx, id))
}

/* ===================== 曲目 ===================== */

/// 添加曲目到歌单，返回**实际新增**数量（已存在的跳过）。
#[tauri::command]
pub fn add_tracks_to_playlist(
    state: State<'_, AppState>,
    id: i64,
    track_ids: Vec<i64>,
) -> AppResult<u32> {
    let now = now_ms();
    let added = state.db.write_tx(move |tx| {
        ensure_playlist(tx, id)?;
        playlist_repo::add_tracks(tx, id, &track_ids, now)
    })?;
    Ok(u32::try_from(added).unwrap_or(u32::MAX))
}

/// 从歌单移除曲目。
#[tauri::command]
pub fn remove_track_from_playlist(
    state: State<'_, AppState>,
    id: i64,
    track_id: i64,
) -> AppResult<()> {
    state
        .db
        .write_tx(move |tx| playlist_repo::remove_track(tx, id, track_id))
}

/// 调整歌单内曲目顺序（越界时夹到合法范围）。
#[tauri::command]
pub fn reorder_playlist_track(
    state: State<'_, AppState>,
    id: i64,
    track_id: i64,
    new_position: u32,
) -> AppResult<()> {
    state
        .db
        .write_tx(move |tx| playlist_repo::reorder(tx, id, track_id, i64::from(new_position)))
}

/* ===================== M3U ===================== */

/// 导出歌单为 M3U `[P1]`。
#[tauri::command]
pub fn export_playlist_m3u(state: State<'_, AppState>, id: i64, path: String) -> AppResult<()> {
    let target = PathBuf::from(path.trim());
    if target.as_os_str().is_empty() {
        return Err(AppError::InvalidArgument("导出路径为空".to_string()));
    }
    if target.is_dir() {
        return Err(AppError::InvalidArgument(format!(
            "导出目标是目录: {}",
            target.display()
        )));
    }

    let (name, ids) = state.db.read(|conn| {
        let name = playlist_repo::name_of(conn, id)?
            .ok_or_else(|| AppError::NotFound(format!("歌单 {id}")))?;
        let ids = playlist_repo::track_ids(conn, id)?;
        Ok((name, ids))
    })?;
    let tracks = state.db.read(|conn| track_repo::get_many(conn, &ids))?;

    let mut out = String::with_capacity(tracks.len() * 128 + 64);
    out.push_str("#EXTM3U\n");
    out.push_str(&format!("#PLAYLIST:{name}\n"));
    for track in &tracks {
        let seconds = track.duration_ms / 1_000;
        let label = if track.artist_name.trim().is_empty() {
            track.title.clone()
        } else {
            format!("{} - {}", track.artist_name, track.title)
        };
        out.push_str(&format!("#EXTINF:{seconds},{label}\n"));
        out.push_str(&track.path);
        out.push('\n');
    }

    std::fs::write(&target, out)?;
    tracing::info!(playlist_id = id, tracks = tracks.len(), "已导出 M3U");
    Ok(())
}

/// 导入 M3U 为新歌单 `[P1]`。
///
/// 已在库里的曲目立刻加入歌单；文件存在但尚未入库的曲目触发一次指定路径扫描，
/// 扫描结束后由后台线程补挂（不阻塞命令）。
#[tauri::command]
pub fn import_playlist_m3u(
    state: State<'_, AppState>,
    path: String,
    name: Option<String>,
) -> AppResult<Playlist> {
    let source = PathBuf::from(path.trim());
    if !source.is_file() {
        return Err(AppError::FileNotFound(source.display().to_string()));
    }

    let bytes = std::fs::read(&source)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let base = source.parent().map(Path::to_path_buf);
    let entries = parse_m3u_entries(&text, base.as_deref());

    let display_name = name
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            source
                .file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "导入的歌单".to_string());

    let now = now_ms();
    let playlist_id = state
        .db
        .write_tx(move |tx| playlist_repo::create(tx, &display_name, "", now))?;

    let extensions = read_supported_extensions(&state);
    let (known_ids, pending) = state.db.read(|conn| {
        let mut known: Vec<i64> = Vec::new();
        let mut pending: Vec<PathBuf> = Vec::new();
        for entry in &entries {
            let normalized = normalize_path(entry);
            match track_repo::id_by_path(conn, &normalized)? {
                Some(id) => known.push(id),
                None => {
                    if entry.is_file() && walker::is_supported(entry, &extensions) {
                        pending.push(entry.clone());
                    }
                }
            }
        }
        Ok((known, pending))
    })?;

    if !known_ids.is_empty() {
        let ids = known_ids;
        state
            .db
            .write_tx(move |tx| playlist_repo::add_tracks(tx, playlist_id, &ids, now))?;
    }

    if !pending.is_empty() {
        match Arc::clone(&state.scanner).start(ScanJob::Paths(pending.clone())) {
            Ok(_) => attach_to_playlist_when_scanned(&state, playlist_id, pending),
            Err(AppError::ScanInProgress) => {
                tracing::info!(
                    playlist_id,
                    "已有扫描在跑，M3U 内的未入库曲目将在下次扫描时纳入"
                );
            }
            Err(err) => tracing::warn!(error = %err, playlist_id, "M3U 触发扫描失败"),
        }
    }

    load_playlist(&state, playlist_id)
}

/// 读回单个歌单（新建 / 导入后回传）。
fn load_playlist(state: &AppState, id: i64) -> AppResult<Playlist> {
    state
        .db
        .read(|conn| playlist_repo::get(conn, id))?
        .ok_or_else(|| AppError::NotFound(format!("歌单 {id}")))
}

/// 解析 M3U 正文里的条目路径（跳过注释与空行，相对路径按 `base` 展开）。
fn parse_m3u_entries(text: &str, base: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim().trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let candidate = PathBuf::from(line);
        let resolved = if candidate.is_absolute() {
            candidate
        } else {
            match base {
                Some(dir) => dir.join(&candidate),
                None => candidate,
            }
        };
        if !out.contains(&resolved) {
            out.push(resolved);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn m3u_parser_skips_comments_and_blank_lines() {
        let text = "#EXTM3U\n#EXTINF:210,A - B\n\n  \nD:\\Music\\a.mp3\n";
        let entries = parse_m3u_entries(text, None);
        assert_eq!(entries, vec![PathBuf::from("D:\\Music\\a.mp3")]);
    }

    #[test]
    fn m3u_parser_strips_bom_and_dedupes() {
        let text = "\u{feff}#EXTM3U\nD:\\a.mp3\nD:\\a.mp3\nD:\\b.mp3\n";
        let entries = parse_m3u_entries(text, None);
        assert_eq!(
            entries,
            vec![PathBuf::from("D:\\a.mp3"), PathBuf::from("D:\\b.mp3")]
        );
    }

    #[test]
    fn m3u_parser_resolves_relative_paths_against_base() {
        let base = Path::new("D:\\Music");
        let entries = parse_m3u_entries("Album\\a.mp3\n", Some(base));
        assert_eq!(entries, vec![base.join("Album").join("a.mp3")]);
    }

    #[test]
    fn m3u_parser_keeps_absolute_paths() {
        let base = Path::new("D:\\Music");
        let entries = parse_m3u_entries("E:\\Other\\b.flac\n", Some(base));
        assert_eq!(entries, vec![PathBuf::from("E:\\Other\\b.flac")]);
    }
}

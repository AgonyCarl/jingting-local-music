//! 库管理命令（架构 §3.3 `commands/library_cmds.rs`、§5.3）——共 27 个。
//!
//! 签名的权威来源是 T04 已写死的 `src/types/ipc.ts`
//! （`CommandArgsMap` / `CommandResultMap`）：**参数名 camelCase → Rust snake_case**，
//! 返回值字段由 `dto::*` 的 `#[serde(rename_all = "camelCase")]` 保证。
//!
//! ## 架构红线
//!
//! - **没有任何「取全部歌曲」的命令**：列表一律 `open_view` + `query_view`
//!   （keyset 游标，无 OFFSET）；
//! - 封面只传 `cover_key`，图片字节走 `cover://` 协议，不经过 IPC；
//! - 耗时命令（重建索引 / 去重 / 缺失检测）声明为 `async`，
//!   让 Tauri 把它们放到异步运行时线程上，不阻塞主线程。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::db::{album_repo, artist_repo, search_repo, source_repo, track_repo, view_repo};
use crate::dto::{
    AddFoldersResult, Album, AlbumDetail, AppInfo, Artist, ArtistDetail, Cursor, DuplicateGroup,
    LyricsPayload, LyricsSource, Page, ScanProgress, SortKey, SourceFolder, TagPatch, Track,
    ViewId, ViewKind, ViewSpec,
};
use crate::error::{AppError, AppResult};
use crate::library::lrc;
use crate::library::missing;
use crate::library::now_ms;
use crate::library::scanner::ScanJob;
use crate::library::{dedupe, tagger};
use crate::state::AppState;

/// 详情页首屏曲目条数（架构红线 1：其余走 `view_id` 分页）。
const DETAIL_FIRST_PAGE: u32 = 200;

/* ===================== 应用信息 ===================== */

/// 读取应用信息（版本、数据目录、便携模式、DB 大小）。
#[tauri::command]
pub fn get_app_info(app: AppHandle, state: State<'_, AppState>) -> AppResult<AppInfo> {
    let exe_path = std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    Ok(AppInfo {
        version: app.package_info().version.to_string(),
        data_dir: state.paths.data_dir.to_string_lossy().to_string(),
        log_dir: state.paths.log_dir.to_string_lossy().to_string(),
        cover_dir: state.paths.cover_dir.to_string_lossy().to_string(),
        exe_path,
        portable: state.paths.portable,
        db_size_bytes: state.db.file_size(),
    })
}

/* ===================== 音乐源 ===================== */

/// 列出全部音乐源文件夹。
#[tauri::command]
pub fn list_source_folders(state: State<'_, AppState>) -> AppResult<Vec<SourceFolder>> {
    state.db.read(source_repo::list)
}

/// 添加音乐源文件夹并触发一次指定路径扫描。
///
/// 已存在或不可访问的路径归入 `skipped`，不报错。
#[tauri::command]
pub fn add_source_folders(
    state: State<'_, AppState>,
    paths: Vec<String>,
) -> AppResult<AddFoldersResult> {
    let now = now_ms();
    let mut added_ids: Vec<i64> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();

    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            skipped.push(raw);
            continue;
        }
        let path = PathBuf::from(trimmed);
        if !path.is_dir() {
            skipped.push(raw);
            continue;
        }
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        let text = canonical.to_string_lossy().to_string();
        let inserted = state
            .db
            .write_tx(move |tx| source_repo::add(&**tx, &text, now))?;
        match inserted {
            Some(id) => {
                added_ids.push(id);
                roots.push(canonical);
            }
            None => skipped.push(raw),
        }
    }

    let added: Vec<SourceFolder> = state.db.read(|conn| {
        let mut out = Vec::with_capacity(added_ids.len());
        for id in &added_ids {
            if let Some(folder) = source_repo::get(conn, *id)? {
                out.push(folder);
            }
        }
        Ok(out)
    })?;

    let scan_id = if roots.is_empty() {
        None
    } else {
        match Arc::clone(&state.scanner).start(ScanJob::Paths(roots)) {
            Ok(id) => Some(id),
            Err(AppError::ScanInProgress) => {
                tracing::info!("已有扫描在跑，新音乐源将在下次扫描时纳入");
                None
            }
            Err(err) => {
                tracing::warn!(error = %err, "添加音乐源后触发扫描失败");
                None
            }
        }
    };

    state.refresh_watch_folders();

    Ok(AddFoldersResult {
        added,
        skipped,
        scan_id,
    })
}

/// 移除音乐源文件夹。
///
/// 架构 §14.2 R16：`remove_tracks = false`（默认）时**只删音乐源记录**，
/// 曲目保留（`source_id` 置空），避免误删导致数据丢失。
#[tauri::command]
pub fn remove_source_folder(
    state: State<'_, AppState>,
    id: i64,
    remove_tracks: bool,
) -> AppResult<()> {
    state.db.write_tx(move |tx| {
        if remove_tracks {
            track_repo::delete_by_source(&**tx, id)?;
        } else {
            tx.execute(
                "UPDATE track SET source_id = NULL WHERE source_id = ?1",
                rusqlite::params![id],
            )?;
        }
        source_repo::remove(&**tx, id)?;
        album_repo::recount_all(&**tx)?;
        artist_repo::recount_all(&**tx)?;
        Ok(())
    })?;
    state.refresh_watch_folders();
    Ok(())
}

/* ===================== 扫描 ===================== */

/// 启动扫描，返回 `scan_id`。
///
/// `mode` 取值：`full` / `incremental`（与前端 `ScanMode` 对齐）。
#[tauri::command]
pub fn start_scan(state: State<'_, AppState>, mode: String) -> AppResult<u64> {
    let job = match mode.as_str() {
        "full" => ScanJob::Full,
        "incremental" => ScanJob::Incremental,
        other => {
            return Err(AppError::InvalidArgument(format!(
                "未知扫描模式 \"{other}\"（应为 full / incremental）"
            )))
        }
    };
    Arc::clone(&state.scanner).start(job)
}

/// 请求取消当前扫描。
#[tauri::command]
pub fn cancel_scan(state: State<'_, AppState>) -> AppResult<()> {
    state.scanner.cancel();
    Ok(())
}

/// 拉取当前扫描进度（页面刷新后补拉用）。
#[tauri::command]
pub fn get_scan_progress(state: State<'_, AppState>) -> AppResult<ScanProgress> {
    Ok(state.scanner.progress())
}

/* ===================== 服务端视图 ===================== */

/// 打开服务端视图，返回 `view_id`。
///
/// 支持 `songs` / `albums` / `artists` / `albumDetail` / `artistDetail` /
/// `playlistDetail` / `favorites` / `history`（T04 接口约定 1）。
#[tauri::command]
pub fn open_view(state: State<'_, AppState>, spec: ViewSpec) -> AppResult<ViewId> {
    Ok(state.views.open(spec))
}

/// 关闭服务端视图。
#[tauri::command]
pub fn close_view(state: State<'_, AppState>, view_id: ViewId) -> AppResult<()> {
    state.views.close(view_id);
    Ok(())
}

/// 读取视图总行数。
#[tauri::command]
pub fn view_count(state: State<'_, AppState>, view_id: ViewId) -> AppResult<u64> {
    let spec = state.views.spec(view_id)?;
    state.db.read(|conn| view_repo::count(conn, &spec))
}

/// 分页拉取歌曲（keyset 游标，**无 OFFSET**）。
#[tauri::command]
pub fn query_view(
    state: State<'_, AppState>,
    view_id: ViewId,
    cursor: Option<Cursor>,
    limit: u32,
) -> AppResult<Page<Track>> {
    let spec = state.views.spec(view_id)?;
    state.db.read(|conn| {
        let total = view_repo::count(conn, &spec)?;
        let (rows, next_cursor) = view_repo::page_tracks(conn, &spec, cursor.as_ref(), limit)?;
        Ok(Page {
            total,
            next_cursor,
            rows,
        })
    })
}

/// 分页拉取专辑。
#[tauri::command]
pub fn query_view_albums(
    state: State<'_, AppState>,
    view_id: ViewId,
    cursor: Option<Cursor>,
    limit: u32,
) -> AppResult<Page<Album>> {
    let spec = state.views.spec(view_id)?;
    state.db.read(|conn| {
        let total = view_repo::count(conn, &spec)?;
        let (rows, next_cursor) = view_repo::page_albums(conn, &spec, cursor.as_ref(), limit)?;
        Ok(Page {
            total,
            next_cursor,
            rows,
        })
    })
}

/// 分页拉取艺术家。
#[tauri::command]
pub fn query_view_artists(
    state: State<'_, AppState>,
    view_id: ViewId,
    cursor: Option<Cursor>,
    limit: u32,
) -> AppResult<Page<Artist>> {
    let spec = state.views.spec(view_id)?;
    state.db.read(|conn| {
        let total = view_repo::count(conn, &spec)?;
        let (rows, next_cursor) = view_repo::page_artists(conn, &spec, cursor.as_ref(), limit)?;
        Ok(Page {
            total,
            next_cursor,
            rows,
        })
    })
}

/* ===================== 详情 ===================== */

/// 按 id 批量取曲目（队列 / 收藏用；**不是**取全库的入口）。
#[tauri::command]
pub fn get_tracks(state: State<'_, AppState>, ids: Vec<i64>) -> AppResult<Vec<Track>> {
    state.db.read(|conn| track_repo::get_many(conn, &ids))
}

/// 专辑详情：只带首屏曲目，其余走 `view_id` 分页（架构红线 1）。
#[tauri::command]
pub fn get_album(state: State<'_, AppState>, id: i64) -> AppResult<AlbumDetail> {
    let album = state
        .db
        .read(|conn| album_repo::get(conn, id))?
        .ok_or_else(|| AppError::NotFound(format!("专辑 {id}")))?;

    let spec = ViewSpec {
        kind: ViewKind::AlbumDetail,
        owner_id: Some(id),
        sort: SortKey::TrackNo,
        desc: false,
        only_missing: false,
    };
    let view_id = state.views.open(spec.clone());
    let (tracks, total) = state.db.read(|conn| {
        let total = view_repo::count(conn, &spec)?;
        let (rows, _) = view_repo::page_tracks(conn, &spec, None, DETAIL_FIRST_PAGE)?;
        Ok((rows, total))
    })?;

    Ok(AlbumDetail {
        album,
        view_id,
        total,
        tracks,
    })
}

/// 艺术家详情：只带首屏曲目，其余走 `view_id` 分页。
#[tauri::command]
pub fn get_artist(state: State<'_, AppState>, id: i64) -> AppResult<ArtistDetail> {
    let artist = state
        .db
        .read(|conn| artist_repo::get(conn, id))?
        .ok_or_else(|| AppError::NotFound(format!("艺术家 {id}")))?;
    let albums = state.db.read(|conn| album_repo::list_by_artist(conn, id))?;

    let spec = ViewSpec {
        kind: ViewKind::ArtistDetail,
        owner_id: Some(id),
        sort: SortKey::Album,
        desc: false,
        only_missing: false,
    };
    let view_id = state.views.open(spec.clone());
    let (tracks, total) = state.db.read(|conn| {
        let total = view_repo::count(conn, &spec)?;
        let (rows, _) = view_repo::page_tracks(conn, &spec, None, DETAIL_FIRST_PAGE)?;
        Ok((rows, total))
    })?;

    Ok(ArtistDetail {
        artist,
        albums,
        view_id,
        total,
        tracks,
    })
}

/* ===================== 曲目操作 ===================== */

/// 设置收藏。
#[tauri::command]
pub fn set_favorite(state: State<'_, AppState>, track_id: i64, favorite: bool) -> AppResult<()> {
    let now = now_ms();
    state
        .db
        .write_tx(move |tx| track_repo::set_favorite(&**tx, track_id, favorite, now))
}

/// 设置评分（0~5）。
#[tauri::command]
pub fn set_rating(state: State<'_, AppState>, track_id: i64, rating: u8) -> AppResult<()> {
    let now = now_ms();
    state
        .db
        .write_tx(move |tx| track_repo::set_rating(&**tx, track_id, rating, now))
}

/// 更新单曲标签，返回更新后的曲目。
///
/// `patch.write_to_file = true` 时同步写回文件标签。
#[tauri::command]
pub fn update_track_tags(
    state: State<'_, AppState>,
    track_id: i64,
    patch: TagPatch,
) -> AppResult<Track> {
    let now = now_ms();
    let source = state
        .db
        .read(|conn| track_repo::source_info(conn, track_id))?
        .ok_or_else(|| AppError::NotFound(format!("曲目 {track_id}")))?;

    if patch.write_to_file {
        tagger::write_tags(Path::new(&source.path), &patch)?;
    }

    state
        .db
        .write_tx(move |tx| track_repo::apply_tag_patch(&**tx, track_id, &patch, now))?;

    state
        .db
        .read(|conn| track_repo::get(conn, track_id))?
        .ok_or_else(|| AppError::NotFound(format!("曲目 {track_id}")))
}

/// 批量更新标签，返回实际更新成功的曲目数。
///
/// 单条失败（文件不可写 / 曲目不存在）只记日志，不中断整批。
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn batch_update_tags(
    state: State<'_, AppState>,
    track_ids: Vec<i64>,
    patch: TagPatch,
) -> AppResult<u32> {
    let now = now_ms();
    let mut updated: u32 = 0;

    for track_id in track_ids {
        let source = match state
            .db
            .read(|conn| track_repo::source_info(conn, track_id))
        {
            Ok(Some(source)) => source,
            Ok(None) => continue,
            Err(err) => {
                tracing::warn!(error = %err, track_id, "读取曲目失败，已跳过");
                continue;
            }
        };

        if patch.write_to_file {
            if let Err(err) = tagger::write_tags(Path::new(&source.path), &patch) {
                tracing::warn!(error = %err, track_id, "写回文件标签失败，已跳过");
                continue;
            }
        }

        let owned = patch.clone();
        match state
            .db
            .write_tx(move |tx| track_repo::apply_tag_patch(&**tx, track_id, &owned, now))
        {
            Ok(()) => updated += 1,
            Err(err) => tracing::warn!(error = %err, track_id, "更新标签失败，已跳过"),
        }
    }

    Ok(updated)
}

/* ===================== 维护 ===================== */

/// 重建全文索引。
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn rebuild_search_index(state: State<'_, AppState>) -> AppResult<()> {
    let written = state.db.write(|conn| search_repo::rebuild(conn))?;
    state.db.optimize()?;
    tracing::info!(written, "全文索引重建完成");
    Ok(())
}

/// 重复曲目检测。
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn find_duplicates(state: State<'_, AppState>) -> AppResult<Vec<DuplicateGroup>> {
    dedupe::find_duplicates(&state.db)
}

/// 标记缺失文件（`status = 1`），返回状态发生变化的曲目数。
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn mark_missing_files(state: State<'_, AppState>) -> AppResult<u64> {
    let changed = missing::mark_missing(&state.db)?;
    state.db.write(|conn| {
        album_repo::recount_all(conn)?;
        artist_repo::recount_all(conn)?;
        Ok(())
    })?;
    Ok(changed)
}

/// 物理删除缺失文件，返回删除行数。
#[tauri::command]
#[allow(clippy::unused_async)]
pub async fn purge_missing_files(state: State<'_, AppState>) -> AppResult<u64> {
    let removed = missing::purge_missing(&state.db)?;
    state.db.write(|conn| {
        album_repo::recount_all(conn)?;
        artist_repo::recount_all(conn)?;
        Ok(())
    })?;
    state.db.optimize()?;
    Ok(removed)
}

/* ===================== 歌词 ===================== */

/// 读取歌词。
///
/// 优先级：外挂 `.lrc`（`source = lrc`，带 `[offset:]`）→ 内嵌歌词
/// （`source = embedded`）→ 无歌词返回 `null`。
#[tauri::command]
pub fn get_lyrics(state: State<'_, AppState>, track_id: i64) -> AppResult<Option<LyricsPayload>> {
    let Some(source) = state
        .db
        .read(|conn| track_repo::source_info(conn, track_id))?
    else {
        return Ok(None);
    };

    if let Some(lrc_path) = source.lrc_path.as_deref() {
        let path = Path::new(lrc_path);
        if path.is_file() {
            let text = lrc::read_lrc(path)?;
            let parsed = lrc::parse(&text);
            return Ok(Some(LyricsPayload {
                source: LyricsSource::Lrc,
                text,
                offset_ms: parsed.offset_ms,
                lrc_path: Some(lrc_path.to_string()),
            }));
        }
    }

    if let Some(text) = source.lyrics_embedded {
        if !text.trim().is_empty() {
            return Ok(Some(LyricsPayload {
                source: LyricsSource::Embedded,
                text,
                offset_ms: 0,
                lrc_path: None,
            }));
        }
    }

    Ok(None)
}

/// 保存手工录入的歌词。
///
/// schema 里没有「手工歌词」列，也没有地方存 `offset_ms`，因此实现为
/// **在曲目同目录写一个同名 `.lrc`**（`[offset:±ms]` 头 + 文本）并回写
/// `track.lrc_path`。之后 `get_lyrics` 会以 `source = lrc` 读回。
#[tauri::command]
pub fn save_manual_lyrics(
    state: State<'_, AppState>,
    track_id: i64,
    text: String,
    offset_ms: i64,
) -> AppResult<()> {
    let now = now_ms();
    let source = state
        .db
        .read(|conn| track_repo::source_info(conn, track_id))?
        .ok_or_else(|| AppError::NotFound(format!("曲目 {track_id}")))?;

    let track_path = PathBuf::from(&source.path);
    let dir = track_path
        .parent()
        .ok_or_else(|| AppError::Internal("曲目路径没有父目录".to_string()))?;
    let stem = track_path
        .file_stem()
        .ok_or_else(|| AppError::Internal("曲目路径没有文件名".to_string()))?;

    let mut name = stem.to_os_string();
    name.push(".lrc");
    let lrc_path = dir.join(name);

    let mut content = String::with_capacity(text.len() + 32);
    content.push_str(&format!("[offset:{offset_ms}]\n"));
    content.push_str(&text);
    std::fs::write(&lrc_path, content)?;

    let lrc_text = lrc_path.to_string_lossy().to_string();
    state
        .db
        .write_tx(move |tx| track_repo::set_lrc_path(&**tx, track_id, Some(&lrc_text), now))?;
    Ok(())
}

/* ===================== 系统 ===================== */

/// 在资源管理器中显示文件 / 目录。
#[tauri::command]
pub fn reveal_in_explorer(app: AppHandle, path: String) -> AppResult<()> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(AppError::FileNotFound(target.display().to_string()));
    }
    app.opener()
        .reveal_item_in_dir(&target)
        .map_err(|err| AppError::Internal(format!("无法在资源管理器中显示: {err}")))
}

//! 系统命令（架构 §3.3 `commands/system_cmds.rs`、§5.3）。
//!
//! 架构 §5.3 把 `get_version` 归在本模块，但 T01 已在
//! [`crate::commands::get_version`] 注册该命令；为了不出现两个同名命令，
//! 这里**不重复实现**，`get_version` 仍由 `commands/mod.rs` 提供。
//! 因此本文件实现其余 7 个命令（78 个命令总数不变）。
//!
//! ## 导入路径的三条入口
//!
//! | 入口 | 行为 |
//! | --- | --- |
//! | `take_launch_files` | 前端启动时取走命令行 / 文件关联传入的路径 |
//! | `import_dropped_paths` | 拖入 / 取走的路径真正入库（目录按音乐源处理） |
//! | 单实例转发 | 第二个实例的路径由 `desktop::cli` 直接调用 [`import_paths`] |
//!
//! 导入是**异步**的：`ScanJob::Paths` 立刻返回 `scan_id`，曲目 id 在扫描结束后才可用，
//! 因此 `ImportResult::track_ids` 只包含「已经在库里」的曲目；新曲目由前端通过
//! `scan://finished` / `library://changed` 事件刷新。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::{AppHandle, State};
use tauri_plugin_opener::OpenerExt;

use crate::commands::settings_cmds::read_supported_extensions;
use crate::db::{normalize_path, playlist_repo, source_repo, track_repo};
use crate::dto::{ImportFailure, ImportResult, WebView2Status};
use crate::error::{AppError, AppResult};
use crate::library::now_ms;
use crate::library::scanner::ScanJob;
use crate::library::walker;
use crate::state::AppState;

/// 等扫描结束再把曲目补挂到歌单的最长等待时间。
const SCAN_WAIT_TIMEOUT: Duration = Duration::from_secs(600);

/// 轮询扫描是否结束的间隔。
const SCAN_POLL_INTERVAL: Duration = Duration::from_millis(200);

/* ===================== 打开 / 退出 ===================== */

/// 用系统默认程序打开路径（文件或目录）。
#[tauri::command]
pub fn open_path_externally(app: AppHandle, path: String) -> AppResult<()> {
    let target = PathBuf::from(path.trim());
    if !target.exists() {
        return Err(AppError::FileNotFound(target.display().to_string()));
    }
    app.opener()
        .open_path(target.to_string_lossy().to_string(), None::<String>)
        .map_err(|err| AppError::Internal(format!("无法用系统默认程序打开: {err:?}")))
}

/// 退出应用。
#[tauri::command]
pub fn quit_app(app: AppHandle) -> AppResult<()> {
    tracing::info!("收到 quit_app，准备退出");
    app.exit(0);
    Ok(())
}

/* ===================== 窗口 ===================== */

/// 切换迷你模式窗口 `[P1]`。
#[tauri::command]
pub fn set_mini_mode(app: AppHandle, enabled: bool) -> AppResult<()> {
    crate::desktop::window::apply_mini_mode(&app, enabled);
    Ok(())
}

/// 切换全屏。
#[tauri::command]
pub fn set_fullscreen(app: AppHandle, enabled: bool) -> AppResult<()> {
    crate::desktop::window::set_fullscreen(&app, enabled)
}

/* ===================== 启动参数 / 拖入导入 ===================== */

/// 取走启动时由命令行 / 文件关联传入的路径（前端启动时取一次）。
#[tauri::command]
pub fn take_launch_files(state: State<'_, AppState>) -> AppResult<Vec<String>> {
    Ok(state.take_launch_files())
}

/// 导入拖入 / 文件关联传入的路径。
///
/// - 目录：加入音乐源并扫描；
/// - 受支持的文件：已在库里的直接返回 id，否则触发一次指定路径扫描；
/// - 不存在 / 扩展名不支持：计入 `failed` 与 `failures`，不中断整批。
#[tauri::command]
pub fn import_dropped_paths(
    state: State<'_, AppState>,
    paths: Vec<String>,
    playlist_id: Option<i64>,
) -> AppResult<ImportResult> {
    import_paths(&state, paths, playlist_id)
}

/// 导入一批路径（命令层与单实例转发共用）。
pub(crate) fn import_paths(
    state: &AppState,
    paths: Vec<String>,
    playlist_id: Option<i64>,
) -> AppResult<ImportResult> {
    let extensions = read_supported_extensions(state);
    let now = now_ms();

    let mut failures: Vec<ImportFailure> = Vec::new();
    let mut to_scan: Vec<PathBuf> = Vec::new();
    let mut known_ids: Vec<i64> = Vec::new();
    let mut accepted: u32 = 0;
    let mut added_folder = false;

    for raw in paths {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            failures.push(ImportFailure {
                path: raw,
                reason: "路径为空".to_string(),
            });
            continue;
        }

        let path = PathBuf::from(trimmed);
        if !path.exists() {
            failures.push(ImportFailure {
                path: raw,
                reason: "文件不存在".to_string(),
            });
            continue;
        }

        if path.is_dir() {
            let canonical = std::fs::canonicalize(&path).unwrap_or(path);
            let text = canonical.to_string_lossy().to_string();
            match state
                .db
                .write_tx(move |tx| source_repo::add(tx, &text, now))
            {
                Ok(_) => {
                    to_scan.push(canonical);
                    added_folder = true;
                    accepted += 1;
                }
                Err(err) => failures.push(ImportFailure {
                    path: raw,
                    reason: format!("加入音乐源失败: {err}"),
                }),
            }
            continue;
        }

        if !walker::is_supported(&path, &extensions) {
            failures.push(ImportFailure {
                path: raw,
                reason: "不支持的音频格式".to_string(),
            });
            continue;
        }

        let normalized = normalize_path(&path);
        match state
            .db
            .read(|conn| track_repo::id_by_path(conn, &normalized))
        {
            Ok(Some(id)) => known_ids.push(id),
            Ok(None) => to_scan.push(path),
            Err(err) => {
                failures.push(ImportFailure {
                    path: raw,
                    reason: format!("查询曲库失败: {err}"),
                });
                continue;
            }
        }
        accepted += 1;
    }

    let scan_id = if to_scan.is_empty() {
        None
    } else {
        match Arc::clone(&state.scanner).start(ScanJob::Paths(to_scan.clone())) {
            Ok(id) => Some(id),
            Err(AppError::ScanInProgress) => {
                tracing::info!("已有扫描在跑，导入路径将在下次扫描时纳入");
                None
            }
            Err(err) => {
                tracing::warn!(error = %err, "导入路径触发扫描失败");
                None
            }
        }
    };

    if let Some(playlist_id) = playlist_id {
        if !known_ids.is_empty() {
            let ids = known_ids.clone();
            if let Err(err) = state
                .db
                .write_tx(move |tx| playlist_repo::add_tracks(tx, playlist_id, &ids, now))
            {
                tracing::warn!(error = %err, playlist_id, "把导入曲目加入歌单失败");
            }
        }
        if scan_id.is_some() {
            attach_to_playlist_when_scanned(state, playlist_id, to_scan);
        }
    }

    if added_folder {
        state.refresh_watch_folders();
    }

    Ok(ImportResult {
        imported: accepted,
        failed: u32::try_from(failures.len()).unwrap_or(u32::MAX),
        track_ids: known_ids,
        scan_id,
        failures,
    })
}

/// 扫描结束后把新曲目补挂到歌单（后台线程，不阻塞命令）。
pub(crate) fn attach_to_playlist_when_scanned(
    state: &AppState,
    playlist_id: i64,
    paths: Vec<PathBuf>,
) {
    if paths.is_empty() {
        return;
    }

    let db = Arc::clone(&state.db);
    let scanner = Arc::clone(&state.scanner);

    let spawned = std::thread::Builder::new()
        .name("lmp-playlist-attach".to_string())
        .spawn(move || {
            let deadline = Instant::now() + SCAN_WAIT_TIMEOUT;
            while scanner.is_running() && Instant::now() < deadline {
                std::thread::sleep(SCAN_POLL_INTERVAL);
            }

            let normalized: Vec<String> = paths.iter().map(|path| normalize_path(path)).collect();
            let ids = match db.read(|conn| {
                let mut out: Vec<i64> = Vec::with_capacity(normalized.len());
                for path in &normalized {
                    if let Some(id) = track_repo::id_by_path(conn, path)? {
                        out.push(id);
                    }
                }
                Ok(out)
            }) {
                Ok(ids) => ids,
                Err(err) => {
                    tracing::warn!(error = %err, "读取导入曲目 id 失败");
                    return;
                }
            };

            if ids.is_empty() {
                return;
            }

            let now = now_ms();
            if let Err(err) =
                db.write_tx(move |tx| playlist_repo::add_tracks(tx, playlist_id, &ids, now))
            {
                tracing::warn!(error = %err, playlist_id, "把扫描到的曲目加入歌单失败");
            }
        });

    if let Err(err) = spawned {
        tracing::warn!(error = %err, "无法启动歌单补挂线程");
    }
}

/* ===================== 诊断 ===================== */

/// 检测 WebView2 运行时（**纯本地诊断，不联网**）。
#[tauri::command]
pub fn check_webview2() -> AppResult<WebView2Status> {
    let version = tauri::webview_version().ok();
    let path = webview2_install_dir().map(|dir| dir.to_string_lossy().to_string());
    Ok(WebView2Status {
        installed: version.is_some() || path.is_some(),
        version,
        path,
    })
}

/// 找 WebView2 的固定版本安装目录（仅探测本地文件系统）。
fn webview2_install_dir() -> Option<PathBuf> {
    for var in ["ProgramFiles(x86)", "ProgramFiles", "ProgramW6432"] {
        let Ok(base) = std::env::var(var) else {
            continue;
        };
        if base.trim().is_empty() {
            continue;
        }
        let candidate = PathBuf::from(base)
            .join("Microsoft")
            .join("EdgeWebView")
            .join("Application");
        if candidate.is_dir() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn webview2_probe_never_panics() {
        // 纯本地探测：有没有装都不能 panic。
        let dir = webview2_install_dir();
        if let Some(path) = dir {
            assert!(path.is_dir());
        }
    }

    #[test]
    fn scan_wait_budget_is_bounded() {
        assert_eq!(SCAN_WAIT_TIMEOUT.as_secs(), 600);
        assert!(SCAN_POLL_INTERVAL < SCAN_WAIT_TIMEOUT);
    }
}

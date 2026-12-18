//! 应用全局状态（架构 §4.3 `AppState`）。
//!
//! T02 阶段在此挂载数据层与扫描管线：
//!
//! | 字段 | 职责 |
//! | --- | --- |
//! | [`AppState::db`] | SQLite 句柄（读池 + 单写线程） |
//! | [`AppState::cover_store`] | 封面磁盘缓存 + 内存 LRU |
//! | [`AppState::scanner`] | 全量 / 增量 / 指定路径扫描 |
//! | [`AppState::views`] | 服务端视图句柄表（keyset 分页） |
//! | [`AppState::watcher`] | 文件监控（**延后启动**） |
//! | [`AppState::launch_files`] | 启动参数 / 文件关联传入的路径（`take_launch_files` 取走） |
//! | [`AppState::engine`] | 播放引擎（T03；输出流全程常驻） |
//!
//! ## 冷启动顺序（架构 §8「冷启动 < 2s」）
//!
//! 数据库打开（~20ms）+ 封面目录创建在 `setup` 里同步完成；
//! **文件监控在首屏之后 500ms 才真正 `watch` 目录**（见
//! [`AppState::start_background_services`]），避免冷启动被 notify 拖慢。
//!
//! 播放引擎在 `AppState::new` 里同步构造（打开输出流 + 起两个后台线程）。
//! 输出设备不可用时引擎降级为「无设备」模式，**不会阻止应用启动**。
//!
//! 设置 / 快捷键（T05）字段由后续任务追加。

use std::path::PathBuf;
use std::sync::Arc;

use parking_lot::Mutex;
use tauri::{AppHandle, Emitter};

use crate::audio::engine::{EngineCtx, PlaybackEngine};
use crate::config::AppPaths;
use crate::db::view_repo::ViewRegistry;
use crate::db::{source_repo, Db};
use crate::dto::FsEvent;
use crate::error::{AppError, AppResult};
use crate::library::cover_store::CoverStore;
use crate::library::scanner::{EmitterFn, ScanEvent, ScanJob, Scanner};
use crate::library::watcher::{EventHandler, Watcher};

/// 封面内存 LRU 上限（架构 §14.2 R2：内存硬上限的一部分，给封面 64MB）。
pub const COVER_MEM_CAP_BYTES: u64 = 64 * 1024 * 1024;

/// 扫描进行中时，watcher 事件最多排队多少个路径（超出部分丢弃，靠下次全量扫描兜底）。
pub const MAX_PENDING_WATCH_PATHS: usize = 5_000;

/// `scan://progress` 事件名（与前端 `src/types/ipc.ts` 的 `EVT` 对齐）。
pub const EVT_SCAN_PROGRESS: &str = "scan://progress";
/// `scan://finished` 事件名。
pub const EVT_SCAN_FINISHED: &str = "scan://finished";
/// `library://changed` 事件名。
pub const EVT_LIBRARY_CHANGED: &str = "library://changed";
/// `settings://changed` 事件名。
pub const EVT_SETTINGS_CHANGED: &str = "settings://changed";

/// `library://changed` 的载荷（与前端 `EventPayloadMap` 对齐）。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryChangedPayload {
    pub added: Vec<i64>,
    pub updated: Vec<i64>,
    pub removed: Vec<i64>,
}

/// 通过 `tauri::Manager::manage` 注入，供命令层用 `State<'_, AppState>` 取用。
pub struct AppState {
    /// 路径与便携模式信息。
    pub paths: Arc<AppPaths>,
    /// 应用句柄（发事件、取窗口、退出等）。
    pub handle: AppHandle,
    /// 数据库句柄。
    pub db: Arc<Db>,
    /// 封面库。
    pub cover_store: Arc<CoverStore>,
    /// 扫描器。
    pub scanner: Arc<Scanner>,
    /// 服务端视图句柄表。
    pub views: Arc<ViewRegistry>,
    /// 文件监控；创建失败时为 `None`（不影响主流程）。
    pub watcher: Option<Arc<Watcher>>,
    /// 启动时由命令行 / 文件关联传入的路径，供 `take_launch_files` 一次性取走。
    pub launch_files: Mutex<Vec<String>>,
    /// 扫描进行中时积压的 watcher 路径，扫描结束后补一次 `Paths` 扫描。
    pub pending_watch: Arc<Mutex<Vec<PathBuf>>>,
    /// 播放引擎（T03）。
    pub engine: Arc<PlaybackEngine>,
}

impl AppState {
    /// 构造应用状态并打开数据库（迁移在 `Db::open` 内完成）。
    ///
    /// 失败时返回错误，应用无法启动。
    pub fn new(paths: Arc<AppPaths>, handle: AppHandle) -> AppResult<Self> {
        let db = Db::open(&paths.db_file)?;
        let cover_store = CoverStore::new(paths.cover_dir.clone(), COVER_MEM_CAP_BYTES)?;

        let pending_watch: Arc<Mutex<Vec<PathBuf>>> = Arc::new(Mutex::new(Vec::new()));
        let scanner_slot: Arc<Mutex<Option<Arc<Scanner>>>> = Arc::new(Mutex::new(None));

        let emitter = build_emitter(
            handle.clone(),
            Arc::clone(&pending_watch),
            Arc::clone(&scanner_slot),
        );
        let scanner = Scanner::new(Arc::clone(&db), Arc::clone(&cover_store), emitter);
        *scanner_slot.lock() = Some(Arc::clone(&scanner));

        let watch_handler = build_watch_handler(Arc::clone(&scanner), Arc::clone(&pending_watch));
        let watcher = match Watcher::new(watch_handler) {
            Ok(watcher) => Some(Arc::new(watcher)),
            Err(err) => {
                tracing::warn!(error = %err, "文件监控启动失败，库将不再自动增量更新");
                None
            }
        };

        // T03：播放引擎。输出设备不可用时降级为「无设备」模式，不阻止启动。
        let engine = PlaybackEngine::new(EngineCtx::new(Arc::clone(&db), Some(handle.clone())))?;

        Ok(Self {
            paths,
            handle,
            db,
            cover_store,
            scanner,
            views: Arc::new(ViewRegistry::new()),
            watcher,
            launch_files: Mutex::new(Vec::new()),
            pending_watch,
            engine,
        })
    }

    /// 首屏之后调用：把 watcher 的监控目录同步为当前启用的音乐源。
    ///
    /// 架构 §8：监控必须延后到首屏渲染之后，保证冷启动 < 2s。
    pub fn start_background_services(&self) {
        self.refresh_watch_folders();
    }

    /// 把 watcher 的监控目录同步为当前启用的音乐源（增删音乐源后也要调用）。
    pub fn refresh_watch_folders(&self) {
        let Some(watcher) = self.watcher.as_ref() else {
            return;
        };
        match self.db.read(source_repo::enabled_ids_and_paths) {
            Ok(sources) => {
                let folders: Vec<PathBuf> = sources
                    .into_iter()
                    .map(|(_, path)| PathBuf::from(path))
                    .collect();
                if let Err(err) = watcher.sync(&folders) {
                    tracing::warn!(error = %err, "同步文件监控目录失败");
                }
            }
            Err(err) => tracing::warn!(error = %err, "读取音乐源失败，无法同步文件监控"),
        }
    }

    /// 记入启动时传入的文件路径（由 `app.rs` 在解析命令行后调用）。
    pub fn push_launch_files(&self, files: Vec<String>) {
        if files.is_empty() {
            return;
        }
        let mut guard = self.launch_files.lock();
        for file in files {
            if guard.len() >= MAX_PENDING_WATCH_PATHS {
                break;
            }
            guard.push(file);
        }
    }

    /// 一次性取走启动时传入的文件路径。
    pub fn take_launch_files(&self) -> Vec<String> {
        std::mem::take(&mut *self.launch_files.lock())
    }
}

/// 构造扫描器的事件回调：把 [`ScanEvent`] 转成前端事件。
fn build_emitter(
    handle: AppHandle,
    pending: Arc<Mutex<Vec<PathBuf>>>,
    scanner_slot: Arc<Mutex<Option<Arc<Scanner>>>>,
) -> Arc<EmitterFn> {
    Arc::new(move |event: ScanEvent| match event {
        ScanEvent::Progress(progress) => {
            if let Err(err) = handle.emit(EVT_SCAN_PROGRESS, progress) {
                tracing::debug!(error = %err, "发送 scan://progress 失败");
            }
        }
        ScanEvent::Finished(progress) => {
            if let Err(err) = handle.emit(EVT_SCAN_FINISHED, progress) {
                tracing::debug!(error = %err, "发送 scan://finished 失败");
            }
            // 扫描期间积压的 watcher 事件在这里补一次指定路径扫描。
            let queued: Vec<PathBuf> = {
                let mut guard = pending.lock();
                std::mem::take(&mut *guard)
            };
            if queued.is_empty() {
                return;
            }
            let maybe_scanner = scanner_slot.lock().clone();
            let Some(scanner) = maybe_scanner else {
                return;
            };
            match scanner.start(ScanJob::Paths(queued)) {
                Ok(scan_id) => tracing::debug!(scan_id, "已补扫积压的文件事件"),
                Err(err) => tracing::warn!(error = %err, "补扫积压文件事件失败"),
            }
        }
        ScanEvent::LibraryChanged {
            added,
            updated,
            removed,
        } => {
            let payload = LibraryChangedPayload {
                added,
                updated,
                removed,
            };
            if let Err(err) = handle.emit(EVT_LIBRARY_CHANGED, payload) {
                tracing::debug!(error = %err, "发送 library://changed 失败");
            }
        }
    })
}

/// 构造 watcher 的事件回调：把文件事件转成一次指定路径扫描。
fn build_watch_handler(
    scanner: Arc<Scanner>,
    pending: Arc<Mutex<Vec<PathBuf>>>,
) -> Arc<EventHandler> {
    Arc::new(move |events: Vec<FsEvent>| {
        let paths: Vec<PathBuf> = events
            .into_iter()
            .map(|event| PathBuf::from(event.path))
            .collect();
        if paths.is_empty() {
            return;
        }
        match Arc::clone(&scanner).start(ScanJob::Paths(paths.clone())) {
            Ok(_) => {}
            Err(AppError::ScanInProgress) => {
                let mut guard = pending.lock();
                if guard.len() < MAX_PENDING_WATCH_PATHS {
                    guard.extend(paths);
                } else {
                    tracing::warn!("积压的文件事件已达上限，本次丢弃（下次全量扫描会兜底）");
                }
            }
            Err(err) => tracing::warn!(error = %err, "触发增量扫描失败"),
        }
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn library_changed_payload_uses_camel_case() {
        let payload = LibraryChangedPayload {
            added: vec![1],
            updated: vec![2],
            removed: vec![3],
        };
        let json = serde_json::to_value(&payload).unwrap();
        assert_eq!(json["added"], serde_json::json!([1]));
        assert_eq!(json["updated"], serde_json::json!([2]));
        assert_eq!(json["removed"], serde_json::json!([3]));
    }

    #[test]
    fn event_names_match_frontend_contract() {
        assert_eq!(EVT_SCAN_PROGRESS, "scan://progress");
        assert_eq!(EVT_SCAN_FINISHED, "scan://finished");
        assert_eq!(EVT_LIBRARY_CHANGED, "library://changed");
        assert_eq!(EVT_SETTINGS_CHANGED, "settings://changed");
    }
}

//! 扫描管线（架构 §3.3 `library/scanner.rs`、§2.6、§6.5）。
//!
//! ## 阶段
//!
//! | phase | 含义 |
//! | --- | --- |
//! | 1 walk | 遍历音乐源，流式收集 [`FileEntry`] |
//! | 2 index | 读库做 diff（`mtime` + `file_size`），决定要解析哪些文件 |
//! | 3 parse | rayon 并行解析标签（**不读封面**，架构红线 6） |
//! | 4 write | 每 500 行一个事务批量 upsert |
//! | 5 cover | **扫描完成之后**的后台封面提取 |
//! | 6 done | 结束 |
//!
//! ## 性能预算（架构 §2.6，10 万首 / 8 线程 / NVMe）
//!
//! 遍历 5s + diff 1s + 并行解析 90s + 写入 20s + optimize 5s = 121s < 180s。
//! 关键手段：遍历与解析流水线化、扫描期 `read_cover_art(false)`、
//! 500 行一批事务、封面延后。
//!
//! ## 封面为什么延后
//!
//! 架构红线 6 与 §14.2 R14：封面解析要把整张图片读进内存，
//! 放进扫描期会让 10 万首的峰值内存与耗时失控。因此
//! [`run_scan`] 先发 `Finished` 事件并清掉运行标志，**再**起一个独立线程
//! 做封面提取——这样既满足"封面在扫描完成之后"，又不会让新的扫描被
//! 封面任务挡住。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use rayon::prelude::*;

use crate::db::{
    album_repo, artist_repo, normalize_path, settings_repo, source_repo, track_repo, Db,
};
use crate::dto::{ScanProgress, TrackRow};
use crate::error::{AppError, AppResult};
use crate::library::cover_store::CoverStore;
use crate::library::now_ms;
use crate::library::tagger;
use crate::library::walker::{self, FileEntry};

/// 阶段：空闲。
pub const PHASE_IDLE: u8 = 0;
/// 阶段：遍历目录。
pub const PHASE_WALK: u8 = 1;
/// 阶段：读库 diff。
pub const PHASE_INDEX: u8 = 2;
/// 阶段：并行解析标签。
pub const PHASE_PARSE: u8 = 3;
/// 阶段：批量写库。
pub const PHASE_WRITE: u8 = 4;
/// 阶段：后台封面提取。
pub const PHASE_COVER: u8 = 5;
/// 阶段：结束。
pub const PHASE_DONE: u8 = 6;

/// 写事务批量大小（架构 §2.5：每 500 行一个事务）。
pub const WRITE_BATCH: usize = 500;

/// 进度事件最小间隔（架构 §5.4：100ms 节流）。
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// 封面任务每批处理的条目数。
pub const COVER_BATCH: u32 = 200;

/// 指定路径扫描时，逐路径查库的上限；超过则退回整库快照。
pub const PATH_LOOKUP_LIMIT: usize = 2_000;

/// 单次封面任务最多处理的条目数（防御性上限）。
pub const MAX_COVER_ITEMS: usize = 200_000;

/// 扫描器对外发出的事件。
#[derive(Clone, Debug)]
pub enum ScanEvent {
    /// 进度更新（100ms 节流）。
    Progress(ScanProgress),
    /// 扫描结束（此时封面任务可能刚开始）。
    Finished(ScanProgress),
    /// 库内容变化（`added` / `updated` / `removed` 为曲目 id）。
    LibraryChanged {
        added: Vec<i64>,
        updated: Vec<i64>,
        removed: Vec<i64>,
    },
}

/// 扫描任务。
#[derive(Clone, Debug)]
pub enum ScanJob {
    /// 全量：解析全部文件并重写全部行（保留收藏 / 封面 / 播放计数）。
    Full,
    /// 增量：只解析 `mtime` / `file_size` 变化或新增的文件。
    Incremental,
    /// 指定路径（watcher / 拖入导入 / 文件关联）。
    Paths(Vec<PathBuf>),
}

/// 事件回调类型。
pub type EmitterFn = dyn Fn(ScanEvent) + Send + Sync;

/// 扫描器。
pub struct Scanner {
    db: Arc<Db>,
    covers: Arc<CoverStore>,
    emitter: Arc<EmitterFn>,
    running: AtomicBool,
    cancel: AtomicBool,
    scan_seq: AtomicU64,
    progress: Mutex<ScanProgress>,
    last_emit: Mutex<Instant>,
}

impl Scanner {
    /// 构造扫描器。`emitter` 在扫描线程 / rayon 工作线程上被调用，必须是 `Send + Sync`。
    pub fn new(db: Arc<Db>, covers: Arc<CoverStore>, emitter: Arc<EmitterFn>) -> Arc<Self> {
        Arc::new(Self {
            db,
            covers,
            emitter,
            running: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
            scan_seq: AtomicU64::new(0),
            progress: Mutex::new(ScanProgress {
                scan_id: 0,
                phase: PHASE_IDLE,
                discovered: 0,
                processed: 0,
                added: 0,
                updated: 0,
                removed: 0,
                failed: 0,
                elapsed_ms: 0,
                current_path: String::new(),
            }),
            last_emit: Mutex::new(Instant::now()),
        })
    }

    /// 是否正在扫描。
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    /// 当前进度快照。
    pub fn progress(&self) -> ScanProgress {
        self.progress.lock().clone()
    }

    /// 请求取消（幂等；不会打断正在提交的事务）。
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// 启动一次扫描，立即返回 `scan_id`。
    ///
    /// 已有扫描在跑时返回 [`AppError::ScanInProgress`]。
    pub fn start(self: Arc<Self>, job: ScanJob) -> AppResult<u64> {
        if self.running.swap(true, Ordering::SeqCst) {
            return Err(AppError::ScanInProgress);
        }
        self.cancel.store(false, Ordering::SeqCst);

        let scan_id = self.scan_seq.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut guard = self.progress.lock();
            *guard = ScanProgress {
                scan_id,
                phase: PHASE_WALK,
                discovered: 0,
                processed: 0,
                added: 0,
                updated: 0,
                removed: 0,
                failed: 0,
                elapsed_ms: 0,
                current_path: String::new(),
            };
        }

        let scanner = Arc::clone(&self);
        let spawned = std::thread::Builder::new()
            .name(format!("lmp-scan-{scan_id}"))
            .spawn(move || run_scan(scanner, scan_id, job));

        match spawned {
            Ok(_) => Ok(scan_id),
            Err(err) => {
                self.running.store(false, Ordering::SeqCst);
                Err(AppError::Internal(format!("无法启动扫描线程: {err}")))
            }
        }
    }

    /// 派发一个事件。
    fn emit(&self, event: ScanEvent) {
        let handler: &EmitterFn = self.emitter.as_ref();
        handler(event);
    }

    /// 按节流规则发一次进度事件。
    fn emit_progress(&self, started: Instant, force: bool) {
        let snapshot = {
            let mut guard = self.progress.lock();
            guard.elapsed_ms = elapsed_ms(started);
            guard.clone()
        };
        if force {
            *self.last_emit.lock() = Instant::now();
            self.emit(ScanEvent::Progress(snapshot));
            return;
        }
        let mut last = self.last_emit.lock();
        if last.elapsed() >= PROGRESS_INTERVAL {
            *last = Instant::now();
            drop(last);
            self.emit(ScanEvent::Progress(snapshot));
        }
    }

    /// 切换阶段并强制发一次进度。
    fn set_phase(&self, phase: u8, started: Instant) {
        {
            let mut guard = self.progress.lock();
            guard.phase = phase;
        }
        self.emit_progress(started, true);
    }

    /// 读取参与扫描的扩展名（来自 `supportedExtensions` 设置）。
    fn supported_extensions(&self) -> Vec<String> {
        let stored = self
            .db
            .read(|conn| settings_repo::get(conn, "supportedExtensions"))
            .ok()
            .flatten();

        if let Some(serde_json::Value::Array(items)) = stored {
            let list: Vec<String> = items
                .iter()
                .filter_map(|item| item.as_str())
                .map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase())
                .filter(|ext| !ext.is_empty())
                .collect();
            if !list.is_empty() {
                return list;
            }
        }

        walker::DEFAULT_EXTENSIONS
            .iter()
            .map(|ext| (*ext).to_string())
            .collect()
    }

    /// 给指定路径匹配所属音乐源（最长前缀匹配，大小写不敏感）。
    fn resolve_sources(&self, paths: &[PathBuf]) -> AppResult<Vec<(Option<i64>, PathBuf)>> {
        let sources = self.db.read(source_repo::all_ids_and_paths)?;
        let lowered: Vec<(i64, String)> = sources
            .into_iter()
            .map(|(id, path)| (id, path.to_lowercase()))
            .collect();

        let mut out = Vec::with_capacity(paths.len());
        for path in paths {
            let normalized = normalize_path(path).to_lowercase();
            let source_id = lowered
                .iter()
                .filter(|(_, root)| normalized.starts_with(root.as_str()))
                .max_by_key(|(_, root)| root.len())
                .map(|(id, _)| *id);
            out.push((source_id, path.clone()));
        }
        Ok(out)
    }

    /// 扫描主流程。
    ///
    /// 返回 `true` 表示"扫描成功且值得启动后台封面任务"；
    /// 没有音乐源 / 被取消时返回 `false`。
    fn execute(&self, scan_id: u64, job: &ScanJob, started: Instant) -> AppResult<bool> {
        let extensions = self.supported_extensions();

        let roots: Vec<(Option<i64>, PathBuf)> = match job {
            ScanJob::Full | ScanJob::Incremental => {
                let sources = self.db.read(source_repo::enabled_ids_and_paths)?;
                sources
                    .into_iter()
                    .map(|(id, path)| (Some(id), PathBuf::from(path)))
                    .collect()
            }
            ScanJob::Paths(paths) => self.resolve_sources(paths)?,
        };

        if roots.is_empty() {
            tracing::info!(scan_id, "没有可扫描的音乐源");
            return Ok(false);
        }

        // ---------- 1. WALK ----------
        self.set_phase(PHASE_WALK, started);
        let mut entries: Vec<(Option<i64>, FileEntry)> = Vec::new();
        let mut walk_failures: u64 = 0;
        for (source_id, root) in &roots {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            let mut local: Vec<(Option<i64>, FileEntry)> = Vec::new();
            let result = walker::walk(root, &extensions, |entry| {
                if self.cancel.load(Ordering::Relaxed) {
                    return false;
                }
                local.push((*source_id, entry));
                true
            });
            match result {
                Ok(_) => entries.extend(local),
                Err(err) => {
                    walk_failures += 1;
                    tracing::warn!(error = %err, root = %root.display(), "遍历音乐源失败");
                }
            }
            {
                let mut guard = self.progress.lock();
                guard.discovered = entries.len() as u64;
            }
            self.emit_progress(started, false);
        }

        let discovered = entries.len() as u64;
        {
            let mut guard = self.progress.lock();
            guard.discovered = discovered;
        }

        if self.cancel.load(Ordering::Relaxed) {
            tracing::info!(scan_id, "扫描已取消（遍历阶段）");
            return Ok(false);
        }

        // ---------- 2. INDEX（diff） ----------
        self.set_phase(PHASE_INDEX, started);
        let existing: HashMap<String, track_repo::ExistingTrack> = match job {
            ScanJob::Paths(_) if entries.len() <= PATH_LOOKUP_LIMIT => {
                let wanted: Vec<String> = entries
                    .iter()
                    .map(|(_, entry)| normalize_path(&entry.path))
                    .collect();
                self.db
                    .read(|conn| track_repo::existing_by_paths(conn, &wanted))?
            }
            _ => {
                let ids: Option<Vec<i64>> = match job {
                    ScanJob::Full | ScanJob::Incremental => {
                        Some(roots.iter().filter_map(|(id, _)| *id).collect::<Vec<i64>>())
                    }
                    ScanJob::Paths(_) => None,
                };
                self.db
                    .read(|conn| track_repo::existing_snapshot(conn, ids.as_deref()))?
            }
        };

        // ---------- 3. PARSE ----------
        self.set_phase(PHASE_PARSE, started);
        let force_parse = matches!(job, ScanJob::Full);
        let to_parse: Vec<(Option<i64>, FileEntry)> = entries
            .iter()
            .filter(|(_, entry)| {
                let key = normalize_path(&entry.path);
                match existing.get(&key) {
                    Some(known) => {
                        force_parse
                            || known.mtime != entry.mtime
                            || known.file_size != i64::try_from(entry.file_size).unwrap_or(i64::MAX)
                    }
                    None => true,
                }
            })
            .cloned()
            .collect();
        let parse_total = to_parse.len() as u64;

        let processed_counter = AtomicU64::new(0);
        let parsed: Vec<(FileEntry, AppResult<TrackRow>)> = to_parse
            .par_iter()
            .map(|(source_id, entry)| {
                let result = tagger::read_metadata(
                    &entry.path,
                    *source_id,
                    entry.file_size,
                    entry.mtime,
                    entry.ctime,
                );
                let done = processed_counter.fetch_add(1, Ordering::Relaxed) + 1;
                if done % 64 == 0 {
                    {
                        let mut guard = self.progress.lock();
                        guard.processed = done;
                        guard.current_path = entry.path.to_string_lossy().to_string();
                    }
                    self.emit_progress(started, false);
                }
                (entry.clone(), result)
            })
            .collect();

        // ---------- 4. WRITE ----------
        self.set_phase(PHASE_WRITE, started);
        let now = now_ms();
        let mut added_ids: Vec<i64> = Vec::new();
        let mut updated_ids: Vec<i64> = Vec::new();
        let mut failed: u64 = 0;
        let mut batch: Vec<TrackRow> = Vec::with_capacity(WRITE_BATCH);

        for (entry, result) in parsed {
            if self.cancel.load(Ordering::Relaxed) {
                break;
            }
            match result {
                Ok(row) => batch.push(row),
                Err(err) => {
                    failed += 1;
                    tracing::warn!(
                        error = %err,
                        path = %entry.path.display(),
                        "解析标签失败，已跳过"
                    );
                }
            }

            if batch.len() >= WRITE_BATCH {
                let rows = std::mem::take(&mut batch);
                let outcome = self
                    .db
                    .write_tx(move |tx| track_repo::upsert_batch(&**tx, &rows, now))?;
                added_ids.extend(outcome.added);
                updated_ids.extend(outcome.updated);
                {
                    let mut guard = self.progress.lock();
                    guard.added = added_ids.len() as u64;
                    guard.updated = updated_ids.len() as u64;
                    guard.failed = failed;
                }
                self.emit_progress(started, false);
            }
        }

        if !batch.is_empty() {
            let rows = std::mem::take(&mut batch);
            let outcome = self
                .db
                .write_tx(move |tx| track_repo::upsert_batch(&**tx, &rows, now))?;
            added_ids.extend(outcome.added);
            updated_ids.extend(outcome.updated);
        }

        // ---------- 5. REMOVED（只标记，不删除） ----------
        let cancelled = self.cancel.load(Ordering::Relaxed);
        let mut removed_ids: Vec<i64> = Vec::new();
        if walk_failures == 0 && !cancelled && matches!(job, ScanJob::Full | ScanJob::Incremental) {
            let walked: HashSet<String> = entries
                .iter()
                .map(|(_, entry)| normalize_path(&entry.path))
                .collect();
            let missing: Vec<i64> = existing
                .iter()
                .filter(|(path, _)| !walked.contains(*path))
                .map(|(_, known)| known.id)
                .collect();
            if !missing.is_empty() {
                removed_ids = missing.clone();
                self.db
                    .write_tx(move |tx| track_repo::set_status(&**tx, &missing, 1, now))?;
            }
        }

        // ---------- 6. 收尾 ----------
        {
            let mut guard = self.progress.lock();
            guard.processed = discovered.max(parse_total);
            guard.added = added_ids.len() as u64;
            guard.updated = updated_ids.len() as u64;
            guard.removed = removed_ids.len() as u64;
            guard.failed = failed;
            guard.current_path = String::new();
        }

        self.db.write(|conn| {
            album_repo::recount_all(conn)?;
            artist_repo::recount_all(conn)?;
            Ok(())
        })?;

        if matches!(job, ScanJob::Full | ScanJob::Incremental) {
            let ids: Vec<i64> = roots.iter().filter_map(|(id, _)| *id).collect();
            self.db.write_tx(move |tx| {
                for id in &ids {
                    source_repo::touch_scanned(&**tx, *id, now)?;
                }
                Ok(())
            })?;
        }

        self.db.optimize()?;

        self.emit(ScanEvent::LibraryChanged {
            added: added_ids.clone(),
            updated: updated_ids.clone(),
            removed: removed_ids.clone(),
        });
        self.emit_progress(started, true);

        tracing::info!(
            scan_id,
            discovered,
            parsed = parse_total,
            added = added_ids.len(),
            updated = updated_ids.len(),
            removed = removed_ids.len(),
            failed,
            elapsed_ms = elapsed_ms(started),
            "扫描完成"
        );
        Ok(true)
    }

    /// 后台封面提取（**在扫描完成之后**运行）。
    fn cover_task(&self, scan_id: u64, started: Instant) {
        tracing::info!(scan_id, "开始后台封面提取");
        self.set_phase(PHASE_COVER, started);

        let mut attempted_albums: HashSet<i64> = HashSet::new();
        let mut attempted_tracks: HashSet<i64> = HashSet::new();
        let mut budget: usize = MAX_COVER_ITEMS;

        // 专辑封面优先（专辑网格最需要）。
        loop {
            if budget == 0 || self.cancel.load(Ordering::Relaxed) {
                break;
            }
            let batch = match self
                .db
                .read(|conn| album_repo::ids_without_cover(conn, COVER_BATCH))
            {
                Ok(batch) => batch,
                Err(err) => {
                    tracing::warn!(error = %err, "读取待提取封面的专辑失败");
                    break;
                }
            };
            let pending: Vec<i64> = batch
                .into_iter()
                .filter(|id| !attempted_albums.contains(id))
                .collect();
            if pending.is_empty() {
                break;
            }

            for album_id in pending {
                if budget == 0 || self.cancel.load(Ordering::Relaxed) {
                    break;
                }
                budget = budget.saturating_sub(1);
                attempted_albums.insert(album_id);

                match self.covers.extract_for_album(&self.db, album_id) {
                    Ok(Some((key, source))) => {
                        let outcome = self.db.write(move |conn| {
                            album_repo::set_cover(conn, album_id, Some(key.as_str()), Some(source))
                        });
                        if let Err(err) = outcome {
                            tracing::warn!(error = %err, album_id, "写入专辑封面失败");
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, album_id, "提取专辑封面失败");
                    }
                }
                {
                    let mut guard = self.progress.lock();
                    guard.current_path = format!("album:{album_id}");
                }
                self.emit_progress(started, false);
            }
        }

        // 艺术家封面：从任一有封面的专辑借一张。
        let artist_sql = "UPDATE artist SET cover_key = (
                SELECT a.cover_key FROM album a
                 WHERE a.artist_id = artist.id AND a.cover_key IS NOT NULL
                 ORDER BY a.id LIMIT 1)
             WHERE cover_key IS NULL AND track_count > 0";
        if let Err(err) = self.db.write(move |conn| {
            conn.execute(artist_sql, [])?;
            Ok(())
        }) {
            tracing::warn!(error = %err, "回填艺术家封面失败");
        }

        // 曲目封面。
        loop {
            if budget == 0 || self.cancel.load(Ordering::Relaxed) {
                break;
            }
            let batch = match self
                .db
                .read(|conn| track_repo::ids_without_cover(conn, COVER_BATCH))
            {
                Ok(batch) => batch,
                Err(err) => {
                    tracing::warn!(error = %err, "读取待提取封面的曲目失败");
                    break;
                }
            };
            let pending: Vec<(i64, String)> = batch
                .into_iter()
                .filter(|(id, _)| !attempted_tracks.contains(id))
                .collect();
            if pending.is_empty() {
                break;
            }

            for (track_id, path) in pending {
                if budget == 0 || self.cancel.load(Ordering::Relaxed) {
                    break;
                }
                budget = budget.saturating_sub(1);
                attempted_tracks.insert(track_id);

                match self.covers.extract_for_track(Path::new(&path)) {
                    Ok(Some((key, source))) => {
                        let outcome = self.db.write(move |conn| {
                            track_repo::set_cover(conn, track_id, Some(key.as_str()), Some(source))
                        });
                        if let Err(err) = outcome {
                            tracing::warn!(error = %err, track_id, "写入曲目封面失败");
                        }
                    }
                    Ok(None) => {}
                    Err(err) => {
                        tracing::warn!(error = %err, track_id, "提取曲目封面失败");
                    }
                }
                {
                    let mut guard = self.progress.lock();
                    guard.current_path = path;
                }
                self.emit_progress(started, false);
            }
        }

        self.set_phase(PHASE_DONE, started);
        tracing::info!(scan_id, "后台封面提取结束");
    }
}

/// 扫描线程入口。
fn run_scan(scanner: Arc<Scanner>, scan_id: u64, job: ScanJob) {
    let started = Instant::now();
    let result = scanner.execute(scan_id, &job, started);
    if let Err(err) = &result {
        tracing::error!(error = %err, scan_id, "扫描失败");
    }

    scanner.set_phase(PHASE_DONE, started);
    scanner.running.store(false, Ordering::SeqCst);
    let snapshot = scanner.progress();
    scanner.emit(ScanEvent::Finished(snapshot));

    if matches!(result, Ok(true)) {
        let cover_scanner = Arc::clone(&scanner);
        let spawned = std::thread::Builder::new()
            .name("lmp-cover".to_string())
            .spawn(move || cover_scanner.cover_task(scan_id, started));
        if let Err(err) = spawned {
            tracing::warn!(error = %err, "无法启动封面后台任务");
        }
    }
}

/// 已经过的毫秒数。
fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn temp_scanner() -> (tempfile::TempDir, Arc<Scanner>, Arc<Mutex<Vec<ScanEvent>>>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("library.db")).unwrap();
        let covers = CoverStore::new(dir.path().join("covers"), 4 << 20).unwrap();
        let events: Arc<Mutex<Vec<ScanEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&events);
        let emitter: Arc<EmitterFn> = Arc::new(move |event| sink.lock().push(event));
        let scanner = Scanner::new(db, covers, emitter);
        (dir, scanner, events)
    }

    fn wait_idle(scanner: &Arc<Scanner>) {
        for _ in 0..400 {
            if !scanner.is_running() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("扫描没有在 10 秒内结束");
    }

    #[test]
    fn scan_with_no_sources_finishes_immediately() {
        let (_dir, scanner, events) = temp_scanner();
        let scan_id = Arc::clone(&scanner).start(ScanJob::Full).unwrap();
        assert!(scan_id >= 1);
        wait_idle(&scanner);

        let finished = events
            .lock()
            .iter()
            .any(|event| matches!(event, ScanEvent::Finished(_)));
        assert!(finished, "必须发出 Finished 事件");
        assert_eq!(scanner.progress().phase, PHASE_DONE);
    }

    #[test]
    fn concurrent_start_is_rejected() {
        let (_dir, scanner, _events) = temp_scanner();
        // 人为置位运行标志，模拟"已有扫描在跑"。
        scanner.running.store(true, Ordering::SeqCst);
        let err = Arc::clone(&scanner).start(ScanJob::Full).unwrap_err();
        assert_eq!(err.code(), "scan_in_progress");
        scanner.running.store(false, Ordering::SeqCst);
    }

    #[test]
    fn scan_ids_increase() {
        let (_dir, scanner, _events) = temp_scanner();
        let first = Arc::clone(&scanner).start(ScanJob::Full).unwrap();
        wait_idle(&scanner);
        let second = Arc::clone(&scanner).start(ScanJob::Incremental).unwrap();
        wait_idle(&scanner);
        assert!(second > first);
    }

    #[test]
    fn full_scan_on_unreadable_source_still_finishes() {
        let (dir, scanner, events) = temp_scanner();
        let db = Arc::clone(&scanner.db);
        let missing_path = dir
            .path()
            .join("does-not-exist")
            .to_string_lossy()
            .to_string();
        db.write_tx(move |tx| {
            source_repo::add(&**tx, &missing_path, 1)?;
            Ok(())
        })
        .unwrap();

        Arc::clone(&scanner).start(ScanJob::Full).unwrap();
        wait_idle(&scanner);

        let finished = events
            .lock()
            .iter()
            .any(|event| matches!(event, ScanEvent::Finished(_)));
        assert!(finished);
        assert_eq!(scanner.progress().discovered, 0);
    }

    #[test]
    fn paths_job_on_unsupported_files_adds_nothing() {
        let (dir, scanner, events) = temp_scanner();
        let file = dir.path().join("note.txt");
        std::fs::write(&file, b"x").unwrap();

        Arc::clone(&scanner)
            .start(ScanJob::Paths(vec![file]))
            .unwrap();
        wait_idle(&scanner);

        assert_eq!(scanner.progress().added, 0);
        let changed = events
            .lock()
            .iter()
            .any(|event| matches!(event, ScanEvent::LibraryChanged { .. }));
        assert!(changed, "无论是否新增都应发 LibraryChanged");
    }

    #[test]
    fn broken_audio_file_counts_as_failed() {
        let (dir, scanner, _events) = temp_scanner();
        let file = dir.path().join("broken.mp3");
        std::fs::write(&file, b"definitely not audio").unwrap();

        Arc::clone(&scanner)
            .start(ScanJob::Paths(vec![file]))
            .unwrap();
        wait_idle(&scanner);

        let progress = scanner.progress();
        assert_eq!(progress.discovered, 1);
        assert_eq!(progress.failed, 1);
        assert_eq!(progress.added, 0);
    }

    #[test]
    fn cancel_before_start_does_not_panic() {
        let (_dir, scanner, _events) = temp_scanner();
        scanner.cancel();
        Arc::clone(&scanner).start(ScanJob::Full).unwrap();
        wait_idle(&scanner);
        // 取消标志在 start 里被复位，扫描正常完成。
        assert!(!scanner.cancel.load(Ordering::Relaxed));
    }

    #[test]
    fn emitter_receives_progress_events() {
        let (_dir, scanner, events) = temp_scanner();
        let counter = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&counter);
        let extra: Arc<EmitterFn> = Arc::new(move |_event| {
            seen.fetch_add(1, Ordering::Relaxed);
        });
        // 额外验证：emitter 类型可被任意闭包构造并调用。
        let handler: &EmitterFn = extra.as_ref();
        handler(ScanEvent::Progress(scanner.progress()));

        Arc::clone(&scanner).start(ScanJob::Full).unwrap();
        wait_idle(&scanner);
        assert!(counter.load(Ordering::Relaxed) >= 1);
        assert!(!events.lock().is_empty());
    }

    #[test]
    fn supported_extensions_falls_back_to_defaults() {
        let (_dir, scanner, _events) = temp_scanner();
        let ext = scanner.supported_extensions();
        assert!(ext.contains(&"mp3".to_string()));
        assert!(ext.contains(&"flac".to_string()));
    }

    #[test]
    fn supported_extensions_reads_setting() {
        let (_dir, scanner, _events) = temp_scanner();
        let db = Arc::clone(&scanner.db);
        db.write_tx(|tx| {
            settings_repo::set(
                &**tx,
                "supportedExtensions",
                &serde_json::json!(["MP3", ".Flac"]),
                1,
            )?;
            Ok(())
        })
        .unwrap();
        let ext = scanner.supported_extensions();
        assert_eq!(ext, vec!["mp3".to_string(), "flac".to_string()]);
    }

    #[test]
    fn resolve_sources_matches_longest_prefix() {
        let (dir, scanner, _events) = temp_scanner();
        let db = Arc::clone(&scanner.db);
        let outer = dir.path().join("Music");
        let inner = outer.join("Rock");
        // 闭包是 `move` 的：先各克隆一份移进去，闭包外保留原值继续用。
        let outer_for_tx = outer.clone();
        let inner_for_tx = inner.clone();
        db.write_tx(move |tx| {
            source_repo::add(&**tx, &outer_for_tx.to_string_lossy(), 1)?;
            source_repo::add(&**tx, &inner_for_tx.to_string_lossy(), 1)?;
            Ok(())
        })
        .unwrap();

        let resolved = scanner.resolve_sources(&[inner.join("a.mp3")]).unwrap();
        assert_eq!(resolved.len(), 1);
        assert!(resolved[0].0.is_some());

        let unrelated = scanner
            .resolve_sources(&[PathBuf::from("z:\\nope\\a.mp3")])
            .unwrap();
        assert!(unrelated[0].0.is_none());
    }
}

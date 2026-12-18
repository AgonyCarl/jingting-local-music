//! 文件监控（架构 §3.3 `library/watcher.rs`、§6.5、§14.2 R13）。
//!
//! - `notify-debouncer-full` 500ms 去抖，合并重命名链、去掉「创建后又修改」的重复事件；
//! - 事件先落到 channel，由工作线程**合并 + 限流**（单批最多 [`MAX_BATCH`] 个路径，
//!   超出部分切批投递），避免超大目录树下的事件风暴；
//! - 临时文件（`~$*` / `*.tmp` / `*.part` / `*.crdownload`）直接丢弃。
//!
//! 本模块**不**直接写库：它只把 [`FsEvent`] 交给回调，由扫描器的
//! [`crate::library::scanner::ScanJob::Paths`] 统一处理。

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use notify_debouncer_full::notify::event::{EventKind, ModifyKind, RenameMode};
use notify_debouncer_full::notify::{Event, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{new_debouncer, DebounceEventResult, Debouncer, RecommendedCache};
use parking_lot::Mutex;

use crate::dto::{FsEvent, FsEventKind};
use crate::error::{AppError, AppResult};
use crate::library::walker;

/// 去抖窗口（架构 §14.2 R13：500ms）。
pub const DEBOUNCE_MS: u64 = 500;

/// 单批最多处理的路径数（架构 §14.2 R13：500）。
pub const MAX_BATCH: usize = 500;

/// 事件回调类型。
pub type EventHandler = dyn Fn(Vec<FsEvent>) + Send + Sync;

type WatcherDebouncer = Debouncer<RecommendedWatcher, RecommendedCache>;

/// 文件监控句柄。
pub struct Watcher {
    debouncer: Mutex<Option<WatcherDebouncer>>,
    watched: Mutex<BTreeSet<PathBuf>>,
}

impl Watcher {
    /// 启动监控线程。`handler` 在独立线程上被调用，收到的是**已合并、已分批**的事件。
    pub fn new(handler: Arc<EventHandler>) -> AppResult<Self> {
        let (tx, rx) = crossbeam_channel::unbounded::<Vec<FsEvent>>();

        let debouncer = new_debouncer(
            Duration::from_millis(DEBOUNCE_MS),
            None,
            move |result: DebounceEventResult| match result {
                Ok(events) => {
                    let raw: Vec<Event> = events
                        .into_iter()
                        .map(|debounced| debounced.event)
                        .collect();
                    let converted = convert(&raw);
                    if !converted.is_empty() {
                        let _ = tx.send(converted);
                    }
                }
                Err(errors) => {
                    for err in errors {
                        tracing::warn!(error = %err, "文件监控报告错误");
                    }
                }
            },
        )
        .map_err(|err| AppError::Internal(format!("无法启动文件监控: {err}")))?;

        std::thread::Builder::new()
            .name("lmp-watcher".to_string())
            .spawn(move || {
                while let Ok(first) = rx.recv() {
                    let mut pending = first;
                    // 尽量把 channel 里已经到达的批次合并进来，减少回调次数。
                    while pending.len() < MAX_BATCH {
                        match rx.try_recv() {
                            Ok(more) => pending.extend(more),
                            Err(_) => break,
                        }
                    }
                    for chunk in chunk_events(pending) {
                        let callback: &EventHandler = handler.as_ref();
                        callback(chunk);
                    }
                }
            })
            .map_err(|err| AppError::Internal(format!("无法启动监控线程: {err}")))?;

        Ok(Self {
            debouncer: Mutex::new(Some(debouncer)),
            watched: Mutex::new(BTreeSet::new()),
        })
    }

    /// 把监控目录集合同步为 `folders`（新增的加监控、消失的取消监控）。
    pub fn sync(&self, folders: &[PathBuf]) -> AppResult<()> {
        let mut debouncer_guard = self.debouncer.lock();
        let Some(debouncer) = debouncer_guard.as_mut() else {
            return Ok(());
        };

        let target: BTreeSet<PathBuf> = folders.iter().cloned().collect();
        let mut watched = self.watched.lock();

        for old in watched.iter() {
            if !target.contains(old) {
                if let Err(err) = debouncer.unwatch(old.as_path()) {
                    tracing::warn!(error = %err, path = %old.display(), "取消监控失败");
                }
            }
        }

        for new in target.iter() {
            if watched.contains(new) {
                continue;
            }
            debouncer
                .watch(new.as_path(), RecursiveMode::Recursive)
                .map_err(|err| {
                    AppError::Internal(format!("无法监控目录 {}: {err}", new.display()))
                })?;
        }

        *watched = target;
        Ok(())
    }

    /// 停止监控（幂等）。
    pub fn stop(&self) {
        if let Some(debouncer) = self.debouncer.lock().take() {
            debouncer.stop();
        }
        self.watched.lock().clear();
    }

    /// 当前监控的目录数。
    pub fn watched_len(&self) -> usize {
        self.watched.lock().len()
    }

    /// 是否仍在运行。
    pub fn is_running(&self) -> bool {
        self.debouncer.lock().is_some()
    }
}

/// 把 notify 事件转成 [`FsEvent`]，并过滤临时文件。
fn convert(events: &[Event]) -> Vec<FsEvent> {
    let mut out = Vec::new();
    for event in events {
        match event.kind {
            EventKind::Create(_) => push_all(&mut out, &event.paths, FsEventKind::Created),
            EventKind::Remove(_) => push_all(&mut out, &event.paths, FsEventKind::Removed),
            EventKind::Modify(ModifyKind::Name(mode)) => match mode {
                RenameMode::Both if event.paths.len() >= 2 => {
                    if !keep(&event.paths[1]) {
                        continue;
                    }
                    out.push(FsEvent {
                        kind: FsEventKind::Renamed,
                        path: event.paths[1].to_string_lossy().to_string(),
                        old_path: Some(event.paths[0].to_string_lossy().to_string()),
                    });
                }
                RenameMode::From => push_all(&mut out, &event.paths, FsEventKind::Removed),
                RenameMode::To => push_all(&mut out, &event.paths, FsEventKind::Created),
                _ => push_all(&mut out, &event.paths, FsEventKind::Modified),
            },
            EventKind::Modify(_) => push_all(&mut out, &event.paths, FsEventKind::Modified),
            _ => {}
        }
    }
    out
}

/// 把一个事件里的所有路径展开成 [`FsEvent`]。
fn push_all(out: &mut Vec<FsEvent>, paths: &[PathBuf], kind: FsEventKind) {
    for path in paths {
        if !keep(path) {
            continue;
        }
        out.push(FsEvent {
            kind,
            path: path.to_string_lossy().to_string(),
            old_path: None,
        });
    }
}

/// 过滤写入中的临时文件。
fn keep(path: &Path) -> bool {
    match path.file_name().and_then(|name| name.to_str()) {
        Some(name) => !walker::is_temp_file(name),
        None => false,
    }
}

/// 去重（同一路径只保留最后一次事件）并按 [`MAX_BATCH`] 分批。
fn chunk_events(events: Vec<FsEvent>) -> Vec<Vec<FsEvent>> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut deduped: Vec<FsEvent> = Vec::new();
    for event in events.into_iter().rev() {
        if seen.insert(event.path.clone()) {
            deduped.push(event);
        }
    }
    deduped.reverse();
    deduped
        .chunks(MAX_BATCH)
        .map(|chunk| chunk.to_vec())
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use notify_debouncer_full::notify::event::{AccessKind, CreateKind, DataChange, RemoveKind};

    /// 构造一个 notify 事件（`paths` 是公开字段，直接赋值）。
    fn event(kind: EventKind, paths: Vec<PathBuf>) -> Event {
        let mut event = Event::new(kind);
        event.paths = paths;
        event
    }

    #[test]
    fn converts_create_modify_remove() {
        let events = vec![
            event(
                EventKind::Create(CreateKind::File),
                vec![PathBuf::from("d:\\a.mp3")],
            ),
            event(
                EventKind::Modify(ModifyKind::Data(DataChange::Content)),
                vec![PathBuf::from("d:\\b.mp3")],
            ),
            event(
                EventKind::Remove(RemoveKind::File),
                vec![PathBuf::from("d:\\c.mp3")],
            ),
        ];
        let converted = convert(&events);
        assert_eq!(converted.len(), 3);
        assert_eq!(converted[0].kind, FsEventKind::Created);
        assert_eq!(converted[1].kind, FsEventKind::Modified);
        assert_eq!(converted[2].kind, FsEventKind::Removed);
        assert!(converted.iter().all(|e| e.old_path.is_none()));
    }

    #[test]
    fn converts_rename_both_into_single_event() {
        let events = vec![event(
            EventKind::Modify(ModifyKind::Name(RenameMode::Both)),
            vec![PathBuf::from("d:\\old.mp3"), PathBuf::from("d:\\new.mp3")],
        )];
        let converted = convert(&events);
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].kind, FsEventKind::Renamed);
        assert_eq!(converted[0].path, "d:\\new.mp3");
        assert_eq!(converted[0].old_path.as_deref(), Some("d:\\old.mp3"));
    }

    #[test]
    fn rename_from_and_to_map_to_remove_and_create() {
        let from = vec![event(
            EventKind::Modify(ModifyKind::Name(RenameMode::From)),
            vec![PathBuf::from("d:\\old.mp3")],
        )];
        assert_eq!(convert(&from)[0].kind, FsEventKind::Removed);

        let to = vec![event(
            EventKind::Modify(ModifyKind::Name(RenameMode::To)),
            vec![PathBuf::from("d:\\new.mp3")],
        )];
        assert_eq!(convert(&to)[0].kind, FsEventKind::Created);
    }

    #[test]
    fn temp_files_are_dropped() {
        let events = vec![event(
            EventKind::Create(CreateKind::File),
            vec![
                PathBuf::from("d:\\~$a.mp3"),
                PathBuf::from("d:\\b.mp3.tmp"),
                PathBuf::from("d:\\ok.mp3"),
            ],
        )];
        let converted = convert(&events);
        assert_eq!(converted.len(), 1);
        assert_eq!(converted[0].path, "d:\\ok.mp3");
    }

    #[test]
    fn access_and_other_events_are_ignored() {
        let events = vec![event(
            EventKind::Access(AccessKind::Read),
            vec![PathBuf::from("d:\\a.mp3")],
        )];
        assert!(convert(&events).is_empty());
    }

    #[test]
    fn chunk_events_dedupes_keeping_latest() {
        let events = vec![
            FsEvent {
                kind: FsEventKind::Created,
                path: "a".to_string(),
                old_path: None,
            },
            FsEvent {
                kind: FsEventKind::Modified,
                path: "a".to_string(),
                old_path: None,
            },
            FsEvent {
                kind: FsEventKind::Created,
                path: "b".to_string(),
                old_path: None,
            },
        ];
        let chunks = chunk_events(events);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].len(), 2);
        assert_eq!(chunks[0][0].path, "a");
        assert_eq!(
            chunks[0][0].kind,
            FsEventKind::Modified,
            "应保留最后一次事件"
        );
        assert_eq!(chunks[0][1].path, "b");
    }

    #[test]
    fn chunk_events_splits_at_max_batch() {
        let events: Vec<FsEvent> = (0..(MAX_BATCH + 10))
            .map(|i| FsEvent {
                kind: FsEventKind::Created,
                path: format!("p{i}"),
                old_path: None,
            })
            .collect();
        let chunks = chunk_events(events);
        assert_eq!(chunks.len(), 2);
        assert_eq!(chunks[0].len(), MAX_BATCH);
        assert_eq!(chunks[1].len(), 10);
    }

    #[test]
    fn keep_rejects_paths_without_file_name() {
        assert!(!keep(Path::new("")));
        assert!(keep(Path::new("d:\\a.mp3")));
        assert!(!keep(Path::new("d:\\a.mp3.part")));
    }

    #[test]
    fn watcher_starts_and_syncs_folders() {
        let dir = tempfile::tempdir().unwrap();
        let handler: Arc<EventHandler> = Arc::new(|_events| {});
        let watcher = Watcher::new(handler).unwrap();
        assert!(watcher.is_running());
        assert_eq!(watcher.watched_len(), 0);

        watcher.sync(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(watcher.watched_len(), 1);

        // 重复同步同一集合不应重复监控。
        watcher.sync(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(watcher.watched_len(), 1);

        watcher.sync(&[]).unwrap();
        assert_eq!(watcher.watched_len(), 0);

        watcher.stop();
        assert!(!watcher.is_running());
        // 停止后再 sync 是 no-op，不应 panic。
        watcher.sync(&[dir.path().to_path_buf()]).unwrap();
    }
}

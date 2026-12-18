//! 播放引擎主体（架构 §3.3 `audio/engine.rs`、§4.3 `PlaybackEngine`、§7 管线）。
//!
//! ## 线程模型（架构 §11.5）
//!
//! ```text
//! Tauri 命令线程
//!   │  play_track / seek / next / ...  （只改状态 + 投递 DecodeCmd，不阻塞）
//!   ▼
//! 解码线程（1 个，阻塞 IO）           250ms ticker 线程（1 个）
//!   │  Decoder::next_buffer()           │  广播 playback://position
//!   │  ring.push()  ← rtrb 无锁          │  消费 WorkerEvent（就绪 / 错误）
//!   ▼                                   │  轮询设备错误 / underrun / 播完
//! rtrb SPSC ring ─────────────► 音频回调线程（cpal，实时优先级）
//!                                  ring.pop() → DspChain → 设备
//! ```
//!
//! ## 架构红线 2：输出流全程常驻
//!
//! 引擎启动时打开一次输出流并 `play()`，**切歌 / seek / 暂停都不重建、不暂停流**。
//! 音频回调靠几个原子量决定行为：
//!
//! - `generation`：控制面每次换源自增，回调发现变化就 `discard_all()` +
//!   `DspChain::reset_state()` + 重新淡入（作废在途解码，**流不动**）；
//! - `active` / `paused`：为 false 时直接输出静音且不消费 ring；
//! - `dsp_seq` / `fade_seq`：参数与淡入淡出请求（纯算术，零分配）。
//!
//! ## 实时安全（红线 2）
//!
//! 音频回调内：**无锁、无 IO、无日志、无 panic、无堆分配**。
//! 所有状态通过 `Atomic*` 传递；`DspChain` 与 scratch 缓冲在开流时一次性分配。
//!
//! ## 换设备
//!
//! 只有用户显式调用 `set_output_device` 才会重建输出流（此时必须新建 ring 与
//! `DspChain`，因为 `RingConsumer` 不可共享）。新 ring 的生产端通过
//! [`DecodeCmd::Rebind`] 交给解码线程。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use crossbeam_channel::{bounded, Receiver, Sender, TryRecvError};
use parking_lot::{Mutex, MutexGuard};
use rusqlite::{params, OptionalExtension};
use tauri::{AppHandle, Emitter};

use crate::db::{history_repo, track_repo, Db};
use crate::dto::playback::{DeviceInfo, EqConfig, PlayMode, PlaybackSnapshot};
use crate::error::{AppError, AppResult};

use super::backend::{AudioBackend, OutputConfig, OutputStream};
use super::backend_cpal::CpalBackend;
use super::decoder::{open_decoder, Decoder, SeekMode};
use super::dsp::{DspChain, DspConfig, DEFAULT_TARGET_LUFS, MAX_CHANNELS, MAX_FRAMES_PER_CALL};
use super::position::PositionEstimator;
use super::queue::PlaybackQueue;
use super::ring::{self, RingConsumer, RingProducer};

/* ===================== 常量 ===================== */

/// `playback://state` 事件名（与前端 `src/types/ipc.ts` 的 `EVT` 对齐）。
pub const EVT_PLAYBACK_STATE: &str = "playback://state";
/// `playback://position` 事件名。
pub const EVT_PLAYBACK_POSITION: &str = "playback://position";
/// `playback://ended` 事件名。
pub const EVT_PLAYBACK_ENDED: &str = "playback://ended";
/// `playback://error` 事件名。
pub const EVT_PLAYBACK_ERROR: &str = "playback://error";

/// 位置事件周期（架构 §5.4：250ms 一次，仅播放中）。
pub const POSITION_TICK_MS: u64 = 250;

/// ring buffer 容量（秒）。架构 §8「ring buffer 固定 2 秒」。
pub const RING_SECONDS: u32 = 2;

/// 预读时长（秒）。架构 §6.2「预读 4 个 packet（约 100ms）后才放行」。
pub const PREBUFFER_SECONDS: u32 = 1;

/// 淡入 / 淡出时长（毫秒）。架构 §6.3「10ms 淡出 / 淡入替代硬切」。
pub const FADE_MS: u32 = 10;

/// 连续 underrun 多少次后上报 `audio_underrun`（架构 §7）。
pub const UNDERRUN_ERROR_THRESHOLD: u32 = 3;

/// 解码线程在 ring 满时的休眠间隔（毫秒）。
const RING_FULL_SLEEP_MS: u64 = 2;

/// 解码线程处理命令前的合并窗口（让「连续切歌 200 次」只开最后一个解码器）。
const COALESCE_SLEEP_MS: u64 = 4;

/// ring 剩余空间低于该值时解码线程让出 CPU。
const RING_LOW_WATERMARK: usize = 4096;

/* ===================== 事件 ===================== */

/// 引擎对外广播的事件（架构 §5.1 `PlaybackEvent`）。
#[derive(Clone, Debug)]
pub enum PlaybackEvent {
    /// 状态变化（切歌 / 播放 / 暂停 / 模式 / 音量 / 均衡器）。
    State(PlaybackSnapshot),
    /// 播放位置（250ms 一次，仅播放中）。
    Position {
        /// 源时间（毫秒）。
        position_ms: u64,
    },
    /// 曲目播完。
    TrackEnded {
        /// 曲目 id。
        track_id: i64,
    },
    /// 解码 / 设备错误。
    Error {
        /// 机器可读错误码。
        code: String,
        /// 面向用户的文案。
        message: String,
    },
    /// 输出设备变化（仅供内部监听者，前端不订阅）。
    DeviceChanged {
        /// 新设备 id；`None` 表示系统默认。
        device_id: Option<String>,
    },
}

/// 事件监听者（控制面线程调用，允许加锁）。
pub type PlaybackListener = Box<dyn Fn(&PlaybackEvent) + Send + Sync>;

/// `playback://position` 载荷。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PositionPayload {
    position_ms: u64,
}

/// `playback://ended` 载荷。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct EndedPayload {
    track_id: i64,
}

/// `playback://error` 载荷。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ErrorPayload {
    code: String,
    message: String,
}

/* ===================== 共享原子状态 ===================== */

/// 音频回调线程与控制面线程之间唯一的数据通道（全部无锁）。
#[derive(Debug)]
struct Shared {
    /// 换源代号。回调发现变化即作废在途音频。
    generation: AtomicU64,
    /// 回调已交给设备的帧数（`PositionEstimator` 用）。
    frames_written: Arc<AtomicU64>,
    /// 源采样率（Hz）。
    src_rate: AtomicU32,
    /// 源声道数。
    src_channels: AtomicU32,
    /// 是否有已就绪的数据源。
    active: AtomicBool,
    /// 是否处于暂停态。
    paused: AtomicBool,
    /// 音量（`f32::to_bits`）。
    volume_bits: AtomicU32,
    /// 是否静音。
    muted: AtomicBool,
    /// 曲目响度（`f32::to_bits`；`NaN` 表示未测量）。
    loudness_bits: AtomicU32,
    /// DSP 参数版本号（变化时回调重新 `reconfigure`）。
    dsp_seq: AtomicU64,
    /// 均衡器开关。
    eq_enabled: AtomicBool,
    /// 10 段均衡器增益（`f32::to_bits`）。
    eq_gains: [AtomicU32; 10],
    /// 变速倍率（`f32::to_bits`）。
    tempo_bits: AtomicU32,
    /// 是否启用响度归一化。
    normalize: AtomicBool,
    /// 目标响度（`f32::to_bits`）。
    target_lufs_bits: AtomicU32,
    /// 淡入淡出请求版本号。
    fade_seq: AtomicU64,
    /// 淡入淡出目标（`f32::to_bits`）。
    fade_target_bits: AtomicU32,
    /// 解码线程是否已读到 EOF。
    eof: AtomicBool,
    /// 回调是否已把 ring 抽干（EOF 之后置位）。
    drained: AtomicBool,
    /// 累计 underrun 次数。
    underrun_total: AtomicU64,
    /// 当前连续 underrun 次数。
    underrun_streak: AtomicU32,
}

/// 原子 `f32` 读取。
#[inline]
fn load_f32(a: &AtomicU32) -> f32 {
    f32::from_bits(a.load(Ordering::Relaxed))
}

/// 原子 `f32` 写入。
#[inline]
fn store_f32(a: &AtomicU32, v: f32) {
    a.store(v.to_bits(), Ordering::Relaxed);
}

impl Shared {
    /// 构造默认共享状态（静音、未激活、原速、关闭 EQ / 归一化）。
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            frames_written: Arc::new(AtomicU64::new(0)),
            src_rate: AtomicU32::new(48_000),
            src_channels: AtomicU32::new(2),
            active: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0_f32.to_bits()),
            muted: AtomicBool::new(false),
            loudness_bits: AtomicU32::new(f32::NAN.to_bits()),
            dsp_seq: AtomicU64::new(0),
            eq_enabled: AtomicBool::new(false),
            eq_gains: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            tempo_bits: AtomicU32::new(1.0_f32.to_bits()),
            normalize: AtomicBool::new(false),
            target_lufs_bits: AtomicU32::new(DEFAULT_TARGET_LUFS.to_bits()),
            fade_seq: AtomicU64::new(0),
            fade_target_bits: AtomicU32::new(1.0_f32.to_bits()),
            eof: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            underrun_total: AtomicU64::new(0),
            underrun_streak: AtomicU32::new(0),
        }
    }

    /// 读出当前 DSP 配置（回调线程用，纯原子读取，零分配）。
    fn dsp_config(&self, sample_rate: u32, channels: u16) -> DspConfig {
        let mut eq_gains = [0.0_f32; 10];
        for (slot, atom) in eq_gains.iter_mut().zip(self.eq_gains.iter()) {
            *slot = load_f32(atom);
        }
        DspConfig {
            sample_rate,
            channels,
            eq_enabled: self.eq_enabled.load(Ordering::Relaxed),
            eq_gains,
            tempo: load_f32(&self.tempo_bits),
            normalize: self.normalize.load(Ordering::Relaxed),
            target_lufs: load_f32(&self.target_lufs_bits),
        }
    }
}

/* ===================== 解码线程协议 ===================== */

/// 控制面投给解码线程的命令。
enum DecodeCmd {
    /// 换源：打开 `path` 并从 `start_ms` 开始解码。
    Load {
        /// 本次换源的代号。
        generation: u64,
        /// 音频文件路径。
        path: PathBuf,
        /// 起始位置（毫秒）。
        start_ms: u64,
        /// 曲目 id（仅用于日志）。
        track_id: i64,
    },
    /// 停止解码（不出声）。
    Stop,
    /// 换设备后重新绑定 ring 生产端。
    Rebind {
        /// 新的生产端。
        producer: RingProducer,
    },
    /// 退出解码线程。
    Shutdown,
}

/// 解码线程回报给控制面的事件。
enum WorkerEvent {
    /// 数据源已就绪（预读完成），可以出声。
    Ready {
        /// 代号。
        generation: u64,
        /// 曲目时长（毫秒，容器未提供时为 0）。
        duration_ms: u64,
        /// 实际 seek 落点（毫秒）。
        landed_ms: u64,
        /// 源采样率。
        sample_rate: u32,
        /// 源声道数。
        channels: u16,
    },
    /// 解码失败。
    Failed {
        /// 代号。
        generation: u64,
        /// 错误码。
        code: String,
        /// 错误文案。
        message: String,
    },
}

/* ===================== 控制面状态 ===================== */

/// 控制面状态（只在命令线程 / ticker 线程访问，用 `parking_lot::Mutex` 保护）。
#[derive(Debug)]
struct Ctrl {
    /// 当前曲目 id。
    track_id: Option<i64>,
    /// 当前曲目路径。
    path: Option<PathBuf>,
    /// 曲目时长（毫秒）。
    duration_ms: u64,
    /// 播放模式。
    mode: PlayMode,
    /// 均衡器配置。
    eq: EqConfig,
    /// 变速倍率。
    tempo: f32,
    /// 是否启用响度归一化。
    normalize: bool,
    /// 音量。
    volume: f32,
    /// 是否静音。
    muted: bool,
    /// 用户意图是否「在播放」。
    want_playing: bool,
    /// 当前曲目已计入播放历史。
    history_recorded: bool,
    /// 当前输出设备 id。
    device_id: Option<String>,
}

impl Default for Ctrl {
    fn default() -> Self {
        Self {
            track_id: None,
            path: None,
            duration_ms: 0,
            mode: PlayMode::Sequence,
            eq: EqConfig::default(),
            tempo: 1.0,
            normalize: false,
            volume: 1.0,
            muted: false,
            want_playing: false,
            history_recorded: false,
            device_id: None,
        }
    }
}

/* ===================== 引擎上下文 ===================== */

/// 构造引擎所需的外部依赖（架构 §4.3 `EngineCtx`）。
pub struct EngineCtx {
    /// 数据库句柄（取曲目路径 / 响度、写播放历史）。
    pub db: Arc<Db>,
    /// 应用句柄（发 `playback://*` 事件）；单测可传 `None`。
    pub handle: Option<AppHandle>,
}

impl EngineCtx {
    /// 构造上下文。
    pub fn new(db: Arc<Db>, handle: Option<AppHandle>) -> Self {
        Self { db, handle }
    }
}

impl std::fmt::Debug for EngineCtx {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineCtx")
            .field("has_handle", &self.handle.is_some())
            .finish()
    }
}

/* ===================== 引擎 ===================== */

/// 播放引擎。
pub struct PlaybackEngine {
    db: Arc<Db>,
    handle: Option<AppHandle>,
    backend: Arc<dyn AudioBackend>,
    shared: Arc<Shared>,
    ctrl: Mutex<Ctrl>,
    queue: Mutex<PlaybackQueue>,
    estimator: PositionEstimator,
    stream: Mutex<Option<Box<dyn OutputStream>>>,
    cmd_tx: Sender<DecodeCmd>,
    evt_rx: Receiver<WorkerEvent>,
    listeners: Mutex<Vec<PlaybackListener>>,
    shutdown: Arc<AtomicBool>,
}

impl std::fmt::Debug for PlaybackEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaybackEngine")
            .field("has_stream", &self.stream.lock().is_some())
            .field("ctrl", &*self.ctrl.lock())
            .finish()
    }
}

/// 取 `parking_lot::Mutex` 守卫（永不中毒）。
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock()
}

impl PlaybackEngine {
    /// 构造引擎并启动解码线程与 ticker 线程。
    ///
    /// **输出设备不可用时不会失败**：`stream` 为 `None`，播放类命令返回
    /// `audio_device` 错误，其余命令（队列 / 模式 / 均衡器）照常工作。
    /// 这样「没有声卡的机器 / CI」也能启动应用。
    pub fn new(ctx: EngineCtx) -> AppResult<Arc<Self>> {
        let backend: Arc<dyn AudioBackend> = Arc::new(CpalBackend::new());
        let shared = Arc::new(Shared::new());
        let estimator = PositionEstimator::new(Arc::clone(&shared.frames_written));

        let (cmd_tx, cmd_rx) = bounded::<DecodeCmd>(64);
        let (evt_tx, evt_rx) = bounded::<WorkerEvent>(64);

        let engine = Arc::new(Self {
            db: ctx.db,
            handle: ctx.handle,
            backend,
            shared: Arc::clone(&shared),
            ctrl: Mutex::new(Ctrl::default()),
            queue: Mutex::new(PlaybackQueue::new()),
            estimator,
            stream: Mutex::new(None),
            cmd_tx,
            evt_rx,
            listeners: Mutex::new(Vec::new()),
            shutdown: Arc::new(AtomicBool::new(false)),
        });

        // 首次开流（失败时降级为「无设备」）。
        engine.open_output(None);

        // 解码线程。
        {
            let worker_shared = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("lmp-decoder".to_string())
                .spawn(move || decoder_worker(cmd_rx, evt_tx, worker_shared))
                .map_err(|e| AppError::Internal(format!("无法启动解码线程：{e}")))?;
        }

        // 250ms ticker：位置事件 / worker 事件 / 设备错误 / underrun / 自动切歌。
        {
            let weak: Weak<PlaybackEngine> = Arc::downgrade(&engine);
            std::thread::Builder::new()
                .name("lmp-playback-ticker".to_string())
                .spawn(move || ticker_loop(weak))
                .map_err(|e| AppError::Internal(format!("无法启动播放 ticker 线程：{e}")))?;
        }

        Ok(engine)
    }

    /* ---------------- 监听者与事件 ---------------- */

    /// 订阅引擎事件（架构 §4.3 `subscribe`）。
    pub fn subscribe(&self, cb: PlaybackListener) {
        lock(&self.listeners).push(cb);
    }

    /// 广播事件：先给监听者，再发 Tauri 事件。
    fn emit(&self, event: PlaybackEvent) {
        {
            let listeners = lock(&self.listeners);
            for cb in listeners.iter() {
                cb(&event);
            }
        }
        let Some(handle) = self.handle.as_ref() else {
            return;
        };
        let result = match &event {
            PlaybackEvent::State(snapshot) => handle.emit(EVT_PLAYBACK_STATE, snapshot),
            PlaybackEvent::Position { position_ms } => handle.emit(
                EVT_PLAYBACK_POSITION,
                PositionPayload {
                    position_ms: *position_ms,
                },
            ),
            PlaybackEvent::TrackEnded { track_id } => handle.emit(
                EVT_PLAYBACK_ENDED,
                EndedPayload {
                    track_id: *track_id,
                },
            ),
            PlaybackEvent::Error { code, message } => handle.emit(
                EVT_PLAYBACK_ERROR,
                ErrorPayload {
                    code: code.clone(),
                    message: message.clone(),
                },
            ),
            PlaybackEvent::DeviceChanged { .. } => Ok(()),
        };
        if let Err(err) = result {
            tracing::debug!(error = %err, "发送 playback:// 事件失败");
        }
    }

    /// 广播当前状态快照。
    fn emit_state(&self) {
        self.emit(PlaybackEvent::State(self.snapshot()));
    }

    /* ---------------- 快照与只读访问 ---------------- */

    /// 当前播放状态快照（`get_playback_snapshot` 与 `playback://state` 共用）。
    pub fn snapshot(&self) -> PlaybackSnapshot {
        let ctrl = lock(&self.ctrl);
        let queue = lock(&self.queue);
        let playing = ctrl.want_playing
            && self.shared.active.load(Ordering::Acquire)
            && !self.shared.paused.load(Ordering::Acquire);
        PlaybackSnapshot {
            track_id: ctrl.track_id,
            position_ms: self.estimator.position_ms(),
            duration_ms: ctrl.duration_ms,
            playing,
            volume: ctrl.volume,
            muted: ctrl.muted,
            mode: ctrl.mode,
            queue_len: u32::try_from(queue.len()).unwrap_or(u32::MAX),
            queue_cursor: u32::try_from(queue.cursor()).unwrap_or(u32::MAX),
            tempo: ctrl.tempo,
            eq_enabled: ctrl.eq.enabled,
            normalize: ctrl.normalize,
        }
    }

    /// 队列全部曲目 id（副本）。
    pub fn queue_ids(&self) -> Vec<i64> {
        lock(&self.queue).ids().to_vec()
    }

    /// 队列当前游标。
    pub fn queue_cursor(&self) -> usize {
        lock(&self.queue).cursor()
    }

    /// 队列长度。
    pub fn queue_len(&self) -> usize {
        lock(&self.queue).len()
    }

    /// 队列当前播放模式。
    pub fn play_mode(&self) -> PlayMode {
        lock(&self.queue).mode()
    }

    /// 是否有可用输出流。
    pub fn has_output(&self) -> bool {
        lock(&self.stream).is_some()
    }

    /// 当前曲目 id。
    pub fn current_track_id(&self) -> Option<i64> {
        lock(&self.ctrl).track_id
    }

    /// 当前输出设备 id（`None` = 系统默认）。
    pub fn output_device_id(&self) -> Option<String> {
        lock(&self.ctrl).device_id.clone()
    }

    /// 累计 underrun 次数（诊断用）。
    pub fn underrun_count(&self) -> u64 {
        self.shared.underrun_total.load(Ordering::Relaxed)
    }

    /* ---------------- 播放控制 ---------------- */

    /// 播放指定曲目（架构 §4.3 `play_track`）。
    ///
    /// `queue_ids` 非空时先整体替换队列；`start_index` 指定替换后的游标。
    pub fn play_track(
        &self,
        track_id: i64,
        queue_ids: Option<Vec<i64>>,
        start_index: Option<u32>,
    ) -> AppResult<()> {
        if let Some(ids) = queue_ids {
            let start = start_index.unwrap_or(0) as usize;
            let mut queue = lock(&self.queue);
            queue.set(ids, start);
            // 队列里找不到目标曲目时，把游标钉到它上面。
            if queue.current_id() != Some(track_id) {
                if let Some(pos) = queue.ids().iter().position(|v| *v == track_id) {
                    queue.set_cursor(pos);
                }
            }
        }
        self.start_track(track_id, 0)
    }

    /// 播放队列中指定下标的曲目（不改变队列内容）。
    pub fn play_at(&self, index: usize) -> AppResult<()> {
        let track_id = {
            let mut queue = lock(&self.queue);
            let cursor = queue.set_cursor(index);
            queue.ids().get(cursor).copied()
        };
        match track_id {
            Some(id) => self.start_track(id, 0),
            None => Err(AppError::InvalidArgument("队列为空，无法播放".to_string())),
        }
    }

    /// 从 `position_ms` 起播放当前曲目。
    pub fn play_position(&self, position_ms: u64) -> AppResult<()> {
        let track_id = lock(&self.ctrl).track_id;
        match track_id {
            Some(id) => self.start_track(id, position_ms),
            None => Err(AppError::InvalidArgument(
                "当前没有正在播放的曲目".to_string(),
            )),
        }
    }

    /// 播放 / 暂停切换。
    pub fn play_pause(&self) -> AppResult<()> {
        let playing = self.shared.active.load(Ordering::Acquire)
            && !self.shared.paused.load(Ordering::Acquire);
        if playing {
            self.pause()
        } else {
            self.resume()
        }
    }

    /// 暂停（输出流不停，回调输出静音且不消费 ring —— 红线 2）。
    pub fn pause(&self) -> AppResult<()> {
        if lock(&self.ctrl).track_id.is_none() {
            return Ok(());
        }
        self.shared.paused.store(true, Ordering::Release);
        self.estimator.set_running(false);
        lock(&self.ctrl).want_playing = false;
        self.emit_state();
        Ok(())
    }

    /// 恢复播放。
    pub fn resume(&self) -> AppResult<()> {
        if lock(&self.ctrl).track_id.is_none() {
            return Ok(());
        }
        self.require_output()?;
        self.shared.paused.store(false, Ordering::Release);
        self.estimator.set_running(true);
        lock(&self.ctrl).want_playing = true;
        self.emit_state();
        Ok(())
    }

    /// 停止播放（清空数据源，队列保留）。
    pub fn stop(&self) -> AppResult<()> {
        self.bump_generation();
        self.shared.paused.store(false, Ordering::Release);
        self.estimator.set_running(false);
        self.estimator.reanchor(0);
        self.estimator.set_duration(0);
        let _ = self.cmd_tx.try_send(DecodeCmd::Stop);
        {
            let mut ctrl = lock(&self.ctrl);
            ctrl.track_id = None;
            ctrl.path = None;
            ctrl.duration_ms = 0;
            ctrl.want_playing = false;
            ctrl.history_recorded = false;
        }
        self.emit_state();
        Ok(())
    }

    /// 拖动进度（架构 §4.3 `seek`）。
    ///
    /// 流程：generation 自增（回调作废旧音频 + 10ms 淡入）→ 解码线程 seek +
    /// 预读 → 位置估算器重新锚定。**输出流不重建**（红线 2）。
    pub fn seek(&self, position_ms: u64) -> AppResult<()> {
        let (track_id, path, duration) = {
            let ctrl = lock(&self.ctrl);
            (ctrl.track_id, ctrl.path.clone(), ctrl.duration_ms)
        };
        let track_id = track_id
            .ok_or_else(|| AppError::InvalidArgument("当前没有正在播放的曲目".to_string()))?;
        let path = path.ok_or_else(|| AppError::InvalidArgument("当前曲目路径缺失".to_string()))?;
        self.require_output()?;

        let target = if duration > 0 {
            position_ms.min(duration)
        } else {
            position_ms
        };
        self.request_load(track_id, path, target, true);
        Ok(())
    }

    /// 下一首。
    pub fn next(&self) -> AppResult<()> {
        let index = lock(&self.queue).next_index();
        match index {
            Some(index) => self.play_at(index),
            // 顺序模式播完队尾：停止播放。
            None => self.stop(),
        }
    }

    /// 上一首（播放超过 3 秒时先回到本曲开头）。
    pub fn prev(&self) -> AppResult<()> {
        if self.estimator.is_running() && self.estimator.position_ms() > 3_000 {
            return self.seek(0);
        }
        let index = lock(&self.queue).prev_index();
        match index {
            Some(index) => self.play_at(index),
            None => self.seek(0),
        }
    }

    /* ---------------- 音量 / 模式 ---------------- */

    /// 设置音量（0.0 ~ 1.0，越界钳制）。
    pub fn set_volume(&self, volume: f32) -> AppResult<()> {
        let v = if volume.is_finite() {
            volume.clamp(0.0, 1.0)
        } else {
            0.0
        };
        store_f32(&self.shared.volume_bits, v);
        lock(&self.ctrl).volume = v;
        self.emit_state();
        Ok(())
    }

    /// 设置静音。
    pub fn set_muted(&self, muted: bool) -> AppResult<()> {
        self.shared.muted.store(muted, Ordering::Release);
        lock(&self.ctrl).muted = muted;
        self.emit_state();
        Ok(())
    }

    /// 设置播放模式。
    pub fn set_play_mode(&self, mode: PlayMode) -> AppResult<()> {
        lock(&self.queue).set_mode(mode);
        lock(&self.ctrl).mode = mode;
        self.emit_state();
        Ok(())
    }

    /* ---------------- 队列 ---------------- */

    /// 替换整个队列并定位游标。
    pub fn set_queue(&self, ids: Vec<i64>, start: usize) -> AppResult<()> {
        let cursor = lock(&self.queue).set(ids, start);
        tracing::debug!(cursor, "播放队列已替换");
        self.emit_state();
        Ok(())
    }

    /// 插入到当前曲目之后。
    pub fn enqueue_next(&self, ids: Vec<i64>) -> AppResult<()> {
        lock(&self.queue).enqueue_next(ids);
        self.emit_state();
        Ok(())
    }

    /// 追加到队尾。
    pub fn append_queue(&self, ids: Vec<i64>) -> AppResult<()> {
        lock(&self.queue).append(ids);
        self.emit_state();
        Ok(())
    }

    /// 移除队列中 `pos` 处的曲目。
    ///
    /// 移除的正好是当前曲目时，改为播放游标现在指向的曲目（队列空则停止）。
    pub fn remove_from_queue(&self, pos: usize) -> AppResult<()> {
        let (cursor, removed_current) = lock(&self.queue).remove(pos);
        if !removed_current {
            self.emit_state();
            return Ok(());
        }
        let next_id = {
            let queue = lock(&self.queue);
            queue.ids().get(cursor).copied()
        };
        match next_id {
            Some(id) => self.start_track(id, 0),
            None => self.stop(),
        }
    }

    /// 移动队列项（游标跟随当前曲目）。
    pub fn move_queue_item(&self, from: usize, to: usize) -> AppResult<()> {
        lock(&self.queue).move_item(from, to);
        self.emit_state();
        Ok(())
    }

    /// 清空队列并停止播放。
    pub fn clear_queue(&self) -> AppResult<()> {
        lock(&self.queue).clear();
        self.stop()
    }

    /* ---------------- DSP 参数 ---------------- */

    /// 设置 10 段均衡器。
    pub fn set_eq(&self, cfg: EqConfig) -> AppResult<()> {
        for (atom, gain) in self.shared.eq_gains.iter().zip(cfg.bands.iter()) {
            let g = if gain.is_finite() { *gain } else { 0.0 };
            store_f32(atom, g);
        }
        self.shared.eq_enabled.store(cfg.enabled, Ordering::Release);
        self.shared.dsp_seq.fetch_add(1, Ordering::AcqRel);
        lock(&self.ctrl).eq = cfg;
        self.emit_state();
        Ok(())
    }

    /// 设置变速倍率（0.5 ~ 2.0，越界钳制）。
    pub fn set_tempo(&self, tempo: f32) -> AppResult<()> {
        let t = if tempo.is_finite() && tempo > 0.0 {
            tempo.clamp(0.5, 2.0)
        } else {
            1.0
        };
        store_f32(&self.shared.tempo_bits, t);
        self.shared.dsp_seq.fetch_add(1, Ordering::AcqRel);
        self.estimator.set_tempo(t);
        lock(&self.ctrl).tempo = t;
        self.emit_state();
        Ok(())
    }

    /// 开关响度归一化。
    pub fn set_normalize(&self, enabled: bool) -> AppResult<()> {
        self.shared.normalize.store(enabled, Ordering::Release);
        self.shared.dsp_seq.fetch_add(1, Ordering::AcqRel);
        lock(&self.ctrl).normalize = enabled;
        self.emit_state();
        Ok(())
    }

    /// 设置当前曲目的响度（LUFS）。`None` 表示未测量（按 0dB 播放）。
    pub fn set_track_loudness(&self, lufs: Option<f32>) {
        let value = lufs.filter(|v| v.is_finite()).unwrap_or(f32::NAN);
        store_f32(&self.shared.loudness_bits, value);
    }

    /* ---------------- 设备 ---------------- */

    /// 列出可用输出设备。
    pub fn list_devices(&self) -> AppResult<Vec<DeviceInfo>> {
        self.backend.list_devices()
    }

    /// 切换输出设备（**这是唯一会重建输出流的路径**）。
    pub fn set_output_device(&self, device_id: Option<String>) -> AppResult<()> {
        let cfg = self.backend.preferred_config(device_id.as_deref())?;
        self.open_output(Some(cfg));

        if !self.has_output() {
            return Err(AppError::AudioDevice(
                "打开指定的音频输出设备失败".to_string(),
            ));
        }
        lock(&self.ctrl).device_id = device_id.clone();
        self.emit(PlaybackEvent::DeviceChanged { device_id });
        self.emit_state();

        // 设备换了：把当前曲目重新喂一遍（generation 自增会作废旧音频）。
        let (track_id, path, pos) = {
            let ctrl = lock(&self.ctrl);
            (
                ctrl.track_id,
                ctrl.path.clone(),
                self.estimator.position_ms(),
            )
        };
        if let (Some(id), Some(path)) = (track_id, path) {
            self.request_load(id, path, pos, true);
        }
        Ok(())
    }

    /* ---------------- 内部：换源 ---------------- */

    /// generation 自增：让解码线程与音频回调同时作废在途数据。
    fn bump_generation(&self) -> u64 {
        self.shared.active.store(false, Ordering::Release);
        self.shared.eof.store(false, Ordering::Release);
        self.shared.drained.store(false, Ordering::Release);
        self.shared.underrun_streak.store(0, Ordering::Release);
        self.shared.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    /// 没有输出流时给出统一错误。
    fn require_output(&self) -> AppResult<()> {
        if self.has_output() {
            Ok(())
        } else {
            Err(AppError::AudioDevice(
                "没有可用的音频输出设备，无法播放".to_string(),
            ))
        }
    }

    /// 加载并播放一首曲目。
    fn start_track(&self, track_id: i64, start_ms: u64) -> AppResult<()> {
        let track = self
            .db
            .read(|conn| track_repo::get(conn, track_id))?
            .ok_or_else(|| AppError::NotFound(format!("曲目 {track_id}")))?;
        if track.status != 0 {
            return Err(AppError::FileNotFound(track.path));
        }
        let path = PathBuf::from(&track.path);
        if !path.exists() {
            return Err(AppError::FileNotFound(track.path));
        }
        self.require_output()?;

        {
            let mut ctrl = lock(&self.ctrl);
            ctrl.track_id = Some(track_id);
            ctrl.path = Some(path.clone());
            ctrl.duration_ms = track.duration_ms;
            ctrl.want_playing = true;
            ctrl.history_recorded = false;
        }
        self.estimator.set_duration(track.duration_ms);
        self.shared.paused.store(false, Ordering::Release);
        self.request_load(track_id, path, start_ms, false);
        Ok(())
    }

    /// 投递换源命令（generation 自增 + 位置重新锚定 + 事件广播）。
    fn request_load(&self, track_id: i64, path: PathBuf, start_ms: u64, is_seek: bool) {
        // 响度归一化：读 DB 里的 integrated LUFS（架构 §7「响度归一化时机」）。
        // 未测量时按 0dB 播放，不阻塞出声。
        self.set_track_loudness(load_track_loudness(&self.db, track_id));

        let generation = self.bump_generation();
        self.estimator.set_running(false);
        self.estimator.reanchor(start_ms);

        if self
            .cmd_tx
            .try_send(DecodeCmd::Load {
                generation,
                path,
                start_ms,
                track_id,
            })
            .is_err()
        {
            tracing::warn!(track_id, "解码命令通道已满，丢弃本次换源请求");
            return;
        }

        if !is_seek {
            self.record_history(track_id);
        }
        self.emit_state();
    }

    /// 记录一次播放历史（失败只写日志，不影响播放）。
    fn record_history(&self, track_id: i64) {
        {
            let mut ctrl = lock(&self.ctrl);
            if ctrl.history_recorded {
                return;
            }
            ctrl.history_recorded = true;
        }
        let played_ms = i64::try_from(lock(&self.ctrl).duration_ms).unwrap_or(i64::MAX);
        let now = crate::library::now_ms();
        if let Err(err) = self
            .db
            .write(move |conn| history_repo::record(conn, track_id, played_ms, now))
        {
            tracing::warn!(error = %err, track_id, "写入播放历史失败");
        }
    }

    /* ---------------- 内部：开流 ---------------- */

    /// 探测系统默认输出设备的配置；失败时只写日志并返回 `None`。
    fn default_output_config(&self) -> Option<OutputConfig> {
        match self.backend.preferred_config(None) {
            Ok(cfg) => Some(cfg),
            Err(err) => {
                tracing::warn!(error = %err, "没有可用的音频输出设备，播放功能不可用");
                None
            }
        }
    }

    /// 打开（或重建）输出流。
    ///
    /// 失败时 `stream` 保持 `None`，引擎进入「无设备」降级模式。
    fn open_output(&self, cfg: Option<OutputConfig>) {
        let Some(cfg) = cfg.or_else(|| self.default_output_config()) else {
            *lock(&self.stream) = None;
            return;
        };

        let sample_rate = cfg.sample_rate.max(1);
        let channels = cfg.channels.max(1);
        let (producer, consumer) =
            ring::create(ring::capacity_for(RING_SECONDS, sample_rate, channels));

        let mut dsp = DspChain::new(self.shared.dsp_config(sample_rate, channels));
        dsp.fade_to(1.0, FADE_MS);

        let sink = build_sink(
            consumer,
            dsp,
            Arc::clone(&self.shared),
            sample_rate,
            channels,
        );

        match self.backend.open(cfg, sink) {
            Ok(stream) => {
                if let Err(err) = stream.play() {
                    tracing::warn!(error = %err, "启动输出流失败");
                    *lock(&self.stream) = None;
                    return;
                }
                *lock(&self.stream) = Some(stream);
                self.estimator.set_output_rate(sample_rate);
                self.shared.underrun_streak.store(0, Ordering::Release);

                // 把新 ring 的生产端交给解码线程。
                let _ = self.cmd_tx.try_send(DecodeCmd::Rebind { producer });
                tracing::info!(sample_rate, channels, "音频输出流已就绪（全程常驻）");
            }
            Err(err) => {
                tracing::warn!(error = %err, "打开音频输出流失败，播放功能不可用");
                *lock(&self.stream) = None;
            }
        }
    }

    /* ---------------- 内部：ticker 支持 ---------------- */

    /// 消费一条解码线程事件。
    fn handle_worker_event(&self, evt: WorkerEvent) {
        let current = self.shared.generation.load(Ordering::Acquire);
        match evt {
            WorkerEvent::Ready {
                generation,
                duration_ms,
                landed_ms,
                sample_rate,
                channels,
            } => {
                if generation != current {
                    return;
                }
                self.shared.src_rate.store(sample_rate, Ordering::Release);
                self.shared
                    .src_channels
                    .store(u32::from(channels), Ordering::Release);
                if duration_ms > 0 {
                    lock(&self.ctrl).duration_ms = duration_ms;
                    self.estimator.set_duration(duration_ms);
                }
                self.estimator.reanchor(landed_ms);
                self.shared.active.store(true, Ordering::Release);
                let paused = self.shared.paused.load(Ordering::Acquire);
                self.estimator.set_running(!paused);
                self.emit_state();
            }
            WorkerEvent::Failed {
                generation,
                code,
                message,
            } => {
                if generation != current {
                    return;
                }
                self.shared.active.store(false, Ordering::Release);
                self.estimator.set_running(false);
                self.emit(PlaybackEvent::Error { code, message });
                self.emit_state();
            }
        }
    }

    /// 曲目播完：发 `playback://ended` 后按模式切歌。
    fn on_track_ended(&self) {
        let track_id = {
            let mut ctrl = lock(&self.ctrl);
            ctrl.want_playing = false;
            ctrl.track_id
        };
        let Some(track_id) = track_id else {
            return;
        };
        self.shared.active.store(false, Ordering::Release);
        self.shared.eof.store(false, Ordering::Release);
        self.shared.drained.store(false, Ordering::Release);
        self.estimator.set_running(false);
        self.emit(PlaybackEvent::TrackEnded { track_id });

        let next = lock(&self.queue).next_index();
        match next {
            Some(index) => {
                if let Err(err) = self.play_at(index) {
                    tracing::warn!(error = %err, "自动切歌失败");
                }
            }
            None => {
                // 顺序模式播完队尾：停在结束位置。
                let duration = lock(&self.ctrl).duration_ms;
                self.estimator.reanchor(duration);
                self.emit_state();
            }
        }
    }

    /// 轮询设备错误（回调线程只投递，不写日志 —— 红线 2）。
    fn poll_device_errors(&self) {
        let message = {
            let stream = lock(&self.stream);
            match stream.as_ref() {
                Some(s) => s.take_error(),
                None => None,
            }
        };
        let Some(message) = message else {
            return;
        };
        self.emit(PlaybackEvent::Error {
            code: "audio_device".to_string(),
            message,
        });
    }

    /// 检查是否需要上报 underrun（越过阈值后只报一次）。
    fn poll_underrun(&self) {
        let streak = self.shared.underrun_streak.load(Ordering::Acquire);
        if streak < UNDERRUN_ERROR_THRESHOLD {
            return;
        }
        if self
            .shared
            .underrun_streak
            .compare_exchange(streak, streak + 1, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        self.emit(PlaybackEvent::Error {
            code: "audio_underrun".to_string(),
            message: "播放卡顿：音频缓冲区多次欠载".to_string(),
        });
    }

    /// EOF 且 ring 已抽干 → 触发「播完」。
    fn poll_drained(&self) {
        if !self.shared.eof.load(Ordering::Acquire)
            || !self.shared.drained.load(Ordering::Acquire)
            || !self.shared.active.load(Ordering::Acquire)
        {
            return;
        }
        self.on_track_ended();
    }
}

impl Drop for PlaybackEngine {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.cmd_tx.try_send(DecodeCmd::Shutdown);
    }
}

/* ===================== 音频回调 ===================== */

/// 构造音频回调闭包。
///
/// **实时安全**：无锁、无 IO、无日志、无 panic、无堆分配（红线 2）。
fn build_sink(
    mut consumer: RingConsumer,
    mut dsp: DspChain,
    shared: Arc<Shared>,
    device_rate: u32,
    device_channels: u16,
) -> Box<dyn FnMut(&mut [f32]) + Send> {
    let out_ch = usize::from(device_channels.max(1));
    let mut scratch: Vec<f32> = vec![0.0; MAX_FRAMES_PER_CALL * MAX_CHANNELS];
    let mut last_gen = shared.generation.load(Ordering::Acquire);
    let mut last_dsp_seq = u64::MAX;
    let mut last_fade_seq = shared.fade_seq.load(Ordering::Acquire);
    let mut last_src_rate = 0_u32;
    let mut last_loudness_bits = u32::MAX;

    Box::new(move |out: &mut [f32]| {
        if out.is_empty() {
            return;
        }

        // 1) generation 变化 → 作废在途音频（切歌 / seek），重新淡入。
        let gen = shared.generation.load(Ordering::Acquire);
        if gen != last_gen {
            last_gen = gen;
            consumer.discard_all();
            dsp.reset_state();
            dsp.fade_to(1.0, FADE_MS);
            shared.frames_written.store(0, Ordering::Release);
            shared.drained.store(false, Ordering::Release);
            last_src_rate = 0;
            last_dsp_seq = u64::MAX;
            last_loudness_bits = u32::MAX;
        }

        // 2) DSP 参数变化（EQ / 变速 / 归一化）→ 零分配 reconfigure。
        let dseq = shared.dsp_seq.load(Ordering::Acquire);
        if dseq != last_dsp_seq {
            last_dsp_seq = dseq;
            dsp.reconfigure(shared.dsp_config(device_rate, device_channels));
        }

        // 3) 源采样率变化 → 只调比率。
        let src_rate = shared.src_rate.load(Ordering::Relaxed);
        if src_rate != last_src_rate && src_rate > 0 {
            last_src_rate = src_rate;
            dsp.set_source_rate(src_rate);
        }

        // 4) 曲目响度变化 → 只算静态增益。
        let lb = shared.loudness_bits.load(Ordering::Relaxed);
        if lb != last_loudness_bits {
            last_loudness_bits = lb;
            let lufs = f32::from_bits(lb);
            dsp.set_track_loudness(if lufs.is_finite() { Some(lufs) } else { None });
        }

        // 5) 淡入淡出请求。
        let fseq = shared.fade_seq.load(Ordering::Acquire);
        if fseq != last_fade_seq {
            last_fade_seq = fseq;
            dsp.fade_to(load_f32(&shared.fade_target_bits), FADE_MS);
        }

        // 6) 没有就绪数据源 / 暂停 → 输出静音，不消费 ring。
        if !shared.active.load(Ordering::Acquire) || shared.paused.load(Ordering::Acquire) {
            for sample in out.iter_mut() {
                *sample = 0.0;
            }
            return;
        }

        // 7) 从 ring 取样本（不足则补零 = underrun）。
        let want = out.len().min(scratch.len());
        let got = consumer.pop_into(&mut scratch[..want]);
        if got < want {
            for sample in scratch[got..want].iter_mut() {
                *sample = 0.0;
            }
            shared.underrun_total.fetch_add(1, Ordering::Relaxed);
            shared.underrun_streak.fetch_add(1, Ordering::Relaxed);
            if got == 0 && shared.eof.load(Ordering::Acquire) {
                shared.drained.store(true, Ordering::Release);
            }
        } else {
            shared.underrun_streak.store(0, Ordering::Relaxed);
        }

        // 8) DSP 处理 → 输出缓冲。
        let src_channels = u16::try_from(shared.src_channels.load(Ordering::Relaxed))
            .unwrap_or(device_channels)
            .max(1);
        dsp.process(&scratch[..want], out, src_channels);

        // 9) 音量 / 静音（纯算术）。
        let volume = if shared.muted.load(Ordering::Relaxed) {
            0.0
        } else {
            load_f32(&shared.volume_bits)
        };
        if (volume - 1.0).abs() > 1e-6 {
            for sample in out.iter_mut() {
                *sample *= volume;
            }
        }

        // 10) 交给设备的帧数（供 PositionEstimator 使用）。
        let frames = (out.len() / out_ch) as u64;
        shared.frames_written.fetch_add(frames, Ordering::Release);
    })
}

/* ===================== 解码线程 ===================== */

/// 解码线程的可变状态（`Rebind` 会替换 ring 生产端）。
struct WorkerState {
    /// 当前 ring 的生产端；换设备时整体替换。
    producer: Option<RingProducer>,
    /// 可复用的解码器（同路径 seek 时不重开文件）。
    current: Option<(PathBuf, Box<dyn Decoder>)>,
}

/// 解码线程主循环。
fn decoder_worker(rx: Receiver<DecodeCmd>, evt_tx: Sender<WorkerEvent>, shared: Arc<Shared>) {
    let mut state = WorkerState {
        producer: None,
        current: None,
    };

    loop {
        let Ok(first) = rx.recv() else {
            return;
        };

        // 合并连续的 Load / Stop：连续切歌 200 次只解码最后一首。
        let mut pending = vec![first];
        std::thread::sleep(Duration::from_millis(COALESCE_SLEEP_MS));
        loop {
            match rx.try_recv() {
                Ok(cmd) => pending.push(cmd),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        let mut load: Option<(u64, PathBuf, u64, i64)> = None;
        let mut stop = false;
        for cmd in pending {
            match cmd {
                DecodeCmd::Load {
                    generation,
                    path,
                    start_ms,
                    track_id,
                } => {
                    load = Some((generation, path, start_ms, track_id));
                    stop = false;
                }
                DecodeCmd::Stop => {
                    load = None;
                    stop = true;
                }
                DecodeCmd::Rebind { producer } => {
                    state.producer = Some(producer);
                    state.current = None;
                }
                DecodeCmd::Shutdown => return,
            }
        }

        if stop {
            state.current = None;
            continue;
        }
        let Some((generation, path, start_ms, track_id)) = load else {
            continue;
        };
        if state.producer.is_none() {
            let _ = evt_tx.try_send(WorkerEvent::Failed {
                generation,
                code: "audio_device".to_string(),
                message: "没有可用的音频输出设备".to_string(),
            });
            continue;
        }

        state.current = decode_one(
            generation,
            &path,
            start_ms,
            track_id,
            state.current.take(),
            &mut state.producer,
            &shared,
            &evt_tx,
        );
    }
}

/// 解码一首曲目直到 EOF / 被抢占 / 出错。
///
/// 返回值是「可复用的解码器」（同路径时下次 seek 直接复用）。
#[allow(clippy::too_many_arguments)]
fn decode_one(
    generation: u64,
    path: &Path,
    start_ms: u64,
    track_id: i64,
    current: Option<(PathBuf, Box<dyn Decoder>)>,
    producer: &mut Option<RingProducer>,
    shared: &Arc<Shared>,
    evt_tx: &Sender<WorkerEvent>,
) -> Option<(PathBuf, Box<dyn Decoder>)> {
    let Some(producer) = producer.as_mut() else {
        return None;
    };

    // 同路径复用解码器（seek 只做 seek，不重开文件）。
    let reused = matches!(&current, Some((p, _)) if p.as_path() == path);
    let mut decoder: Box<dyn Decoder> = if reused {
        match current {
            Some((_, d)) => d,
            None => return None,
        }
    } else {
        match open_decoder(path) {
            Ok(d) => d,
            Err(err) => {
                let _ = evt_tx.try_send(WorkerEvent::Failed {
                    generation,
                    code: err.code().to_string(),
                    message: format!("{}（曲目 {track_id}）", err),
                });
                return None;
            }
        }
    };

    let props = decoder.props().clone();
    let duration_ms = props
        .duration
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(0))
        .unwrap_or(0);

    // seek：先 Accurate，失败回退 Coarse（架构 §8「seek 失败回退 Coarse」）。
    let landed_ms = if start_ms > 0 {
        let target = Duration::from_millis(start_ms);
        match decoder.seek(target, SeekMode::Accurate) {
            Ok(landed) => u64::try_from(landed.as_millis()).unwrap_or(start_ms),
            Err(_) => match decoder.seek(target, SeekMode::Coarse) {
                Ok(landed) => u64::try_from(landed.as_millis()).unwrap_or(start_ms),
                Err(err) => {
                    let _ = evt_tx.try_send(WorkerEvent::Failed {
                        generation,
                        code: err.code().to_string(),
                        message: format!("跳转失败：{err}"),
                    });
                    return Some((path.to_path_buf(), decoder));
                }
            },
        }
    } else {
        0
    };

    if shared.generation.load(Ordering::Acquire) != generation {
        return Some((path.to_path_buf(), decoder));
    }

    // 预读：填到阈值或 EOF 才放行（架构 §6.2）。
    let divisor = (RING_SECONDS / PREBUFFER_SECONDS.max(1)).max(1) as usize;
    let prebuffer = (producer.capacity() / divisor).max(1);
    let mut pushed = 0usize;
    let mut reached_eof = false;
    while pushed < prebuffer {
        if shared.generation.load(Ordering::Acquire) != generation {
            return Some((path.to_path_buf(), decoder));
        }
        match decoder.next_buffer() {
            Ok(Some(buf)) => {
                pushed += push_all(producer, &buf.samples, generation, shared);
            }
            Ok(None) => {
                reached_eof = true;
                break;
            }
            Err(err) => {
                let _ = evt_tx.try_send(WorkerEvent::Failed {
                    generation,
                    code: err.code().to_string(),
                    message: format!("解码失败：{err}"),
                });
                return Some((path.to_path_buf(), decoder));
            }
        }
    }

    if shared.generation.load(Ordering::Acquire) != generation {
        return Some((path.to_path_buf(), decoder));
    }

    shared.eof.store(false, Ordering::Release);
    shared.drained.store(false, Ordering::Release);
    let _ = evt_tx.try_send(WorkerEvent::Ready {
        generation,
        duration_ms,
        landed_ms,
        sample_rate: props.sample_rate.max(1),
        channels: props.channels.max(1),
    });

    if reached_eof {
        shared.eof.store(true, Ordering::Release);
        return Some((path.to_path_buf(), decoder));
    }

    // 主循环：解码 → ring。
    loop {
        if shared.generation.load(Ordering::Acquire) != generation {
            return Some((path.to_path_buf(), decoder));
        }
        if producer.is_abandoned() {
            return Some((path.to_path_buf(), decoder));
        }
        if producer.available() < RING_LOW_WATERMARK {
            std::thread::sleep(Duration::from_millis(RING_FULL_SLEEP_MS));
            continue;
        }
        match decoder.next_buffer() {
            Ok(Some(buf)) => {
                let written = push_all(producer, &buf.samples, generation, shared);
                if written == 0 && shared.generation.load(Ordering::Acquire) != generation {
                    return Some((path.to_path_buf(), decoder));
                }
            }
            Ok(None) => {
                shared.eof.store(true, Ordering::Release);
                return Some((path.to_path_buf(), decoder));
            }
            Err(err) => {
                shared.eof.store(true, Ordering::Release);
                let _ = evt_tx.try_send(WorkerEvent::Failed {
                    generation,
                    code: err.code().to_string(),
                    message: format!("解码失败：{err}"),
                });
                return Some((path.to_path_buf(), decoder));
            }
        }
    }
}

/// 把一块样本完整推入 ring（分批 + 让出 CPU），返回实际写入数。
///
/// 被 generation 抢占时提前返回。
fn push_all(
    producer: &mut RingProducer,
    samples: &[f32],
    generation: u64,
    shared: &Arc<Shared>,
) -> usize {
    let mut written = 0usize;
    let mut offset = 0usize;
    while offset < samples.len() {
        if shared.generation.load(Ordering::Acquire) != generation {
            return written;
        }
        if producer.is_abandoned() {
            return written;
        }
        let n = producer.push_slice(&samples[offset..]);
        written += n;
        offset += n;
        if offset < samples.len() {
            std::thread::sleep(Duration::from_millis(RING_FULL_SLEEP_MS));
        }
    }
    written
}

/* ===================== ticker 线程 ===================== */

/// 250ms ticker：位置事件 / worker 事件 / 设备错误 / underrun / 播完检测。
fn ticker_loop(weak: Weak<PlaybackEngine>) {
    loop {
        std::thread::sleep(Duration::from_millis(POSITION_TICK_MS));
        let Some(engine) = weak.upgrade() else {
            return;
        };
        if engine.shutdown.load(Ordering::Acquire) {
            return;
        }

        // 1) 解码线程事件（非阻塞全部消费）。
        loop {
            match engine.evt_rx.try_recv() {
                Ok(evt) => engine.handle_worker_event(evt),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }

        // 2) 设备错误 / underrun。
        engine.poll_device_errors();
        engine.poll_underrun();

        // 3) EOF 且 ring 抽干 → 播完。
        engine.poll_drained();

        // 4) 位置事件（仅播放中，架构 §5.4）。
        let playing = engine.shared.active.load(Ordering::Acquire)
            && !engine.shared.paused.load(Ordering::Acquire);
        if playing {
            engine.emit(PlaybackEvent::Position {
                position_ms: engine.estimator.position_ms(),
            });
        }
    }
}

/* ===================== 响度读写 ===================== */

/// 读取 `track.loudness_lufs`。
///
/// T02 的 `Track` DTO 未暴露该列，这里直接查列（复用 `Db::read`，不新增 repo）。
pub fn load_track_loudness(db: &Db, track_id: i64) -> Option<f32> {
    let result = db.read(|conn| {
        let value: Option<f64> = conn
            .query_row(
                "SELECT loudness_lufs FROM track WHERE id = ?1",
                params![track_id],
                |row| row.get::<_, Option<f64>>(0),
            )
            .optional()?
            .flatten();
        Ok(value)
    });
    match result {
        Ok(Some(v)) if v.is_finite() => Some(v as f32),
        _ => None,
    }
}

/// 回写 `track.loudness_lufs`。
pub fn store_track_loudness(db: &Db, track_id: i64, lufs: f32) {
    if !lufs.is_finite() {
        return;
    }
    let value = f64::from(lufs);
    if let Err(err) = db.write(move |conn| {
        conn.execute(
            "UPDATE track SET loudness_lufs = ?2 WHERE id = ?1",
            params![track_id, value],
        )?;
        Ok(())
    }) {
        tracing::warn!(error = %err, track_id, "回写曲目响度失败");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 构造一个纯内存的 `Db`（临时文件，迁移由 `Db::open` 完成）。
    fn temp_db() -> (tempfile::TempDir, Arc<Db>) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("test.db")).unwrap();
        (dir, db)
    }

    fn chain() -> DspChain {
        let mut dsp = DspChain::new(DspConfig {
            sample_rate: 48_000,
            channels: 2,
            ..DspConfig::default()
        });
        dsp.fade_to(1.0, 1);
        dsp
    }

    #[test]
    fn event_names_match_frontend_contract() {
        assert_eq!(EVT_PLAYBACK_STATE, "playback://state");
        assert_eq!(EVT_PLAYBACK_POSITION, "playback://position");
        assert_eq!(EVT_PLAYBACK_ENDED, "playback://ended");
        assert_eq!(EVT_PLAYBACK_ERROR, "playback://error");
    }

    #[test]
    fn position_payload_is_camel_case() {
        let json = serde_json::to_value(PositionPayload { position_ms: 42 }).unwrap();
        assert_eq!(json["positionMs"], 42);
    }

    #[test]
    fn ended_payload_is_camel_case() {
        let json = serde_json::to_value(EndedPayload { track_id: 7 }).unwrap();
        assert_eq!(json["trackId"], 7);
    }

    #[test]
    fn error_payload_has_code_and_message() {
        let json = serde_json::to_value(ErrorPayload {
            code: "decode".to_string(),
            message: "坏了".to_string(),
        })
        .unwrap();
        assert_eq!(json["code"], "decode");
        assert_eq!(json["message"], "坏了");
    }

    #[test]
    fn atomic_f32_roundtrip() {
        let a = AtomicU32::new(0);
        store_f32(&a, -0.25);
        assert_eq!(load_f32(&a), -0.25);
        store_f32(&a, f32::NAN);
        assert!(load_f32(&a).is_nan());
    }

    #[test]
    fn shared_defaults_are_sane() {
        let s = Shared::new();
        assert_eq!(load_f32(&s.volume_bits), 1.0);
        assert_eq!(load_f32(&s.tempo_bits), 1.0);
        assert!(!s.active.load(Ordering::Acquire));
        assert!(!s.paused.load(Ordering::Acquire));
        assert!(!s.muted.load(Ordering::Acquire));
        assert!(load_f32(&s.loudness_bits).is_nan());
        assert_eq!(load_f32(&s.target_lufs_bits), DEFAULT_TARGET_LUFS);
    }

    #[test]
    fn dsp_config_reads_atomics() {
        let s = Shared::new();
        s.eq_enabled.store(true, Ordering::Release);
        store_f32(&s.eq_gains[5], 6.0);
        store_f32(&s.tempo_bits, 1.5);
        s.normalize.store(true, Ordering::Release);
        let cfg = s.dsp_config(48_000, 2);
        assert!(cfg.eq_enabled);
        assert_eq!(cfg.eq_gains[5], 6.0);
        assert_eq!(cfg.tempo, 1.5);
        assert!(cfg.normalize);
        assert_eq!(cfg.sample_rate, 48_000);
        assert_eq!(cfg.channels, 2);
    }

    #[test]
    fn sink_outputs_silence_without_active_source() {
        let (producer, consumer) = ring::create(4096);
        drop(producer);
        let shared = Arc::new(Shared::new());
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);
        let mut out = vec![1.0_f32; 64];
        sink(&mut out);
        assert!(out.iter().all(|v| *v == 0.0), "未激活时应输出静音");
    }

    #[test]
    fn sink_outputs_silence_when_paused() {
        let (mut producer, consumer) = ring::create(4096);
        assert_eq!(producer.push_slice(&[0.5; 512]), 512);
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.paused.store(true, Ordering::Release);
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);
        let mut out = vec![1.0_f32; 64];
        sink(&mut out);
        assert!(out.iter().all(|v| *v == 0.0), "暂停时应输出静音");
    }

    #[test]
    fn sink_consumes_ring_and_counts_frames() {
        let (mut producer, consumer) = ring::create(16_384);
        assert_eq!(producer.push_slice(&[0.25; 2048]), 2048);
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(48_000, Ordering::Release);
        shared.src_channels.store(2, Ordering::Release);
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);
        let mut out = vec![0.0_f32; 512];
        sink(&mut out);
        assert!(out.iter().any(|v| v.abs() > 0.0), "应有音频输出");
        assert_eq!(shared.frames_written.load(Ordering::Acquire), 256);
    }

    #[test]
    fn sink_mutes_output() {
        let (mut producer, consumer) = ring::create(16_384);
        assert_eq!(producer.push_slice(&[0.5; 2048]), 2048);
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(48_000, Ordering::Release);
        shared.src_channels.store(2, Ordering::Release);
        shared.muted.store(true, Ordering::Release);
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);
        let mut out = vec![0.0_f32; 512];
        sink(&mut out);
        assert!(out.iter().all(|v| v.abs() < 1e-6), "静音时应无输出");
    }

    #[test]
    fn sink_applies_volume() {
        fn render(volume: f32) -> Vec<f32> {
            let (mut producer, consumer) = ring::create(16_384);
            assert_eq!(producer.push_slice(&[0.5; 4096]), 4096);
            let shared = Arc::new(Shared::new());
            shared.active.store(true, Ordering::Release);
            shared.src_rate.store(48_000, Ordering::Release);
            shared.src_channels.store(2, Ordering::Release);
            store_f32(&shared.volume_bits, volume);
            let mut sink = build_sink(consumer, chain(), shared, 48_000, 2);
            let mut out = vec![0.0_f32; 2048];
            sink(&mut out);
            out
        }

        let full = render(1.0);
        let halved = render(0.5);
        let peak_full = full.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        let peak_half = halved.iter().fold(0.0_f32, |a, b| a.max(b.abs()));
        assert!(peak_full > 0.0, "原音量应有输出");
        assert!(
            peak_half < peak_full * 0.75,
            "0.5 音量应明显更小：{peak_half} vs {peak_full}"
        );
    }

    #[test]
    fn generation_change_resets_frame_counter() {
        let (mut producer, consumer) = ring::create(16_384);
        assert_eq!(producer.push_slice(&[0.9; 4096]), 4096);
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(48_000, Ordering::Release);
        shared.src_channels.store(2, Ordering::Release);
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);

        let mut out = vec![0.0_f32; 256];
        sink(&mut out);
        assert_eq!(shared.frames_written.load(Ordering::Acquire), 128);

        // 换源：generation 自增 + 旧音频作废
        shared.generation.fetch_add(1, Ordering::AcqRel);
        let mut out2 = vec![0.0_f32; 256];
        sink(&mut out2);
        assert_eq!(
            shared.frames_written.load(Ordering::Acquire),
            128,
            "generation 切换应把帧计数归零后重新累加"
        );
    }

    #[test]
    fn underrun_is_counted_and_marks_drained_on_eof() {
        let (producer, consumer) = ring::create(1024);
        drop(producer);
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(48_000, Ordering::Release);
        shared.src_channels.store(2, Ordering::Release);
        shared.eof.store(true, Ordering::Release);
        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), 48_000, 2);
        let mut out = vec![0.0_f32; 128];
        sink(&mut out);
        assert!(shared.underrun_total.load(Ordering::Acquire) >= 1);
        assert!(
            shared.drained.load(Ordering::Acquire),
            "EOF 且 ring 为空时应标记 drained"
        );
    }

    #[test]
    fn empty_output_buffer_is_handled() {
        let (producer, consumer) = ring::create(1024);
        drop(producer);
        let shared = Arc::new(Shared::new());
        let mut sink = build_sink(consumer, chain(), shared, 48_000, 2);
        let mut out: Vec<f32> = Vec::new();
        sink(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn push_all_writes_everything() {
        let (mut producer, _consumer) = ring::create(8192);
        let shared = Arc::new(Shared::new());
        let gen = shared.generation.load(Ordering::Acquire);
        let data = vec![0.1_f32; 1000];
        assert_eq!(push_all(&mut producer, &data, gen, &shared), 1000);
    }

    #[test]
    fn push_all_stops_on_generation_change() {
        let (mut producer, _consumer) = ring::create(1 << 20);
        let shared = Arc::new(Shared::new());
        let data = vec![0.1_f32; 4096];
        // 用一个已经过期的 generation：第一次检查就返回
        let stale = shared.generation.load(Ordering::Acquire) + 1;
        assert_eq!(push_all(&mut producer, &data, stale, &shared), 0);
    }

    #[test]
    fn ctrl_default_is_idle() {
        let c = Ctrl::default();
        assert!(c.track_id.is_none());
        assert!(c.path.is_none());
        assert_eq!(c.duration_ms, 0);
        assert_eq!(c.mode, PlayMode::Sequence);
        assert_eq!(c.volume, 1.0);
        assert!(!c.muted);
        assert!(!c.want_playing);
        assert!(!c.normalize);
        assert_eq!(c.tempo, 1.0);
    }

    #[test]
    fn engine_ctx_debug_does_not_leak_handle() {
        let (_dir, db) = temp_db();
        let ctx = EngineCtx::new(db, None);
        let text = format!("{ctx:?}");
        assert!(text.contains("EngineCtx"));
        assert!(text.contains("has_handle"));
    }

    #[test]
    fn loudness_roundtrip_through_db() {
        let (_dir, db) = temp_db();
        assert_eq!(load_track_loudness(&db, 1), None, "不存在的曲目返回 None");
        store_track_loudness(&db, 1, f32::NAN);
        assert_eq!(load_track_loudness(&db, 1), None, "非有限值不应回写");
    }
}

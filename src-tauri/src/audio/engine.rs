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

use super::backend::{AudioBackend, AudioSink, OutputConfig, OutputStream};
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
    /// DSP 链累计丢弃的样本数（诊断用；回调线程只写，控制面只读）。
    dsp_dropped: AtomicU64,
    /* ---- 以下 7 个是纯诊断量：回调线程只 `store`，ticker 每 250ms 读出来打日志 ---- */
    /// 诊断：回调侧重采样器当前是否生效（源率 ≠ 设备率）。
    diag_resample_active: AtomicBool,
    /// 诊断：回调侧重采样器的输入（源）采样率。
    diag_resampler_in_rate: AtomicU32,
    /// 诊断：回调侧重采样器的输出（设备）采样率。
    diag_resampler_out_rate: AtomicU32,
    /// 诊断：重采样器内部尚未消费的样本数。
    diag_pending_samples: AtomicU32,
    /// 诊断：ring 中当前可读的样本数。
    diag_ring_available: AtomicU32,
    /// 诊断：DSP 输出积压缓冲里尚未消费的样本数。
    diag_outbox_backlog: AtomicU32,
    /// 诊断：rubato 下一次处理**实际**需要的输入帧数。
    ///
    /// **这是唯一能暴露「外部 `in_rate` 与 rubato 内部比率脱节」的指标**：
    /// `diag_resampler_in_rate` 读的是我们自己的字段，rubato 内部比率被复位
    /// 成 1.0 时它照样返回 44100，看起来一切正常；而这个值由 rubato 按**内部**
    /// `resample_ratio` 算出，44.1k→48k 约 941、1:1 直通为 1024。
    diag_next_input_frames: AtomicU32,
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
            dsp_dropped: AtomicU64::new(0),
            diag_resample_active: AtomicBool::new(false),
            diag_resampler_in_rate: AtomicU32::new(0),
            diag_resampler_out_rate: AtomicU32::new(0),
            diag_pending_samples: AtomicU32::new(0),
            diag_ring_available: AtomicU32::new(0),
            diag_outbox_backlog: AtomicU32::new(0),
            diag_next_input_frames: AtomicU32::new(0),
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

    /// DSP 链累计丢弃的样本数（诊断用，正常应恒为 0）。
    pub fn dsp_dropped_samples(&self) -> u64 {
        self.shared.dsp_dropped.load(Ordering::Relaxed)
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
    ///
    /// 同时把 `src_rate` / `src_channels` 置 0：在解码线程写入新曲目的真实值之前
    /// （`decode_one` 在发 `Ready` 之前才写），回调读到的必须是「未知」而不是
    /// 上一首的参数。回调侧对 0 值有兜底（按设备参数处理），且 `active` 此时为
    /// false、回调在输出静音后直接 return，因此不会改变任何可闻行为——
    /// 只是消除了「换源瞬间回调拿上一首采样率跑最多 250ms」的窗口。
    fn bump_generation(&self) -> u64 {
        self.shared.active.store(false, Ordering::Release);
        self.shared.eof.store(false, Ordering::Release);
        self.shared.drained.store(false, Ordering::Release);
        self.shared.underrun_streak.store(0, Ordering::Release);
        self.shared.src_rate.store(0, Ordering::Release);
        self.shared.src_channels.store(0, Ordering::Release);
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
        tracing::info!(
            generation,
            track_id,
            start_ms,
            is_seek,
            path = %path.display(),
            "换源"
        );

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
                // 解码线程已在发 Ready **之前**写过这两个原子量（避免 250ms 窗口
                // 内回调用旧采样率）；这里再写一次是幂等的，只为兜底。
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

        let (next, mode) = {
            let queue = lock(&self.queue);
            (queue.next_index(), queue.mode())
        };
        tracing::info!(track_id, mode = ?mode, next = ?next, "曲目播完");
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

    /// 把回调线程写下的诊断原子量读出来打一条 `debug` 日志（每 250ms 一次）。
    ///
    /// 回调内**只允许 `store`**（红线 2：零分配 / 零锁 / 零日志），所以真正的
    /// 日志落在这里。用于排查「重采样比率未生效」「输出积压」这类只靠听感
    /// 很难定位的问题。
    ///
    /// **刻意不做 `!active` 早退**：换源瞬间 `active` 为 false，而那恰恰是最
    /// 需要看的时刻（重采样比率有没有被重新施加）。早退会让诊断日志在换源
    /// 期间完全静默。
    ///
    /// 日志级别是 `debug`，默认（`LMP_LOG=info`）不输出；排查时用
    /// `LMP_LOG=debug` 打开。开启后每 250ms 一行，属于诊断模式的可接受开销。
    fn poll_diagnostics(&self) {
        tracing::debug!(
            active = self.shared.active.load(Ordering::Acquire),
            paused = self.shared.paused.load(Ordering::Acquire),
            generation = self.shared.generation.load(Ordering::Acquire),
            src_rate = self.shared.src_rate.load(Ordering::Relaxed),
            src_channels = self.shared.src_channels.load(Ordering::Relaxed),
            resample_active = self.shared.diag_resample_active.load(Ordering::Relaxed),
            resampler_in_rate = self.shared.diag_resampler_in_rate.load(Ordering::Relaxed),
            resampler_out_rate = self.shared.diag_resampler_out_rate.load(Ordering::Relaxed),
            next_input_frames = self.shared.diag_next_input_frames.load(Ordering::Relaxed),
            pending_samples = self.shared.diag_pending_samples.load(Ordering::Relaxed),
            ring_available = self.shared.diag_ring_available.load(Ordering::Relaxed),
            outbox_backlog = self.shared.diag_outbox_backlog.load(Ordering::Relaxed),
            dsp_dropped = self.shared.dsp_dropped.load(Ordering::Relaxed),
            "音频管线诊断"
        );
    }
}

impl Drop for PlaybackEngine {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        let _ = self.cmd_tx.try_send(DecodeCmd::Shutdown);
    }
}

/* ===================== 音频回调 ===================== */

/// 计算「每输出 1 个设备帧，需要向 ring 索取多少**源**帧」。
///
/// 这是修复「变速」的核心：ring 里存的是**源采样率 / 源声道**的样本，
/// 而 `out` 是 cpal 按**设备采样率**给的缓冲。修复前回调直接
/// `want = out.len()`，等于每秒从 ring 抽走 `dev_rate` 帧源样本，
/// 而源文件每秒只有 `src_rate` 帧内容，于是 44.1k 源在 48k 设备上
/// 被 1.0884 倍速消费（音高不变、速度偏快）。换算后：
///
/// ```text
/// 源帧数 = 设备帧数 × (src_rate / dev_rate) × tempo
/// ```
///
/// - `tempo`：DSP 真正启用变速器时的播放倍率（倍速 = 源消耗更快）；
/// - 任何非法输入（0 / NaN / 无穷）都兜底为 1.0，**绝不 panic**。
#[inline]
fn source_frames_per_device_frame(src_rate: u32, dev_rate: u32, tempo: f32) -> f64 {
    if src_rate == 0 || dev_rate == 0 {
        return 1.0;
    }
    let t = if tempo.is_finite() && tempo > 0.0 {
        f64::from(tempo)
    } else {
        1.0
    };
    let ratio = (f64::from(src_rate) / f64::from(dev_rate)) * t;
    if ratio.is_finite() && ratio > 0.0 {
        ratio.clamp(1.0 / 64.0, 64.0)
    } else {
        1.0
    }
}

/// 按小数累加器把「本次回调要输出多少设备帧」换算成「要向 ring 索取多少源帧」。
///
/// 直接 `floor(out_frames * ratio)` 会丢掉小数部分：512 帧回调 × 0.91875
/// 每回调少 0.4 帧，一万次回调就少 4000 帧（听感上是持续掉帧）。
/// 用累加器把小数欠账带到下一次回调，长期总量严格等于 `out_frames × ratio`。
///
/// - `max_frames`：单次索取上限（受预分配 scratch 限制），超限时丢弃欠账，
///   避免异常参数把后续回调全部饿死；
/// - 任何非有限 / 非正输入都兜底为 0，**绝不 panic**。
#[inline]
fn take_source_frames(debt: &mut f64, out_frames: usize, ratio: f64, max_frames: usize) -> usize {
    *debt += out_frames as f64 * ratio;
    let mut frames = if debt.is_finite() && *debt > 0.0 {
        debt.floor() as usize
    } else {
        0
    };
    if frames > max_frames {
        frames = max_frames;
        *debt = 0.0;
    } else {
        *debt -= frames as f64;
    }
    frames
}

/// 构造音频回调闭包。
///
/// **实时安全**：无锁、无 IO、无日志、无 panic、无堆分配（红线 2）。
fn build_sink(
    mut consumer: RingConsumer,
    mut dsp: DspChain,
    shared: Arc<Shared>,
    device_rate: u32,
    device_channels: u16,
) -> AudioSink {
    let out_ch = usize::from(device_channels.max(1));
    let dev_rate = device_rate.max(1);
    let mut scratch: Vec<f32> = vec![0.0; MAX_FRAMES_PER_CALL * MAX_CHANNELS];
    let mut last_gen = shared.generation.load(Ordering::Acquire);
    let mut last_dsp_seq = u64::MAX;
    let mut last_fade_seq = shared.fade_seq.load(Ordering::Acquire);
    let mut last_src_rate = 0_u32;
    let mut last_loudness_bits = u32::MAX;
    // 源帧索取量的小数累加器：保留每回调取整丢掉的小数部分，
    // 否则 3000 次回调下来会累积出可闻的速率漂移。
    let mut src_debt: f64 = 0.0;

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
            // 换源：累加器必须清零，否则会把上一首的小数欠账带进新曲目。
            src_debt = 0.0;
        }

        // 2) DSP 参数变化（EQ / 变速 / 归一化）→ 零分配 reconfigure。
        let dseq = shared.dsp_seq.load(Ordering::Acquire);
        if dseq != last_dsp_seq {
            last_dsp_seq = dseq;
            dsp.reconfigure(shared.dsp_config(dev_rate, device_channels));
        }

        // 3) 源采样率 / 源声道数变化 → 只调比率。
        //    为 0 / 非法时兜底成设备参数，绝不让 DSP 拿到 0。
        let raw_rate = shared.src_rate.load(Ordering::Relaxed);
        let src_rate = if raw_rate > 0 { raw_rate } else { dev_rate };
        if src_rate != last_src_rate {
            last_src_rate = src_rate;
            dsp.set_source_rate(src_rate);
        }
        let raw_channels = shared.src_channels.load(Ordering::Relaxed);
        let src_channels = u16::try_from(raw_channels)
            .ok()
            .filter(|c| *c > 0)
            .unwrap_or(device_channels.max(1));
        let src_ch = usize::from(src_channels);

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

        // 5.1) 诊断量：只做原子 `store`，零分配 / 零锁 / 零日志（红线 2）。
        //
        //      **必须放在第 6 步之前**：换源瞬间 `active` 为 false，第 6 步会
        //      输出静音后直接 return —— 而换源瞬间恰恰是最需要看的时刻
        //      （重采样比率有没有被重新施加、白噪就发生在这里）。放在第 6 步
        //      之后会让诊断量在换源期间一直停留在上一首的旧值。
        //
        //      由 250ms ticker 的 `poll_diagnostics` 读出来打 `tracing::debug!`。
        if let Some(r) = dsp.resampler.as_ref() {
            shared
                .diag_resample_active
                .store(r.is_active(), Ordering::Relaxed);
            shared
                .diag_resampler_in_rate
                .store(r.input_rate(), Ordering::Relaxed);
            shared
                .diag_resampler_out_rate
                .store(r.output_rate(), Ordering::Relaxed);
            shared.diag_pending_samples.store(
                u32::try_from(r.buffered_samples()).unwrap_or(u32::MAX),
                Ordering::Relaxed,
            );
            // rubato 内部比率的唯一可信代理指标（详见 `Resampler::next_input_frames`）。
            shared.diag_next_input_frames.store(
                u32::try_from(r.next_input_frames()).unwrap_or(u32::MAX),
                Ordering::Relaxed,
            );
        } else {
            shared.diag_resample_active.store(false, Ordering::Relaxed);
            shared.diag_next_input_frames.store(0, Ordering::Relaxed);
        }
        shared.diag_ring_available.store(
            u32::try_from(consumer.available()).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );
        shared.diag_outbox_backlog.store(
            u32::try_from(dsp.outbox_backlog()).unwrap_or(u32::MAX),
            Ordering::Relaxed,
        );

        // 6) 没有就绪数据源 / 暂停 → 输出静音，不消费 ring。
        if !shared.active.load(Ordering::Acquire) || shared.paused.load(Ordering::Acquire) {
            for sample in out.iter_mut() {
                *sample = 0.0;
            }
            return;
        }

        // 7) 按采样率 / 变速倍率换算「向 ring 索取多少**源**样本」。
        let out_frames = (out.len() / out_ch).min(MAX_FRAMES_PER_CALL);
        let ratio = source_frames_per_device_frame(src_rate, dev_rate, dsp.applied_tempo());
        // 单次索取的源样本数不得超过预分配 scratch（容量固定，绝不扩容）。
        let max_src_frames = (scratch.len() / src_ch).max(1);
        let src_frames = take_source_frames(&mut src_debt, out_frames, ratio, max_src_frames);
        let want = src_frames * src_ch;

        // 8) 从 ring 取样本（不足则补零 = underrun）。
        let got = if want > 0 {
            consumer.pop_into(&mut scratch[..want])
        } else {
            0
        };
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
            if want == 0 && shared.eof.load(Ordering::Acquire) && consumer.available() == 0 {
                // 回调缓冲极小、这次一个源样本都不用取：ring 已空且到 EOF，
                // 仍要标记 drained，否则曲目永远等不到「播完」。
                shared.drained.store(true, Ordering::Release);
            }
        }

        // 9) DSP 处理 → 输出缓冲（内部按设备声道 / 设备采样率换算）。
        dsp.process(&scratch[..want], out, src_channels);
        shared
            .dsp_dropped
            .store(dsp.dropped_samples(), Ordering::Relaxed);

        // 10) 音量 / 静音（纯算术）。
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

        // 11) 交给设备的帧数（供 PositionEstimator 使用）。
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

/// 在解码器上 seek 到 `start_ms`：先 Accurate，失败回退 Coarse
/// （架构 §8「seek 失败回退 Coarse」），返回实际落点（毫秒）。
fn seek_with_fallback(decoder: &mut dyn Decoder, start_ms: u64) -> AppResult<u64> {
    let target = Duration::from_millis(start_ms);
    let landed = match decoder.seek(target, SeekMode::Accurate) {
        Ok(landed) => landed,
        Err(_) => decoder.seek(target, SeekMode::Coarse)?,
    };
    Ok(u64::try_from(landed.as_millis()).unwrap_or(start_ms))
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
    let producer = producer.as_mut()?;

    // 解码器选择：
    // - 同路径 + `start_ms > 0`（真正的时间 seek）→ 复用现有解码器，只做 seek；
    // - 其余情况（含「同路径 + `start_ms == 0`」）→ **重开文件**。
    //
    // 为什么「同路径 + 从头开始」不能复用：曲目播完时 `on_track_ended()` 会用
    // 同一路径、`start_ms = 0` 再次走 `decode_one`。而 symphonia 的
    // `FormatReader::next_packet()` 在 EOF 之后**永久返回 `Ok(None)`**（不会回绕），
    // 复用旧解码器会让预读循环立刻判定 EOF、一个样本都不推；控制面随即再次判定
    // 「播完」，形成「播完 → 重播 → 立刻播完」的死循环（表现为播放键不停跳动
    // 却不出声）。更保守地：即使解码器不在 EOF，`start_ms == 0` 也不 seek，
    // 复用意味着「从当前位置继续」而不是「从头开始」，同样是错的。
    //
    // 之所以不改成「复用 + `seek(0)`」：symphonia 在已 EOF 的 format reader 上
    // 能否回绕**没有测试覆盖**（`decoder_symphonia` 只验证了「seek 后能继续解码」），
    // 而「从头播放」是最高频的路径，不能赌。
    let reused = matches!(&current, Some((p, _)) if p.as_path() == path);
    let can_reuse = reused && start_ms > 0;
    tracing::info!(
        generation,
        track_id,
        start_ms,
        reused,
        can_reuse,
        path = %path.display(),
        "解码开始"
    );
    if reused && !can_reuse {
        // `info!` 而非 `warn!`：修复后「同路径 + start_ms == 0」是完全正常的路径
        // —— 单曲循环每次重播、`prev()` 播超 3 秒回开头、队列里同一文件连续出现、
        // 用户在 UI 上反复点从头播放，都会走到这里。用 `warn!` 会把正常行为
        // 污染成告警。
        tracing::info!(
            generation,
            track_id,
            start_ms,
            "同路径从头重播：丢弃已用过的解码器并重开文件"
        );
    }
    let mut decoder: Box<dyn Decoder> = if can_reuse {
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

    // seek：先 Accurate，失败回退 Coarse（架构 §8「seek 失败回退 Coarse」）。
    let mut landed_ms = 0u64;
    if start_ms > 0 {
        let first = seek_with_fallback(decoder.as_mut(), start_ms);
        let seek_result: AppResult<u64> = match first {
            Ok(landed) => Ok(landed),
            Err(first_err) => {
                if !can_reuse {
                    Err(first_err)
                } else {
                    // 复用的解码器 seek 失败（常见于已读到 EOF、format reader
                    // 无法回绕）：重开文件再试一次，仍然失败才上报错误。
                    match open_decoder(path) {
                        Ok(mut fresh) => match seek_with_fallback(fresh.as_mut(), start_ms) {
                            Ok(landed) => {
                                decoder = fresh;
                                Ok(landed)
                            }
                            Err(err) => Err(err),
                        },
                        Err(err) => Err(err),
                    }
                }
            }
        };
        match seek_result {
            Ok(landed) => landed_ms = landed,
            Err(err) => {
                let _ = evt_tx.try_send(WorkerEvent::Failed {
                    generation,
                    code: err.code().to_string(),
                    message: format!("跳转失败：{err}"),
                });
                return Some((path.to_path_buf(), decoder));
            }
        }
    }

    // 时长必须用**最终**的解码器读：上面的 seek 失败重试可能已经把 `decoder`
    // 换成了重开的 `fresh`，而 `open_decoder` 内部会 `probe_format()` 修正
    // `sample_rate` / `channels`，重开后的属性理论上可能与复用的不同。
    // （同路径文件两次 `open` 之间内容不变，实际不会出错，但留着是隐患。）
    let duration_ms = decoder
        .props()
        .duration
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(0))
        .unwrap_or(0);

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

    // 源采样率 / 声道数必须**先于** Ready 事件写入原子量：音频回调按
    // 「源采样率」向 ring 换算索取量，若等 250ms ticker 处理到 Ready 才更新，
    // 换曲瞬间回调会拿上一首的采样率跑最多 250ms（变速 / 音调异常）。
    // 预读过程中解码器还可能修正属性（symphonia 以首个解码帧为准），因此这里重读。
    let src_rate = decoder.props().sample_rate.max(1);
    let src_channels = decoder.props().channels.max(1);
    shared.src_rate.store(src_rate, Ordering::Release);
    shared
        .src_channels
        .store(u32::from(src_channels), Ordering::Release);
    tracing::info!(
        generation,
        track_id,
        src_rate,
        src_channels,
        landed_ms,
        prebuffer_target = prebuffer,
        prebuffered = pushed,
        reached_eof,
        "预读完成"
    );

    shared.eof.store(false, Ordering::Release);
    shared.drained.store(false, Ordering::Release);
    let _ = evt_tx.try_send(WorkerEvent::Ready {
        generation,
        duration_ms,
        landed_ms,
        sample_rate: src_rate,
        channels: src_channels,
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

        // 2.1) 音频管线诊断（回调只 store 原子量，日志在这里落盘）。
        engine.poll_diagnostics();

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

    /* ---------- 采样率换算（根因 1）与丢弃统计（根因 2）回归测试 ---------- */

    /// 驱动一个「源信号常驻 ring、连续回调 N 次」的假 sink，
    /// 返回（累计从 ring 消费的源样本数, 共享状态）。
    fn drive_sink(
        src_rate: u32,
        src_channels: u32,
        out_frames: usize,
        callbacks: usize,
    ) -> (usize, Arc<Shared>) {
        let dev_rate = 48_000_u32;
        // `max(1)`：源声道数为 0 时兜底，避免测试夹具自己除零。
        let src_ch = (src_channels as usize).max(1);
        let (mut producer, consumer) = ring::create(ring::capacity_for(2, dev_rate, 2));
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(src_rate, Ordering::Release);
        shared.src_channels.store(src_channels, Ordering::Release);

        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), dev_rate, 2);
        let fill = vec![0.1_f32; 65_536];
        let mut out = vec![0.0_f32; out_frames * 2];
        let mut pushed = 0usize;
        for _ in 0..callbacks {
            // 每次回调前把 ring 补满（模拟解码线程），保证不欠载。
            let room = producer.available();
            let n = (room.min(fill.len()) / src_ch) * src_ch;
            if n > 0 {
                pushed += producer.push_slice(&fill[..n]);
            }
            sink(&mut out);
        }
        (ring_consumed(&producer, pushed), shared)
    }

    /// 由「累计推入数」反推「累计被回调消费掉的样本数」。
    ///
    /// `RingProducer::available()` 是**空闲槽位**数，不是已填充数：
    /// `已填充 = capacity - available`，而 `已消费 = 已推入 - 已填充`。
    fn ring_consumed(producer: &RingProducer, pushed: usize) -> usize {
        pushed
            .saturating_add(producer.available())
            .saturating_sub(producer.capacity())
    }

    #[test]
    fn source_frames_per_device_frame_is_sanitized() {
        assert!((source_frames_per_device_frame(44_100, 48_000, 1.0) - 0.918_75).abs() < 1e-9);
        assert!((source_frames_per_device_frame(48_000, 48_000, 1.0) - 1.0).abs() < 1e-9);
        // 变速：倍速时源消耗更快
        assert!((source_frames_per_device_frame(48_000, 48_000, 2.0) - 2.0).abs() < 1e-9);
        // 非法变速倍率兜底成 1.0（倍率，不是比率），绝不 panic
        assert!((source_frames_per_device_frame(44_100, 48_000, f32::NAN) - 0.918_75).abs() < 1e-9);
        assert!((source_frames_per_device_frame(44_100, 48_000, -2.0) - 0.918_75).abs() < 1e-9);
        assert!((source_frames_per_device_frame(44_100, 48_000, 0.0) - 0.918_75).abs() < 1e-9);
        // 非法采样率兜底成 1.0（既不除零也不 panic）
        assert!((source_frames_per_device_frame(0, 48_000, 1.0) - 1.0).abs() < 1e-9);
        assert!((source_frames_per_device_frame(44_100, 0, 1.0) - 1.0).abs() < 1e-9);
        // 极端比率被钳制，不会让回调索取天文数字
        assert!(source_frames_per_device_frame(4_000_000, 8_000, 2.0) <= 64.0);
        assert!(source_frames_per_device_frame(8_000, 4_000_000, 2.0) >= 1.0 / 64.0);
    }

    #[test]
    fn source_frame_accumulator_has_no_long_term_drift() {
        let ratio = source_frames_per_device_frame(44_100, 48_000, 1.0);
        let callbacks = 10_000usize;
        let out_frames = 512usize;
        let mut debt = 0.0_f64;
        let mut total = 0usize;
        for _ in 0..callbacks {
            total += take_source_frames(&mut debt, out_frames, ratio, usize::MAX);
        }
        let expected = (callbacks as f64 * out_frames as f64 * ratio).floor() as usize;
        assert!(
            total.abs_diff(expected) <= 1,
            "累加器长期总量应等于 out_frames × ratio：{total} vs {expected}"
        );
        // 逐回调直接取整会丢掉小数部分（512 × 0.91875 = 470.4 → 每回调少 0.4 帧）
        let naive = (0..callbacks)
            .map(|_| (out_frames as f64 * ratio).floor() as usize)
            .sum::<usize>();
        assert!(
            naive + 1_000 < total,
            "逐回调取整会累积掉帧（{naive}），累加器不应（{total}）"
        );
    }

    #[test]
    fn source_frame_accumulator_respects_cap_and_bad_input() {
        let mut debt = 0.0_f64;
        // 上限截断：欠账被丢弃，不会把后续回调饿死
        assert_eq!(take_source_frames(&mut debt, 4_096, 4.0, 1_024), 1_024);
        assert!(debt.abs() < 1e-9, "超限时应清零欠账");
        // 非有限输入兜底为 0
        let mut bad = f64::NAN;
        assert_eq!(take_source_frames(&mut bad, 480, f64::NAN, 1_024), 0);
        let mut neg = -5.0_f64;
        assert_eq!(take_source_frames(&mut neg, 0, 1.0, 1_024), 0);
    }

    #[test]
    fn sink_consumes_source_at_source_rate_not_device_rate() {
        // 44.1kHz 源 → 48kHz 设备：这是用户报告「变速」的现场。
        let src_rate = 44_100_u32;
        let out_frames = 480usize;
        let callbacks = 3_000usize;
        let (consumed, shared) = drive_sink(src_rate, 2, out_frames, callbacks);

        let src_seconds = consumed as f64 / 2.0 / f64::from(src_rate);
        let dev_seconds = (callbacks * out_frames) as f64 / 48_000.0;
        let ratio = src_seconds / dev_seconds;
        assert!(
            (ratio - 1.0).abs() < 0.005,
            "44.1k 源在 48k 设备上必须按源速率消费（实测比例 {ratio}，修复前为 1.0884）"
        );
        assert_eq!(
            shared.underrun_total.load(Ordering::Acquire),
            0,
            "ring 充足时不应欠载"
        );
        assert_eq!(
            shared.dsp_dropped.load(Ordering::Acquire),
            0,
            "不应丢弃任何样本"
        );
    }

    #[test]
    fn sink_is_passthrough_when_source_matches_device_rate() {
        let out_frames = 480usize;
        let callbacks = 2_000usize;
        let (consumed, shared) = drive_sink(48_000, 2, out_frames, callbacks);

        let src_frames = consumed / 2;
        let ratio = src_frames as f64 / (callbacks * out_frames) as f64;
        assert!(
            (ratio - 1.0).abs() < 0.005,
            "同采样率应 1:1 直通（实测 {ratio}）"
        );
        assert_eq!(shared.dsp_dropped.load(Ordering::Acquire), 0);
        assert_eq!(shared.underrun_total.load(Ordering::Acquire), 0);
    }

    #[test]
    fn sink_never_drops_samples_under_sustained_playback() {
        // 根因 2：修复前约 1800 次回调后 outbox 被撑满并持续丢帧。
        let (_, shared) = drive_sink(44_100, 2, 480, 6_000);
        assert_eq!(
            shared.dsp_dropped.load(Ordering::Acquire),
            0,
            "连续 6000 次回调后不应丢弃任何样本"
        );
        assert_eq!(
            shared.underrun_total.load(Ordering::Acquire),
            0,
            "连续 6000 次回调后不应欠载"
        );
    }

    #[test]
    fn generation_change_resets_rate_accumulator() {
        let dev_rate = 48_000_u32;
        let out_frames = 512usize;
        let (mut producer, consumer) = ring::create(ring::capacity_for(2, dev_rate, 2));
        let shared = Arc::new(Shared::new());
        shared.active.store(true, Ordering::Release);
        shared.src_rate.store(44_100, Ordering::Release);
        shared.src_channels.store(2, Ordering::Release);

        let mut sink = build_sink(consumer, chain(), Arc::clone(&shared), dev_rate, 2);
        let fill = vec![0.1_f32; 65_536];
        let mut out = vec![0.0_f32; out_frames * 2];

        // 旧曲目（44.1k）先跑一段，把小数欠账「养」出来。
        for _ in 0..500 {
            let room = producer.available();
            let n = (room.min(fill.len()) / 2) * 2;
            if n > 0 {
                producer.push_slice(&fill[..n]);
            }
            sink(&mut out);
        }

        // 换源：generation 自增 + 新曲目 48k。
        shared.generation.fetch_add(1, Ordering::AcqRel);
        shared.src_rate.store(48_000, Ordering::Release);
        // 第一次回调会 discard_all + reset_state，跑完再开始计量。
        sink(&mut out);

        let callbacks = 2_000usize;
        let mut pushed = 0usize;
        for _ in 0..callbacks {
            let room = producer.available();
            let n = (room.min(fill.len()) / 2) * 2;
            if n > 0 {
                pushed += producer.push_slice(&fill[..n]);
            }
            sink(&mut out);
        }
        let consumed = ring_consumed(&producer, pushed);
        let ratio = (consumed / 2) as f64 / (callbacks * out_frames) as f64;
        assert!(
            (ratio - 1.0).abs() < 0.005,
            "换曲后不应残留旧速率欠账（实测 {ratio}）"
        );
    }

    #[test]
    fn sink_falls_back_when_source_rate_is_zero() {
        let (_, shared) = drive_sink(0, 2, 480, 200);
        // 采样率为 0 时兜底成设备采样率：既不 panic，也不欠载。
        assert_eq!(shared.underrun_total.load(Ordering::Acquire), 0);
        assert_eq!(shared.dsp_dropped.load(Ordering::Acquire), 0);
    }

    #[test]
    fn sink_handles_mono_source_at_source_rate() {
        let out_frames = 480usize;
        let callbacks = 1_000usize;
        let (consumed, shared) = drive_sink(44_100, 1, out_frames, callbacks);

        let src_seconds = consumed as f64 / f64::from(44_100_u32);
        let dev_seconds = (callbacks * out_frames) as f64 / 48_000.0;
        let ratio = src_seconds / dev_seconds;
        assert!(
            (ratio - 1.0).abs() < 0.005,
            "单声道源同样要按源采样率换算（实测 {ratio}）"
        );
        assert_eq!(shared.dsp_dropped.load(Ordering::Acquire), 0);
    }

    /* ---------- 单曲循环「播完 → 重播」死循环回归测试 ---------- */

    /// 生成一个 16-bit PCM WAV（单声道），用于端到端解码验证。
    ///
    /// 与 `decoder_symphonia` 的测试夹具保持一致，**不引入任何新依赖**。
    fn write_test_wav(path: &Path, sample_rate: u32, seconds: f32) {
        let frames = (f64::from(sample_rate) * f64::from(seconds)) as usize;
        let data_len = (frames * 2) as u32;
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let t = i as f64 / f64::from(sample_rate);
            let v = (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            let s = (v * 30_000.0) as i16;
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    /// `decode_one` 交回的可复用解码器（路径 + 解码器）。
    type ReusableDecoder = (PathBuf, Box<dyn Decoder>);

    /// `run_decode_once` 的返回值：（ring 里实际填充的样本数, 收到的 `Ready`
    /// 事件数, 交回的可复用解码器）。
    type DecodeOnceResult = (usize, usize, Option<ReusableDecoder>);

    /// 跑一次 `decode_one`，返回（ring 里实际填充的样本数, 收到的 `Ready` 事件数,
    /// 交回的可复用解码器）。
    ///
    /// ring 容量取 1 MiB：预读阈值 = `capacity / 2` = 524 288 样本，远大于
    /// 1 秒 44.1kHz 单声道（44 100 样本），因此整段音频会在**预读阶段**读完，
    /// `decode_one` 发完 `Ready` 就立刻返回，不会进入会阻塞的主循环。
    fn run_decode_once(
        path: &Path,
        start_ms: u64,
        current: Option<ReusableDecoder>,
    ) -> DecodeOnceResult {
        let (producer, consumer) = ring::create(1 << 20);
        let shared = Arc::new(Shared::new());
        let generation = shared.generation.load(Ordering::Acquire);
        let (evt_tx, evt_rx) = bounded::<WorkerEvent>(8);
        let mut producer_opt = Some(producer);

        let next = decode_one(
            generation,
            path,
            start_ms,
            1,
            current,
            &mut producer_opt,
            &shared,
            &evt_tx,
        );

        let filled = consumer.available();
        let mut ready = 0usize;
        while let Ok(evt) = evt_rx.try_recv() {
            if matches!(evt, WorkerEvent::Ready { .. }) {
                ready += 1;
            }
        }
        (filled, ready, next)
    }

    /// 用一个全新解码器完整解一遍，返回总帧数（基准值）。
    fn full_decode_frames(path: &Path) -> usize {
        let mut dec = open_decoder(path).unwrap();
        let mut frames = 0usize;
        while let Some(buf) = dec.next_buffer().unwrap() {
            frames += buf.frames();
        }
        frames
    }

    /// 回归：单曲循环重播时，**已读到 EOF** 的解码器必须被丢弃并重开文件。
    ///
    /// 修复前 `decode_one` 只在 `start_ms > 0` 时 seek，`start_ms == 0` 时直接
    /// 复用旧解码器；而 symphonia 的 `next_packet()` 在 EOF 之后**永久返回
    /// `Ok(None)`**，于是预读阶段一个样本都不推、立刻再次判定 EOF，控制面再次
    /// 触发「播完」——形成「播完 → 重播 → 立刻播完」的死循环。
    #[test]
    fn reused_decoder_at_eof_is_rewound_when_start_ms_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_test_wav(&path, 44_100, 1.0);

        // 先把一个解码器读到 EOF。
        let mut dec = open_decoder(&path).unwrap();
        let mut frames = 0usize;
        while let Some(buf) = dec.next_buffer().unwrap() {
            frames += buf.frames();
        }
        assert!(
            frames > 40_000,
            "1 秒 44.1kHz 应解出约 44100 帧，实际 {frames}"
        );
        // 再取一次，确认 symphonia 在 EOF 之后不会回绕。
        assert!(
            dec.next_buffer().unwrap().is_none(),
            "前提：symphonia 在 EOF 之后应永久返回 None"
        );

        let (filled, ready, _next) = run_decode_once(&path, 0, Some((path.clone(), dec)));

        assert_eq!(ready, 1, "应发出一次 Ready 事件");
        assert!(
            filled > 40_000,
            "重播必须真的推出样本（修复前为 0 → 立刻再判 EOF → 死循环）：实际 {filled}"
        );
    }

    /// 回归：解码器即使**不在** EOF，`start_ms == 0` 也必须**从头**开始，
    /// 而不是「从当前位置继续」。
    #[test]
    fn reused_decoder_midstream_starts_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        // 取 3 秒：保证 symphonia 不会把整段塞进第一个 packet，
        // 「读一块之后停在文件中间」这个前提才成立。
        write_test_wav(&path, 44_100, 3.0);

        let full_frames = full_decode_frames(&path);
        assert!(
            full_frames > 130_000,
            "基准：3 秒 44.1kHz 应有约 132300 帧，实际 {full_frames}"
        );

        // 只读一块，让解码器停在文件中间。
        let mut dec = open_decoder(&path).unwrap();
        let first_buf = dec.next_buffer().unwrap().expect("应解出第一块");
        let consumed = first_buf.frames();
        assert!(consumed > 0, "第一块不应为空");

        let (filled, ready, _next) = run_decode_once(&path, 0, Some((path.clone(), dec)));

        assert_eq!(ready, 1);
        // 无论第一块有多大，修复后都必须**重新解出整段**；
        // 修复前只会解出「第一块之后的剩余部分」（若第一块已读完则是 0）。
        assert_eq!(
            filled, full_frames,
            "start_ms == 0 必须从头重新解码整段（{full_frames} 帧）；\
             修复前只会解出第一块之后的剩余部分（已消耗 {consumed} 帧），实际 {filled}"
        );
    }

    /// 回归：单曲循环「播完 → 重播」必须真的推出数据，而不是再来一次 EOF。
    ///
    /// 完整复现死循环链条：第一轮 `decode_one` 读到 EOF 并把解码器交回
    /// （`WorkerState::current`），第二轮用**同一路径 + `start_ms = 0`** 再调一次。
    /// 修复前第二轮 `pushed == 0`、立刻再判 EOF，控制面无限循环
    /// （表现为播放键不停跳动却不出声）。
    #[test]
    fn loop_one_replay_emits_data_not_another_eof() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_test_wav(&path, 44_100, 1.0);

        // 第一轮：正常播放到 EOF，解码器交回给解码线程。
        let (first_filled, first_ready, next) = run_decode_once(&path, 0, None);
        assert_eq!(first_ready, 1, "第一轮应发出 Ready");
        assert!(first_filled > 40_000, "第一轮应解出整段：{first_filled}");
        let reused = next.expect("第一轮结束应交回可复用解码器");

        // 第二轮：单曲循环用同一路径 + start_ms = 0 重播。
        let (second_filled, second_ready, _next2) = run_decode_once(&path, 0, Some(reused));

        assert_eq!(second_ready, 1, "第二轮同样要发 Ready");
        assert!(
            second_filled > 40_000,
            "重播必须真的推出样本（修复前为 0 → 立刻再判 EOF → 死循环）：实际 {second_filled}"
        );
    }
}

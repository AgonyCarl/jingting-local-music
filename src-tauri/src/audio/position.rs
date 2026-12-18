//! 播放位置估算器（架构 §3.3 `audio/position.rs`、§2.2 D6）。
//!
//! 架构 D6：**播放位置用「墙钟锚点 + 延迟补偿」估算，不每帧回调**。
//! 空闲 CPU <1% 要求下，250ms 一次事件足够驱动进度条与歌词。
//!
//! ## 实现要点
//!
//! 1. **墙钟锚点**：记录 `(anchor_ms, anchor_at)`，播放中位置 =
//!    `anchor_ms + 经过的墙钟毫秒 × tempo`。
//! 2. **延迟补偿**：设备输出有缓冲延迟，`frames_written` 计数的是「交给设备的帧」，
//!    真正出声要再减去 `latency_frames`。
//! 3. **漂移校正**：音频回调线程维护一个无锁原子计数器 `frames_written`
//!    （设备帧数）。每次读取位置时把它折算成源时间，与墙钟估算比较；
//!    偏差超过 [`DRIFT_TOLERANCE_MS`] 时以帧计数为准重新锚定。
//!    这保证了 underrun / 设备卡顿不会让进度条「虚跑」。
//!
//! **本类型只被控制面线程调用**（250ms ticker 与命令层），
//! 音频回调线程只写它引用的那个原子计数器。

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

/// 墙钟估算与帧计数估算允许的最大偏差（毫秒）。超过即以帧计数重新锚定。
pub const DRIFT_TOLERANCE_MS: f64 = 80.0;

/// 默认设备延迟（帧）。cpal 未暴露精确延迟时的保守估计。
pub const DEFAULT_LATENCY_FRAMES: u64 = 0;

struct EstimatorState {
    anchor_ms: u64,
    anchor_at: Instant,
    anchor_frames: u64,
    running: bool,
    tempo: f32,
    duration_ms: u64,
}

/// 播放位置估算器。
pub struct PositionEstimator {
    frames: Arc<AtomicU64>,
    out_rate: AtomicU32,
    latency_frames: AtomicU64,
    state: Mutex<EstimatorState>,
}

impl std::fmt::Debug for PositionEstimator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PositionEstimator")
            .field("out_rate", &self.out_rate.load(Ordering::Relaxed))
            .field(
                "latency_frames",
                &self.latency_frames.load(Ordering::Relaxed),
            )
            .finish()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

impl PositionEstimator {
    /// 以回调线程维护的设备帧计数器构造。
    pub fn new(frames: Arc<AtomicU64>) -> Self {
        Self {
            frames,
            out_rate: AtomicU32::new(48_000),
            latency_frames: AtomicU64::new(DEFAULT_LATENCY_FRAMES),
            state: Mutex::new(EstimatorState {
                anchor_ms: 0,
                anchor_at: Instant::now(),
                anchor_frames: 0,
                running: false,
                tempo: 1.0,
                duration_ms: 0,
            }),
        }
    }

    /// 设置设备采样率（Hz）。
    pub fn set_output_rate(&self, sample_rate: u32) {
        self.out_rate.store(sample_rate.max(1), Ordering::Relaxed);
    }

    /// 设置设备延迟（设备帧数）。
    pub fn set_latency_frames(&self, frames: u64) {
        self.latency_frames.store(frames, Ordering::Relaxed);
    }

    /// 设置曲目总时长（毫秒），用于把位置钳制在有效范围内。
    pub fn set_duration(&self, duration_ms: u64) {
        lock(&self.state).duration_ms = duration_ms;
    }

    /// 设置变速倍率。
    pub fn set_tempo(&self, tempo: f32) {
        let mut st = lock(&self.state);
        if !tempo.is_finite() || tempo <= 0.0 {
            return;
        }
        if (st.tempo - tempo).abs() < 1e-6 {
            return;
        }
        // 变速会改变「墙钟 → 源位置」的斜率，必须先落锚再改倍率。
        let current = self.compute(&st);
        st.anchor_ms = current;
        st.anchor_at = Instant::now();
        st.anchor_frames = self.frames.load(Ordering::Relaxed);
        st.tempo = tempo;
    }

    /// 把位置重新锚定到 `position_ms`。
    ///
    /// 换源 / seek 时调用。帧计数锚点固定取 0——引擎在换源时会把
    /// `frames_written` 归零（generation 切换），二者保持一致。
    pub fn reanchor(&self, position_ms: u64) {
        let mut st = lock(&self.state);
        st.anchor_ms = position_ms;
        st.anchor_at = Instant::now();
        st.anchor_frames = 0;
    }

    /// 切换「是否在走时」。
    ///
    /// - 暂停时：把当前位置固化到锚点；
    /// - 恢复时：从固化位置继续走时。
    pub fn set_running(&self, running: bool) {
        let mut st = lock(&self.state);
        if st.running == running {
            return;
        }
        if running {
            st.running = true;
            st.anchor_at = Instant::now();
            st.anchor_frames = self.frames.load(Ordering::Relaxed);
        } else {
            st.anchor_ms = self.compute(&st);
            st.anchor_at = Instant::now();
            st.anchor_frames = self.frames.load(Ordering::Relaxed);
            st.running = false;
        }
    }

    /// 当前是否在走时。
    pub fn is_running(&self) -> bool {
        lock(&self.state).running
    }

    /// 当前播放位置（源时间，毫秒）。
    pub fn position_ms(&self) -> u64 {
        let mut st = lock(&self.state);
        if !st.running {
            return clamp(st.anchor_ms, st.duration_ms);
        }

        let wall = st.anchor_ms as f64
            + st.anchor_at.elapsed().as_secs_f64() * 1000.0 * f64::from(st.tempo);
        let frames_pos = self.frames_position_ms(&st);

        let pos = if (wall - frames_pos).abs() > DRIFT_TOLERANCE_MS {
            // 以帧计数为准重新锚定，消除 underrun / 设备卡顿造成的虚跑。
            let corrected = clamp_f64(frames_pos, st.duration_ms);
            st.anchor_ms = corrected;
            st.anchor_at = Instant::now();
            st.anchor_frames = self.frames.load(Ordering::Relaxed);
            corrected as f64
        } else {
            wall
        };

        clamp_f64(pos, st.duration_ms)
    }

    /// 由帧计数折算源位置（毫秒）。
    fn frames_position_ms(&self, st: &EstimatorState) -> f64 {
        let rate = f64::from(self.out_rate.load(Ordering::Relaxed).max(1));
        let latency = self.latency_frames.load(Ordering::Relaxed);
        let delta = self
            .frames
            .load(Ordering::Relaxed)
            .saturating_sub(st.anchor_frames)
            .saturating_sub(latency);
        st.anchor_ms as f64 + (delta as f64 / rate) * 1000.0 * f64::from(st.tempo)
    }

    /// 内部：按当前状态估算位置（不触发漂移校正）。
    fn compute(&self, st: &EstimatorState) -> u64 {
        if !st.running {
            return clamp(st.anchor_ms, st.duration_ms);
        }
        let wall = st.anchor_ms as f64
            + st.anchor_at.elapsed().as_secs_f64() * 1000.0 * f64::from(st.tempo);
        clamp_f64(wall, st.duration_ms)
    }
}

fn clamp(v: u64, duration_ms: u64) -> u64 {
    if duration_ms == 0 {
        v
    } else {
        v.min(duration_ms)
    }
}

fn clamp_f64(v: f64, duration_ms: u64) -> u64 {
    if !v.is_finite() || v <= 0.0 {
        return 0;
    }
    let v = v as u64;
    clamp(v, duration_ms)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use std::time::Duration;

    use super::*;

    fn estimator() -> (PositionEstimator, Arc<AtomicU64>) {
        let frames = Arc::new(AtomicU64::new(0));
        (PositionEstimator::new(Arc::clone(&frames)), frames)
    }

    #[test]
    fn idle_position_is_anchor() {
        let (est, _f) = estimator();
        est.reanchor(1234);
        assert_eq!(est.position_ms(), 1234);
        assert!(!est.is_running());
    }

    #[test]
    fn running_position_advances_with_wall_clock() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.reanchor(0);
        est.set_running(true);
        // 模拟回调已写 48000 帧（1 秒）
        frames.store(48_000, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(30));
        let pos = est.position_ms();
        assert!(pos > 0, "位置应前进，实测 {pos}");
    }

    #[test]
    fn paused_position_freezes() {
        let (est, _f) = estimator();
        est.reanchor(500);
        est.set_running(true);
        std::thread::sleep(Duration::from_millis(20));
        est.set_running(false);
        let frozen = est.position_ms();
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(est.position_ms(), frozen, "暂停后位置不应变化");
    }

    #[test]
    fn frames_counter_corrects_drift() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.reanchor(0);
        est.set_running(true);
        // 设备只写了 0 帧（严重卡顿），墙钟却过了很久
        std::thread::sleep(Duration::from_millis(200));
        let pos = est.position_ms();
        assert!(pos < 120, "帧计数为 0 时位置应被拉回，实测 {pos}");
        // 写入 1 秒的帧后应回到约 1000ms
        frames.store(48_000, Ordering::Relaxed);
        let pos2 = est.position_ms();
        assert!((900..=1100).contains(&pos2), "应约 1000ms，实测 {pos2}");
    }

    #[test]
    fn latency_compensation_subtracts_delay() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.set_latency_frames(4_800); // 100ms
        est.reanchor(0);
        est.set_running(true);
        frames.store(48_000, Ordering::Relaxed);
        let pos = est.position_ms();
        assert!((880..=920).contains(&pos), "应扣除 100ms 延迟，实测 {pos}");
    }

    #[test]
    fn tempo_scales_position() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.set_tempo(2.0);
        est.reanchor(0);
        est.set_running(true);
        frames.store(48_000, Ordering::Relaxed);
        let pos = est.position_ms();
        assert!(
            (1900..=2100).contains(&pos),
            "2 倍速 1 秒墙钟应走 2 秒源时间，实测 {pos}"
        );
    }

    #[test]
    fn duration_clamps_position() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.set_duration(1_000);
        est.reanchor(0);
        est.set_running(true);
        frames.store(480_000, Ordering::Relaxed);
        assert_eq!(est.position_ms(), 1_000, "位置不应超过曲目时长");
    }

    #[test]
    fn reanchor_resets_frame_anchor_to_zero() {
        let (est, frames) = estimator();
        est.set_output_rate(48_000);
        est.reanchor(2_000);
        est.set_running(true);
        frames.store(96_000, Ordering::Relaxed);
        // 换源后再锚定：帧计数从头算
        frames.store(0, Ordering::Relaxed);
        est.reanchor(5_000);
        let pos = est.position_ms();
        assert!(
            (5_000..=5_200).contains(&pos),
            "重新锚定后应从 5000ms 起算，实测 {pos}"
        );
    }

    #[test]
    fn invalid_tempo_is_ignored() {
        let (est, _f) = estimator();
        est.set_tempo(f32::NAN);
        est.set_tempo(-2.0);
        est.reanchor(100);
        assert_eq!(est.position_ms(), 100);
    }

    #[test]
    fn clamp_helpers() {
        assert_eq!(clamp(500, 0), 500);
        assert_eq!(clamp(500, 100), 100);
        assert_eq!(clamp_f64(-1.0, 0), 0);
        assert_eq!(clamp_f64(f64::NAN, 0), 0);
        assert_eq!(clamp_f64(1500.0, 1000), 1000);
    }
}

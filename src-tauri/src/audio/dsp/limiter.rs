//! 前瞻式峰值限幅器（架构 §4.3 `Limiter`）。
//!
//! ## 为什么重写
//!
//! 旧实现是「瞬时攻击 + 指数释放」的峰值包络跟随器，有三个致命缺陷：
//!
//! 1. **它是硬削波器，不是软限幅**。瞬时攻击让 `env` 一步追上峰值，于是
//!    `x * (threshold / env)` 把任何超阈值样本钉死在恰好 ±threshold
//!    （实测 40Hz 满幅正弦 THD ≈ -34.8 dB，可闻）。
//! 2. **逐样本 + 跨声道共享 `env`**。交织样本逐个 `tick()`，一个 `env`
//!    服务所有声道 → 左右声道增益互相调制（实测 L=1.2 / R=0.3 时 R 被 L 的
//!    峰值拖到 0.2376），表现为立体声像抖动 + 颗粒感。
//! 3. 释放律 `env ← c·env + (1-c)·|x|` 是**向 |x| 收敛而非向 0 衰减**，
//!    `env` 永远被信号托着，无法回到「不限幅」状态。
//!
//! ## 新语义
//!
//! 带前瞻（lookahead）的峰值限幅器：**输出绝不超过阈值，且增益在时间上连续**。
//! 这是唯一能同时满足「不硬削波」和「不超 1.0」的做法。
//!
//! - 延迟线把每一帧推迟 [`LOOKAHEAD_FRAMES`] 帧再输出（48kHz 下约 0.67ms，
//!   对音乐播放无感知），换来「峰值走出延迟线之前增益已经降到位」；
//! - 增益下降走**线性斜坡**（每帧最多降 [`RAMP`]），保证无瞬时跳变；
//! - 增益恢复走**指数释放**；
//! - **整帧施加同一个增益**，彻底消除跨声道调制。
//!
//! ## 为什么输出不会超阈值（正确性论证）
//!
//! 第 `t` 次调用输出的是第 `t - LOOKAHEAD_FRAMES` 帧，记它的峰值为 `p_out`。
//! 峰值窗口覆盖 `[t - LOOKAHEAD_FRAMES, t]`，即从**即将输出的那一帧**到当前帧，
//! 因此 `p_out` 一定在窗口内，`target(t) ≤ threshold / p_out`。
//!
//! 而 `p_out` 从第 `t - LOOKAHEAD_FRAMES` 次调用起就一直留在窗口里，
//! 增益从那时开始以每帧 `RAMP = 1 / LOOKAHEAD_FRAMES` 的速度下降；
//! 到第 `t` 次调用时已经历 `LOOKAHEAD_FRAMES + 1` 步，累计降幅
//! `(LOOKAHEAD_FRAMES + 1) * RAMP > 1.0`，足以从任意初值（≤ 1.0）降到位，
//! 且 `.max(target)` 会把结果钳到 `target` 以下。于是
//! `|out| = p_out * gain ≤ p_out * threshold / p_out = threshold`。∎
//!
//! **实时安全**：`tick_frame` 不分配内存、不加锁、不 panic。
//! 所有缓冲在 [`Limiter::new`] 一次性预分配。

/// 前瞻帧数（设备帧）。48kHz 下约 0.67ms。
pub const LOOKAHEAD_FRAMES: usize = 32;

/// 增益每帧最大降幅（线性斜坡）。
///
/// 取 `1.0 / LOOKAHEAD_FRAMES`：`LOOKAHEAD_FRAMES` 帧累计降幅恰为 1.0，
/// 保证任何目标增益都能在峰值走出延迟线之前降到位。
pub const RAMP: f32 = 1.0 / LOOKAHEAD_FRAMES as f32;

/// 前瞻式峰值限幅器。
#[derive(Clone, Debug)]
pub struct Limiter {
    /// 阈值（线性幅度），建议 0.89 ~ 0.99。
    pub threshold: f32,
    /// 释放系数（0..1），越接近 1 释放越慢。
    pub release_coeff: f32,
    /// 声道数（构造时固定，决定延迟线宽度）。
    channels: usize,
    /// 延迟线（环形），长度 `LOOKAHEAD_FRAMES * channels`。
    delay: Vec<f32>,
    /// 延迟线写指针（指向最旧的一帧）。
    delay_pos: usize,
    /// 峰值历史（环形），长度 `LOOKAHEAD_FRAMES + 1`。
    ///
    /// 之所以是 `+ 1`：窗口必须**同时**覆盖「即将输出的那一帧」与「当前帧」，
    /// 两端相距 `LOOKAHEAD_FRAMES` 帧，共 `LOOKAHEAD_FRAMES + 1` 帧。
    /// 若只留 `LOOKAHEAD_FRAMES` 帧，输出帧的峰值会刚好落在窗口之外，
    /// 增益来不及降到位，输出就会超过阈值。
    peaks: Vec<f32>,
    /// 峰值历史写指针。
    peaks_pos: usize,
    /// 当前施加的增益（0..=1）。
    gain: f32,
}

impl Limiter {
    /// 构造限幅器，并一次性预分配延迟线与峰值历史。
    ///
    /// - `threshold`：输出峰值上限（线性幅度），会被钳制到 `0.05..=0.999`；
    /// - `release_ms`：增益恢复时间常数（毫秒）；
    /// - `sample_rate`：工作采样率（Hz）；
    /// - `channels`：声道数，决定延迟线宽度（运行期固定）。
    pub fn new(threshold: f32, release_ms: f32, sample_rate: u32, channels: u16) -> Self {
        let sr = f64::from(sample_rate.max(1));
        let ms = f64::from(if release_ms.is_finite() {
            release_ms.max(0.1)
        } else {
            50.0
        });
        let coeff = (-1.0 / (ms * sr / 1000.0)).exp();
        let channels = usize::from(channels.max(1));
        Self {
            threshold: threshold.clamp(0.05, 0.999),
            release_coeff: coeff as f32,
            channels,
            delay: vec![0.0; LOOKAHEAD_FRAMES * channels],
            delay_pos: 0,
            peaks: vec![0.0; LOOKAHEAD_FRAMES + 1],
            peaks_pos: 0,
            gain: 1.0,
        }
    }

    /// 处理一帧（`channels` 个交织样本）。
    ///
    /// **输出比输入晚 [`LOOKAHEAD_FRAMES`] 帧**（48kHz 下约 0.67ms）——
    /// 这是前瞻的固有代价，对音乐播放无感知。
    ///
    /// 1. 读出延迟线里 `LOOKAHEAD_FRAMES` 帧之前的那一帧到 `out`，
    ///    再把 `frame` 写入延迟线；
    /// 2. 用本帧峰值更新峰值历史，取整个窗口
    ///    （**即将输出的那一帧** ~ 当前帧）的最大峰值；
    /// 3. `target = threshold / peak`（未超阈值则为 1.0）；
    /// 4. 增益下降走线性斜坡、恢复走指数释放；
    /// 5. **整帧施加同一个增益**（消除跨声道调制）。
    ///
    /// `frame` / `out` 长度不足一个声道帧时本方法直接返回，绝不越界。
    ///
    /// **实时安全**：不分配内存、不加锁、不 panic。
    pub fn tick_frame(&mut self, frame: &[f32], out: &mut [f32]) {
        let ch = self.channels;
        if ch == 0 || frame.len() < ch || out.len() < ch {
            return;
        }

        // 1) 延迟线：先读出最旧的一帧（LOOKAHEAD_FRAMES 帧之前），再写入当前帧。
        //    用 `zip` 而不是下标循环：三个缓冲长度可能不同，`zip` 天然按最短对齐。
        let base = self.delay_pos * ch;
        {
            let slot = &mut self.delay[base..base + ch];
            for ((o, s), d) in out.iter_mut().zip(frame.iter()).zip(slot.iter_mut()) {
                *o = *d;
                *d = *s;
            }
        }
        self.delay_pos = (self.delay_pos + 1) % LOOKAHEAD_FRAMES;

        // 2) 峰值历史：写入本帧峰值，再取整个窗口的最大值。
        //    `a > frame_peak` 对 NaN 为 false，因此 NaN 会被忽略而不是污染窗口。
        let mut frame_peak = 0.0_f32;
        for v in frame.iter().take(ch) {
            let a = v.abs();
            if a > frame_peak {
                frame_peak = a;
            }
        }
        self.peaks[self.peaks_pos] = frame_peak;
        self.peaks_pos = (self.peaks_pos + 1) % self.peaks.len();
        let mut peak = 0.0_f32;
        for p in self.peaks.iter() {
            if *p > peak {
                peak = *p;
            }
        }

        // 3) 目标增益：只有窗口峰值真的超过阈值才需要压缩。
        let target = if peak > self.threshold && peak.is_finite() {
            self.threshold / peak
        } else {
            1.0
        };

        // 4) 增益推进：下降走线性斜坡（无瞬时跳变），恢复走指数释放。
        if target < self.gain {
            self.gain = (self.gain - RAMP).max(target);
        } else {
            self.gain = target + (self.gain - target) * self.release_coeff;
        }
        if !self.gain.is_finite() {
            self.gain = 1.0;
        }

        // 5) 整帧同一增益。
        for v in out.iter_mut().take(ch) {
            *v *= self.gain;
        }
    }

    /// 清空延迟线 / 峰值历史，并把增益复位为 1.0（seek / 换源后调用）。
    pub fn reset(&mut self) {
        self.delay.fill(0.0);
        self.peaks.fill(0.0);
        self.delay_pos = 0;
        self.peaks_pos = 0;
        self.gain = 1.0;
    }

    /// 当前施加的增益（0..=1，诊断 / 测试用）。
    pub fn gain(&self) -> f32 {
        self.gain
    }

    /// 前瞻帧数（输出相对输入的固定延迟）。
    pub fn lookahead_frames(&self) -> usize {
        LOOKAHEAD_FRAMES
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(0.99, 60.0, 48_000, 2)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 连续喂 `frames` 帧同一幅值，返回整段输出峰值。
    fn run_const(lim: &mut Limiter, value: f32, frames: usize, channels: usize) -> f32 {
        let frame = vec![value; channels];
        let mut out = vec![0.0f32; channels];
        let mut peak = 0.0_f32;
        for _ in 0..frames {
            lim.tick_frame(&frame, &mut out);
            for v in out.iter() {
                peak = peak.max(v.abs());
            }
        }
        peak
    }

    #[test]
    fn quiet_signal_is_untouched() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000, 2);
        let frame = [0.3f32, 0.3];
        let mut out = [0.0f32; 2];
        for _ in 0..(LOOKAHEAD_FRAMES + 64) {
            lim.tick_frame(&frame, &mut out);
        }
        // 延迟线已填满，且 0.3 远低于阈值 0.9：输出必须与输入逐样本一致。
        assert!(
            (out[0] - 0.3).abs() < 1e-6 && (out[1] - 0.3).abs() < 1e-6,
            "安静信号不应被改动，实测 {out:?}"
        );
        assert!((lim.gain() - 1.0).abs() < 1e-6, "增益应保持 1.0");
    }

    #[test]
    fn loud_signal_is_clamped_to_threshold() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000, 2);
        let peak = run_const(&mut lim, 2.0, LOOKAHEAD_FRAMES + 64, 2);
        assert!(peak <= 0.9 + 1e-5, "输出应被限制在阈值内，实测 {peak}");
        assert!(
            peak > 0.9 * 0.98,
            "输出应贴近阈值而不是被压成静音，实测 {peak}"
        );
    }

    #[test]
    fn output_never_exceeds_threshold_on_burst() {
        let mut lim = Limiter::new(0.8, 20.0, 48_000, 2);
        let mut frame = [0.0f32; 2];
        let mut out = [0.0f32; 2];
        let mut peak = 0.0_f32;
        for i in 0..4800 {
            let x = if i % 2 == 0 { 3.0 } else { -3.0 };
            frame[0] = x;
            frame[1] = x;
            lim.tick_frame(&frame, &mut out);
            peak = peak.max(out[0].abs()).max(out[1].abs());
        }
        assert!(peak <= 0.8 + 1e-5, "峰值 {peak} 超过阈值");
    }

    #[test]
    fn gain_recovers_after_peak_is_gone() {
        let mut lim = Limiter::new(0.5, 10.0, 48_000, 2);
        // 先喂一段满幅，把增益压下去。
        run_const(&mut lim, 1.0, LOOKAHEAD_FRAMES + 64, 2);
        let min_gain = lim.gain();
        assert!(
            min_gain < 0.6,
            "满幅输入应把增益压到阈值附近，实测 {min_gain}"
        );
        // 再喂静音：峰值历史在 LOOKAHEAD_FRAMES + 1 帧后清空，增益应回升。
        run_const(&mut lim, 0.0, 4800, 2);
        assert!(
            lim.gain() > 0.99,
            "峰值消失后增益应回升到接近 1.0，实测 {}",
            lim.gain()
        );
    }

    #[test]
    fn reset_clears_delay_and_gain() {
        let mut lim = Limiter::new(0.5, 10.0, 48_000, 2);
        run_const(&mut lim, 1.0, LOOKAHEAD_FRAMES + 64, 2);
        assert!(lim.gain() < 1.0, "满幅输入应触发限幅");
        lim.reset();
        assert_eq!(lim.gain(), 1.0, "reset 后增益应回到 1.0");
        // 延迟线必须被清空：reset 后第一次 tick 读到的是全 0。
        let frame = [1.0f32, 1.0];
        let mut out = [9.0f32; 2];
        lim.tick_frame(&frame, &mut out);
        assert_eq!(out, [0.0, 0.0], "reset 后延迟线应是空的");
    }

    #[test]
    fn threshold_is_clamped() {
        let lim = Limiter::new(5.0, 10.0, 48_000, 2);
        assert!(lim.threshold <= 0.999);
        let lim2 = Limiter::new(-1.0, 10.0, 48_000, 2);
        assert!(lim2.threshold >= 0.05);
    }

    #[test]
    fn short_buffers_are_ignored() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000, 2);
        let mut out = [0.0f32; 2];
        lim.tick_frame(&[0.5], &mut out);
        assert_eq!(out, [0.0, 0.0], "缓冲长度不足时不应改动输出");
        assert_eq!(lim.gain(), 1.0);
    }

    #[test]
    fn one_gain_per_frame_across_channels() {
        let mut lim = Limiter::new(0.99, 60.0, 48_000, 2);
        let frame = [1.2f32, 0.3];
        let mut out = [0.0f32; 2];
        for _ in 0..(LOOKAHEAD_FRAMES + 64) {
            lim.tick_frame(&frame, &mut out);
        }
        assert!(out[1].abs() > 1e-6, "R 声道不应被压成 0");
        assert!(
            (out[0] / out[1] - 1.2 / 0.3).abs() < 1e-3,
            "整帧必须施加同一增益，实测 L={} R={}",
            out[0],
            out[1]
        );
    }

    #[test]
    fn gain_never_jumps_more_than_ramp() {
        let mut lim = Limiter::new(0.99, 60.0, 48_000, 2);
        let mut frame = [0.0f32; 2];
        let mut out = [0.0f32; 2];
        let mut prev = lim.gain();
        let mut min_gain = f32::MAX;
        for i in 0..4096 {
            let t = i as f64 / 48_000.0;
            let v = (2.0 * std::f64::consts::PI * 440.0 * t).sin() as f32;
            frame[0] = v;
            frame[1] = v;
            lim.tick_frame(&frame, &mut out);
            let g = lim.gain();
            let delta = (g - prev).abs();
            assert!(
                delta <= RAMP + 1e-5,
                "第 {i} 帧增益跳变 {delta} 超过 RAMP {RAMP}"
            );
            prev = g;
            min_gain = min_gain.min(g);
        }
        assert!(
            min_gain < 1.0,
            "满幅正弦应触发限幅（最小增益 {min_gain}）"
        );
    }

    #[test]
    fn lookahead_frames_is_reported() {
        let lim = Limiter::new(0.99, 60.0, 48_000, 2);
        assert_eq!(lim.lookahead_frames(), LOOKAHEAD_FRAMES);
    }
}

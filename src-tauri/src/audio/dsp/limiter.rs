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
//! **这段论证完全依赖「峰值窗口长度 = `LOOKAHEAD_FRAMES + 1`」**。
//! 若窗口只有 `LOOKAHEAD_FRAMES` 帧，`p_out` 会在第 `t` 次调用时**刚好滑出窗口**，
//! `target` 变回 `1.0` 并走释放分支（增益回升一步），这一步回升恰好作用在
//! 正要输出的那一帧上，输出就会超过阈值。详见 `peaks` 字段的注释。
//!
//! ## 非有限值（Inf / NaN）
//!
//! 输出处有兜底：任何非有限值都被替换成 `0.0`，**绝不会直达声卡**。
//! `peak` 由 `>` 归约得到，而与 NaN 的比较恒为 false，所以 NaN 帧进不了
//! 峰值窗口、`peak` 永远不会是 NaN；`peak == +Inf` 时 `threshold / +Inf = 0.0`，
//! 增益在 32 帧内线性降到 0，Inf 走出延迟线时 `Inf * 0.0 = NaN` 同样被兜底拦掉。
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
    /// 窗口必须**同时**覆盖「即将输出的那一帧」与「当前帧」，两端相距
    /// `LOOKAHEAD_FRAMES` 帧，共 `LOOKAHEAD_FRAMES + 1` 帧。`33` 是**最小充分值**
    /// （取 34 也安全，取 32 会超阈值）。
    ///
    /// ## 为什么不能只留 `LOOKAHEAD_FRAMES`（32）帧
    ///
    /// 注意真正的原因**不是**「增益来不及降到位」——实测增益在峰值进入窗口后的
    /// 第 28 次调用就已降到 `target`，比输出时刻（第 32 次调用）还早 4 帧，
    /// 完全来得及。真正的问题是：
    ///
    /// 窗口只有 32 帧时，输出那一帧的峰值在第 32 次调用时**刚好滑出窗口**
    /// → `target` 变回 `1.0` → 走**释放分支**（`gain = target + (gain - target) * coeff`）
    /// → 增益**回升一步**，而这一步回升恰好作用在正要输出的那一帧上。
    ///
    /// 实测（稀疏 10.0 脉冲，阈值 0.99）：
    /// - `peaks = 32` → 输出峰值 **0.99312772 > 0.99** ❌
    /// - `peaks = 33` → 输出峰值 **0.99000001** ✅
    ///
    /// **要调的是窗口长度，不是 `RAMP`**——把 `RAMP` 调大只会让增益掉得更陡，
    /// 掩盖不了「输出帧峰值已滑出窗口」这个事实。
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
        // 释放时间与线性斜坡 `RAMP` 的关系（只影响「相邻两帧增益变化 ≤ RAMP」
        // 这一性质，不影响「输出不超阈值」）：
        //
        // 恢复分支每帧最大升幅 = (target - gain) * (1 - coeff) ≤ 1 - coeff。
        // 要让它不超过 `RAMP = 1 / LOOKAHEAD_FRAMES`，需要
        // `coeff ≥ 1 - 1 / LOOKAHEAD_FRAMES = (L - 1) / L`。
        // 代入 `coeff = exp(-1000 / (release_ms * sr))`：
        //   `1000 / (release_ms * sr) ≤ ln(L / (L - 1))`
        //   ⟹ `release_ms ≥ 1000 / (ln(L / (L - 1)) * sr)` ≈ `31497 / sr`
        //   （48kHz 下 ≈ 0.656ms）。
        //
        // 验证：`release_ms = 0.1`（钳制下限）@48kHz → `coeff = 0.81193`，
        // 最大升幅 **0.188 > RAMP 0.03125**；`release_ms = 60`（生产配置）
        // → 最大升幅 0.00034716，余量约 90 倍。
        //
        // **这里只做断言，不改变 `release_ms` 的钳制行为**（钳制下限仍是
        // 0.1ms，属于既有约定）；`debug_assert!` 在 release 构建中被编译掉，
        // 且 `new` 只在引擎构造期调用，不在音频回调里，零实时风险。
        let l = LOOKAHEAD_FRAMES as f64;
        let min_release_ms = 1000.0 / (l / (l - 1.0)).ln() / sr;
        debug_assert!(
            ms >= min_release_ms,
            "release_ms 过小（{ms}ms @ {sr}Hz，最小需 {min_release_ms}ms）：恢复分支的单帧升幅会超过 RAMP"
        );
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
    /// 3. `target = threshold / peak`（未超阈值则为 1.0）。
    ///    `peak == +Inf` 时 `target = 0.0`，增益被压到 0（**不能**因为
    ///    「非有限」就跳回 `1.0`，否则 Inf 会原样输出）；
    /// 4. 增益下降走线性斜坡、恢复走指数释放；
    /// 5. **整帧施加同一个增益**（消除跨声道调制），并在输出处把任何
    ///    非有限值（Inf / NaN）兜底成 `0.0`，**绝不交给声卡**。
    ///
    /// `frame` / `out` 长度不足一个声道帧时本方法把 `out` 整块清零后返回，
    /// 绝不越界、也**绝不留下陈旧值**（调用方会把 `out` 整块推入输出缓冲，
    /// 留着上一帧的值等于把它重复一遍 → 爆音）。
    ///
    /// **实时安全**：不分配内存、不加锁、不 panic。
    pub fn tick_frame(&mut self, frame: &[f32], out: &mut [f32]) {
        let ch = self.channels;
        if ch == 0 || frame.len() < ch || out.len() < ch {
            // 缓冲长度不足：必须把 `out` 清零，绝不能「什么都不写」。
            // 早退若不写 `out`，调用方（`DspChain`）会把上一帧的陈旧值
            // 整块推入输出缓冲 → 重复样本 → 爆音。
            out.fill(0.0);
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
        //
        //    **这里故意不加 `peak.is_finite()`**：加上会让 `peak == +Inf` 时
        //    整个条件为假、走 `else` 得到 `target = 1.0`，等于放任 Inf 原样
        //    输出，并且让 Inf 占据窗口的那 33 帧里其他超阈值帧完全失去保护。
        //
        //    非有限值的三种情况：
        //    - `peak` **永远不会是 NaN**：它由 `>` 归约得到，而与 NaN 的比较
        //      恒为 false，所以 NaN 帧根本进不了峰值窗口（`frame_peak` 也是
        //      同理）。万一它真的变成 NaN，`NaN > threshold` 为 false 会走
        //      `else` 分支得到 `target = 1.0`，增益朝 1.0 正常推进，
        //      **不会产生 NaN 增益污染后续状态**；
        //    - `peak == +Inf`：`threshold / +Inf == 0.0`，目标增益为 0，
        //      增益在 32 帧内线性降到 0；Inf 走出延迟线时 `Inf * 0.0 = NaN`，
        //      被第 5 步的输出兜底拦成 0.0，**绝不会直达声卡**；
        //      同时窗口内其他超阈值帧也被这 32 帧的深度压缩覆盖
        //      （回归测试 `inf_frame_is_zeroed_and_window_stays_protected`）。
        let target = if peak > self.threshold {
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
        // 防御性兜底：`target` 恒为有限值（`threshold ∈ [0.05, 0.999]`，
        // `peak > threshold > 0`），因此 `gain` 也恒为有限值；这一行只是
        // 万一未来改动破坏该不变量时不让 NaN 增益污染后续所有帧。
        if !self.gain.is_finite() {
            self.gain = 1.0;
        }

        // 5) 整帧同一增益；**输出处兜底非有限值**（Inf / NaN 样本绝不能直达声卡）。
        for v in out.iter_mut().take(ch) {
            let y = *v * self.gain;
            *v = if y.is_finite() { y } else { 0.0 };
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

    /// 声道数（构造时固定，等于延迟线宽度 / 每帧样本数）。
    ///
    /// 调用方（`DspChain`）必须保证喂进来的 `frame` / `out` 长度都 ≥ 这个值，
    /// 否则 `tick_frame` 会走早退分支并把 `out` 清零。
    pub fn channels(&self) -> usize {
        self.channels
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
    fn short_buffers_zero_the_output_instead_of_leaving_stale_values() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000, 2);
        // 预填哨兵值：早退分支必须把 `out` 清零，而不是留着上一帧的陈旧值
        // （`DspChain` 会把 `out` 整块推入输出缓冲，留旧值 = 重复样本 = 爆音）。
        let mut out = [9.0f32; 2];
        lim.tick_frame(&[0.5], &mut out);
        assert_eq!(
            out,
            [0.0, 0.0],
            "缓冲长度不足时必须清零输出，不得保留陈旧值"
        );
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
        // 用相对误差而不是绝对误差：旧实现的偏差实测 0.00104，原先 1e-3 的
        // 绝对容差只剩 4% 余量；1e-5 相对误差对 f32 舍入（~5e-7）仍有 20 倍余量。
        let expected = 1.2 / 0.3;
        let ratio = out[0] / out[1];
        let rel_err = (ratio - expected).abs() / expected;
        assert!(
            rel_err < 1e-5,
            "整帧必须施加同一增益，实测 L={} R={}（比值 {ratio}，相对误差 {rel_err}）",
            out[0],
            out[1]
        );
    }

    /// 稀疏巨幅脉冲：窗口长度必须是 `LOOKAHEAD_FRAMES + 1`，否则超阈值。
    ///
    /// 这是**唯一**能区分「窗口长度对不对」的测试，替代了原先那个数学恒真的
    /// `gain_never_jumps_more_than_ramp`（相邻两帧增益变化 ≤ RAMP：下降分支
    /// 由构造保证、恢复分支生产配置下最大升幅 0.00034716 << RAMP 0.03125，
    /// 余量 90 倍，等于没测；旧实现同样能通过）。
    ///
    /// 机制：峰值走出延迟线那一刻（第 32 次调用）如果窗口只有 32 帧，
    /// 该峰值刚好滑出窗口 → `target` 变回 1.0 → 走释放分支 → 增益回升一步，
    /// 而这一步回升恰好作用在正要输出的那一帧上。
    /// 实测 `peaks = 32` 输出峰值 0.99312772 > 0.99，`peaks = 33` 为 0.99000001。
    #[test]
    fn sparse_pulse_never_exceeds_threshold() {
        let mut lim = Limiter::new(0.99, 60.0, 48_000, 2);
        let mut frame = [0.0f32; 2];
        let mut out = [0.0f32; 2];
        let mut peak = 0.0_f32;
        // 每 256 帧打一个 10.0 的脉冲，脉冲之间是静音（窗口被完全清空）。
        for i in 0..4096 {
            let v = if i % 256 == 100 { 10.0 } else { 0.0 };
            frame[0] = v;
            frame[1] = v;
            lim.tick_frame(&frame, &mut out);
            peak = peak.max(out[0].abs()).max(out[1].abs());
        }
        assert!(
            peak <= 0.99 + 1e-5,
            "稀疏脉冲输出峰值 {peak} 超过阈值 0.99（峰值窗口长度不足？）"
        );
        // 同时必须真的贴近阈值——否则「输出恒为 0」也能骗过上面那条断言。
        assert!(
            peak > 0.98,
            "稀疏脉冲应被限到贴近阈值而不是被压成静音，实测 {peak}"
        );
    }

    /// NaN 帧：不得污染窗口、不得污染增益，输出必须被兜底成有限值。
    #[test]
    fn nan_frame_does_not_poison_gain_and_is_zeroed_on_output() {
        let mut lim = Limiter::new(0.99, 60.0, 48_000, 2);
        let mut out = [0.0f32; 2];
        // 先把延迟线填满 0.5（远低于阈值，增益保持 1.0）。
        for _ in 0..(LOOKAHEAD_FRAMES + 8) {
            lim.tick_frame(&[0.5, 0.5], &mut out);
        }
        assert!(
            (lim.gain() - 1.0).abs() < 1e-6,
            "安静信号下增益应保持 1.0，实测 {}",
            lim.gain()
        );
        // 注入一帧 NaN（左声道）。
        lim.tick_frame(&[f32::NAN, 0.5], &mut out);
        // NaN 不参与峰值计算（`NaN > x` 恒为 false），增益必须仍是有限值且不被压低。
        assert!(lim.gain().is_finite(), "NaN 帧不得让增益变成非有限值");
        assert!(
            (lim.gain() - 1.0).abs() < 1e-6,
            "NaN 帧不应影响增益，实测 {}",
            lim.gain()
        );
        // 把 NaN 那一帧挤出延迟线，逐帧断言输出恒为有限值。
        for _ in 0..(LOOKAHEAD_FRAMES + 8) {
            lim.tick_frame(&[0.5, 0.5], &mut out);
            assert!(
                out[0].is_finite() && out[1].is_finite(),
                "输出不得含非有限值，实测 {out:?}"
            );
            assert!(lim.gain().is_finite(), "增益必须始终是有限值");
        }
        // 限幅器必须仍然正常工作：1.5 的输入必须被压回阈值内。
        let peak = run_const(&mut lim, 1.5, LOOKAHEAD_FRAMES + 64, 2);
        assert!(
            peak <= 0.99 + 1e-5,
            "NaN 之后限幅器必须仍然生效，实测 {peak}"
        );
    }

    /// Inf 帧：必须被兜底成 0，且不得让窗口内其他超阈值帧失去保护。
    ///
    /// 这是本轮修复的核心回归：旧代码把 `peak.is_finite()` 放在 `&&` 里，
    /// `peak == +Inf` 时整个条件为假 → 走 `else` → `target = 1.0`，
    /// 于是 (1) Inf 原样输出给声卡；(2) Inf 占据窗口的 33 帧内其他超阈值帧
    /// 完全失去保护（验证者构造「帧 5 = Inf，帧 10~30 = 1.5」实测输出 1.2656）。
    #[test]
    fn inf_frame_is_zeroed_and_window_stays_protected() {
        let mut lim = Limiter::new(0.99, 60.0, 48_000, 2);
        let mut out = [0.0f32; 2];
        let mut peak = 0.0_f32;
        for i in 0..96 {
            // 第 5 帧 = +Inf，第 10~30 帧 = 1.5（超阈值），其余 = 0.1。
            let v = if i == 5 {
                f32::INFINITY
            } else if (10..=30).contains(&i) {
                1.5
            } else {
                0.1
            };
            lim.tick_frame(&[v, v], &mut out);
            assert!(
                out[0].is_finite() && out[1].is_finite(),
                "第 {i} 帧输出含非有限值 {out:?}（Inf 直达声卡 = 硬削波爆音）"
            );
            assert!(lim.gain().is_finite(), "第 {i} 帧增益变成非有限值");
            peak = peak.max(out[0].abs()).max(out[1].abs());
        }
        assert!(
            peak <= 0.99 + 1e-5,
            "Inf 不得让窗口内的超阈值帧失去保护，实测峰值 {peak}"
        );
    }

    #[test]
    fn lookahead_frames_is_reported() {
        let lim = Limiter::new(0.99, 60.0, 48_000, 2);
        assert_eq!(lim.lookahead_frames(), LOOKAHEAD_FRAMES);
    }

    #[test]
    fn channels_is_reported() {
        let lim = Limiter::new(0.99, 60.0, 48_000, 2);
        assert_eq!(lim.channels(), 2);
        // 构造参数为 0 时必须钳到 1，绝不能造出 0 声道（延迟线长度为 0）。
        assert_eq!(Limiter::new(0.99, 60.0, 48_000, 0).channels(), 1);
    }
}

//! 10 段均衡器（架构 §2.2、§4.3 `Equalizer`）。
//!
//! 10 个 RBJ peaking biquad 串联，中心频率见 [`EQ_FREQS`]，Q 固定 1.414。
//! 参数变更时用 20ms 线性过渡，避免增益突变产生爆音。
//!
//! **实时安全**：`process` / `set_gains` / `reset` 均不分配内存、不加锁。

use super::biquad::Biquad;

/// 10 段均衡器的中心频率（Hz）。
pub const EQ_FREQS: [f32; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// 每段固定 Q 值。
pub const EQ_Q: f32 = 1.414;

/// 单段增益允许范围（dB）。
pub const EQ_MAX_GAIN_DB: f32 = 15.0;

/// 增益过渡时长（毫秒）。
const TRANSITION_MS: u32 = 20;

/// 过渡计算粒度（帧）。越小越平滑，越大越省 CPU。
const BLOCK_FRAMES: usize = 64;

/// 10 段均衡器。
#[derive(Clone, Debug)]
pub struct Equalizer {
    bands: [Biquad; 10],
    enabled: bool,
    targets: [f32; 10],
    current: [f32; 10],
    sample_rate: u32,
}

impl Equalizer {
    /// 以给定采样率构造一个全平（0dB）均衡器。
    pub fn new(sample_rate: u32) -> Self {
        let bands = std::array::from_fn(|i| Biquad::peaking(EQ_FREQS[i], EQ_Q, 0.0, sample_rate));
        Self {
            bands,
            enabled: false,
            targets: [0.0; 10],
            current: [0.0; 10],
            sample_rate: sample_rate.max(1),
        }
    }

    /// 设置 10 段目标增益（dB），实际增益会在 20ms 内平滑过渡。
    pub fn set_gains(&mut self, gains_db: [f32; 10]) {
        for (i, g) in gains_db.iter().enumerate() {
            let v = if g.is_finite() { *g } else { 0.0 };
            self.targets[i] = v.clamp(-EQ_MAX_GAIN_DB, EQ_MAX_GAIN_DB);
        }
    }

    /// 开关均衡器。关闭时 `process` 直接返回，不做任何运算。
    pub fn set_enabled(&mut self, on: bool) {
        self.enabled = on;
    }

    /// 当前是否启用。
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// 当前目标增益（dB）。
    pub fn gains(&self) -> [f32; 10] {
        self.targets
    }

    /// 就地处理一段交织样本。
    ///
    /// `channels` 为交织声道数；`buf.len()` 必须是声道数的整数倍（多余尾部会被忽略）。
    pub fn process(&mut self, buf: &mut [f32], channels: u16) {
        if !self.enabled {
            return;
        }
        let ch = usize::from(channels.max(1));
        let frames = buf.len() / ch;
        if frames == 0 {
            return;
        }

        let mut frame = 0usize;
        while frame < frames {
            self.advance_gains();
            let end = (frame + BLOCK_FRAMES).min(frames);
            for band in self.bands.iter_mut() {
                for f in frame..end {
                    let base = f * ch;
                    for c in 0..ch {
                        let y = band.tick(f64::from(buf[base + c]), c);
                        buf[base + c] = y as f32;
                    }
                }
            }
            frame = end;
        }
    }

    /// 清空所有滤波器的延迟状态，并把当前增益对齐到目标值。
    pub fn reset(&mut self) {
        for band in self.bands.iter_mut() {
            band.reset();
        }
        self.current = self.targets;
        for i in 0..10 {
            self.bands[i].set_peaking(EQ_FREQS[i], EQ_Q, self.current[i], self.sample_rate);
        }
    }

    /// 把当前增益向目标推进一个 block，并按需重算系数。
    fn advance_gains(&mut self) {
        if self.current == self.targets {
            return;
        }
        let transition_frames =
            (u64::from(self.sample_rate) * u64::from(TRANSITION_MS) / 1000).max(1) as f32;
        let alpha = (BLOCK_FRAMES as f32 / transition_frames).clamp(0.0, 1.0);

        for i in 0..10 {
            let delta = self.targets[i] - self.current[i];
            if delta.abs() <= 0.01 {
                self.current[i] = self.targets[i];
            } else {
                self.current[i] += delta * alpha;
            }
            self.bands[i].set_peaking(EQ_FREQS[i], EQ_Q, self.current[i], self.sample_rate);
        }
    }
}

impl Default for Equalizer {
    fn default() -> Self {
        Self::new(48_000)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn rms_db(buf: &[f32]) -> f64 {
        let sum: f64 = buf.iter().map(|s| f64::from(*s) * f64::from(*s)).sum();
        let n = buf.len().max(1) as f64;
        10.0 * (sum / n).log10()
    }

    fn tone(freq: f32, sample_rate: u32, len: usize) -> Vec<f32> {
        (0..len)
            .map(|i| {
                let t = i as f64 / f64::from(sample_rate);
                (2.0 * std::f64::consts::PI * f64::from(freq) * t).sin() as f32
            })
            .collect()
    }

    #[test]
    fn disabled_equalizer_is_passthrough() {
        let mut eq = Equalizer::new(48_000);
        eq.set_gains([12.0; 10]);
        let mut buf = tone(1000.0, 48_000, 4096);
        let original = buf.clone();
        eq.process(&mut buf, 2);
        assert_eq!(buf, original);
    }

    #[test]
    fn band_gain_matches_target() {
        let sr = 48_000;
        let mut eq = Equalizer::new(sr);
        eq.set_enabled(true);
        eq.set_gains([0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 0.0, 0.0, 0.0, 0.0]);
        eq.reset();

        let mut buf = tone(1000.0, sr, 48_000);
        let before = rms_db(&buf[24_000..]);
        eq.process(&mut buf, 1);
        let after = rms_db(&buf[24_000..]);
        let delta = after - before;
        assert!(
            (delta - 12.0).abs() < 0.6,
            "1kHz 段应提升约 12dB，实测 {delta:.2}dB"
        );
    }

    #[test]
    fn gains_are_clamped() {
        let mut eq = Equalizer::new(48_000);
        eq.set_gains([99.0, -99.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        let g = eq.gains();
        assert_eq!(g[0], EQ_MAX_GAIN_DB);
        assert_eq!(g[1], -EQ_MAX_GAIN_DB);
    }

    #[test]
    fn non_finite_gains_fall_back_to_zero() {
        let mut eq = Equalizer::new(48_000);
        eq.set_gains([
            f32::NAN,
            f32::INFINITY,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ]);
        let g = eq.gains();
        assert_eq!(g[0], 0.0);
        assert_eq!(g[1], 0.0);
    }

    #[test]
    fn transition_is_gradual() {
        let sr = 48_000;
        let mut eq = Equalizer::new(sr);
        eq.set_enabled(true);
        eq.set_gains([0.0; 10]);
        eq.reset();
        // 突然拉到 +12dB，前 64 帧内增益应处于中间值
        eq.set_gains([12.0; 10]);
        let mut buf = tone(31.0, sr, 64);
        let before = rms_db(&buf);
        eq.process(&mut buf, 1);
        let after = rms_db(&buf);
        let delta = after - before;
        assert!(delta < 11.0, "过渡期内增益不应一步到位，实测 {delta:.2}dB");
    }

    #[test]
    fn reset_aligns_current_to_target() {
        let mut eq = Equalizer::new(48_000);
        eq.set_gains([6.0; 10]);
        eq.reset();
        assert_eq!(eq.current, eq.targets);
    }

    #[test]
    fn stereo_state_is_independent() {
        let sr = 48_000;
        let mut eq = Equalizer::new(sr);
        eq.set_enabled(true);
        eq.set_gains([0.0, 0.0, 0.0, 0.0, 0.0, 6.0, 0.0, 0.0, 0.0, 0.0]);
        eq.reset();
        // 左声道有信号、右声道静音
        let mut buf = Vec::new();
        for i in 0..4800 {
            let t = i as f64 / f64::from(sr);
            buf.push((2.0 * std::f64::consts::PI * 1000.0 * t).sin() as f32);
            buf.push(0.0);
        }
        eq.process(&mut buf, 2);
        // 右声道应保持接近静音（仅极小串扰）
        let right: f32 = buf.iter().skip(1).step_by(2).map(|v| v.abs()).sum();
        assert!(right < 1e-3, "右声道应保持静音，实测能量 {right}");
    }
}

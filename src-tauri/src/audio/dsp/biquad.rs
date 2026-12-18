//! RBJ 双二阶滤波器（架构 §2.2「10 段均衡器」、§4.3 `Biquad`）。
//!
//! 系数公式来自 Robert Bristow-Johnson 的 *Cookbook formulae for audio
//! equalizer biquad filter coefficients*（peaking EQ）。滤波器结构采用
//! Transposed Direct Form II，每个声道两格延迟状态。
//!
//! **实时安全**：`tick` 与 `reset` 不分配内存、不加锁、不 panic。

use std::f64::consts::PI;

/// 双二阶滤波器（每声道一份延迟状态，最多支持 2 个独立声道状态）。
///
/// 声道数超过 2 时，多余声道复用 `ch & 1` 的状态槽（5.1 / 7.1 场景下
/// 滤波器状态共享，听感上可接受，架构 §4.3 规定的字段形状即为 `[f64; 2]`）。
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    /// 前馈系数 b0（已按 a0 归一化）。
    pub b0: f64,
    /// 前馈系数 b1。
    pub b1: f64,
    /// 前馈系数 b2。
    pub b2: f64,
    /// 反馈系数 a1。
    pub a1: f64,
    /// 反馈系数 a2。
    pub a2: f64,
    /// 延迟状态 1（按声道）。
    pub z1: [f64; 2],
    /// 延迟状态 2（按声道）。
    pub z2: [f64; 2],
}

impl Biquad {
    /// 计算 peaking EQ 的归一化系数 `(b0, b1, b2, a1, a2)`。
    ///
    /// `gain_db` 为 0 时系数退化为直通（b = a）。
    pub fn peaking_coeffs(freq: f32, q: f32, gain_db: f32, sample_rate: u32) -> [f64; 5] {
        let fs = f64::from(sample_rate.max(1));
        let f = f64::from(freq).clamp(1.0, fs * 0.49);
        let q = f64::from(q).max(0.05);
        let a = 10.0_f64.powf(f64::from(gain_db) / 40.0);
        let w0 = 2.0 * PI * f / fs;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);

        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;

        let norm = if a0.abs() < f64::EPSILON { 1.0 } else { a0 };
        [b0 / norm, b1 / norm, b2 / norm, a1 / norm, a2 / norm]
    }

    /// 构造一个 peaking EQ 滤波器。
    pub fn peaking(freq: f32, q: f32, gain_db: f32, sample_rate: u32) -> Self {
        let c = Self::peaking_coeffs(freq, q, gain_db, sample_rate);
        Self {
            b0: c[0],
            b1: c[1],
            b2: c[2],
            a1: c[3],
            a2: c[4],
            z1: [0.0; 2],
            z2: [0.0; 2],
        }
    }

    /// 只更新系数，保留延迟状态（用于均衡器参数平滑过渡）。
    pub fn set_peaking(&mut self, freq: f32, q: f32, gain_db: f32, sample_rate: u32) {
        let c = Self::peaking_coeffs(freq, q, gain_db, sample_rate);
        self.b0 = c[0];
        self.b1 = c[1];
        self.b2 = c[2];
        self.a1 = c[3];
        self.a2 = c[4];
    }

    /// 处理单个样本。`ch` 为声道下标。
    #[inline]
    pub fn tick(&mut self, x: f64, ch: usize) -> f64 {
        let idx = ch & 1;
        let y = self.b0 * x + self.z1[idx];
        self.z1[idx] = self.b1 * x - self.a1 * y + self.z2[idx];
        self.z2[idx] = self.b2 * x - self.a2 * y;
        y
    }

    /// 清空延迟状态。
    pub fn reset(&mut self) {
        self.z1 = [0.0; 2];
        self.z2 = [0.0; 2];
    }
}

impl Default for Biquad {
    fn default() -> Self {
        Self::peaking(1000.0, 1.414, 0.0, 48_000)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 用正弦波测量滤波器在某个频点的实际增益（dB）。
    ///
    /// `center_hz` 是滤波器中心频率，`probe_hz` 是用来激励的正弦频率。
    fn measure_gain_db_at(center_hz: f32, probe_hz: f32, gain_db: f32, sample_rate: u32) -> f64 {
        let mut biquad = Biquad::peaking(center_hz, 1.414, gain_db, sample_rate);
        let total = sample_rate as usize * 2;
        let settle = sample_rate as usize / 2;
        let mut peak_in = 0.0_f64;
        let mut peak_out = 0.0_f64;
        for i in 0..total {
            let t = i as f64 / f64::from(sample_rate);
            let x = (2.0 * PI * f64::from(probe_hz) * t).sin();
            let y = biquad.tick(x, 0);
            if i >= settle {
                peak_in = peak_in.max(x.abs());
                peak_out = peak_out.max(y.abs());
            }
        }
        20.0 * (peak_out / peak_in).log10()
    }

    /// 中心频率与探测频率相同时的便捷写法。
    fn measure_gain_db(freq: f32, gain_db: f32, sample_rate: u32) -> f64 {
        measure_gain_db_at(freq, freq, gain_db, sample_rate)
    }

    #[test]
    fn zero_gain_is_transparent() {
        let mut biquad = Biquad::peaking(1000.0, 1.414, 0.0, 48_000);
        for i in 0..2000 {
            let x = (i as f64 * 0.01).sin();
            let y = biquad.tick(x, 0);
            assert!((y - x).abs() < 1e-9, "直通滤波器应保持输入不变");
        }
    }

    #[test]
    fn one_khz_band_hits_plus_twelve_db() {
        let measured = measure_gain_db(1000.0, 12.0, 48_000);
        assert!(
            (measured - 12.0).abs() < 0.5,
            "1kHz +12dB 实测 {measured:.2}dB，应接近 12dB"
        );
    }

    #[test]
    fn one_khz_band_hits_minus_twelve_db() {
        let measured = measure_gain_db(1000.0, -12.0, 48_000);
        assert!(
            (measured + 12.0).abs() < 0.5,
            "1kHz -12dB 实测 {measured:.2}dB，应接近 -12dB"
        );
    }

    #[test]
    fn far_band_is_untouched() {
        // 31Hz 提升 12dB 时，10kHz 处增益应接近 0dB
        let measured = measure_gain_db_at(31.0, 10_000.0, 12.0, 48_000);
        assert!(
            measured.abs() < 0.5,
            "远端频点增益应接近 0dB，实测 {measured:.2}"
        );
    }

    #[test]
    fn channels_have_independent_state() {
        let mut biquad = Biquad::peaking(1000.0, 1.414, 6.0, 48_000);
        let _ = biquad.tick(0.5, 0);
        assert!(biquad.z1[0] != 0.0);
        assert_eq!(biquad.z1[1], 0.0);
    }

    #[test]
    fn reset_clears_state() {
        let mut biquad = Biquad::peaking(1000.0, 1.414, 6.0, 48_000);
        for _ in 0..100 {
            let _ = biquad.tick(0.9, 1);
        }
        biquad.reset();
        assert_eq!(biquad.z1, [0.0; 2]);
        assert_eq!(biquad.z2, [0.0; 2]);
    }

    #[test]
    fn set_peaking_keeps_state() {
        let mut biquad = Biquad::peaking(1000.0, 1.414, 0.0, 48_000);
        let _ = biquad.tick(0.4, 0);
        let before = biquad.z1;
        biquad.set_peaking(1000.0, 1.414, 6.0, 48_000);
        assert_eq!(biquad.z1, before);
        assert!(biquad.b0 > 1.0);
    }
}

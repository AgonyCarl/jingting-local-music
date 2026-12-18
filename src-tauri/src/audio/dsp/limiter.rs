//! 软限幅器（架构 §4.3 `Limiter`）。
//!
//! 峰值包络跟随 + 瞬时攻击 / 指数释放。用于响度归一化增益之后的防削波，
//! 架构 §2.2 明确规定「不做实时 AGC」，因此这里只做静态增益后的安全兜底。
//!
//! **实时安全**：`tick` 不分配内存、不加锁、不 panic。

/// 软限幅器。
#[derive(Clone, Copy, Debug)]
pub struct Limiter {
    /// 阈值（线性幅度），建议 0.89 ~ 0.98。
    pub threshold: f32,
    /// 释放系数（0..1），越接近 1 释放越慢。
    pub release_coeff: f32,
    /// 当前包络（线性幅度）。
    env: f32,
}

impl Limiter {
    /// 构造限幅器。
    ///
    /// `release_ms` 为释放时间常数（毫秒），`sample_rate` 为工作采样率。
    pub fn new(threshold: f32, release_ms: f32, sample_rate: u32) -> Self {
        let sr = f64::from(sample_rate.max(1));
        let ms = f64::from(if release_ms.is_finite() {
            release_ms.max(0.1)
        } else {
            50.0
        });
        let coeff = (-1.0 / (ms * sr / 1000.0)).exp();
        Self {
            threshold: threshold.clamp(0.05, 0.999),
            release_coeff: coeff as f32,
            env: 0.0,
        }
    }

    /// 处理单个样本。
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let abs = x.abs();
        if abs > self.env {
            // 瞬时攻击：包络立即追上峰值，避免过冲。
            self.env = abs;
        } else {
            self.env = self.release_coeff * self.env + (1.0 - self.release_coeff) * abs;
        }
        if self.env <= self.threshold || !self.env.is_finite() {
            return x;
        }
        x * (self.threshold / self.env)
    }

    /// 清空包络状态。
    pub fn reset(&mut self) {
        self.env = 0.0;
    }

    /// 当前包络值（诊断用）。
    pub fn envelope(&self) -> f32 {
        self.env
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(0.95, 60.0, 48_000)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn quiet_signal_is_untouched() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000);
        for _ in 0..1000 {
            let y = lim.tick(0.3);
            assert!((y - 0.3).abs() < 1e-6);
        }
    }

    #[test]
    fn loud_signal_is_clamped_to_threshold() {
        let mut lim = Limiter::new(0.9, 50.0, 48_000);
        let y = lim.tick(2.0);
        assert!(y.abs() <= 0.9 + 1e-6, "输出应被限制在阈值内，实测 {y}");
        assert!(y > 0.0);
    }

    #[test]
    fn output_never_exceeds_threshold_on_burst() {
        let mut lim = Limiter::new(0.8, 20.0, 48_000);
        let mut peak = 0.0_f32;
        for i in 0..4800 {
            let x = if i % 2 == 0 { 3.0 } else { -3.0 };
            peak = peak.max(lim.tick(x).abs());
        }
        assert!(peak <= 0.8 + 1e-5, "峰值 {peak} 超过阈值");
    }

    #[test]
    fn envelope_releases_over_time() {
        let mut lim = Limiter::new(0.5, 10.0, 48_000);
        let _ = lim.tick(1.0);
        let peak = lim.envelope();
        for _ in 0..4800 {
            let _ = lim.tick(0.0);
        }
        assert!(lim.envelope() < peak * 0.05, "包络应在释放后回落");
    }

    #[test]
    fn reset_clears_envelope() {
        let mut lim = Limiter::new(0.5, 10.0, 48_000);
        let _ = lim.tick(1.0);
        lim.reset();
        assert_eq!(lim.envelope(), 0.0);
    }

    #[test]
    fn threshold_is_clamped() {
        let lim = Limiter::new(5.0, 10.0, 48_000);
        assert!(lim.threshold <= 0.999);
        let lim2 = Limiter::new(-1.0, 10.0, 48_000);
        assert!(lim2.threshold >= 0.05);
    }
}

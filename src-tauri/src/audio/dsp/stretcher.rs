//! 变速不变调（架构 §2.2、§4.3 `TimeStretcher`）。
//!
//! 采用 `wsola` 0.3.0（MIT，纯 Rust，无 C 依赖，流式 API）。
//! **明确不使用 `rubberband`**（GPL-2.0-or-later，会污染整个产品的许可）。
//!
//! **实时安全**：`set_tempo` / `push` / `pull` / `reset` 不加锁、不 panic。
//! `push` 内部由 wsola 追加到它自己的输入缓冲（`Vec` 摊还增长），
//! 这是该库流式 API 的固有行为，属于架构 §11.8「避免每样本堆分配」的
//! 已知例外：分配是摊还的、极少发生，且不在锁内。

use std::num::{NonZeroU16, NonZeroU32};

use wsola::TimeStretch;

use crate::error::{AppError, AppResult};

/// 变速不变调处理器抽象。
pub trait TimeStretcher: Send {
    /// 设置播放速度倍率（1.0 = 原速，1.5 = 1.5 倍速且音高不变）。
    fn set_tempo(&mut self, tempo: f32);
    /// 喂入交织样本。
    fn push(&mut self, frames: &[f32]);
    /// 拉取处理后的样本，返回实际写入 `out` 的样本数；数据不足时返回 0。
    fn pull(&mut self, out: &mut [f32]) -> usize;
    /// 流结束时冲刷尾部的样本，返回实际写入数。
    fn flush(&mut self, out: &mut [f32]) -> usize;
    /// 丢弃全部缓冲并复位状态（seek / 换源后调用）。
    fn reset(&mut self);
}

/// `wsola` 实现的变速不变调处理器。
#[derive(Debug)]
pub struct WsolaStretcher {
    inner: TimeStretch,
    unit: usize,
}

impl WsolaStretcher {
    /// 以给定采样率与声道数构造。
    ///
    /// 采样率 / 声道数为 0 时返回 [`AppError::InvalidArgument`]，
    /// 不做静默兜底（0 会让 wsola 的分析窗口退化）。
    pub fn new(sample_rate: u32, channels: u16) -> AppResult<Self> {
        let sr = NonZeroU32::new(sample_rate)
            .ok_or_else(|| AppError::InvalidArgument("采样率必须大于 0".into()))?;
        let ch = NonZeroU16::new(channels)
            .ok_or_else(|| AppError::InvalidArgument("声道数必须大于 0".into()))?;
        let inner = TimeStretch::new(sr, ch)
            .map_err(|e| AppError::Decode(format!("变速器初始化失败: {e}")))?;
        let unit = inner.min_output_buff_size().max(1);
        Ok(Self { inner, unit })
    }

    /// 单次 `pull` 的最小输出粒度（样本数）。输出缓冲长度必须是它的整数倍。
    pub fn unit(&self) -> usize {
        self.unit
    }
}

impl TimeStretcher for WsolaStretcher {
    fn set_tempo(&mut self, tempo: f32) {
        self.inner.set_tempo(tempo);
    }

    fn push(&mut self, frames: &[f32]) {
        if frames.is_empty() {
            return;
        }
        self.inner.push(frames);
    }

    fn pull(&mut self, out: &mut [f32]) -> usize {
        let usable = (out.len() / self.unit) * self.unit;
        if usable == 0 {
            return 0;
        }
        match self.inner.pull(&mut out[..usable]) {
            Ok(n) => n.min(usable),
            // NotEnoughInput / BufferNotAligned / NotEnoughBuffer 都视为「暂时没有输出」
            Err(_) => 0,
        }
    }

    fn flush(&mut self, out: &mut [f32]) -> usize {
        self.inner.set_draining();
        self.pull(out)
    }

    fn reset(&mut self) {
        self.inner.reset();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn tone(freq: f32, sample_rate: u32, frames: usize, channels: u16) -> Vec<f32> {
        let ch = usize::from(channels);
        let mut out = Vec::with_capacity(frames * ch);
        for i in 0..frames {
            let t = i as f64 / f64::from(sample_rate);
            let v = (2.0 * std::f64::consts::PI * f64::from(freq) * t).sin() as f32;
            for _ in 0..ch {
                out.push(v);
            }
        }
        out
    }

    #[test]
    fn unit_is_positive_and_channel_aligned() {
        let s = WsolaStretcher::new(48_000, 2).unwrap();
        assert!(s.unit() > 0);
        assert_eq!(s.unit() % 2, 0);
    }

    #[test]
    fn pull_without_input_returns_zero() {
        let mut s = WsolaStretcher::new(48_000, 2).unwrap();
        let mut out = vec![0.0f32; s.unit() * 4];
        assert_eq!(s.pull(&mut out), 0);
    }

    #[test]
    fn faster_tempo_produces_less_output() {
        let sr = 48_000;
        let input = tone(440.0, sr, sr as usize, 2);

        let mut normal = WsolaStretcher::new(sr, 2).unwrap();
        normal.set_tempo(1.0);
        normal.push(&input);
        let mut out_a = vec![0.0f32; normal.unit() * 64];
        let mut total_a = 0usize;
        for _ in 0..16 {
            total_a += normal.pull(&mut out_a);
        }

        let mut fast = WsolaStretcher::new(sr, 2).unwrap();
        fast.set_tempo(2.0);
        fast.push(&input);
        let mut out_b = vec![0.0f32; fast.unit() * 64];
        let mut total_b = 0usize;
        for _ in 0..16 {
            total_b += fast.pull(&mut out_b);
        }

        assert!(total_a > 0, "原速应产生输出");
        assert!(total_b > 0, "倍速应产生输出");
        assert!(
            total_b < total_a,
            "2 倍速输出应少于原速：{total_b} vs {total_a}"
        );
    }

    #[test]
    fn output_is_frame_aligned() {
        let sr = 48_000;
        let mut s = WsolaStretcher::new(sr, 2).unwrap();
        s.push(&tone(440.0, sr, sr as usize / 2, 2));
        let mut out = vec![0.0f32; s.unit() * 8];
        let n = s.pull(&mut out);
        assert_eq!(n % 2, 0, "输出必须是整帧");
        assert_eq!(n % s.unit(), 0, "输出必须是 unit 的整数倍");
    }

    #[test]
    fn unaligned_output_buffer_is_handled() {
        let sr = 48_000;
        let mut s = WsolaStretcher::new(sr, 2).unwrap();
        s.push(&tone(440.0, sr, sr as usize / 2, 2));
        // 故意给一个不是 unit 整数倍的长度
        let mut out = vec![0.0f32; s.unit() * 4 + 3];
        let n = s.pull(&mut out);
        assert!(n.is_multiple_of(s.unit()), "应只写入对齐部分，实际 {n}");
    }

    #[test]
    fn reset_discards_buffered_input() {
        let sr = 48_000;
        let mut s = WsolaStretcher::new(sr, 2).unwrap();
        s.push(&tone(440.0, sr, sr as usize / 2, 2));
        s.reset();
        let mut out = vec![0.0f32; s.unit() * 4];
        assert_eq!(s.pull(&mut out), 0, "reset 后不应再有输出");
    }

    #[test]
    fn flush_emits_tail() {
        let sr = 48_000;
        let mut s = WsolaStretcher::new(sr, 2).unwrap();
        s.push(&tone(440.0, sr, sr as usize / 2, 2));
        let mut out = vec![0.0f32; s.unit() * 32];
        let mut total = 0usize;
        for _ in 0..8 {
            total += s.pull(&mut out);
        }
        total += s.flush(&mut out);
        assert!(total > 0);
    }

    #[test]
    fn invalid_rates_are_rejected() {
        assert!(WsolaStretcher::new(0, 2).is_err());
        assert!(WsolaStretcher::new(48_000, 0).is_err());
    }
}

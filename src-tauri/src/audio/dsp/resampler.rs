//! 重采样（架构 §2.2「rubato 5.1.1 异步重采样」、§4.3 `Resampler`）。
//!
//! 源文件采样率 ≠ 设备采样率时启用（44.1k 文件 → 48k 设备是常见场景）。
//!
//! **关键设计**：重采样器在引擎启动时**一次性构造**（声道数 = 设备声道数、
//! 固定输出块大小），运行期只通过 `Adjustable::set_resample_ratio` 调整比率。
//! 这样音频回调线程**永远不会因为换曲而分配内存**（架构 §11.8 / 红线 2）。
//!
//! **实时安全**：`process` / `set_input_rate` / `reset` 不分配内存、不加锁、不 panic。

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Async, FixedAsync, Resampler as RubatoResampler, SincInterpolationParameters};

use crate::error::{AppError, AppResult};

/// 固定输出块大小（帧）。与设备回调典型帧数同量级，兼顾延迟与 CPU。
pub const CHUNK_FRAMES: usize = 1024;

/// 允许的最大相对比率（覆盖 8kHz ~ 192kHz 源文件对 44.1k/48k 设备）。
const MAX_RELATIVE_RATIO: f64 = 16.0;

/// 输入缓冲容量（样本数），按最大比率预留，运行期不再增长。
const PENDING_CAPACITY: usize = CHUNK_FRAMES * 32 * 8;

/// `rubato` 异步重采样器封装。
pub struct Resampler {
    inner: Box<dyn RubatoResampler<f32> + Send>,
    channels: usize,
    out_rate: u32,
    in_rate: u32,
    pending: Vec<f32>,
    pending_pos: usize,
    block: Vec<f32>,
    /// 累计因缓冲容量不足而丢弃的样本数（诊断用，只增不减）。
    dropped: u64,
}

impl std::fmt::Debug for Resampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Resampler")
            .field("channels", &self.channels)
            .field("in_rate", &self.in_rate)
            .field("out_rate", &self.out_rate)
            .field("buffered", &(self.pending.len() - self.pending_pos))
            .field("dropped", &self.dropped)
            .finish()
    }
}

impl Resampler {
    /// 构造重采样器。
    ///
    /// - `out_rate`：设备采样率（重采样目标）。
    /// - `channels`：设备声道数（也是重采样器声道数）。
    pub fn new(out_rate: u32, channels: u16) -> AppResult<Self> {
        let channels = usize::from(channels.max(1));
        let params = SincInterpolationParameters::default();
        let inner = Async::<f32>::new_sinc(
            1.0,
            MAX_RELATIVE_RATIO,
            &params,
            CHUNK_FRAMES,
            channels,
            FixedAsync::Output,
        )
        .map_err(|e| AppError::AudioDevice(format!("重采样器构造失败: {e}")))?;

        let block_len = CHUNK_FRAMES * channels;
        Ok(Self {
            inner: Box::new(inner),
            channels,
            out_rate: out_rate.max(1),
            in_rate: out_rate.max(1),
            pending: Vec::with_capacity(PENDING_CAPACITY),
            pending_pos: 0,
            block: vec![0.0; block_len],
            dropped: 0,
        })
    }

    /// 累计因缓冲容量不足而丢弃的样本数（诊断用）。
    ///
    /// 正常运行时恒为 0；非 0 说明输出缓冲留的余量不够（放大倍数超预期）。
    pub fn dropped_samples(&self) -> u64 {
        self.dropped
    }

    /// 当前输入采样率。
    pub fn input_rate(&self) -> u32 {
        self.in_rate
    }

    /// 目标（设备）采样率。
    pub fn output_rate(&self) -> u32 {
        self.out_rate
    }

    /// 是否需要重采样（源率 ≠ 目标率）。
    pub fn is_active(&self) -> bool {
        self.in_rate != self.out_rate
    }

    /// 换曲时更新源采样率。
    ///
    /// 只调整比率，不重建对象，因此**不分配内存**。
    pub fn set_input_rate(&mut self, in_rate: u32) {
        let in_rate = in_rate.max(1);
        if in_rate == self.in_rate {
            return;
        }
        self.in_rate = in_rate;
        let ratio = f64::from(self.out_rate) / f64::from(in_rate);
        if let Some(adj) = self.inner.as_adjustable() {
            // 比率越界时静默保持原比率，绝不 panic。
            let _ = adj.set_resample_ratio(
                ratio.clamp(1.0 / MAX_RELATIVE_RATIO, MAX_RELATIVE_RATIO),
                false,
            );
        }
    }

    /// 清空内部缓冲并复位滤波器状态（seek / 换源后调用）。
    pub fn reset(&mut self) {
        self.pending.clear();
        self.pending_pos = 0;
        self.inner.reset();
    }

    /// 把 `input`（设备声道、源采样率）重采样后追加到 `output`（设备采样率）。
    ///
    /// `output` 必须是预分配好的 `Vec`，本方法只会 `extend_from_slice`，
    /// 容量不足时丢弃超出部分并计入 [`Resampler::dropped_samples`]
    /// （安全阀，避免回调内分配）。
    pub fn process(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        let room = self.pending.capacity().saturating_sub(self.pending.len());
        let take = input.len().min(room);
        if take == 0 {
            self.dropped = self.dropped.saturating_add(input.len() as u64);
            return;
        }
        append_bounded(&mut self.pending, &input[..take]);
        self.dropped = self.dropped.saturating_add((input.len() - take) as u64);

        loop {
            let need_frames = self.inner.input_frames_next();
            let need = need_frames * self.channels;
            if need == 0 || self.pending.len() - self.pending_pos < need {
                break;
            }
            let out_frames = self.inner.output_frames_next();
            let out_len = out_frames * self.channels;
            if out_len == 0 || out_len > self.block.len() {
                break;
            }

            let written_frames = {
                let src = &self.pending[self.pending_pos..self.pending_pos + need];
                let adapter_in = match InterleavedSlice::new(src, self.channels, need_frames) {
                    Ok(a) => a,
                    Err(_) => break,
                };
                let mut adapter_out = match InterleavedSlice::new_mut(
                    &mut self.block[..out_len],
                    self.channels,
                    out_frames,
                ) {
                    Ok(a) => a,
                    Err(_) => break,
                };
                match self
                    .inner
                    .process_into_buffer(&adapter_in, &mut adapter_out, None)
                {
                    Ok((_, out_written)) => out_written,
                    Err(_) => break,
                }
            };

            self.pending_pos += need;
            let written = (written_frames * self.channels).min(out_len);
            let lost = append_counted(output, &self.block[..written]);
            self.dropped = self.dropped.saturating_add(lost as u64);
        }

        if self.pending_pos > 0 {
            self.pending.drain(..self.pending_pos);
            self.pending_pos = 0;
        }
    }
}

/// 在不触发分配的前提下追加样本，返回被丢弃的样本数。
pub(crate) fn append_counted(dst: &mut Vec<f32>, src: &[f32]) -> usize {
    let room = dst.capacity().saturating_sub(dst.len());
    let take = src.len().min(room);
    if take > 0 {
        dst.extend_from_slice(&src[..take]);
    }
    src.len() - take
}

/// 在不触发分配的前提下追加样本，超出容量部分丢弃。
pub(crate) fn append_bounded(dst: &mut Vec<f32>, src: &[f32]) {
    let _ = append_counted(dst, src);
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn tone(freq: f32, rate: u32, frames: usize, channels: usize) -> Vec<f32> {
        let mut out = Vec::with_capacity(frames * channels);
        for i in 0..frames {
            let t = i as f64 / f64::from(rate);
            let v = (2.0 * std::f64::consts::PI * f64::from(freq) * t).sin() as f32;
            for _ in 0..channels {
                out.push(v);
            }
        }
        out
    }

    #[test]
    fn construction_succeeds() {
        let r = Resampler::new(48_000, 2).unwrap();
        assert_eq!(r.output_rate(), 48_000);
        assert!(!r.is_active());
    }

    #[test]
    fn upsample_produces_more_frames() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        assert!(r.is_active());

        let input = tone(440.0, 44_100, 44_100, 2);
        let mut out: Vec<f32> = Vec::with_capacity(96_000);
        r.process(&input, &mut out);
        assert!(!out.is_empty(), "应产生输出");
        assert!(
            out.len() > input.len(),
            "48k 输出应多于 44.1k 输入：{} vs {}",
            out.len(),
            input.len()
        );
    }

    #[test]
    fn downsample_produces_fewer_frames() {
        let mut r = Resampler::new(44_100, 2).unwrap();
        r.set_input_rate(96_000);
        let input = tone(440.0, 96_000, 96_000, 2);
        let mut out: Vec<f32> = Vec::with_capacity(96_000);
        r.process(&input, &mut out);
        assert!(!out.is_empty());
        assert!(out.len() < input.len(), "44.1k 输出应少于 96k 输入");
    }

    #[test]
    fn output_is_channel_aligned() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 8192, 2);
        let mut out: Vec<f32> = Vec::with_capacity(32_768);
        r.process(&input, &mut out);
        assert_eq!(out.len() % 2, 0);
    }

    #[test]
    fn reset_clears_pending() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 1024, 2);
        let mut out: Vec<f32> = Vec::with_capacity(8192);
        r.process(&input, &mut out);
        r.reset();
        // reset 后少量输入不足以凑满一个块，输出应为空
        let mut out2: Vec<f32> = Vec::with_capacity(8192);
        r.process(&input[..16], &mut out2);
        assert!(out2.is_empty());
    }

    #[test]
    fn append_bounded_never_allocates() {
        let mut v: Vec<f32> = Vec::with_capacity(4);
        append_bounded(&mut v, &[1.0; 10]);
        assert_eq!(v.len(), 4);
        assert_eq!(v.capacity(), 4);
    }

    #[test]
    fn append_counted_reports_discarded_tail() {
        let mut v: Vec<f32> = Vec::with_capacity(4);
        assert_eq!(append_counted(&mut v, &[1.0; 10]), 6);
        assert_eq!(v.len(), 4);
        assert_eq!(v.capacity(), 4);
        assert_eq!(append_counted(&mut v, &[2.0; 3]), 3, "满了之后全部丢弃");
    }

    #[test]
    fn dropped_stays_zero_when_output_has_room() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 44_100, 2);
        let mut out: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut out);
        assert!(!out.is_empty());
        assert_eq!(r.dropped_samples(), 0, "容量充足时不应丢弃任何样本");
    }

    #[test]
    fn dropped_is_counted_when_output_is_too_small() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 44_100, 2);
        let mut out: Vec<f32> = Vec::with_capacity(1024);
        r.process(&input, &mut out);
        assert!(out.len() <= 1024);
        assert!(
            r.dropped_samples() > 0,
            "输出缓冲过小时应统计被丢弃的样本数"
        );
    }

    #[test]
    fn extreme_ratio_is_clamped_not_panicking() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(1);
        r.set_input_rate(1_000_000);
        let input = tone(440.0, 48_000, 4096, 2);
        let mut out: Vec<f32> = Vec::with_capacity(32_768);
        r.process(&input, &mut out);
        // 只要求不 panic、不越界
        assert!(out.len() <= out.capacity());
    }

    #[test]
    fn mono_channel_count_is_supported() {
        let mut r = Resampler::new(48_000, 1).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 8192, 1);
        let mut out: Vec<f32> = Vec::with_capacity(32_768);
        r.process(&input, &mut out);
        assert!(!out.is_empty());
    }
}

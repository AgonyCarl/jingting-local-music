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

    /// 内部输入缓冲里**尚未被消费**的样本数（诊断用）。
    pub fn buffered_samples(&self) -> usize {
        self.pending.len().saturating_sub(self.pending_pos)
    }

    /// rubato 下一次处理**实际**需要的输入帧数（诊断用，纯字段读，零分配）。
    ///
    /// **这是判断「rubato 内部比率是否真的生效」的唯一可信代理指标**：
    /// [`Resampler::input_rate`] 读的是本结构体自己的 `in_rate` 字段，
    /// 即使 rubato 内部比率与它脱节（本 PR 修的那类 bug）也照样返回正确的值，
    /// 因此**无法暴露脱节**。而 `input_frames_next()` 是 rubato 按**内部**
    /// `resample_ratio` 算出来的，外部字段骗不了它。
    ///
    /// 固定输出块 [`CHUNK_FRAMES`] = 1024 帧时，源率与设备率的差异会直接反映
    /// 在这个数字上（`last_index` 与插值器长度是公共加项，两者相消）：
    ///
    /// - 44.1k → 48k（比率 1.0884）：约 `1024 / 1.0884` ≈ **941** 帧
    /// - 1:1 直通（比率 1.0，即比率被复位后的状态）：**1024** 帧
    ///
    /// 两者相差约 `1024 × (1 − 1/1.0884)` ≈ **83** 帧 —— 诊断日志里看到这个
    /// 差值就说明内部比率生效；看到两者相等就说明比率被复位成了 1.0。
    pub fn next_input_frames(&self) -> usize {
        self.inner.input_frames_next()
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
    /// 只调整比率，不重建对象，因此**不分配内存**
    /// （rubato 5.1.1 的 `Async::set_resample_ratio` 只做范围校验 +
    /// `apply_ratio` + `update_lengths`，全是字段赋值与算术，零分配）。
    ///
    /// **刻意不做「比率未变就早退」**：rubato 的 `Async::reset()` 会把内部
    /// `resample_ratio` / `target_ratio` **一并恢复成构造值**（见
    /// [`Resampler::reset`] 的说明），而本结构体的 `in_rate` 字段并不跟着变。
    /// 早退会让「外部认为已经设过」而「内部其实已被复位」的情况**永久错位**，
    /// 表现为换源 / seek 之后 44.1k 源被当成 1:1 直通（1.0884 倍速、
    /// 音高升约 1.47 半音）。重复施加同一个比率是幂等的，代价只有一次
    /// 算术运算，因此这里无条件重设。
    pub fn set_input_rate(&mut self, in_rate: u32) {
        self.in_rate = in_rate.max(1);
        self.apply_ratio(false);
    }

    /// 清空内部缓冲并复位滤波器状态（seek / 换源后调用）。
    ///
    /// **必须同时重新施加比率**：rubato 5.1.1 的 `Async::reset()` 实现是
    ///
    /// ```text
    /// self.resample_ratio = self.resample_ratio_original;
    /// self.target_ratio  = self.resample_ratio_original;
    /// ```
    ///
    /// 也就是把比率**恢复成构造值**。本结构体用 `Async::new_sinc(1.0, ...)`
    /// 构造，所以复位后比率恒为 1.0 —— 只复位不重设，「44.1k 源 → 48k 设备」
    /// 就会退化成 1:1 直通。
    pub fn reset(&mut self) {
        self.apply_ratio(true);
    }

    /// 把当前 `out_rate / in_rate` 重新施加到 rubato（纯算术，零分配）。
    ///
    /// - `reset_state = true`：先清空输入缓冲与滤波器状态（换源 / seek）；
    /// - `reset_state = false`：只改比率，保留已缓冲的样本（同一首曲目内微调）。
    ///
    /// **参数名刻意不叫 `reset`**：`Adjustable::set_resample_ratio` 的第二个
    /// 参数叫 **`ramp`**，语义是「在下一个 chunk 期间从旧比率线性过渡到新比率」，
    /// **不是**「复位内部状态」。换源 / seek 必须**立即**生效，因此这里恒传
    /// `ramp = false`；传 `true` 会让新曲目的第一个 chunk 继续用旧比率处理。
    ///
    /// 比率越界时静默保持原比率，**绝不 panic**（回调内红线 2）。
    fn apply_ratio(&mut self, reset_state: bool) {
        if reset_state {
            self.pending.clear();
            self.pending_pos = 0;
            self.inner.reset();
        }
        let ratio = f64::from(self.out_rate) / f64::from(self.in_rate);
        if let Some(adj) = self.inner.as_adjustable() {
            // 第二个参数是 `ramp`（渐变），必须恒为 `false`：见本方法文档。
            let _ = adj.set_resample_ratio(
                ratio.clamp(1.0 / MAX_RELATIVE_RATIO, MAX_RELATIVE_RATIO),
                false,
            );
        }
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

    /// 回归护栏：`reset()` 之后比率必须保持不变。
    ///
    /// 喂 1 秒 44.1kHz 立体声（88 200 样本）→ 48kHz 输出应约 96 000 样本。
    /// `reset()` 之后再喂同样的音频，输出长度必须仍然约 96 000；
    /// 若比率被复位成 1.0，输出会退化成与输入等长（88 200）。
    ///
    /// **这是有效的回归护栏**：rubato 5.1.1 的 `Async::reset()` 源码明确写着
    /// `self.resample_ratio = self.resample_ratio_original`，也就是**确实会**
    /// 把比率复位成构造值（本结构体构造时传的是 1.0）。因此把
    /// [`Resampler::reset`] 里的 `apply_ratio(true)` 改回去，本测试必然失败
    /// （实测预期 `second ≈ 88 200`，相对漂移 ≈ 0.081 > 0.02）。
    ///
    /// `println!` 的三个数字**需要 `--nocapture` 才能看到**（CI 已配置）。
    #[test]
    fn ratio_survives_reset() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        assert!(r.is_active());
        let input = tone(440.0, 44_100, 44_100, 2);
        assert_eq!(input.len(), 88_200);

        let mut first: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut first);

        r.reset();

        let mut second: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut second);

        println!(
            "ratio_survives_reset: input={} first={} second={}",
            input.len(),
            first.len(),
            second.len()
        );

        assert!(
            first.len() > input.len(),
            "48k 输出应多于 44.1k 输入：first={} input={}",
            first.len(),
            input.len()
        );
        let drift = (second.len() as f64 - first.len() as f64).abs() / first.len() as f64;
        assert!(
            drift < 0.02,
            "reset() 之后比率必须保持不变：first={} second={}（相对漂移 {drift:.4}）",
            first.len(),
            second.len()
        );
        // 显式排除「比率被复位成 1.0」这种退化（输出会与输入等长）。
        assert!(
            second.len() > input.len() / 20 * 21,
            "reset() 之后不应退化成 1:1 直通：second={} input={}",
            second.len(),
            input.len()
        );
    }

    /// 去掉 `set_input_rate` 早退之后的回归护栏。
    ///
    /// 人为把 rubato 内部比率改回 1.0（模拟「内部状态与 `in_rate` 字段脱节」），
    /// 然后用**同一个** `in_rate` 再调一次 `set_input_rate`：
    /// 修复前会早退，比率永久停在 1.0；修复后必须重新施加。
    #[test]
    fn set_input_rate_reapplies_ratio_even_when_unchanged() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 44_100, 2);

        // 人为破坏内部比率（外部 `in_rate` 字段仍是 44_100）。
        if let Some(adj) = r.inner.as_adjustable() {
            adj.set_resample_ratio(1.0, false).unwrap();
        }
        r.pending.clear();
        r.pending_pos = 0;

        // 比率「未变」，但必须被重新施加。
        r.set_input_rate(44_100);

        let mut out: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut out);
        assert!(
            out.len() > input.len() / 20 * 21,
            "set_input_rate 必须重新施加比率：out={} input={}",
            out.len(),
            input.len()
        );
    }

    /// 护栏：[`Resampler::next_input_frames`] 必须反映 rubato 的**内部**比率，
    /// 而不是本结构体自己的 `in_rate` 字段。
    ///
    /// 固定输出块 [`CHUNK_FRAMES`] = 1024 帧时，44.1k→48k（比率 1.0884）每个输出块
    /// 只需要约 `1024 / 1.0884` ≈ 941 个输入帧，1:1 直通需要 1024 个；两者相差
    /// `1024 × (1 − 1/1.0884)` ≈ **83** 帧（`last_index` 与插值器长度是公共加项，
    /// 两者相消）。
    ///
    /// 若这个方法退化成「只读外部字段」，差值会变成 0，诊断日志就失去判读价值。
    #[test]
    fn next_input_frames_reflects_internal_ratio() {
        let mut r = Resampler::new(48_000, 2).unwrap();

        // 1:1 直通（比率 1.0）。
        r.set_input_rate(48_000);
        assert!(!r.is_active());
        let passthrough = r.next_input_frames();

        // 44.1k → 48k（比率 1.0884）。全程不 process，`last_index` 保持构造值，
        // 因此两次读数的差值只由比率决定。
        r.set_input_rate(44_100);
        assert!(r.is_active());
        let upsampling = r.next_input_frames();

        assert!(
            upsampling < passthrough,
            "比率 > 1 时每个输出块需要的输入帧更少：upsampling={upsampling} passthrough={passthrough}"
        );
        let gap = passthrough - upsampling;
        assert!(
            (40..=120).contains(&gap),
            "差值应约 1024 × (1 − 1/1.0884) ≈ 83 帧；实际 {gap}\
             （passthrough={passthrough} upsampling={upsampling}）"
        );
    }

    /// 定性 rubato `Async::reset()` 是否会把内部 `resample_ratio` 复位成构造值。
    ///
    /// 这里**绕过本结构体的修复**（`Resampler::reset` 已经会重新施加比率），
    /// 直接对 `inner` 调 `reset()`，复现修复前「只复位不重设」的路径：
    /// - `second ≈ first` → rubato 保留了比率；
    /// - `second ≈ input` → rubato 把比率复位成了 1.0。
    ///
    /// **rubato 5.1.1 的源码已给出答案**：`Async::reset()` 里写的是
    /// `self.resample_ratio = self.resample_ratio_original;` —— **确实会**复位，
    /// 而本结构体构造时传的原始比率是 1.0。因此**预期 `second ≈ input`**。
    /// 本测试是对该结论的实测复核（rubato 升级后行为若变，这里会打印新数字）。
    ///
    /// 断言只要求落在这两种已知行为之一（排除第三种未知行为），所以它是
    /// **定性测试而不是回归护栏** —— 真正的护栏是 [`ratio_survives_reset`] 与
    /// [`set_input_rate_reapplies_ratio_even_when_unchanged`]。
    ///
    /// `println!` 的三个数字**需要 `--nocapture` 才能在 CI 日志看到**
    /// （`.github/workflows/ci.yml` 的「单元测试」步骤已加 `-- --nocapture`）。
    #[test]
    fn rubato_inner_reset_ratio_characterization() {
        let mut r = Resampler::new(48_000, 2).unwrap();
        r.set_input_rate(44_100);
        let input = tone(440.0, 44_100, 44_100, 2);

        let mut first: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut first);

        // 绕过 `Resampler::reset()`（它会重新施加比率），只复位 rubato 内部状态。
        r.pending.clear();
        r.pending_pos = 0;
        r.inner.reset();

        let mut second: Vec<f32> = Vec::with_capacity(262_144);
        r.process(&input, &mut second);

        println!(
            "rubato_inner_reset_ratio_characterization: input={} first={} second={}",
            input.len(),
            first.len(),
            second.len()
        );

        let preserved =
            (second.len() as f64 - first.len() as f64).abs() <= first.len() as f64 * 0.02;
        let reset_to_one =
            (second.len() as f64 - input.len() as f64).abs() <= input.len() as f64 * 0.02;
        assert!(
            preserved || reset_to_one,
            "rubato reset() 后输出长度既不等于「比率保留」（{}）也不等于「比率复位为 1.0」（{}），实际 {}",
            first.len(),
            input.len(),
            second.len()
        );
    }
}

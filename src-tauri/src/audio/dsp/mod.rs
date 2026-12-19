//! DSP 链组装（架构 §3.3 `audio/dsp/mod.rs`、§4.3 `DspChain`、§7 管线）。
//!
//! ## 管线顺序
//!
//! ```text
//! 源样本（源采样率 / 源声道）
//!   → 声道混合（→ 设备声道）
//!   → 重采样（→ 设备采样率）
//!   → 10 段均衡器（设备采样率 / 设备声道）
//!   → 变速不变调（wsola）
//!   → 响度静态增益
//!   → 软限幅
//!   → 淡入淡出
//!   → 输出缓冲（设备采样率 / 设备声道）
//! ```
//!
//! ## 为什么重采样排在均衡器之前（与架构 §7 示意图的偏差）
//!
//! 架构 §7 的示意图写作「EQ → stretch → resample → gain → limiter → fade」。
//! 实现中把重采样提到均衡器之前，原因是**实时安全**：
//! 重采样器与变速器一旦构造，声道数与工作采样率就固定了。若让它们工作在
//! 「源采样率 / 源声道」上，每换一首歌都要重建滤波器（堆分配），
//! 而音频回调线程**严禁分配内存**（架构 §11.8、红线 2）。
//! 把重采样提到最前面后，均衡器 / 变速器永远工作在固定的
//! 「设备采样率 / 设备声道」上，换曲只需调用 `set_resample_ratio` /
//! `set_tempo`（纯算术，零分配），整条链在回调内零分配、零锁。
//! 音质上二者等价（EQ 是线性时不变系统，重采样前后施加无差别）。
//!
//! ## 实时安全保证
//!
//! 所有内部缓冲在 [`DspChain::new`] 时一次性分配；`process` 只做
//! `clear` / `extend_from_slice` / `drain`（容量不变时零分配），
//! 越界部分由安全阀丢弃并计入 [`DspChain::dropped_samples`]。
//! 整个 `process` 路径无锁、无 IO、无日志、无 panic。

pub mod biquad;
pub mod equalizer;
pub mod limiter;
pub mod loudness;
pub mod resampler;
pub mod stretcher;

pub use biquad::Biquad;
pub use equalizer::{Equalizer, EQ_FREQS, EQ_MAX_GAIN_DB, EQ_Q};
pub use limiter::Limiter;
pub use loudness::{measure_lufs, LoudnessGain, DEFAULT_TARGET_LUFS};
pub use resampler::Resampler;
pub use stretcher::{TimeStretcher, WsolaStretcher};

use resampler::append_counted;

/// 单次回调允许的最大帧数（设备帧）。cpal 实际值通常在 128 ~ 4096。
pub const MAX_FRAMES_PER_CALL: usize = 8192;

/// 支持的最大声道数。
pub const MAX_CHANNELS: usize = 8;

/// 单级缓冲容量（样本数）。
const STAGE_CAP: usize = MAX_FRAMES_PER_CALL * MAX_CHANNELS;

/// 重采样 / 变速阶段的缓冲容量（样本数）。
///
/// 重采样会把输入放大 `out_rate / in_rate` 倍（44.1k → 48k 约 1.088 倍，
/// 8k → 48k 为 6 倍），变速器在 0.5 倍速下也会把输出放大 2 倍。
/// 若沿用 [`STAGE_CAP`]，放大后的尾部样本会被安全阀静默丢弃，
/// 因此这里预留 4 倍余量；仍然放不下的部分会被丢弃，但会计入
/// [`DspChain::dropped_samples`]，便于诊断而不是「无声无息地少一段」。
const STAGE_OUT_CAP: usize = STAGE_CAP * 4;

/// 输出积压缓冲容量（样本数）。
const OUTBOX_CAP: usize = MAX_FRAMES_PER_CALL * MAX_CHANNELS * 2;

/// 单次 `process` 内变速器最多拉取轮数（防止异常输入导致死循环）。
const MAX_PULL_ITERATIONS: usize = 256;

/// DSP 链配置。
#[derive(Clone, Copy, Debug)]
pub struct DspConfig {
    /// 设备采样率（Hz）。
    pub sample_rate: u32,
    /// 设备声道数。
    pub channels: u16,
    /// 是否启用均衡器。
    pub eq_enabled: bool,
    /// 10 段均衡器增益（dB）。
    pub eq_gains: [f32; 10],
    /// 变速倍率（1.0 = 原速）。
    pub tempo: f32,
    /// 是否启用响度归一化。
    pub normalize: bool,
    /// 目标响度（LUFS）。
    pub target_lufs: f32,
}

impl Default for DspConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            eq_enabled: false,
            eq_gains: [0.0; 10],
            tempo: 1.0,
            normalize: false,
            target_lufs: DEFAULT_TARGET_LUFS,
        }
    }
}

/// 完整 DSP 链。
pub struct DspChain {
    /// 10 段均衡器。
    pub eq: Equalizer,
    /// 重采样器（构造失败时为 `None`，此时跳过重采样）。
    pub resampler: Option<Resampler>,
    /// 变速不变调处理器（构造失败时为 `None`，此时跳过变速）。
    pub stretcher: Option<Box<dyn TimeStretcher>>,
    /// 响度静态增益。
    pub gain: LoudnessGain,
    /// 软限幅器。
    pub limiter: Limiter,
    /// 当前淡入淡出系数（0..1）。
    fade: f32,
    /// 目标淡入淡出系数。
    fade_target: f32,
    /// 每个样本的淡入淡出步长。
    fade_step: f32,

    src_rate: u32,
    out_rate: u32,
    out_channels: u16,
    tempo: f32,
    stretcher_active: bool,

    mixed: Vec<f32>,
    resampled: Vec<f32>,
    stretched: Vec<f32>,
    scratch: Vec<f32>,
    outbox: Vec<f32>,
    outbox_pos: usize,
    last_frames_out: usize,
    /// 累计被安全阀丢弃的样本数（诊断用，只增不减，不随 `reset_state` 清零）。
    dropped_samples: u64,
}

impl std::fmt::Debug for DspChain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DspChain")
            .field("src_rate", &self.src_rate)
            .field("out_rate", &self.out_rate)
            .field("out_channels", &self.out_channels)
            .field("tempo", &self.tempo)
            .field("fade", &self.fade)
            .field("last_frames_out", &self.last_frames_out)
            .field("dropped_samples", &self.dropped_samples)
            .finish()
    }
}

impl DspChain {
    /// 按配置构造 DSP 链，并一次性分配全部内部缓冲。
    pub fn new(cfg: DspConfig) -> Self {
        let out_rate = cfg.sample_rate.max(1);
        let out_channels = cfg.channels.max(1);

        let mut eq = Equalizer::new(out_rate);
        eq.set_gains(cfg.eq_gains);
        eq.set_enabled(cfg.eq_enabled);

        let resampler = Resampler::new(out_rate, out_channels).ok();
        let (stretcher, stretch_unit): (Option<Box<dyn TimeStretcher>>, usize) =
            match WsolaStretcher::new(out_rate, out_channels) {
                Ok(s) => {
                    let unit = s.unit().max(1);
                    (Some(Box::new(s) as Box<dyn TimeStretcher>), unit)
                }
                Err(_) => (None, 1),
            };
        // 变速器的 `pull` 要求输出缓冲长度是 `unit` 的整数倍：`Vec::with_capacity`
        // 的 `len` 是 0，直接传给 `pull` 会永远拿不到任何输出（变速等于静音）。
        // 因此 scratch 必须一次性填充到对齐长度。
        let scratch_len = (STAGE_CAP / stretch_unit).max(1) * stretch_unit;

        let mut gain = LoudnessGain::new();
        gain.enabled = cfg.normalize;
        gain.target_lufs = cfg.target_lufs;

        Self {
            eq,
            resampler,
            stretcher,
            gain,
            limiter: Limiter::new(0.95, 60.0, out_rate),
            fade: 0.0,
            fade_target: 0.0,
            fade_step: 0.0,
            src_rate: out_rate,
            out_rate,
            out_channels,
            tempo: sanitize_tempo(cfg.tempo),
            stretcher_active: false,
            mixed: Vec::with_capacity(STAGE_CAP),
            resampled: Vec::with_capacity(STAGE_OUT_CAP),
            stretched: Vec::with_capacity(STAGE_OUT_CAP),
            scratch: vec![0.0; scratch_len],
            outbox: Vec::with_capacity(OUTBOX_CAP),
            outbox_pos: 0,
            last_frames_out: 0,
            dropped_samples: 0,
        }
    }

    /// 更新可调参数（均衡器 / 变速 / 归一化）。
    ///
    /// **不会**重建重采样器与变速器——它们的声道数与工作采样率在
    /// [`DspChain::new`] 时固定，运行期调整参数全部是零分配操作。
    pub fn reconfigure(&mut self, cfg: DspConfig) {
        self.eq.set_gains(cfg.eq_gains);
        self.eq.set_enabled(cfg.eq_enabled);
        self.tempo = sanitize_tempo(cfg.tempo);
        self.gain.enabled = cfg.normalize;
        self.gain.target_lufs = cfg.target_lufs;
    }

    /// 告知当前曲目的源采样率（换曲 / seek 后由引擎调用）。
    ///
    /// 只调整重采样比率，不重建对象，因此零分配。
    pub fn set_source_rate(&mut self, sample_rate: u32) {
        self.src_rate = sample_rate.max(1);
        if let Some(r) = self.resampler.as_mut() {
            r.set_input_rate(self.src_rate);
        }
    }

    /// 当前源采样率。
    pub fn source_rate(&self) -> u32 {
        self.src_rate
    }

    /// 设置曲目响度（LUFS），用于计算静态增益。
    pub fn set_track_loudness(&mut self, track_lufs: Option<f32>) {
        self.gain.set_track(track_lufs);
    }

    /// 当前变速倍率。
    pub fn tempo(&self) -> f32 {
        self.tempo
    }

    /// 复位全部有状态环节（seek / 换源后调用），并把淡入淡出归零。
    pub fn reset_state(&mut self) {
        self.eq.reset();
        if let Some(r) = self.resampler.as_mut() {
            r.reset();
        }
        if let Some(s) = self.stretcher.as_mut() {
            s.reset();
        }
        self.limiter.reset();
        self.mixed.clear();
        self.resampled.clear();
        self.stretched.clear();
        // `scratch` 是纯临时缓冲，长度必须保持为变速器 `unit` 的整数倍，
        // 因此这里**不能** `clear()`（`len` 归零会让变速器永远拿不到输出）。
        self.outbox.clear();
        self.outbox_pos = 0;
        self.fade = 0.0;
        self.fade_target = 0.0;
        self.fade_step = 0.0;
        self.last_frames_out = 0;
        self.stretcher_active = false;
    }

    /// 把淡入淡出系数在 `ms` 毫秒内线性过渡到 `target`。
    pub fn fade_to(&mut self, target: f32, ms: u32) {
        let target = if target.is_finite() {
            target.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let frames = (u64::from(self.out_rate) * u64::from(ms.max(1)) / 1000).max(1) as f32;
        self.fade_target = target;
        self.fade_step = ((target - self.fade) / frames).abs().max(1e-6);
    }

    /// 上一次 [`DspChain::process`] 实际写入输出缓冲的设备帧数。
    pub fn last_frames_out(&self) -> usize {
        self.last_frames_out
    }

    /// 累计被安全阀丢弃的样本数（诊断用）。
    ///
    /// 正常运行时恒为 0；一旦非 0，说明某一级的预分配缓冲不够大
    /// （重采样 / 变速放大倍数超预期，或输出积压缓冲被撑满）。
    pub fn dropped_samples(&self) -> u64 {
        self.dropped_samples
    }

    /// 输出积压缓冲里**尚未被消费**的样本数（诊断 / 测试用）。
    ///
    /// 修复前该值会单调增长到容量上限后开始静默丢样本；
    /// 修复后必须始终远小于 [`OUTBOX_CAP`]。
    pub fn outbox_backlog(&self) -> usize {
        self.outbox.len().saturating_sub(self.outbox_pos)
    }

    /// 实际生效的变速倍率。
    ///
    /// 变速器构造失败时变速不生效，恒返回 1.0——引擎据此决定向 ring
    /// 索取多少源样本，避免「DSP 没变速、索取量却按变速倍率放大」造成音调异常。
    pub fn applied_tempo(&self) -> f32 {
        if self.stretcher.is_some() {
            self.tempo
        } else {
            1.0
        }
    }

    /// 记录一次安全阀丢弃（饱和加法，绝不溢出 panic）。
    #[inline]
    fn record_drop(&mut self, lost: u64) {
        if lost > 0 {
            self.dropped_samples = self.dropped_samples.saturating_add(lost);
        }
    }

    /// 处理一段样本。
    ///
    /// - `input`：源采样率 / 源声道（`channels`）的交织样本，长度任意；
    /// - `output`：设备采样率 / 设备声道的交织缓冲。本方法会填满能填的部分，
    ///   其余**自动补静音**（underrun 时即为静音），调用方无需预填。
    pub fn process(&mut self, input: &[f32], output: &mut [f32], channels: u16) {
        self.last_frames_out = 0;
        if output.is_empty() {
            return;
        }
        let out_ch = usize::from(self.out_channels.max(1));

        // 1) 声道混合 → 设备声道
        self.mixed.clear();
        mix_channels(input, usize::from(channels.max(1)), out_ch, &mut self.mixed);

        // 2) 重采样 → 设备采样率
        //
        // 注意：`record_drop` 需要独占 `&mut self`，而 `match` 分支里 `r` /
        // `s` 还持有对 `self.resampler` 的可变借用，因此先把丢弃数算进局部变量，
        // 等借用结束后再统一记账（E0502）。
        self.resampled.clear();
        let resample_lost: u64 = match self.resampler.as_mut() {
            Some(r) if r.is_active() => {
                let before = r.dropped_samples();
                r.process(&self.mixed, &mut self.resampled);
                r.dropped_samples().saturating_sub(before)
            }
            _ => append_counted(&mut self.resampled, &self.mixed) as u64,
        };
        self.record_drop(resample_lost);

        // 3) 均衡器（固定工作在设备采样率 / 设备声道）
        if self.eq.is_enabled() {
            self.eq.process(&mut self.resampled, self.out_channels);
        }

        // 4) 变速不变调
        self.stretched.clear();
        let want_stretch = (self.tempo - 1.0).abs() > 1e-3 && self.stretcher.is_some();
        let mut stretch_lost: u64 = 0;
        if want_stretch {
            if let Some(s) = self.stretcher.as_mut() {
                s.set_tempo(self.tempo);
                s.push(&self.resampled);
                let mut guard = 0usize;
                loop {
                    let n = s.pull(&mut self.scratch);
                    if n == 0 {
                        break;
                    }
                    stretch_lost += append_counted(&mut self.stretched, &self.scratch[..n]) as u64;
                    guard += 1;
                    if guard >= MAX_PULL_ITERATIONS {
                        break;
                    }
                }
            }
        } else {
            if self.stretcher_active {
                if let Some(s) = self.stretcher.as_mut() {
                    s.reset();
                }
            }
            stretch_lost = append_counted(&mut self.stretched, &self.resampled) as u64;
        }
        self.stretcher_active = want_stretch;
        self.record_drop(stretch_lost);

        // 5) 响度增益 → 限幅 → 淡入淡出，写入输出积压缓冲。
        //
        // **必须先回收已消费前缀**：修复前 `room` 按 `capacity - outbox.len()` 计算，
        // 而 `outbox_pos` 之前的数据其实已经交给设备了却没被回收，`outbox.len()`
        // 会单调增长到容量上限后让 `room` 归零，重采样产出的样本被整块静默丢弃
        // （表现为周期性卡顿 / 断音）。`drain` 只移动尾部数据、容量不变，零分配。
        if self.outbox_pos >= self.outbox.len() {
            self.outbox.clear();
        } else if self.outbox_pos > 0 {
            self.outbox.drain(..self.outbox_pos);
        }
        self.outbox_pos = 0;

        let room = self.outbox.capacity().saturating_sub(self.outbox.len());
        let take = self.stretched.len().min(room);
        self.record_drop((self.stretched.len() - take) as u64);
        // 先把 `stretched` 整块移出（`mem::take` 不分配），这样循环体里
        // `advance_fade` / `limiter.tick` 可以安全地独占 `&mut self`（E0502）。
        // 循环结束后把原 `Vec` 放回去，容量保持不变（零分配）。
        let gain = self.gain.linear_gain();
        let stretched = std::mem::take(&mut self.stretched);
        for sample in stretched.iter().take(take) {
            let v = self.limiter.tick(*sample * gain);
            let f = self.advance_fade();
            self.outbox.push(v * f);
        }
        self.stretched = stretched;

        // 6) 排空积压缓冲到输出（`outbox_pos` 在第 5 步已归零）。
        let available = self.outbox.len() - self.outbox_pos;
        let n = available.min(output.len());
        if n > 0 {
            output[..n].copy_from_slice(&self.outbox[self.outbox_pos..self.outbox_pos + n]);
            self.outbox_pos += n;
        }
        // 没填满的尾部补静音：调用方（cpal）给的缓冲内容不保证是 0。
        output[n..].fill(0.0);
        self.last_frames_out = n / out_ch;
    }

    /// 推进淡入淡出系数一个样本步长。
    #[inline]
    fn advance_fade(&mut self) -> f32 {
        if self.fade < self.fade_target {
            self.fade = (self.fade + self.fade_step).min(self.fade_target);
        } else if self.fade > self.fade_target {
            self.fade = (self.fade - self.fade_step).max(self.fade_target);
        }
        self.fade
    }
}

/// 把变速倍率收敛到合法区间。
fn sanitize_tempo(tempo: f32) -> f32 {
    if !tempo.is_finite() || tempo <= 0.0 {
        return 1.0;
    }
    tempo.clamp(0.5, 2.0)
}

/// 声道混合：把 `src_ch` 声道交织样本转换为 `dst_ch` 声道。
///
/// - 声道数相同：直通；
/// - 单声道 → 多声道：复制到所有声道；
/// - 多声道 → 单声道：算术平均；
/// - 多声道 → 少声道：保留前 `dst_ch` 个声道；
/// - 多声道 → 多声道（dst > src）：按 `c % src_ch` 复制。
///
/// `out` 必须是预分配好的 `Vec`，本函数不会触发堆分配。
fn mix_channels(input: &[f32], src_ch: usize, dst_ch: usize, out: &mut Vec<f32>) {
    let src_ch = src_ch.max(1);
    let dst_ch = dst_ch.max(1);
    if input.is_empty() {
        return;
    }
    let frames = input.len() / src_ch;
    let total = (frames * dst_ch).min(out.capacity());
    out.clear();

    let mut written = 0usize;
    'outer: for f in 0..frames {
        let base = f * src_ch;
        for c in 0..dst_ch {
            if written >= total {
                break 'outer;
            }
            let v = if src_ch == dst_ch {
                input[base + c]
            } else if src_ch == 1 {
                input[base]
            } else if dst_ch == 1 {
                let mut acc = 0.0_f32;
                for k in 0..src_ch {
                    acc += input[base + k];
                }
                acc / src_ch as f32
            } else if c < src_ch {
                input[base + c]
            } else {
                input[base + (c % src_ch)]
            };
            out.push(v);
            written += 1;
        }
    }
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

    fn chain() -> DspChain {
        let mut c = DspChain::new(DspConfig {
            sample_rate: 48_000,
            channels: 2,
            ..DspConfig::default()
        });
        c.fade_to(1.0, 1);
        c
    }

    #[test]
    fn passthrough_at_same_rate_and_channels() {
        let mut c = chain();
        let input = tone(440.0, 48_000, 2048, 2);
        let mut out = vec![0.0f32; 2048];
        c.process(&input, &mut out, 2);
        assert_eq!(c.last_frames_out(), 1024);
        // 淡入淡出在 1ms 内完成，前几十个样本应逐步爬升
        assert!(out[0].abs() < 0.2);
        assert!(out[2047].abs() > 0.0);
    }

    #[test]
    fn mono_source_is_upmixed_to_stereo() {
        let mut c = chain();
        let input = tone(440.0, 48_000, 1024, 1);
        let mut out = vec![0.0f32; 2048];
        c.process(&input, &mut out, 1);
        assert!(out[0] == out[1] || out[2] == out[3]);
        assert!(out.iter().any(|v| v.abs() > 0.01));
    }

    #[test]
    fn stereo_source_is_downmixed_to_mono() {
        let cfg = DspConfig {
            sample_rate: 48_000,
            channels: 1,
            ..DspConfig::default()
        };
        let mut c = DspChain::new(cfg);
        c.fade_to(1.0, 1);
        let input = vec![1.0f32; 4096 * 2];
        let mut out = vec![0.0f32; 4096];
        c.process(&input, &mut out, 2);
        // 前 1ms 是淡入（`out[0]` 接近 0），所以取淡入结束之后的样本断言：
        // 两个声道都是 1.0 → 下混平均仍为 1.0，软限幅（阈值 0.95）会把它压到 0.95。
        let tail = &out[256..];
        assert!(
            tail.iter().all(|v| *v <= 1.0 && *v > 0.5),
            "立体声 1.0 下混到单声道后应仍接近 1.0"
        );
    }

    #[test]
    fn empty_input_yields_silence() {
        let mut c = chain();
        let mut out = vec![0.0f32; 512];
        c.process(&[], &mut out, 2);
        assert_eq!(c.last_frames_out(), 0);
        assert!(out.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn resampling_happens_when_rates_differ() {
        let mut c = chain();
        c.set_source_rate(44_100);
        assert_eq!(c.source_rate(), 44_100);
        let input = tone(440.0, 44_100, 8192, 2);
        let mut out = vec![0.0f32; 8192];
        c.process(&input, &mut out, 2);
        assert!(c.last_frames_out() > 0);
        assert!(out.iter().any(|v| v.abs() > 0.01));
    }

    #[test]
    fn tempo_change_alters_output_length() {
        let mut c = chain();
        c.reconfigure(DspConfig {
            tempo: 2.0,
            ..DspConfig::default()
        });
        assert_eq!(c.tempo(), 2.0);
        // 变速器需要攒够一个分析窗口才会吐数据，因此多喂几轮再统计。
        let input = tone(440.0, 48_000, 8192, 2);
        let mut out = vec![0.0f32; 16_384];
        let mut total_frames = 0usize;
        for _ in 0..8 {
            c.process(&input, &mut out, 2);
            total_frames += c.last_frames_out();
        }
        assert!(
            total_frames > 0,
            "变速开启后应产生输出（否则变速路径是静音的）"
        );
    }

    #[test]
    fn tempo_is_sanitized() {
        assert_eq!(sanitize_tempo(f32::NAN), 1.0);
        assert_eq!(sanitize_tempo(-1.0), 1.0);
        assert_eq!(sanitize_tempo(0.1), 0.5);
        assert_eq!(sanitize_tempo(9.0), 2.0);
        assert_eq!(sanitize_tempo(1.25), 1.25);
    }

    #[test]
    fn reset_state_silences_pipeline() {
        let mut c = chain();
        let input = tone(440.0, 48_000, 4096, 2);
        let mut out = vec![0.0f32; 4096];
        c.process(&input, &mut out, 2);
        c.reset_state();
        assert_eq!(c.last_frames_out(), 0);
        let mut out2 = vec![0.0f32; 4096];
        c.process(&[], &mut out2, 2);
        assert!(out2.iter().all(|v| *v == 0.0));
    }

    #[test]
    fn fade_to_zero_attenuates_output() {
        let mut c = chain();
        c.fade_to(1.0, 1);
        let input = vec![0.5f32; 2048];
        let mut out = vec![0.0f32; 2048];
        c.process(&input, &mut out, 2);
        c.fade_to(0.0, 5);
        let mut out2 = vec![0.0f32; 4096];
        c.process(&input, &mut out2, 2);
        let tail = &out2[3500..];
        assert!(tail.iter().all(|v| v.abs() < 0.05), "淡出后应接近静音");
    }

    #[test]
    fn loudness_gain_is_applied() {
        let mut c = chain();
        c.reconfigure(DspConfig {
            normalize: true,
            ..DspConfig::default()
        });
        c.set_track_loudness(Some(-24.0));
        let input = vec![0.1f32; 4096];
        let mut out = vec![0.0f32; 4096];
        c.process(&input, &mut out, 2);
        // 增益约 +10dB（×3.16），0.1 → 0.316
        let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak > 0.2, "应被放大，实测峰值 {peak}");
    }

    #[test]
    fn limiter_prevents_clipping() {
        let mut c = chain();
        c.reconfigure(DspConfig {
            normalize: true,
            ..DspConfig::default()
        });
        c.set_track_loudness(Some(-40.0));
        let input = vec![0.9f32; 4096];
        let mut out = vec![0.0f32; 4096];
        c.process(&input, &mut out, 2);
        let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak <= 1.0, "限幅后不应超过 1.0，实测 {peak}");
    }

    #[test]
    fn equalizer_is_applied_when_enabled() {
        let mut c = chain();
        c.reconfigure(DspConfig {
            eq_enabled: true,
            eq_gains: [0.0, 0.0, 0.0, 0.0, 0.0, 12.0, 0.0, 0.0, 0.0, 0.0],
            ..DspConfig::default()
        });
        c.eq.reset();
        // 输入幅度取 0.1：提升 12dB 后约 0.4，不会触发 0.95 的软限幅，
        // 这样能量比才能真实反映均衡器增益（满幅输入会被限幅器削平）。
        let input: Vec<f32> = tone(1000.0, 48_000, 16_384, 2)
            .into_iter()
            .map(|v| v * 0.1)
            .collect();
        let mut out = vec![0.0f32; input.len()];
        c.process(&input, &mut out, 2);
        let energy: f32 = out.iter().map(|v| v * v).sum();
        let ref_energy: f32 = input.iter().map(|v| v * v).sum();
        assert!(
            energy > ref_energy * 4.0,
            "1kHz 提升 12dB 后能量应显著增加（{energy} vs {ref_energy}）"
        );
    }

    #[test]
    fn mix_channels_handles_all_cases() {
        let mut out: Vec<f32> = Vec::with_capacity(16);
        mix_channels(&[1.0, 2.0, 3.0, 4.0], 2, 2, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 3.0, 4.0]);

        mix_channels(&[1.0, 2.0], 1, 2, &mut out);
        assert_eq!(out, vec![1.0, 1.0, 2.0, 2.0]);

        mix_channels(&[1.0, 3.0], 2, 1, &mut out);
        assert_eq!(out, vec![2.0]);

        mix_channels(&[1.0, 2.0, 3.0], 3, 2, &mut out);
        assert_eq!(out, vec![1.0, 2.0]);

        mix_channels(&[1.0, 2.0], 2, 4, &mut out);
        assert_eq!(out, vec![1.0, 2.0, 1.0, 2.0]);
    }

    #[test]
    fn mix_channels_respects_capacity() {
        let mut out: Vec<f32> = Vec::with_capacity(2);
        mix_channels(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], 2, 2, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out.capacity(), 2);
    }

    #[test]
    fn repeated_process_calls_do_not_grow_buffers() {
        let mut c = chain();
        let input = tone(440.0, 48_000, 1024, 2);
        let cap_mixed = c.mixed.capacity();
        let cap_out = c.outbox.capacity();
        for _ in 0..64 {
            let mut out = vec![0.0f32; 1024];
            c.process(&input, &mut out, 2);
        }
        assert_eq!(c.mixed.capacity(), cap_mixed);
        assert_eq!(c.outbox.capacity(), cap_out);
    }

    /* ---------- 输出积压缓冲回收（根因 2）与丢弃统计回归测试 ---------- */

    /// 按「源采样率 → 设备采样率」换算每次要喂多少源帧（与引擎回调同一套算术）。
    fn drive_resampling_chain(
        src_rate: u32,
        out_frames: usize,
        callbacks: usize,
    ) -> (DspChain, usize) {
        let mut c = chain();
        c.set_source_rate(src_rate);
        let out_ch = 2usize;
        let mut out = vec![0.0f32; out_frames * out_ch];
        let mut debt = 0.0f64;
        let mut produced_frames = 0usize;
        let ratio = f64::from(src_rate) / 48_000.0;
        for _ in 0..callbacks {
            debt += out_frames as f64 * ratio;
            let src_frames = debt.floor() as usize;
            debt -= src_frames as f64;
            let input = vec![0.1f32; src_frames * out_ch];
            c.process(&input, &mut out, 2);
            produced_frames += c.last_frames_out();
        }
        (c, produced_frames)
    }

    #[test]
    fn outbox_backlog_stays_bounded_without_drops() {
        // 修复前：outbox.len() 单调增长到 OUTBOX_CAP 后开始静默丢样本。
        let (c, produced) = drive_resampling_chain(44_100, 480, 6_000);
        assert!(
            c.outbox_backlog() < OUTBOX_CAP / 8,
            "未消费积压必须有界，实测 {}（容量 {OUTBOX_CAP}）",
            c.outbox_backlog()
        );
        assert_eq!(c.dropped_samples(), 0, "连续 6000 次回调不应丢弃任何样本");
        assert!(produced > 0, "整条链必须持续产出设备帧（实测 {produced}）");
    }

    #[test]
    fn same_rate_chain_produces_one_frame_per_source_frame() {
        let (c, produced) = drive_resampling_chain(48_000, 480, 2_000);
        // 2000 次 × 480 帧 = 960000 帧；同采样率应 1:1
        assert!(
            produced.abs_diff(2_000 * 480) <= 2_048,
            "同采样率应近似 1:1 直通，实测 {produced}"
        );
        assert_eq!(c.dropped_samples(), 0);
        assert!(c.outbox_backlog() < OUTBOX_CAP / 8);
    }

    #[test]
    fn dropped_is_counted_when_outbox_is_saturated() {
        // 人为把 outbox 压到几乎满：产出的样本放不下时必须被计数，而不是静默消失。
        let mut c = chain();
        c.outbox.resize(OUTBOX_CAP - 16, 0.0);
        let input = vec![0.1f32; 4_096];
        let mut out = vec![0.0f32; 4_096];
        c.process(&input, &mut out, 2);
        assert!(c.dropped_samples() > 0, "积压缓冲满时必须统计丢弃的样本数");
        assert!(c.outbox_backlog() <= OUTBOX_CAP);
    }

    #[test]
    fn process_zero_fills_unwritten_tail() {
        let mut c = chain();
        // 输入为空 → 一个样本都写不出来，输出必须整块是静音（不依赖调用方预填）。
        let mut out = vec![0.75f32; 512];
        c.process(&[], &mut out, 2);
        assert_eq!(c.last_frames_out(), 0);
        assert!(out.iter().all(|v| *v == 0.0), "未写满的尾部必须补静音");
    }

    #[test]
    fn dropped_stays_zero_for_normal_passthrough() {
        // 喂入量 == 输出量（同采样率、每次 512 帧进 / 512 帧出）：
        // 积压缓冲收支平衡，一个样本都不该丢。
        let mut c = chain();
        let input = tone(440.0, 48_000, 512, 2);
        for _ in 0..256 {
            let mut out = vec![0.0f32; 1_024];
            c.process(&input, &mut out, 2);
        }
        assert_eq!(c.dropped_samples(), 0, "正常直通不应丢弃样本");
        assert!(c.outbox_backlog() < OUTBOX_CAP / 8);
    }

    #[test]
    fn unbalanced_feed_is_counted_not_silent() {
        // 喂入量长期大于输出量（2:1）：积压缓冲被撑满后必须丢弃并计数，
        // 而不是像修复前那样「无声无息地少一段」。
        let mut c = chain();
        let input = tone(440.0, 48_000, 1_024, 2);
        for _ in 0..256 {
            let mut out = vec![0.0f32; 1_024];
            c.process(&input, &mut out, 2);
        }
        assert!(
            c.dropped_samples() > 0,
            "收支不平衡时必须统计被丢弃的样本数"
        );
        assert!(
            c.outbox_backlog() <= OUTBOX_CAP,
            "未消费积压不得超过容量上限"
        );
    }

    #[test]
    fn applied_tempo_falls_back_to_one_without_stretcher() {
        let mut c = chain();
        c.reconfigure(DspConfig {
            tempo: 2.0,
            ..DspConfig::default()
        });
        // 变速器构造成功时 applied_tempo 跟随配置；失败时恒为 1.0。
        let expected = if c.stretcher.is_some() { 2.0 } else { 1.0 };
        assert!((c.applied_tempo() - expected).abs() < 1e-6);
    }
}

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
//! `clear` + `extend_from_slice`（容量足够时零分配），越界部分由安全阀丢弃。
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

use resampler::append_bounded;

/// 单次回调允许的最大帧数（设备帧）。cpal 实际值通常在 128 ~ 4096。
pub const MAX_FRAMES_PER_CALL: usize = 8192;

/// 支持的最大声道数。
pub const MAX_CHANNELS: usize = 8;

/// 单级缓冲容量（样本数）。
const STAGE_CAP: usize = MAX_FRAMES_PER_CALL * MAX_CHANNELS;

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
            resampled: Vec::with_capacity(STAGE_CAP),
            stretched: Vec::with_capacity(STAGE_CAP),
            scratch: vec![0.0; scratch_len],
            outbox: Vec::with_capacity(OUTBOX_CAP),
            outbox_pos: 0,
            last_frames_out: 0,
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

    /// 处理一段样本。
    ///
    /// - `input`：源采样率 / 源声道（`channels`）的交织样本，长度任意；
    /// - `output`：设备采样率 / 设备声道的交织缓冲，**由调用方预填静音**，
    ///   本方法只写入能填满的部分，其余保持静音（underrun 时即为静音）。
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
        self.resampled.clear();
        match self.resampler.as_mut() {
            Some(r) if r.is_active() => r.process(&self.mixed, &mut self.resampled),
            _ => append_bounded(&mut self.resampled, &self.mixed),
        }

        // 3) 均衡器（固定工作在设备采样率 / 设备声道）
        if self.eq.is_enabled() {
            self.eq.process(&mut self.resampled, self.out_channels);
        }

        // 4) 变速不变调
        self.stretched.clear();
        let want_stretch = (self.tempo - 1.0).abs() > 1e-3 && self.stretcher.is_some();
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
                    append_bounded(&mut self.stretched, &self.scratch[..n]);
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
            append_bounded(&mut self.stretched, &self.resampled);
        }
        self.stretcher_active = want_stretch;

        // 5) 响度增益 → 限幅 → 淡入淡出，写入输出积压缓冲
        let gain = self.gain.linear_gain();
        let room = self.outbox.capacity().saturating_sub(self.outbox.len());
        let take = self.stretched.len().min(room);
        // 先把 `stretched` 整块移出（`mem::take` 不分配），这样循环体里
        // `advance_fade` / `limiter.tick` 可以安全地独占 `&mut self`（E0502）。
        // 循环结束后把原 `Vec` 放回去，容量保持不变（零分配）。
        let stretched = std::mem::take(&mut self.stretched);
        for sample in stretched.iter().take(take) {
            let v = self.limiter.tick(*sample * gain);
            let f = self.advance_fade();
            self.outbox.push(v * f);
        }
        self.stretched = stretched;

        // 6) 排空积压缓冲到输出
        let available = self.outbox.len() - self.outbox_pos;
        let n = available.min(output.len());
        if n > 0 {
            output[..n].copy_from_slice(&self.outbox[self.outbox_pos..self.outbox_pos + n]);
            self.outbox_pos += n;
        }
        if self.outbox_pos >= self.outbox.len() {
            self.outbox.clear();
            self.outbox_pos = 0;
        }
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
}

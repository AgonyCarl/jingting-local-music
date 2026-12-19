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
//!   → 前瞻式峰值限幅（整帧同一增益，固定延迟 `LOOKAHEAD_FRAMES` 帧）
//!   → 淡入淡出
//!   → 输出缓冲（设备采样率 / 设备声道）
//! ```
//!
//! ## 限幅器为什么始终生效（不做「增益 > 1 才限幅」的判据）
//!
//! 音源本身就可能超过 1.0：symphonia 解码 MP3 / AAC 时不做削波，
//! 解码后峰值 1.1 ~ 1.3 是常态。若只在「响度增益 > 1」时才限幅，
//! 这些过冲会原样交给声卡被硬削波，爆音依旧。因此限幅器**无条件**工作，
//! 由它保证输出永不超过阈值（详见 [`limiter`] 模块文档）。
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
    /// 前瞻式峰值限幅器。
    pub limiter: Limiter,
    /// 限幅器输入帧缓冲（长度 = 设备声道数，预分配，回调内零分配）。
    limit_in: Vec<f32>,
    /// 限幅器输出帧缓冲（长度 = 设备声道数，预分配，回调内零分配）。
    limit_out: Vec<f32>,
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

        let limiter = Limiter::new(0.99, 60.0, out_rate, out_channels);
        let limit_in = vec![0.0; usize::from(out_channels)];
        let limit_out = vec![0.0; usize::from(out_channels)];
        // 限幅器按帧工作，`limit_in` / `limit_out` 的长度必须恰好等于
        // `limiter.channels()`。一旦不相等，`tick_frame` 会走早退分支
        // （把 `out` 清零），整条链会**静默**变成一段段静音而不是报错。
        // 生产路径恒满足该不变量，这里用 `debug_assert!` 把它钉住，
        // 免得将来有人改 `out_channels` 或 `Limiter::new` 的 `channels` 参数时
        // 出现「无人察觉的爆音 / 静音」。`debug_assert!` 在 release 构建中
        // 被编译掉，且 `new` 只在引擎构造期调用，不在音频回调里。
        debug_assert_eq!(
            limit_in.len(),
            limiter.channels(),
            "限幅器输入帧缓冲长度必须等于限幅器声道数"
        );
        debug_assert_eq!(
            limit_out.len(),
            limiter.channels(),
            "限幅器输出帧缓冲长度必须等于限幅器声道数"
        );

        Self {
            eq,
            resampler,
            stretcher,
            gain,
            limiter,
            limit_in,
            limit_out,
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
        // 限幅器按**帧**工作，因此 `take` 必须按设备声道整帧对齐；
        // 凑不满一整帧的尾巴会被丢弃并计入 `dropped_samples`（绝不静默消失）。
        let frames = take / out_ch;
        let aligned = frames * out_ch;
        self.record_drop((self.stretched.len() - aligned) as u64);
        // 先把 `stretched` / `limit_out` 整块移出（`mem::take` 不分配），
        // 这样循环体里 `limiter.tick_frame` / `advance_fade` / `outbox.push`
        // 可以安全地独占 `&mut self`（E0502）。循环结束后把原 `Vec` 放回去，
        // 容量保持不变（零分配）。
        let gain = self.gain.linear_gain();
        let stretched = std::mem::take(&mut self.stretched);
        let mut limit_out = std::mem::take(&mut self.limit_out);
        // 注意：下面这段循环会把 `limit_out` **全部**元素推入 `outbox`，
        // 因此它必须恰好是一帧宽（= `limiter.channels()` = `out_ch`）。
        // 该不变量由 `DspChain::new` 里的 `debug_assert_eq!` 钉住；
        // 这里**故意不再断言**——`process` 跑在实时音频回调里，
        // 而回调内禁止 panic（架构红线），所以只在构造期拦。
        for f in 0..frames {
            let base = f * out_ch;
            // 1) 响度静态增益 → 限幅器输入帧缓冲（预分配，长度 = 设备声道数）
            let src = &stretched[base..base + out_ch];
            for (dst, s) in self.limit_in.iter_mut().zip(src.iter()) {
                *dst = *s * gain;
            }
            // 2) 前瞻式限幅：整帧施加同一个增益（消除跨声道增益调制），
            //    输出比输入晚 `LOOKAHEAD_FRAMES` 帧（48kHz 下约 0.67ms）。
            self.limiter.tick_frame(&self.limit_in, &mut limit_out);
            // 3) 淡入淡出 → 输出积压缓冲
            for &v in &limit_out {
                let fade = self.advance_fade();
                self.outbox.push(v * fade);
            }
        }
        self.stretched = stretched;
        self.limit_out = limit_out;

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
        // 两个声道都是 1.0 → 下混平均仍为 1.0，前瞻式限幅器（阈值 0.99）
        // 会把它压到 0.99（仍 > 0.5，不会被压成静音）。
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
        // 输入幅度取 0.1：提升 12dB 后约 0.4，不会触发 0.99 的限幅，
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

    /* ---------- 前瞻式限幅器回归测试（旧实现是硬削波 + 跨声道调制） ---------- */

    #[test]
    fn limiter_keeps_full_scale_signal_below_threshold() {
        // 满幅信号（峰值恰为 1.0）：输出不得超过阈值 0.99，
        // 且必须**贴近 1.0**——旧实现会把它钉死在 0.95。
        //
        // 下界取 0.98 而不是 0.95：若阈值被调回 0.95，输出峰值就是 0.95，
        // 0.95 的断言会退化成恒真；0.98 能真正区分「阈值是 0.99」与「阈值是 0.95」。
        // （输出峰值 ≈ 0.99，余量 0.01，来自 `gain ≥ target ≥ 0.99 / 1.0`。）
        let mut c = chain();
        let input = tone(440.0, 48_000, 4_096, 2);
        let mut out = vec![0.0f32; input.len()];
        c.process(&input, &mut out, 2);
        let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(
            peak <= 0.99 + 1e-4,
            "输出峰值不得超过阈值 0.99，实测 {peak}"
        );
        assert!(
            peak > 0.98,
            "满幅信号应贴近 1.0（未被压到旧阈值 0.95），实测 {peak}"
        );
    }

    #[test]
    fn limiter_gain_is_identical_across_channels() {
        // 旧缺陷 2 的直接回归：逐样本 + 跨声道共享 env 时，
        // L=1.2 / R=0.3 会让 R 被 L 的峰值拖到 0.2376（比值被破坏）。
        // 新实现整帧同一增益，同一帧内 L/R 输出比必须等于输入比 1.2 / 0.3。
        //
        // 容差取**相对误差 1e-5**：旧实现的偏差实测 0.00104，原先 1e-3 的
        // 绝对容差只剩 4% 余量，等于没测；1e-5 对应 f32 舍入（~5e-7）仍有 20 倍余量。
        let mut c = chain();
        let frames = 512usize;
        let mut input = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            input.push(1.2f32); // L
            input.push(0.3f32); // R
        }
        let mut out = vec![0.0f32; input.len()];
        c.process(&input, &mut out, 2);
        // 前瞻延迟 LOOKAHEAD_FRAMES 帧 + 1ms 淡入，跳过过渡段再断言。
        let skip = limiter::LOOKAHEAD_FRAMES + 64;
        let expected = 1.2 / 0.3;
        for f in skip..frames {
            let l_out = out[f * 2];
            let r_out = out[f * 2 + 1];
            assert!(
                r_out.abs() > 1e-6,
                "第 {f} 帧 R 声道不应被 L 的峰值压成 0（实测 {r_out}）"
            );
            let ratio = l_out / r_out;
            let rel_err = (ratio - expected).abs() / expected;
            assert!(
                rel_err < 1e-5,
                "同一帧内 L/R 输出比必须等于输入比 1.2/0.3，第 {f} 帧实测 {ratio}（相对误差 {rel_err}）"
            );
        }
    }

    /// 稀疏巨幅脉冲：峰值窗口长度必须是 `LOOKAHEAD_FRAMES + 1`。
    ///
    /// 替代原先那个数学恒真的 `limiter_gain_changes_gradually`
    /// （相邻两帧增益变化 ≤ RAMP：下降分支由构造保证；恢复分支在生产配置
    /// release=60ms @48k 下最大升幅 0.00034716 << RAMP 0.03125，余量 90 倍，
    /// 旧实现同样能通过，完全没有区分力）。
    ///
    /// 机制：峰值走出延迟线那一刻（第 32 次调用）如果窗口只有 32 帧，
    /// 该峰值刚好滑出窗口 → `target` 变回 1.0 → 走释放分支 → 增益回升一步，
    /// 而这一步回升恰好作用在正要输出的那一帧上。
    /// 实测 `peaks = 32` 输出峰值 0.99312772 > 0.99，`peaks = 33` 为 0.99000001。
    #[test]
    fn limiter_sparse_pulse_never_exceeds_threshold() {
        let mut c = chain();
        let frames = 4_096usize;
        let mut input = vec![0.0f32; frames * 2];
        // 每 256 帧打一个 10.0 的脉冲（两声道），脉冲之间是静音（窗口被完全清空）。
        for f in 0..frames {
            if f % 256 == 100 {
                input[f * 2] = 10.0;
                input[f * 2 + 1] = 10.0;
            }
        }
        let mut out = vec![0.0f32; input.len()];
        c.process(&input, &mut out, 2);
        let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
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

    #[test]
    fn limiter_still_active_when_normalize_enabled() {
        // 场景 A（**有区分力**）：normalize = false，响度增益恒为 1.0。
        // 若有人把上一轮那个已被推翻的 `need_limit = gain > 1.0 + 1e-6` 判据
        // 加回来，此时增益 == 1.0 会让限幅器被整个跳过，1.3 的音源原样输出。
        let mut c = chain(); // 默认 normalize = false
        let hot = vec![1.3f32; 4_096];
        let mut out_a = vec![0.0f32; 4_096];
        c.process(&hot, &mut out_a, 2);
        let peak_a = out_a.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(
            peak_a <= 0.99 + 1e-4,
            "normalize=false 时限幅器也必须生效（增益恒为 1.0，不能作为跳过判据），实测 {peak_a}"
        );

        // 场景 B：normalize = true + 极安静曲目（-40 LUFS → 增益被钳到 +12dB）。
        let mut c2 = chain();
        c2.reconfigure(DspConfig {
            normalize: true,
            ..DspConfig::default()
        });
        c2.set_track_loudness(Some(-40.0));
        let input = vec![0.9f32; 4_096];
        let mut out_b = vec![0.0f32; 4_096];
        c2.process(&input, &mut out_b, 2);
        let peak_b = out_b.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(peak_b <= 1.0, "响度归一化开启时限幅仍应生效，实测 {peak_b}");
    }

    #[test]
    fn limiter_output_never_exceeds_one_for_hot_source() {
        // 模拟 MP3 / AAC 解码过冲（symphonia 不削波，峰值 1.1 ~ 1.3 是常态）：
        // 这类音源必须被限幅器兜住，否则会被声卡硬削波。
        //
        // ⚠️ **这个测试守的不是旧限幅器的缺陷**（旧 0.95 / 新 0.99 都 ≤ 0.9901，
        // 区分不了新旧），而是**上一轮那个已被推翻的错误修复**
        // `need_limit = gain > 1.0 + 1e-6`：本例响度增益恒为 1.0（normalize=false），
        // 该判据会把限幅器整个跳过，输出峰值 = 1.3 > 0.9901 → 断言失败。
        // 也就是说它是「限幅器必须无条件工作」的守卫，别误以为它在测旧实现。
        let mut c = chain();
        let input: Vec<f32> = tone(440.0, 48_000, 4_096, 2)
            .into_iter()
            .map(|v| v * 1.3)
            .collect();
        let mut out = vec![0.0f32; input.len()];
        c.process(&input, &mut out, 2);
        let peak = out.iter().fold(0.0f32, |a, b| a.max(b.abs()));
        assert!(
            peak <= 0.99 + 1e-4,
            "峰值 1.3 的音源输出不得超过阈值，实测 {peak}"
        );
    }
}

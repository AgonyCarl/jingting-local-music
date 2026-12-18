//! 响度归一化（架构 §2.2、§4.3 `LoudnessGain`、§7「响度归一化时机」）。
//!
//! - 扫描期由 T02 用 [`measure_lufs`] 测量曲目 integrated LUFS 并写入
//!   `track.loudness_lufs`；
//! - 播放期只做**静态增益**：`gain_db = target_lufs - track_lufs`，
//!   之后由 [`super::limiter::Limiter`] 防削波。**不做实时 AGC**。
//!
//! **实时安全**：`set_track` / `linear_gain` 不分配内存、不加锁。

use std::path::Path;

use crate::error::{AppError, AppResult};

use super::super::decoder::open_decoder;

/// 默认目标响度（LUFS）。流媒体常用 -14 LUFS。
pub const DEFAULT_TARGET_LUFS: f32 = -14.0;

/// 允许的最大增益范围（dB），防止把极安静的录音放大成噪声。
const MAX_GAIN_DB: f32 = 12.0;
const MIN_GAIN_DB: f32 = -24.0;

/// 响度增益。
#[derive(Clone, Copy, Debug)]
pub struct LoudnessGain {
    /// 是否启用响度归一化。
    pub enabled: bool,
    /// 目标响度（LUFS）。
    pub target_lufs: f32,
    /// 当前生效的增益（dB）。
    pub gain_db: f32,
}

impl LoudnessGain {
    /// 以默认目标响度构造。
    pub fn new() -> Self {
        Self {
            enabled: false,
            target_lufs: DEFAULT_TARGET_LUFS,
            gain_db: 0.0,
        }
    }

    /// 换曲时设置曲目响度。
    ///
    /// `None`（尚未测量）或非有限值时增益归零，即按 0dB 播放。
    pub fn set_track(&mut self, track_lufs: Option<f32>) {
        self.gain_db = match track_lufs {
            Some(lufs) if lufs.is_finite() && lufs > -70.0 => {
                (self.target_lufs - lufs).clamp(MIN_GAIN_DB, MAX_GAIN_DB)
            }
            _ => 0.0,
        };
    }

    /// 线性增益系数。
    #[inline]
    pub fn linear_gain(&self) -> f32 {
        if !self.enabled || !self.gain_db.is_finite() {
            return 1.0;
        }
        10.0_f32.powf(self.gain_db / 20.0)
    }
}

impl Default for LoudnessGain {
    fn default() -> Self {
        Self::new()
    }
}

/// 用 `ebur128` 现场测量一个音频文件的 integrated LUFS。
///
/// 供扫描期（T02）与「首次播放某曲时后台补测」使用。
/// 测量失败（文件损坏 / 时长过短 / 无有效数据）时返回 `Ok(None)`，不视为错误。
pub fn measure_lufs(path: &Path) -> AppResult<Option<f32>> {
    let mut decoder = open_decoder(path)?;
    let props = decoder.props().clone();
    if props.channels == 0 || props.sample_rate == 0 {
        return Ok(None);
    }

    let mut meter = ebur128::EbuR128::new(
        u32::from(props.channels),
        props.sample_rate,
        ebur128::Mode::I,
    )
    .map_err(|e| AppError::Decode(format!("响度计初始化失败: {e}")))?;

    loop {
        match decoder.next_buffer() {
            Ok(Some(buf)) => {
                if buf.channels != props.channels || buf.sample_rate != props.sample_rate {
                    continue;
                }
                meter
                    .add_frames_f32(&buf.samples)
                    .map_err(|e| AppError::Decode(format!("响度测量失败: {e}")))?;
            }
            Ok(None) => break,
            // 单个包解码失败不中断测量，decoder 内部已跳过损坏包
            Err(_) => break,
        }
    }

    match meter.loudness_global() {
        Ok(lufs) if lufs.is_finite() && lufs > -70.0 => Ok(Some(lufs as f32)),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn disabled_gain_is_unity() {
        let mut g = LoudnessGain::new();
        g.set_track(Some(-30.0));
        assert_eq!(g.linear_gain(), 1.0);
    }

    #[test]
    fn quieter_track_gets_positive_gain() {
        let mut g = LoudnessGain::new();
        g.enabled = true;
        g.set_track(Some(-24.0));
        assert!((g.gain_db - 10.0).abs() < 1e-5);
        assert!(g.linear_gain() > 3.0);
    }

    #[test]
    fn louder_track_gets_negative_gain() {
        let mut g = LoudnessGain::new();
        g.enabled = true;
        g.set_track(Some(-6.0));
        assert!((g.gain_db + 8.0).abs() < 1e-5);
        assert!(g.linear_gain() < 0.5);
    }

    #[test]
    fn gain_is_clamped() {
        let mut g = LoudnessGain::new();
        g.enabled = true;
        // 低于 -70 LUFS 视为「没有有效测量」，按 0dB 播放（与 measure_lufs 一致）
        g.set_track(Some(-90.0));
        assert_eq!(g.gain_db, 0.0);
        // 极安静但有效的录音：增益被钳制到 +12dB
        g.set_track(Some(-40.0));
        assert_eq!(g.gain_db, MAX_GAIN_DB);
        // 极响的录音：增益被钳制到 -24dB
        g.set_track(Some(20.0));
        assert_eq!(g.gain_db, MIN_GAIN_DB);
    }

    #[test]
    fn missing_loudness_yields_zero_gain() {
        let mut g = LoudnessGain::new();
        g.enabled = true;
        g.set_track(None);
        assert_eq!(g.gain_db, 0.0);
        assert_eq!(g.linear_gain(), 1.0);
    }

    #[test]
    fn non_finite_loudness_yields_zero_gain() {
        let mut g = LoudnessGain::new();
        g.enabled = true;
        g.set_track(Some(f32::NAN));
        assert_eq!(g.gain_db, 0.0);
        g.set_track(Some(f32::INFINITY));
        assert_eq!(g.gain_db, 0.0);
    }

    #[test]
    fn measure_missing_file_returns_error() {
        let err = measure_lufs(Path::new("Z:/definitely/not/here.flac"));
        assert!(err.is_err());
    }
}

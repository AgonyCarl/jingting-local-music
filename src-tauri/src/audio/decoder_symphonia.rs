//! symphonia 解码实现（架构 §2.3、§3.3 `audio/decoder_symphonia.rs`）。
//!
//! 覆盖 MP3 / FLAC / WAV / OGG Vorbis / M4A(AAC·ALAC) / AIFF / CAF 等。
//!
//! > **feature 陷阱（架构 §2.3 已核实）**：symphonia 0.6.1 的默认 feature
//! > **不含** `mp3` / `aac` / `alac` / `isomp4`，必须在 `Cargo.toml` 显式开启，
//! > 否则 MP3 与 M4A 直接无法解码。本项目 `Cargo.toml` 已按架构 §10.1 全量开启。
//!
//! 解码线程是阻塞 IO 线程，允许分配内存（架构 §11.5）。

use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{
    FormatOptions, FormatReader, SeekMode as SymphoniaSeekMode, SeekTo, TrackType,
};
use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Duration as SymphoniaDuration, Time, TimeBase};
use symphonia::default::{get_codecs, get_probe};

use crate::error::{AppError, AppResult};

use super::decoder::{extension_of, AudioBuffer, AudioProps, Decoder, SeekMode};

/// symphonia 解码器。
pub struct SymphoniaDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    params: AudioCodecParameters,
    track_id: u32,
    props: AudioProps,
    time_base: Option<TimeBase>,
    scratch: Vec<f32>,
}

impl std::fmt::Debug for SymphoniaDecoder {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SymphoniaDecoder")
            .field("track_id", &self.track_id)
            .field("props", &self.props)
            .finish()
    }
}

/// 打开一个 symphonia 解码器。
pub fn open(path: &Path) -> AppResult<Box<dyn Decoder>> {
    let file = File::open(path).map_err(|e| match e.kind() {
        ErrorKind::NotFound => AppError::FileNotFound(path.display().to_string()),
        _ => AppError::Io(e),
    })?;

    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());

    let mut hint = Hint::new();
    if let Some(ext) = extension_of(path) {
        hint.with_extension(&ext);
    }

    let format = get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| AppError::Decode(format!("无法识别音频容器（{}）：{e}", path.display())))?;

    // 先把需要的字段拷出来，结束对 `format` 的借用。
    let (track_id, params, time_base, track_duration, num_frames) = {
        let track = format
            .default_track(TrackType::Audio)
            .ok_or_else(|| AppError::Decode("文件中没有可用的音频轨".to_string()))?;
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .cloned()
            .ok_or_else(|| AppError::Decode("音频轨缺少编解码参数".to_string()))?;
        (
            track.id,
            params,
            track.time_base,
            track.duration,
            track.num_frames,
        )
    };

    let decoder = get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| AppError::Decode(format!("不支持的音频编码：{e}")))?;

    let codec = decoder.codec_info().short_name.to_string();
    let props = AudioProps {
        sample_rate: params.sample_rate.unwrap_or(0),
        channels: params
            .channels
            .as_ref()
            .map(|c| c.count() as u16)
            .unwrap_or(0),
        duration: compute_duration(time_base, track_duration, num_frames, params.sample_rate),
        codec,
    };

    let mut state = SymphoniaDecoder {
        format,
        decoder,
        params,
        track_id,
        props,
        time_base,
        scratch: Vec::new(),
    };

    // 少数容器不在 codec_params 里给出采样率 / 声道数，此时解一包补齐。
    if state.props.sample_rate == 0 || state.props.channels == 0 {
        state.probe_format()?;
    }

    Ok(Box::new(state))
}

/// 把秒数校验并转换成 symphonia 的 [`Time`]。
///
/// 负数 / 非有限值 / 超出可表示范围的位置一律返回 [`AppError::InvalidArgument`]，
/// 绝不 panic、也不静默夹取到 0。
fn seek_time(secs: f64) -> AppResult<Time> {
    if !secs.is_finite() || secs < 0.0 {
        return Err(AppError::InvalidArgument(format!("seek 位置非法：{secs}")));
    }
    Time::try_from_secs_f64(secs)
        .ok_or_else(|| AppError::InvalidArgument(format!("seek 位置超出范围：{secs}")))
}

/// 由时间基 + 时长（或帧数 + 采样率）推算时长。
fn compute_duration(
    time_base: Option<TimeBase>,
    track_duration: Option<SymphoniaDuration>,
    num_frames: Option<u64>,
    sample_rate: Option<u32>,
) -> Option<Duration> {
    if let (Some(tb), Some(dur)) = (time_base, track_duration) {
        if let Some(time) = tb.calc_duration(dur) {
            let secs = time.as_secs_f64();
            if secs.is_finite() && secs > 0.0 {
                return Some(Duration::from_secs_f64(secs));
            }
        }
    }
    if let (Some(frames), Some(rate)) = (num_frames, sample_rate) {
        if rate > 0 && frames > 0 {
            return Some(Duration::from_secs_f64(frames as f64 / f64::from(rate)));
        }
    }
    None
}

impl SymphoniaDecoder {
    /// 容器要求重置时，用保存的 codec 参数重建解码器。
    fn rebuild_decoder(&mut self) -> AppResult<()> {
        self.decoder = get_codecs()
            .make_audio_decoder(&self.params, &AudioDecoderOptions::default())
            .map_err(|e| AppError::Decode(format!("重建解码器失败：{e}")))?;
        Ok(())
    }

    /// 解出第一块有效 PCM，用它的 spec 补齐采样率 / 声道数。
    fn probe_format(&mut self) -> AppResult<()> {
        for _ in 0..64 {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => break,
                Err(SymphoniaError::ResetRequired) => {
                    self.rebuild_decoder()?;
                    continue;
                }
                Err(e) => return Err(AppError::Decode(format!("读取数据包失败：{e}"))),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => continue,
                Err(SymphoniaError::ResetRequired) => {
                    self.rebuild_decoder()?;
                    continue;
                }
                Err(e) => return Err(AppError::Decode(format!("解码失败：{e}"))),
            };
            if decoded.frames() == 0 {
                continue;
            }
            let rate = decoded.spec().rate();
            let channels = decoded.spec().channels().count() as u16;
            if rate > 0 && channels > 0 {
                self.props.sample_rate = rate;
                self.props.channels = channels;
                // 复位，让正式播放从文件头重新开始。
                self.decoder.reset();
                let time = Time::try_from_secs_f64(0.0)
                    .ok_or_else(|| AppError::Internal("时间构造失败".to_string()))?;
                let _ = self.format.seek(
                    SymphoniaSeekMode::Coarse,
                    SeekTo::Time {
                        time,
                        track_id: Some(self.track_id),
                    },
                );
                self.decoder.reset();
                return Ok(());
            }
        }
        Err(AppError::Decode("无法确定音频采样率 / 声道数".to_string()))
    }
}

impl Decoder for SymphoniaDecoder {
    fn props(&self) -> &AudioProps {
        &self.props
    }

    fn next_buffer(&mut self) -> AppResult<Option<AudioBuffer>> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                Err(SymphoniaError::ResetRequired) => {
                    self.rebuild_decoder()?;
                    continue;
                }
                Err(e) => return Err(AppError::Decode(format!("读取数据包失败：{e}"))),
            };
            if packet.track_id != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                // 单个损坏包：丢弃后继续，绝不中断整首歌（架构 §11.1）。
                Err(SymphoniaError::DecodeError(_)) | Err(SymphoniaError::IoError(_)) => continue,
                Err(SymphoniaError::ResetRequired) => {
                    self.rebuild_decoder()?;
                    continue;
                }
                Err(e) => return Err(AppError::Decode(format!("解码失败：{e}"))),
            };

            if decoded.frames() == 0 {
                continue;
            }
            let rate = decoded.spec().rate();
            let channels = decoded.spec().channels().count() as u16;
            self.scratch.clear();
            decoded.copy_to_vec_interleaved::<f32>(&mut self.scratch);

            if rate > 0 && channels > 0 {
                self.props.sample_rate = rate;
                self.props.channels = channels;
            }

            return Ok(Some(AudioBuffer {
                sample_rate: rate,
                channels,
                samples: self.scratch.clone(),
            }));
        }
    }

    fn seek(&mut self, pos: Duration, mode: SeekMode) -> AppResult<Duration> {
        let secs = pos.as_secs_f64();
        let time = seek_time(secs)?;
        let sym_mode = match mode {
            SeekMode::Accurate => SymphoniaSeekMode::Accurate,
            SeekMode::Coarse => SymphoniaSeekMode::Coarse,
        };
        let seeked = self
            .format
            .seek(
                sym_mode,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| AppError::Decode(format!("seek 失败：{e}")))?;
        // seek 之后解码器状态失效，必须复位（symphonia 文档明确要求）。
        self.decoder.reset();

        let actual = self
            .time_base
            .and_then(|tb| tb.calc_time(seeked.actual_ts))
            .map(|t| t.as_secs_f64())
            .filter(|s| s.is_finite())
            .unwrap_or(secs);
        Ok(Duration::from_secs_f64(actual.max(0.0)))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 生成一个 16-bit PCM WAV（单声道），用于端到端解码验证。
    fn write_wav(path: &Path, sample_rate: u32, seconds: f32) {
        let frames = (f64::from(sample_rate) * f64::from(seconds)) as usize;
        let data_len = (frames * 2) as u32;
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(b"fmt ");
        bytes.extend_from_slice(&16u32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
        bytes.extend_from_slice(&1u16.to_le_bytes()); // 单声道
        bytes.extend_from_slice(&sample_rate.to_le_bytes());
        bytes.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        bytes.extend_from_slice(&2u16.to_le_bytes());
        bytes.extend_from_slice(&16u16.to_le_bytes());
        bytes.extend_from_slice(b"data");
        bytes.extend_from_slice(&data_len.to_le_bytes());
        for i in 0..frames {
            let t = i as f64 / f64::from(sample_rate);
            let v = (2.0 * std::f64::consts::PI * 440.0 * t).sin();
            let s = (v * 30_000.0) as i16;
            bytes.extend_from_slice(&s.to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn decodes_generated_wav_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, 44_100, 1.0);

        let mut dec = open(&path).unwrap();
        assert_eq!(dec.props().sample_rate, 44_100);
        assert_eq!(dec.props().channels, 1);
        assert!(
            dec.props().codec.starts_with("pcm"),
            "WAV 应识别为 PCM 编码，实际 {}",
            dec.props().codec
        );

        let mut total_frames = 0usize;
        while let Some(buf) = dec.next_buffer().unwrap() {
            assert_eq!(buf.sample_rate, 44_100);
            assert_eq!(buf.channels, 1);
            total_frames += buf.frames();
        }
        assert!(
            total_frames > 40_000,
            "1 秒 44.1kHz 应解出约 44100 帧，实际 {total_frames}"
        );
    }

    #[test]
    fn duration_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, 48_000, 2.0);
        let dec = open(&path).unwrap();
        let dur = dec.props().duration.unwrap();
        assert!(dur.as_secs_f64() > 1.9 && dur.as_secs_f64() < 2.1);
    }

    #[test]
    fn seek_resets_and_continues() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tone.wav");
        write_wav(&path, 44_100, 2.0);
        let mut dec = open(&path).unwrap();
        let landed = dec
            .seek(Duration::from_millis(1000), SeekMode::Coarse)
            .unwrap();
        assert!(landed.as_secs_f64() >= 0.9);
        let buf = dec.next_buffer().unwrap();
        assert!(buf.is_some(), "seek 后应能继续解码");
    }

    #[test]
    fn seek_rejects_invalid_position() {
        // `Duration` 本身不可能为负（`Duration::from_secs_f64(-1.0)` 会直接 panic），
        // 负值 / 非有限值只可能来自内部换算，因此这里直接校验换算函数。
        let err = seek_time(-1.0).err().expect("负位置应被拒绝");
        assert_eq!(err.code(), "invalid_argument");
        assert!(seek_time(f64::NAN).is_err());
        assert!(seek_time(0.0).is_ok());
    }

    #[test]
    fn missing_file_is_file_not_found() {
        let err = open(Path::new("Z:/nope/x.flac"))
            .err()
            .expect("缺失文件应返回错误");
        assert_eq!(err.code(), "file_not_found");
    }

    #[test]
    fn garbage_is_decode_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.flac");
        std::fs::write(&path, vec![0xABu8; 8192]).unwrap();
        let err = open(&path).err().expect("垃圾文件应返回错误");
        assert_eq!(err.code(), "decode");
    }

    #[test]
    fn compute_duration_prefers_timebase() {
        let tb = TimeBase::try_new(1, 1000).unwrap();
        let dur = compute_duration(Some(tb), Some(SymphoniaDuration::new(1500)), None, None);
        assert!(dur.is_some());
        let secs = dur.unwrap().as_secs_f64();
        assert!((secs - 1.5).abs() < 1e-6);
    }

    #[test]
    fn compute_duration_falls_back_to_frames() {
        let dur = compute_duration(None, None, Some(48_000), Some(48_000));
        assert_eq!(dur.unwrap().as_secs_f64(), 1.0);
        assert!(compute_duration(None, None, None, None).is_none());
    }
}

//! 解码器抽象与工厂（架构 §3.3 `audio/decoder.rs`、§4.3 `Decoder`）。
//!
//! `Decoder` trait 把「容器 + 编码」的多样性收敛为三个操作：读属性、
//! 取下一块 PCM、seek。具体实现按扩展名 / 探测结果选择：
//!
//! - [`super::decoder_symphonia`]：MP3 / FLAC / WAV / OGG / M4A(AAC·ALAC) 等；
//! - [`super::decoder_ape`]：APE（Monkey's Audio）—— **P1，当前仅提供
//!   明确的「格式不支持」错误**，保证「可入库、可浏览、不可播放」的降级路径
//!   不会 panic、不会静默失败（架构 §2.3 APE 处理策略第 3 条）。

use std::path::Path;
use std::time::Duration;

use crate::error::{AppError, AppResult};

/// 音频流属性。
#[derive(Clone, Debug)]
pub struct AudioProps {
    /// 采样率（Hz）。
    pub sample_rate: u32,
    /// 声道数。
    pub channels: u16,
    /// 时长（容器未提供时为 `None`）。
    pub duration: Option<Duration>,
    /// 编解码器 / 容器短名（如 `mp3`、`flac`）。
    pub codec: String,
}

/// 一块解码后的 PCM。
#[derive(Clone, Debug)]
pub struct AudioBuffer {
    /// 采样率（Hz）。
    pub sample_rate: u32,
    /// 声道数。
    pub channels: u16,
    /// 交织样本（`f32`，范围 -1.0 ~ 1.0）。
    pub samples: Vec<f32>,
}

impl AudioBuffer {
    /// 帧数。
    pub fn frames(&self) -> usize {
        let ch = usize::from(self.channels.max(1));
        self.samples.len() / ch
    }
}

/// seek 精度。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekMode {
    /// 精确 seek：落点一定在目标位置之前，需继续解码到目标。
    Accurate,
    /// 粗略 seek：落点可能在目标前后，速度优先。
    Coarse,
}

/// 解码器抽象。
pub trait Decoder: Send {
    /// 音频流属性。
    fn props(&self) -> &AudioProps;
    /// 取下一块 PCM；流结束时返回 `Ok(None)`。
    fn next_buffer(&mut self) -> AppResult<Option<AudioBuffer>>;
    /// seek 到 `pos`，返回实际落点。
    fn seek(&mut self, pos: Duration, mode: SeekMode) -> AppResult<Duration>;
}

/// symphonia 0.6.1 在本项目 Cargo.toml 中显式开启的扩展名（架构 §2.3）。
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "mp1", "mp2", "flac", "wav", "wave", "ogg", "oga", "opus", "m4a", "mp4", "aac", "adts",
    "aiff", "aif", "aifc", "caf", "mka", "mkv", "webm",
];

/// APE 扩展名（当前不可播放）。
pub const APE_EXTENSION: &str = "ape";

/// 取小写扩展名。
pub fn extension_of(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
}

/// 判断路径是否为 APE 文件。
pub fn is_ape(path: &Path) -> bool {
    extension_of(path).as_deref() == Some(APE_EXTENSION)
}

/// 判断扩展名是否在 symphonia 支持范围内。
pub fn is_supported(path: &Path) -> bool {
    match extension_of(path) {
        Some(ext) => SUPPORTED_EXTENSIONS.contains(&ext.as_str()),
        None => false,
    }
}

/// 按扩展名 + 内容探测打开解码器。
///
/// - APE：返回明确的「格式不支持」错误（见模块文档）；
/// - 其余：交给 symphonia 探测，失败时返回 [`AppError::Decode`]；
/// - 文件不存在：返回 [`AppError::FileNotFound`]。
pub fn open_decoder(path: &Path) -> AppResult<Box<dyn Decoder>> {
    if !path.exists() {
        return Err(AppError::FileNotFound(path.display().to_string()));
    }
    if is_ape(path) {
        return super::decoder_ape::open(path);
    }
    super::decoder_symphonia::open(path)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn extension_is_lowercased() {
        assert_eq!(extension_of(Path::new("A.MP3")).as_deref(), Some("mp3"));
        assert_eq!(extension_of(Path::new("b.Flac")).as_deref(), Some("flac"));
        assert_eq!(extension_of(Path::new("noext")), None);
    }

    #[test]
    fn ape_is_detected() {
        assert!(is_ape(Path::new("song.ape")));
        assert!(is_ape(Path::new("song.APE")));
        assert!(!is_ape(Path::new("song.flac")));
    }

    #[test]
    fn supported_extensions_cover_five_formats() {
        for ext in ["mp3", "flac", "wav", "ogg", "m4a"] {
            assert!(
                SUPPORTED_EXTENSIONS.contains(&ext),
                "架构 §2.3 要求的格式 {ext} 必须在支持列表中"
            );
        }
    }

    #[test]
    fn ape_returns_explicit_unsupported_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake.ape");
        std::fs::write(&path, b"MAC ").unwrap();
        let err = open_decoder(&path).err().expect("APE 应返回错误");
        assert_eq!(err.code(), "decode");
        let msg = err.to_string();
        assert!(msg.contains("APE"), "错误信息应明确指出 APE：{msg}");
    }

    #[test]
    fn missing_file_returns_file_not_found() {
        let err = open_decoder(Path::new("Z:/nope/nope.mp3"))
            .err()
            .expect("缺失文件应返回错误");
        assert_eq!(err.code(), "file_not_found");
    }

    #[test]
    fn garbage_file_returns_decode_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("garbage.mp3");
        std::fs::write(&path, vec![0u8; 4096]).unwrap();
        let err = open_decoder(&path).err().expect("垃圾文件应返回错误");
        assert_eq!(err.code(), "decode");
    }

    #[test]
    fn audio_buffer_frames() {
        let buf = AudioBuffer {
            sample_rate: 44_100,
            channels: 2,
            samples: vec![0.0; 10],
        };
        assert_eq!(buf.frames(), 5);
    }
}

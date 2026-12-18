//! 音频输出后端抽象（架构 §3.3 `audio/backend.rs`、§4.3 `AudioBackend` / `OutputStream`）。
//!
//! 默认实现是 [`super::backend_cpal::CpalBackend`]（cpal 0.18.2）。
//! 架构 §2.2 为「WASAPI 独占模式」预留了第二后端
//! [`super::backend_wasapi::WasapiBackend`]（P2，当前仅占位）。
//!
//! **实时安全约束**：传给 [`AudioBackend::open`] 的 `sink` 会在音频回调线程上
//! 被调用，实现方必须保证回调内不加锁、不做 IO、不写日志、不 panic
//! （架构 §11.5 / 红线 2）。

use crate::error::AppResult;

/// 音频输出设备信息（复用跨边界 DTO，避免重复定义）。
pub use crate::dto::playback::DeviceInfo;

/// 音频回调类型：在音频线程上被调用，收到设备采样率 / 设备声道的交织 `f32` 缓冲
/// （已预填静音），只写入它能填满的部分。
///
/// 单独抽出别名是为了满足 `clippy::type_complexity`；
/// 语义上等价于 `Box<dyn FnMut(&mut [f32]) + Send>`。
pub type AudioSink = Box<dyn FnMut(&mut [f32]) + Send>;

/// 打开输出流所需的配置。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputConfig {
    /// 设备 ID；`None` 表示系统默认输出设备。
    pub device_id: Option<String>,
    /// 期望采样率（Hz）。设备不支持时由后端回退到默认值。
    pub sample_rate: u32,
    /// 期望声道数。
    pub channels: u16,
    /// 是否请求独占模式（仅 WASAPI 后端支持，cpal 后端忽略）。
    pub exclusive: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            sample_rate: 48_000,
            channels: 2,
            exclusive: false,
        }
    }
}

/// 一条已打开的输出流。
///
/// 架构 D2：**输出流全程常驻，切歌只换数据源不重建流**。
/// 因此本 trait 只提供启动 / 暂停，不提供「换源」语义。
pub trait OutputStream: Send {
    /// 启动回调（开始消费 sink）。
    fn play(&self) -> AppResult<()>;
    /// 暂停回调。
    fn pause(&self) -> AppResult<()>;
    /// 实际协商到的采样率（Hz）。
    fn sample_rate(&self) -> u32;
    /// 实际协商到的声道数。
    fn channels(&self) -> u16;
    /// 非阻塞取出一条后端上报的设备错误（无错误时返回 `None`）。
    ///
    /// 这是架构 §4.3 `OutputStream` 的**扩展方法**（带默认实现，
    /// 不影响已有实现）。错误由控制面线程轮询后转成 `playback://error` 事件，
    /// 从而保证**音频回调线程里既不加锁也不写日志**。
    fn take_error(&self) -> Option<String> {
        None
    }
}

/// 音频输出后端。
pub trait AudioBackend: Send + Sync {
    /// 后端标识（`cpal` / `wasapi`）。
    fn name(&self) -> &'static str;

    /// 列出可用输出设备。
    fn list_devices(&self) -> AppResult<Vec<DeviceInfo>>;

    /// 打开一条输出流。
    ///
    /// `sink` 收到的是设备采样率 / 设备声道的交织 `f32` 缓冲，
    /// 且**已被预填静音**——sink 只写它能填满的部分。
    fn open(&self, cfg: OutputConfig, sink: AudioSink) -> AppResult<Box<dyn OutputStream>>;

    /// 探测设备实际能提供的采样率 / 声道数（不建立流）。
    ///
    /// 引擎需要在建流之前就知道设备格式，才能预先分配 ring buffer 与 DSP 缓冲。
    /// 这是架构 §4.3 `AudioBackend` 的**扩展方法**（不改变原有四个方法签名）。
    fn preferred_config(&self, device_id: Option<&str>) -> AppResult<OutputConfig>;
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn default_output_config_is_48k_stereo() {
        let cfg = OutputConfig::default();
        assert_eq!(cfg.sample_rate, 48_000);
        assert_eq!(cfg.channels, 2);
        assert!(!cfg.exclusive);
        assert!(cfg.device_id.is_none());
    }

    #[test]
    fn device_info_is_serializable() {
        let info = DeviceInfo {
            id: "wasapi:xyz".to_string(),
            name: "Speakers".to_string(),
            is_default: true,
        };
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(json["id"], "wasapi:xyz");
        assert_eq!(json["name"], "Speakers");
        assert_eq!(json["isDefault"], true);
    }
}

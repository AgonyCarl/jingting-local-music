//! cpal 输出后端（架构 §2.2「cpal 0.18.2 直连」、§3.3 `audio/backend_cpal.rs`）。
//!
//! ## 实时安全
//!
//! - 数据回调只调用引擎提供的 `sink`，`sink` 内部只做无锁 ring buffer 读写 +
//!   DSP，不加锁、不做 IO、不写日志、不 panic（架构红线 2）。
//! - **错误回调也不写日志、不加锁**：它只把错误字符串 `try_send` 到一个
//!   有界 crossbeam channel，由控制面线程通过
//!   [`OutputStream::take_error`] 轮询并转成 `playback://error` 事件。
//!
//! ## 设备格式协商
//!
//! 优先使用 48kHz（架构 §2.2 指出 44.1k 文件 → 48k 设备是常见场景，由 DSP 链
//! 的 rubato 重采样兜底）；设备不支持时回退到设备默认采样率。

use std::str::FromStr;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, Device, DeviceId, Host, StreamConfig};

use crossbeam_channel::{bounded, Receiver};

use crate::error::{AppError, AppResult};

use super::backend::{AudioBackend, DeviceInfo, OutputConfig, OutputStream};

/// 建流超时（毫秒）。cpal 0.18 的 `build_output_stream` 需要显式传入。
const BUILD_TIMEOUT_MS: u64 = 500;

/// 设备错误通道容量。满了就丢弃，绝不阻塞音频线程。
const ERROR_CHANNEL_CAPACITY: usize = 16;

/// 引擎偏好的采样率（Hz）。
const PREFERRED_SAMPLE_RATE: u32 = 48_000;

/// cpal 输出后端（默认后端）。
#[derive(Debug, Default)]
pub struct CpalBackend;

impl CpalBackend {
    /// 构造后端。
    pub fn new() -> Self {
        Self
    }
}

/// 解析设备 ID 并取得设备。
fn resolve_device(host: &Host, device_id: Option<&str>) -> AppResult<Device> {
    match device_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => {
            let parsed = DeviceId::from_str(id)
                .map_err(|e| AppError::AudioDevice(format!("音频设备 ID 无法解析（{id}）：{e}")))?;
            host.device_by_id(&parsed)
                .ok_or_else(|| AppError::AudioDevice(format!("找不到音频输出设备：{id}")))
        }
        None => host
            .default_output_device()
            .ok_or_else(|| AppError::AudioDevice("系统没有可用的音频输出设备".to_string())),
    }
}

/// 设备可读名称。
fn device_name(device: &Device) -> String {
    match device.description() {
        Ok(desc) => desc.name().to_string(),
        Err(_) => device.to_string(),
    }
}

/// cpal 输出流。
struct CpalStream {
    stream: cpal::Stream,
    sample_rate: u32,
    channels: u16,
    errors: Receiver<String>,
}

impl OutputStream for CpalStream {
    fn play(&self) -> AppResult<()> {
        self.stream
            .play()
            .map_err(|e| AppError::AudioDevice(format!("启动输出流失败：{e}")))
    }

    fn pause(&self) -> AppResult<()> {
        self.stream
            .pause()
            .map_err(|e| AppError::AudioDevice(format!("暂停输出流失败：{e}")))
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn take_error(&self) -> Option<String> {
        self.errors.try_recv().ok()
    }
}

impl AudioBackend for CpalBackend {
    fn name(&self) -> &'static str {
        "cpal"
    }

    fn list_devices(&self) -> AppResult<Vec<DeviceInfo>> {
        let host = cpal::default_host();
        let default_id = host
            .default_output_device()
            .and_then(|d| d.id().ok())
            .map(|id| id.to_string());

        let devices = host
            .output_devices()
            .map_err(|e| AppError::AudioDevice(format!("枚举音频设备失败：{e}")))?;

        let mut out = Vec::new();
        for device in devices {
            let Ok(id) = device.id() else { continue };
            let id = id.to_string();
            let is_default = default_id.as_deref() == Some(id.as_str());
            out.push(DeviceInfo {
                id,
                name: device_name(&device),
                is_default,
            });
        }
        Ok(out)
    }

    fn preferred_config(&self, device_id: Option<&str>) -> AppResult<OutputConfig> {
        let host = cpal::default_host();
        let device = resolve_device(&host, device_id)?;
        let default = device
            .default_output_config()
            .map_err(|e| AppError::AudioDevice(format!("读取设备默认配置失败：{e}")))?;

        let channels = default.channels();
        let mut sample_rate = default.sample_rate();

        if let Ok(ranges) = device.supported_output_configs() {
            for range in ranges {
                if range.channels() != channels {
                    continue;
                }
                if range.min_sample_rate() <= PREFERRED_SAMPLE_RATE
                    && range.max_sample_rate() >= PREFERRED_SAMPLE_RATE
                {
                    sample_rate = PREFERRED_SAMPLE_RATE;
                    break;
                }
            }
        }

        Ok(OutputConfig {
            device_id: device_id.map(str::to_string),
            sample_rate,
            channels: channels.max(1),
            exclusive: false,
        })
    }

    fn open(
        &self,
        cfg: OutputConfig,
        sink: Box<dyn FnMut(&mut [f32]) + Send>,
    ) -> AppResult<Box<dyn OutputStream>> {
        let host = cpal::default_host();
        let device = resolve_device(&host, cfg.device_id.as_deref())?;

        let config = StreamConfig {
            channels: cfg.channels.max(1),
            sample_rate: cfg.sample_rate.max(1),
            buffer_size: BufferSize::Default,
        };

        let (err_tx, err_rx) = bounded::<String>(ERROR_CHANNEL_CAPACITY);
        let mut sink = sink;

        let stream = device
            .build_output_stream::<f32, _, _>(
                config,
                move |data: &mut [f32], _info: &cpal::OutputCallbackInfo| {
                    // 唯一允许的回调体：把缓冲交给引擎的 sink。
                    sink(data);
                },
                move |err: cpal::Error| {
                    // 不写日志、不加锁：只做一次非阻塞投递。
                    let _ = err_tx.try_send(err.to_string());
                },
                Some(Duration::from_millis(BUILD_TIMEOUT_MS)),
            )
            .map_err(|e| AppError::AudioDevice(format!("打开音频输出流失败：{e}")))?;

        Ok(Box::new(CpalStream {
            stream,
            sample_rate: config.sample_rate,
            channels: config.channels,
            errors: err_rx,
        }))
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn backend_name_is_cpal() {
        assert_eq!(CpalBackend::new().name(), "cpal");
    }

    #[test]
    fn resolve_device_rejects_malformed_id() {
        let host = cpal::default_host();
        // 缺少 "host:device" 分隔符
        let err = resolve_device(&host, Some("no-colon-here")).unwrap_err();
        assert_eq!(err.code(), "audio_device");
    }

    #[test]
    fn resolve_device_rejects_unknown_id() {
        let host = cpal::default_host();
        let err = resolve_device(&host, Some("wasapi:definitely-not-a-real-device")).unwrap_err();
        assert_eq!(err.code(), "audio_device");
    }

    #[test]
    fn list_devices_never_panics() {
        // CI 机器通常没有音频设备；这里只要求「不 panic、返回 Ok 或 audio_device 错误」。
        let backend = CpalBackend::new();
        match backend.list_devices() {
            Ok(list) => {
                for info in list {
                    assert!(!info.id.is_empty());
                }
            }
            Err(e) => assert_eq!(e.code(), "audio_device"),
        }
    }

    #[test]
    fn preferred_config_reports_device_error_without_device() {
        let backend = CpalBackend::new();
        match backend.preferred_config(Some("wasapi:definitely-not-a-real-device")) {
            Ok(_) => {}
            Err(e) => assert_eq!(e.code(), "audio_device"),
        }
    }
}

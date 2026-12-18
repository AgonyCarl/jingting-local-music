//! WASAPI 独占输出后端占位（架构 §2.2「第二后端 P2-05」、§3.3 `backend_wasapi.rs`）。
//!
//! ## 当前状态：P2，不实现
//!
//! 架构 §2.2 结论：cpal 0.18.2 **无法**请求 WASAPI 独占模式 / RAW 模式
//! （社区已知限制）。为满足 P2-05「独占模式」，在 `AudioBackend` trait 下
//! 增加 `WasapiBackend`，仅在用户显式开启「独占输出」时启用。
//!
//! 本任务（T03）只保留**接口占位**：
//!
//! - 三个方法都返回明确的 [`AppError::AudioDevice`]，说明该后端尚未实现；
//! - 不引入任何 `wasapi` crate 调用（`Cargo.toml` 已声明依赖，P2 启用）；
//! - 不 panic、不静默失败，前端据此显示「独占模式暂不可用」。
//!
//! 将来实现时只需把三个方法换成 `wasapi` 0.28.0 的真实调用，
//! 引擎侧（`AudioBackend` trait）无需改动。

use crate::error::{AppError, AppResult};

use super::backend::{AudioBackend, DeviceInfo, OutputConfig, OutputStream};

/// WASAPI 独占后端尚未实现时对外暴露的稳定错误文案。
pub const WASAPI_UNSUPPORTED_MESSAGE: &str =
    "WASAPI 独占输出为 P2 功能，当前版本尚未实现，请使用默认（cpal）输出";

/// WASAPI 独占输出后端（P2 占位）。
#[derive(Debug, Default)]
pub struct WasapiBackend;

impl WasapiBackend {
    /// 构造后端。
    pub fn new() -> Self {
        Self
    }

    fn unsupported<T>() -> AppResult<T> {
        Err(AppError::AudioDevice(
            WASAPI_UNSUPPORTED_MESSAGE.to_string(),
        ))
    }
}

impl AudioBackend for WasapiBackend {
    fn name(&self) -> &'static str {
        "wasapi"
    }

    fn list_devices(&self) -> AppResult<Vec<DeviceInfo>> {
        Self::unsupported()
    }

    fn open(
        &self,
        _cfg: OutputConfig,
        _sink: Box<dyn FnMut(&mut [f32]) + Send>,
    ) -> AppResult<Box<dyn OutputStream>> {
        Self::unsupported()
    }

    fn preferred_config(&self, _device_id: Option<&str>) -> AppResult<OutputConfig> {
        Self::unsupported()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn backend_name_is_wasapi() {
        assert_eq!(WasapiBackend::new().name(), "wasapi");
    }

    #[test]
    fn list_devices_reports_unsupported() {
        let err = WasapiBackend::new().list_devices().unwrap_err();
        assert_eq!(err.code(), "audio_device");
        assert!(err.to_string().contains("P2"));
    }

    #[test]
    fn open_reports_unsupported() {
        let backend = WasapiBackend::new();
        let sink: Box<dyn FnMut(&mut [f32]) + Send> = Box::new(|_buf: &mut [f32]| {});
        let err = backend
            .open(OutputConfig::default(), sink)
            .err()
            .expect("WASAPI 后端应返回错误");
        assert_eq!(err.code(), "audio_device");
    }

    #[test]
    fn preferred_config_reports_unsupported() {
        let err = WasapiBackend::new().preferred_config(None).unwrap_err();
        assert_eq!(err.code(), "audio_device");
    }
}

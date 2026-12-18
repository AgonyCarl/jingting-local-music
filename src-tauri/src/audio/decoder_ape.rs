//! APE（Monkey's Audio）解码适配（架构 §2.3「APE 处理策略」、§3.3 `decoder_ape.rs`）。
//!
//! ## 当前状态：P1，不实现解码
//!
//! 决策记录（`docs/03-DECISIONS.md`）：APE 维持 P1，「不做解码实现，但必须
//! 设计可入库可浏览、不可播放的降级路径」。symphonia 的 `ape` feature 只是
//! APE **元数据**（`symphonia-metadata/ape`），**不是** APE 音频解码；
//! 而 `ape-decoder` / `oxideav-ape` 两个候选库都尚未在本项目实测验证
//! （架构 §14.2 R4）。
//!
//! 因此本模块**故意**只提供一个明确失败的入口：
//!
//! - 不 panic、不静默失败；
//! - 返回 [`AppError::Decode`]，错误码 `decode`，信息里明确写出「APE 暂不支持播放」；
//! - 前端据此显示「格式不支持」标识（架构 §2.3 第 3 条）。
//!
//! 未来接入真实 APE 解码器时，只需把 [`open`] 换成真实实现，
//! 上层（工厂 / 引擎 / UI）无需改动。

use std::path::Path;

use crate::error::{AppError, AppResult};

use super::decoder::Decoder;

/// APE 不支持播放时对外暴露的稳定错误文案。
pub const APE_UNSUPPORTED_MESSAGE: &str =
    "APE（Monkey's Audio）格式当前仅支持入库与浏览，暂不支持播放";

/// 打开 APE 解码器。
///
/// **始终返回错误**（P1 未实现解码）。签名与真实解码器保持一致，
/// 便于将来无缝替换。
pub fn open(path: &Path) -> AppResult<Box<dyn Decoder>> {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("<unknown>");
    Err(AppError::Decode(format!(
        "{APE_UNSUPPORTED_MESSAGE}：{name}"
    )))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn open_always_fails_with_decode_error() {
        let err = open(Path::new("C:/music/track.ape"))
            .err()
            .expect("APE 应返回错误");
        assert_eq!(err.code(), "decode");
    }

    #[test]
    fn error_message_mentions_ape_and_file_name() {
        let err = open(Path::new("C:/music/周杰伦 - 晴天.ape"))
            .err()
            .expect("APE 应返回错误");
        let msg = err.to_string();
        assert!(msg.contains("APE"), "{msg}");
        assert!(msg.contains("晴天"), "{msg}");
    }

    #[test]
    fn error_message_is_stable() {
        assert!(APE_UNSUPPORTED_MESSAGE.contains("APE"));
        assert!(APE_UNSUPPORTED_MESSAGE.contains("暂不支持播放"));
    }
}

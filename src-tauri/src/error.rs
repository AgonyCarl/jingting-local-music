//! 统一错误体系（架构 §4.3 / §11.1）。
//!
//! - 所有命令返回 [`AppResult<T>`]；
//! - 序列化到前端时固定为 `{ code: String, message: String }`，`code` 为稳定的
//!   机器可读标识，前端按 `code` 决定 UI 行为；
//! - 非测试代码禁止 `unwrap()` / `expect()`（`Cargo.toml` 的 `[lints.clippy]` 已 deny）。

use serde::ser::{Serialize, SerializeStruct, Serializer};
use thiserror::Error;

/// 应用统一错误类型。
#[derive(Debug, Error)]
pub enum AppError {
    /// 数据库错误。
    #[error("数据库错误: {0}")]
    Db(#[from] rusqlite::Error),
    /// 文件系统 / IO 错误。
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    /// 标签解析失败。
    #[error("标签解析失败: {0}")]
    Tag(String),
    /// 音频解码失败。
    #[error("解码失败: {0}")]
    Decode(String),
    /// 音频设备错误。
    #[error("音频设备错误: {0}")]
    AudioDevice(String),
    /// 文件不存在。
    #[error("文件不存在: {0}")]
    FileNotFound(String),
    /// 参数非法。
    #[error("参数非法: {0}")]
    InvalidArgument(String),
    /// 扫描进行中，拒绝重复触发。
    #[error("扫描进行中")]
    ScanInProgress,
    /// 目标实体未找到。
    #[error("未找到: {0}")]
    NotFound(String),
    /// 内部错误（不应出现的分支）。
    #[error("内部错误: {0}")]
    Internal(String),
}

impl AppError {
    /// 稳定的机器可读错误码（架构 §11.1）。
    pub fn code(&self) -> &'static str {
        match self {
            AppError::Db(_) => "db",
            AppError::Io(_) => "io",
            AppError::Tag(_) => "tag",
            AppError::Decode(_) => "decode",
            AppError::AudioDevice(_) => "audio_device",
            AppError::FileNotFound(_) => "file_not_found",
            AppError::InvalidArgument(_) => "invalid_argument",
            AppError::ScanInProgress => "scan_in_progress",
            AppError::NotFound(_) => "not_found",
            AppError::Internal(_) => "internal",
        }
    }
}

impl Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut state = serializer.serialize_struct("AppError", 2)?;
        state.serialize_field("code", self.code())?;
        let message = self.to_string();
        state.serialize_field("message", &message)?;
        state.end()
    }
}

/// 统一结果别名。
pub type AppResult<T> = Result<T, AppError>;

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn code_is_stable_for_every_variant() {
        let cases: Vec<(AppError, &str)> = vec![
            (AppError::Tag("x".into()), "tag"),
            (AppError::Decode("x".into()), "decode"),
            (AppError::AudioDevice("x".into()), "audio_device"),
            (AppError::FileNotFound("x".into()), "file_not_found"),
            (AppError::InvalidArgument("x".into()), "invalid_argument"),
            (AppError::ScanInProgress, "scan_in_progress"),
            (AppError::NotFound("x".into()), "not_found"),
            (AppError::Internal("x".into()), "internal"),
            (
                AppError::Io(std::io::Error::new(std::io::ErrorKind::NotFound, "x")),
                "io",
            ),
        ];
        for (err, expected) in cases {
            assert_eq!(err.code(), expected);
        }
    }

    #[test]
    fn serializes_to_code_and_message() {
        let err = AppError::NotFound("曲目 42".into());
        let json = serde_json::to_value(&err).unwrap();
        assert_eq!(json["code"], "not_found");
        assert_eq!(json["message"], "未找到: 曲目 42");
        assert_eq!(json.as_object().unwrap().len(), 2);
    }

    #[test]
    fn io_error_converts_via_from() {
        let io_err = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let err: AppError = io_err.into();
        assert_eq!(err.code(), "io");
    }
}

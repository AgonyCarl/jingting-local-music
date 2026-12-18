//! 音频播放引擎（架构 §3.3 `audio/`、§7「播放引擎内部管线」）。
//!
//! ## 模块划分
//!
//! | 模块 | 职责 |
//! | --- | --- |
//! | [`decoder`] / [`decoder_symphonia`] / [`decoder_ape`] | 解码器抽象与实现 |
//! | [`backend`] / [`backend_cpal`] / [`backend_wasapi`] | 输出后端抽象与实现 |
//! | [`ring`] | 无锁 SPSC 环形缓冲（rtrb） |
//! | [`dsp`] | 声道混合 / 重采样 / EQ / 变速 / 响度增益 / 限幅 / 淡入淡出 |
//! | [`position`] | 墙钟锚点 + 帧计数漂移校正的位置估算 |
//! | [`queue`] | 播放队列与四种播放模式 |
//! | [`engine`] | 引擎主体：命令入口、状态机、解码线程、事件广播 |
//!
//! ## 架构红线（§14.3）
//!
//! 1. 音频回调内**不加锁、不做 IO、不写日志、不 panic**；
//! 2. 切歌 / seek **不重建输出流**，只换数据源，靠 generation 作废在途解码；
//! 3. 不引入任何网络客户端；
//! 4. APE 不实现解码，但工厂返回明确的「格式不支持」错误。

pub mod backend;
pub mod backend_cpal;
pub mod backend_wasapi;
pub mod decoder;
pub mod decoder_ape;
pub mod decoder_symphonia;
pub mod dsp;
pub mod engine;
pub mod position;
pub mod queue;
pub mod ring;

pub use backend::{AudioBackend, DeviceInfo, OutputConfig, OutputStream};
pub use backend_cpal::CpalBackend;
pub use backend_wasapi::WasapiBackend;
pub use decoder::{open_decoder, AudioBuffer, AudioProps, Decoder, SeekMode};
pub use dsp::{DspChain, DspConfig};
pub use engine::{EngineCtx, PlaybackEngine, PlaybackEvent};
pub use position::PositionEstimator;
pub use queue::PlaybackQueue;

//! 静听（LocalMusicPlayer）——库入口。
//!
//! 模块划分与架构 §3.3 一致：T01 只落地外壳、错误、路径、日志、DTO 与命令注册，
//! 数据库 / 扫描 / 音频引擎 / 桌面集成由 T02 ~ T05 追加。

pub mod app;
pub mod audio;
pub mod commands;
pub mod config;
pub mod db;
pub mod desktop;
pub mod dto;
pub mod error;
pub mod library;
pub mod logging;
pub mod state;

pub use error::{AppError, AppResult};

/// 启动应用。失败时打印到 stderr 并以非零码退出。
pub fn run() {
    if let Err(err) = app::run() {
        eprintln!("[静听] 启动失败：{err}");
        std::process::exit(1);
    }
}

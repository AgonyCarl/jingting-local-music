//! 日志初始化（架构 §11.2）。
//!
//! - `tracing` + `tracing-subscriber` + `tracing-appender`，按天滚动写文件；
//! - release 默认 `info`，环境变量 `LMP_LOG=debug` 可提升（仅本机，不联网）；
//! - 只写本地文件，不上报任何远端；
//! - 初始化失败**不阻断启动**，退回 stderr。
//!
//! 注意：音频回调线程内禁止写日志（由 T03 引擎侧保证）。

use std::path::Path;

use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;

/// 日志文件名前缀（滚动后形如 `jingting.log.2026-12-18`）。
const LOG_FILE_NAME: &str = "jingting.log";

/// 初始化全局日志订阅器。重复调用会被忽略。
pub fn init(log_dir: &Path) {
    if let Err(err) = try_init(log_dir) {
        eprintln!("[静听] 日志初始化失败，已退回 stderr：{err}");
    }
}

fn try_init(log_dir: &Path) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    std::fs::create_dir_all(log_dir)?;

    let appender = RollingFileAppender::new(Rotation::DAILY, log_dir, LOG_FILE_NAME);
    let (writer, guard) = tracing_appender::non_blocking(appender);

    let filter = EnvFilter::try_from_env("LMP_LOG").unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(writer)
        .with_ansi(false)
        .with_target(true)
        .try_init()?;

    // `WorkerGuard` 必须存活到进程结束，否则后台写线程会在 drop 时 flush 并退出。
    // 这里有意泄漏（进程级单例，整个生命周期只创建一次）。
    std::mem::forget(guard);

    Ok(())
}

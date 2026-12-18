//! 命令行参数解析（架构 §3.3 `desktop/cli.rs`）。
//!
//! ## 支持的参数
//!
//! | 参数 | 含义 |
//! | --- | --- |
//! | `--mini` / `-m` | 以迷你模式启动 |
//! | `--help` / `-h` | 显示帮助（仅解析，不自动退出） |
//! | `--version` / `-V` | 显示版本（仅解析，不自动退出） |
//! | `--` | 之后全部按路径处理 |
//!
//! 其余以 `-` 开头的参数一律忽略——Tauri / WebView2 会注入自己的内部开关，
//! 不能把它们当成文件路径。
//!
//! ## 文件关联
//!
//! 资源管理器双击音频文件时，Windows 会把路径作为**位置参数**传给 exe；
//! 这里只保留**真实存在**的路径，避免把开关或乱码当成文件导入。

use std::ffi::OsString;
use std::path::Path;

use tauri::{AppHandle, Manager};

use crate::state::AppState;

/// 迷你模式开关。
pub const FLAG_MINI: &str = "--mini";
/// 帮助开关。
pub const FLAG_HELP: &str = "--help";
/// 版本开关。
pub const FLAG_VERSION: &str = "--version";
/// 之后全部按位置参数处理。
pub const FLAG_TERMINATOR: &str = "--";

/// 解析结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliArgs {
    /// 真实存在的文件 / 目录路径（保持命令行顺序）。
    pub files: Vec<String>,
    /// 是否以迷你模式启动。
    pub mini: bool,
    /// 是否请求帮助。
    pub help: bool,
    /// 是否请求版本号。
    pub version: bool,
}

/// 解析命令行（`args` 必须包含 `argv[0]`）。
///
/// 用 [`std::env::args_os`] 而不是 `args()`：后者遇到非 Unicode 参数会 panic，
/// 而文件关联传入的路径在极端情况下可能不是合法 UTF-8。
pub fn parse<I>(args: I) -> CliArgs
where
    I: IntoIterator<Item = OsString>,
{
    let mut out = CliArgs::default();
    let mut iter = args.into_iter();
    // argv[0] 是可执行文件自身。
    let _ = iter.next();

    let mut only_positional = false;
    for arg in iter {
        let text = arg.to_string_lossy();
        let trimmed = text.trim();

        if !only_positional && trimmed.starts_with('-') {
            match trimmed {
                FLAG_TERMINATOR => only_positional = true,
                FLAG_MINI | "-m" => out.mini = true,
                FLAG_HELP | "-h" => out.help = true,
                FLAG_VERSION | "-V" => out.version = true,
                _ => {}
            }
            continue;
        }

        let cleaned = trimmed.trim_matches('"');
        if cleaned.is_empty() {
            continue;
        }
        if Path::new(cleaned).exists() {
            out.files.push(cleaned.to_string());
        }
    }

    out
}

/// 处理第二个实例：唤起主窗口并直接导入它带来的文件。
///
/// 单实例插件会把第二个进程的 `argv` 转发给第一个进程并让第二个进程立即退出；
/// 这里**不**把路径塞进 `launch_files`（前端只在启动时取一次），而是直接入库，
/// 前端通过 `library://changed` / `scan://finished` 事件刷新。
pub fn handle_second_instance(app: &AppHandle, argv: Vec<String>) {
    let parsed = parse(argv.into_iter().map(OsString::from));
    crate::desktop::window::show_main(app);

    if parsed.files.is_empty() {
        return;
    }

    let handle = app.clone();
    let files = parsed.files;
    let spawned = std::thread::Builder::new()
        .name("lmp-second-instance".to_string())
        .spawn(move || {
            let Some(state) = handle.try_state::<AppState>() else {
                tracing::warn!("应用状态尚未初始化，忽略第二个实例传入的文件");
                return;
            };
            if let Err(err) = crate::commands::system_cmds::import_paths(&state, files, None) {
                tracing::warn!(error = %err, "处理第二个实例传入的文件失败");
            }
        });

    if let Err(err) = spawned {
        tracing::warn!(error = %err, "无法启动第二实例导入线程");
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn empty_argv_yields_defaults() {
        let parsed = parse(args(&["LocalMusicPlayer.exe"]));
        assert_eq!(parsed, CliArgs::default());
    }

    #[test]
    fn flags_are_recognised() {
        let parsed = parse(args(&["app.exe", "--mini", "--help", "-V"]));
        assert!(parsed.mini);
        assert!(parsed.help);
        assert!(parsed.version);
        assert!(parsed.files.is_empty());
    }

    #[test]
    fn unknown_switches_are_ignored() {
        let parsed = parse(args(&["app.exe", "--no-sandbox", "--tauri-internal"]));
        assert_eq!(parsed, CliArgs::default());
    }

    #[test]
    fn non_existent_paths_are_dropped() {
        let parsed = parse(args(&["app.exe", "Z:\\definitely\\missing.mp3"]));
        assert!(parsed.files.is_empty());
    }

    #[test]
    fn existing_paths_are_kept_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.mp3");
        let second = dir.path().join("b.flac");
        std::fs::write(&first, b"x").unwrap();
        std::fs::write(&second, b"y").unwrap();

        let parsed = parse(args(&[
            "app.exe",
            first.to_str().unwrap(),
            second.to_str().unwrap(),
        ]));
        assert_eq!(parsed.files.len(), 2);
        assert_eq!(parsed.files[0], first.to_str().unwrap());
        assert_eq!(parsed.files[1], second.to_str().unwrap());
    }

    #[test]
    fn terminator_disables_flag_parsing() {
        let parsed = parse(args(&["app.exe", "--", "--mini"]));
        assert!(!parsed.mini);
        assert!(parsed.files.is_empty(), "--mini 不是真实路径，应被丢弃");
    }

    #[test]
    fn quoted_paths_are_unwrapped() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("带 空格.mp3");
        std::fs::write(&file, b"x").unwrap();

        let quoted = format!("\"{}\"", file.to_str().unwrap());
        let parsed = parse(args(&["app.exe", quoted.as_str()]));
        assert_eq!(parsed.files.len(), 1);
        assert_eq!(parsed.files[0], file.to_str().unwrap());
    }
}

//! Tauri 命令注册汇总（架构 §3.3 / §5.3）。
//!
//! T01 只实现 `get_version`；库管理、播放、歌单、搜索、设置、系统命令
//! 分别由 T02 ~ T05 在 `library_cmds.rs` / `playback_cmds.rs` /
//! `playlist_cmds.rs` / `search_cmds.rs` / `settings_cmds.rs` / `system_cmds.rs`
//! 中实现，并在 `app.rs` 的 `generate_handler!` 列表里登记。
//!
//! ⚠️ 新增命令必须同时更新 `src/types/ipc.ts` 的 `CommandArgsMap` / `CommandResultMap`。

pub mod library_cmds;
pub mod playback_cmds;
pub mod search_cmds;

use tauri::AppHandle;

/// 返回应用版本号。
///
/// 版本号唯一来源是 `package.json`（CI 会校验它与 `Cargo.toml`、`tauri.conf.json` 一致）。
#[tauri::command]
pub fn get_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

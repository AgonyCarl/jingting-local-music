//! Tauri 命令注册汇总（架构 §3.3 / §5.3）。
//!
//! 78 个命令按模块拆分：
//!
//! | 模块 | 命令数 | 任务 |
//! | --- | --- | --- |
//! | `library_cmds` | 27 | T02 |
//! | `playback_cmds` | 26 | T03 |
//! | `playlist_cmds` | 9 | T05 |
//! | `search_cmds` | 1 | T02 |
//! | `settings_cmds` | 7 | T05 |
//! | `system_cmds` | 7 | T05 |
//! | 本模块 `get_version` | 1 | T01 |
//!
//! ⚠️ 新增命令必须同时更新 `src/types/ipc.ts` 的 `CommandArgsMap` / `CommandResultMap`。

pub mod library_cmds;
pub mod playback_cmds;
pub mod playlist_cmds;
pub mod search_cmds;
pub mod settings_cmds;
pub mod system_cmds;

use tauri::AppHandle;

/// 返回应用版本号。
///
/// 版本号唯一来源是 `package.json`（CI 会校验它与 `Cargo.toml`、`tauri.conf.json` 一致）。
///
/// 架构 §5.3 把本命令归在 `system_cmds.rs`，但 T01 已在此注册；为避免
/// `generate_handler!` 出现两个同名命令，这里保留单一实现。
#[tauri::command]
pub fn get_version(app: AppHandle) -> String {
    app.package_info().version.to_string()
}

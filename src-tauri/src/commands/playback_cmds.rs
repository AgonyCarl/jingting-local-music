//! 播放命令（架构 §3.3 `commands/playback_cmds.rs`、§5.3）——共 26 个。
//!
//! 签名的权威来源是 T04 已写死的 `src/types/ipc.ts`
//! （`CommandArgsMap` / `CommandResultMap`）：**参数名 camelCase → Rust snake_case**，
//! 返回值字段由 `dto::*` 的 `#[serde(rename_all = "camelCase")]` 保证。
//!
//! ## 架构红线
//!
//! - 命令线程**不得阻塞**：`PlaybackEngine` 的所有方法只改状态 + 投递解码命令，
//!   真正的解码 / IO 在独立的解码线程上；
//! - 列表数据（`get_queue`）单页上限 [`QUEUE_PAGE_LIMIT`]，不一次性把全量曲库
//!   传给前端（红线 1）；
//! - 没有任何命令会重建输出流，**唯一例外**是 `set_audio_device`
//!   （用户显式换设备）。

use tauri::State;

use crate::db::{history_repo, track_repo};
use crate::dto::{DeviceInfo, EqConfig, PlayMode, PlaybackSnapshot, QueuePayload, Track};
use crate::error::AppResult;
use crate::state::AppState;

/// `get_queue` 单页返回的曲目数上限（架构 §5.3：「分页 limit 500」）。
pub const QUEUE_PAGE_LIMIT: usize = 500;

/// `get_play_history` 的条数上限（架构 §8：前端只展示最近若干条）。
pub const HISTORY_LIMIT_MAX: u32 = 500;

/* ===================== 播放控制 ===================== */

/// 播放指定曲目。
///
/// `queueIds` / `startIndex` 非空时先整体替换队列（前端「双击列表某行」用）。
#[tauri::command]
pub fn play_track(
    state: State<'_, AppState>,
    track_id: i64,
    queue_ids: Option<Vec<i64>>,
    start_index: Option<u32>,
) -> AppResult<()> {
    state.engine.play_track(track_id, queue_ids, start_index)
}

/// 播放 / 暂停切换。
#[tauri::command]
pub fn play_pause(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.play_pause()
}

/// 暂停。
#[tauri::command]
pub fn pause(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.pause()
}

/// 恢复播放。
#[tauri::command]
pub fn resume(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.resume()
}

/// 停止播放（队列保留）。
#[tauri::command]
pub fn stop(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.stop()
}

/// 拖动进度（毫秒）。
#[tauri::command]
pub fn playback_seek(state: State<'_, AppState>, position_ms: u64) -> AppResult<()> {
    state.engine.seek(position_ms)
}

/// 下一首。
#[tauri::command]
pub fn playback_next(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.next()
}

/// 上一首（播放超过 3 秒时先回到本曲开头）。
#[tauri::command]
pub fn playback_prev(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.prev()
}

/* ===================== 音量 / 模式 ===================== */

/// 设置音量（0.0 ~ 1.0，越界钳制）。
#[tauri::command]
pub fn set_volume(state: State<'_, AppState>, volume: f32) -> AppResult<()> {
    state.engine.set_volume(volume)
}

/// 设置静音。
#[tauri::command]
pub fn set_muted(state: State<'_, AppState>, muted: bool) -> AppResult<()> {
    state.engine.set_muted(muted)
}

/// 设置播放模式（`sequence` / `loopall` / `loopone` / `shuffle`）。
#[tauri::command]
pub fn set_play_mode(state: State<'_, AppState>, mode: PlayMode) -> AppResult<()> {
    state.engine.set_play_mode(mode)
}

/// 读取播放状态快照。
#[tauri::command]
pub fn get_playback_snapshot(state: State<'_, AppState>) -> AppResult<PlaybackSnapshot> {
    Ok(state.engine.snapshot())
}

/* ===================== 队列 ===================== */

/// 替换整个队列并定位游标。
#[tauri::command]
pub fn set_queue(
    state: State<'_, AppState>,
    track_ids: Vec<i64>,
    start_index: u32,
) -> AppResult<()> {
    state.engine.set_queue(track_ids, start_index as usize)
}

/// 插入到当前曲目之后。
#[tauri::command]
pub fn enqueue_next(state: State<'_, AppState>, track_ids: Vec<i64>) -> AppResult<()> {
    state.engine.enqueue_next(track_ids)
}

/// 追加到队尾。
#[tauri::command]
pub fn append_queue(state: State<'_, AppState>, track_ids: Vec<i64>) -> AppResult<()> {
    state.engine.append_queue(track_ids)
}

/// 移除队列中指定位置的曲目。
#[tauri::command]
pub fn remove_from_queue(state: State<'_, AppState>, position: u32) -> AppResult<()> {
    state.engine.remove_from_queue(position as usize)
}

/// 移动队列项（游标跟随当前曲目）。
#[tauri::command]
pub fn move_queue_item(state: State<'_, AppState>, from: u32, to: u32) -> AppResult<()> {
    state.engine.move_queue_item(from as usize, to as usize)
}

/// 清空队列并停止播放。
#[tauri::command]
pub fn clear_queue(state: State<'_, AppState>) -> AppResult<()> {
    state.engine.clear_queue()
}

/// 读取队列（曲目列表按 [`QUEUE_PAGE_LIMIT`] 分页，`offset` 固定为 0）。
///
/// **红线 1**：只回传队首 500 条的完整 `Track`，其余只给 id 列表。
#[tauri::command]
pub fn get_queue(state: State<'_, AppState>) -> AppResult<QueuePayload> {
    let track_ids = state.engine.queue_ids();
    let cursor = state.engine.queue_cursor();
    let total = track_ids.len();
    let page: Vec<i64> = track_ids.iter().take(QUEUE_PAGE_LIMIT).copied().collect();
    let tracks: Vec<Track> = state.db.read(|conn| track_repo::get_many(conn, &page))?;

    Ok(QueuePayload {
        track_ids,
        tracks,
        cursor: u32::try_from(cursor).unwrap_or(u32::MAX),
        total: u32::try_from(total).unwrap_or(u32::MAX),
        offset: 0,
        mode: state.engine.play_mode(),
    })
}

/* ===================== DSP 参数 ===================== */

/// 设置 10 段均衡器。
#[tauri::command]
pub fn set_equalizer(state: State<'_, AppState>, config: EqConfig) -> AppResult<()> {
    state.engine.set_eq(config)
}

/// 设置变速倍率（0.5 ~ 2.0，越界钳制）。
#[tauri::command]
pub fn set_tempo(state: State<'_, AppState>, tempo: f32) -> AppResult<()> {
    state.engine.set_tempo(tempo)
}

/// 开关响度归一化。
#[tauri::command]
pub fn set_normalize(state: State<'_, AppState>, enabled: bool) -> AppResult<()> {
    state.engine.set_normalize(enabled)
}

/* ===================== 设备 ===================== */

/// 列出可用音频输出设备。
#[tauri::command]
pub fn list_audio_devices(state: State<'_, AppState>) -> AppResult<Vec<DeviceInfo>> {
    state.engine.list_devices()
}

/// 切换音频输出设备（`None` = 系统默认）。
///
/// **这是唯一会重建输出流的命令**（架构红线 2 的显式例外）。
#[tauri::command]
pub fn set_audio_device(state: State<'_, AppState>, device_id: Option<String>) -> AppResult<()> {
    state.engine.set_output_device(device_id)
}

/* ===================== 播放历史 ===================== */

/// 最近播放过的曲目（按最近一次播放时间倒序，同一曲目只出现一次）。
#[tauri::command]
pub fn get_play_history(state: State<'_, AppState>, limit: u32) -> AppResult<Vec<Track>> {
    let limit = limit.clamp(1, HISTORY_LIMIT_MAX);
    state
        .db
        .read(|conn| history_repo::recent_tracks(conn, limit))
}

/// 清空播放历史（不动 `track.play_count`）。
#[tauri::command]
pub fn clear_play_history(state: State<'_, AppState>) -> AppResult<()> {
    let removed = state.db.write(|conn| history_repo::clear(conn))?;
    tracing::info!(removed, "播放历史已清空");
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::error::AppError;

    #[test]
    fn queue_page_limit_matches_architecture() {
        assert_eq!(QUEUE_PAGE_LIMIT, 500, "架构 §5.3 规定 get_queue 单页 500");
    }

    #[test]
    fn history_limit_is_clamped() {
        assert_eq!(0_u32.clamp(1, HISTORY_LIMIT_MAX), 1);
        assert_eq!(10_u32.clamp(1, HISTORY_LIMIT_MAX), 10);
        assert_eq!(
            u32::MAX.clamp(1, HISTORY_LIMIT_MAX),
            HISTORY_LIMIT_MAX,
            "超限请求应被钳制"
        );
    }

    #[test]
    fn device_info_error_code_is_stable() {
        let err = AppError::AudioDevice("x".into());
        assert_eq!(err.code(), "audio_device");
    }
}

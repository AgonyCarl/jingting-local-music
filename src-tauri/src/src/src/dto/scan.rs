//! 扫描相关 DTO（架构 §4.3 `dto/scan.rs`）。

use serde::Serialize;

/// 扫描进度（`get_scan_progress` 与 `scan://progress` / `scan://finished` 事件共用）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanProgress {
    pub scan_id: u64,
    /// 0 idle / 1 walk / 2 index / 3 parse / 4 write / 5 cover / 6 done
    pub phase: u8,
    pub discovered: u64,
    pub processed: u64,
    pub added: u64,
    pub updated: u64,
    pub removed: u64,
    pub failed: u64,
    pub elapsed_ms: u64,
    pub current_path: String,
}

/// 文件系统事件种类。
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FsEventKind {
    Created,
    Modified,
    Removed,
    Renamed,
}

/// 文件系统事件（watcher → scanner）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FsEvent {
    pub kind: FsEventKind,
    pub path: String,
    /// 仅 `kind = renamed` 时有值。
    pub old_path: Option<String>,
}

/// 音乐源文件夹（`list_source_folders`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SourceFolder {
    pub id: i64,
    pub path: String,
    pub enabled: bool,
    /// 加入时间（Unix 毫秒）。
    pub added_at: i64,
    /// 最近一次扫描完成时间（Unix 毫秒）；从未扫描为 `None`。
    pub last_scan_at: Option<i64>,
    pub track_count: u32,
}

/// 添加音乐源结果（`add_source_folders`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AddFoldersResult {
    pub added: Vec<SourceFolder>,
    /// 已存在或不可访问而被跳过的路径。
    pub skipped: Vec<String>,
    /// 已触发的扫描 id；未触发为 `None`。
    pub scan_id: Option<u64>,
}

/// 导入失败明细。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImportFailure {
    pub path: String,
    pub reason: String,
}

/// 拖入 / 文件关联导入结果（`import_dropped_paths`）。
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ImportResult {
    pub imported: u32,
    pub failed: u32,
    pub track_ids: Vec<i64>,
    pub scan_id: Option<u64>,
    pub failures: Vec<ImportFailure>,
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn scan_progress_uses_camel_case_keys() {
        let progress = ScanProgress {
            scan_id: 3,
            phase: 4,
            discovered: 100,
            processed: 50,
            added: 40,
            updated: 5,
            removed: 1,
            failed: 4,
            elapsed_ms: 12_345,
            current_path: "D:\\Music\\a.flac".to_string(),
        };
        let json = serde_json::to_value(&progress).unwrap();
        assert_eq!(json["scanId"], 3);
        assert_eq!(json["phase"], 4);
        assert_eq!(json["elapsedMs"], 12_345);
        assert_eq!(json["currentPath"], "D:\\Music\\a.flac");
    }

    #[test]
    fn fs_event_kind_is_lowercase() {
        assert_eq!(
            serde_json::to_value(FsEventKind::Renamed).unwrap(),
            "renamed"
        );
    }
}

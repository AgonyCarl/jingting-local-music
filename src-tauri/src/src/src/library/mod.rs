//! 曲库子系统（架构 §3.3 `library/`）。
//!
//! - [`walker`]：目录遍历（流式、可取消）；
//! - [`tagger`]：标签读写（**扫描期不读封面**，架构红线 6）；
//! - [`tag_normalizer`] / [`pinyin`]：中文乱码修复、sort key、拼音首字母；
//! - [`cover_store`]：封面提取 / 缩放 / 磁盘缓存 / LRU（**只落盘不入库**，架构红线 4）；
//! - [`scanner`]：全量 / 增量 / 指定路径扫描 + 进度 + 取消；
//! - [`watcher`]：notify + 500ms 去抖的文件监控；
//! - [`dedupe`] / [`missing`]：重复检测与缺失文件维护；
//! - [`lrc`]：外挂歌词加载与解析。

pub mod cover_store;
pub mod dedupe;
pub mod lrc;
pub mod missing;
pub mod pinyin;
pub mod scanner;
pub mod tag_normalizer;
pub mod tagger;
pub mod walker;
pub mod watcher;

use std::time::{SystemTime, UNIX_EPOCH};

pub use cover_store::CoverStore;
pub use scanner::{ScanEvent, ScanJob, Scanner};
pub use tag_normalizer::TagNormalizer;
pub use watcher::Watcher;

/// 当前时间（Unix 毫秒）。系统时钟早于 epoch 时返回 0。
pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(delta) => i64::try_from(delta.as_millis()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn now_ms_is_after_2020() {
        // 2020-01-01T00:00:00Z = 1_577_836_800_000 ms
        assert!(now_ms() > 1_577_836_800_000);
    }
}

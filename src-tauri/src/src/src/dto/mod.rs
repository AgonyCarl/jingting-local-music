//! 跨边界数据传输对象（DTO）。
//!
//! 命名与类型约定见架构 §11.4：
//! - Rust 字段 `snake_case`，跨边界一律 `#[serde(rename_all = "camelCase")]`；
//! - 时间戳统一 Unix 毫秒；时长统一毫秒并带 `_ms` 后缀；
//! - 枚举统一小写（或 camelCase，见各文件）字符串。
//!
//! ⚠️ 每个结构体都与 `src/types/models.ts` 中同名类型字段一一对应，
//! 修改任何一侧都必须同步另一侧（`src-tauri/src/dto/*.rs` 的单测会校验序列化键名）。

pub mod album;
pub mod artist;
pub mod playback;
pub mod playlist;
pub mod scan;
pub mod search;
pub mod settings;
pub mod track;
pub mod view;

pub use album::{Album, AlbumDetail};
pub use artist::{Artist, ArtistDetail};
pub use playback::{DeviceInfo, EqConfig, PlayMode, PlaybackSnapshot, QueuePayload};
pub use playlist::{Playlist, PlaylistDetail};
pub use scan::{
    AddFoldersResult, FsEvent, FsEventKind, ImportFailure, ImportResult, ScanProgress, SourceFolder,
};
pub use search::SearchResult;
pub use settings::{
    AppInfo, AppSettings, CloseBehavior, PlayerState, ShortcutBinding, Theme, WebView2Status,
};
pub use track::{DuplicateGroup, LyricsPayload, LyricsSource, TagPatch, Track, TrackRow};
pub use view::{Cursor, Page, SortKey, ViewId, ViewKind, ViewSpec};

//! SQLite DDL 常量（架构 §4.1，**逐字照抄**，不得自行改动表结构）。
//!
//! - [`PRAGMA_INIT`]：每个连接建立后执行一次；
//! - [`DDL_V1`]：user_version = 1 的全部建表 / 建索引语句（含哨兵艺术家行）；
//! - [`SEED_V1`]：补齐外键默认值的哨兵专辑行（`track.album_id DEFAULT 1`）。
//!
//! 迁移由 `PRAGMA user_version` 驱动，见 `super::migrations`。

/// 连接建立时执行的 PRAGMA（架构 §4.1 顶部）。
///
/// `journal_mode = WAL` 是决策 D4 的基础：扫描写入与 UI 查询并发不阻塞。
pub const PRAGMA_INIT: &str = r#"
PRAGMA journal_mode   = WAL;
PRAGMA synchronous    = NORMAL;
PRAGMA foreign_keys   = ON;
PRAGMA busy_timeout   = 5000;
PRAGMA cache_size     = -64000;
PRAGMA temp_store     = MEMORY;
PRAGMA mmap_size      = 268435456;
"#;

/// user_version = 1 的完整 DDL（架构 §4.1）。
pub const DDL_V1: &str = r#"
-- ============ 音乐源 ============
CREATE TABLE IF NOT EXISTS source_folder (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    path          TEXT    NOT NULL UNIQUE,
    added_at      INTEGER NOT NULL,
    last_scan_at  INTEGER,
    enabled       INTEGER NOT NULL DEFAULT 1
);

-- ============ 艺术家 ============
CREATE TABLE IF NOT EXISTS artist (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL UNIQUE,
    name_sort     TEXT    NOT NULL,
    name_pinyin   TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    track_count   INTEGER NOT NULL DEFAULT 0,
    album_count   INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO artist (id, name, name_sort, name_pinyin)
    VALUES (1, '未知艺术家', '未知艺术家', 'Z');

-- ============ 专辑 ============
CREATE TABLE IF NOT EXISTS album (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    title         TEXT    NOT NULL,
    title_sort    TEXT    NOT NULL,
    artist_id     INTEGER NOT NULL DEFAULT 1 REFERENCES artist(id) ON DELETE SET DEFAULT,
    year          INTEGER,
    genre         TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    cover_source  TEXT,
    track_count   INTEGER NOT NULL DEFAULT 0,
    duration_ms   INTEGER NOT NULL DEFAULT 0,
    UNIQUE (title, artist_id, year)
);

-- ============ 曲目 ============
CREATE TABLE IF NOT EXISTS track (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id       INTEGER REFERENCES source_folder(id) ON DELETE CASCADE,
    path            TEXT    NOT NULL UNIQUE,
    path_hash       BLOB    NOT NULL,
    file_size       INTEGER NOT NULL,
    mtime           INTEGER NOT NULL,
    ctime           INTEGER NOT NULL,
    format          TEXT    NOT NULL,
    codec           TEXT    NOT NULL DEFAULT '',
    duration_ms     INTEGER NOT NULL DEFAULT 0,
    bitrate         INTEGER,
    sample_rate     INTEGER,
    channels        INTEGER,
    bits_per_sample INTEGER,
    title           TEXT    NOT NULL DEFAULT '',
    title_sort      TEXT    NOT NULL DEFAULT '',
    artist_id       INTEGER NOT NULL DEFAULT 1 REFERENCES artist(id) ON DELETE SET DEFAULT,
    album_id        INTEGER NOT NULL DEFAULT 1 REFERENCES album(id)  ON DELETE SET DEFAULT,
    genre           TEXT    NOT NULL DEFAULT '',
    year            INTEGER,
    track_no        INTEGER,
    disc_no         INTEGER,
    composer        TEXT    NOT NULL DEFAULT '',
    comment         TEXT    NOT NULL DEFAULT '',
    lyrics_embedded TEXT,
    lrc_path        TEXT,
    cover_key       TEXT,
    cover_source    TEXT,
    loudness_lufs   REAL,
    file_hash       BLOB,
    play_count      INTEGER NOT NULL DEFAULT 0,
    last_played_at  INTEGER,
    favorite        INTEGER NOT NULL DEFAULT 0,
    rating          INTEGER NOT NULL DEFAULT 0,
    status          INTEGER NOT NULL DEFAULT 0,
    tag_encoding    TEXT    NOT NULL DEFAULT 'utf8',
    added_at        INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
);

-- ============ 歌单 ============
CREATE TABLE IF NOT EXISTS playlist (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    name          TEXT    NOT NULL,
    description   TEXT    NOT NULL DEFAULT '',
    cover_key     TEXT,
    sort_order    INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS playlist_track (
    playlist_id   INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
    track_id      INTEGER NOT NULL REFERENCES track(id)    ON DELETE CASCADE,
    position      INTEGER NOT NULL,
    added_at      INTEGER NOT NULL,
    PRIMARY KEY (playlist_id, track_id)
) WITHOUT ROWID;

-- ============ 播放历史 ============
CREATE TABLE IF NOT EXISTS play_history (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id      INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE,
    played_at     INTEGER NOT NULL,
    played_ms     INTEGER NOT NULL DEFAULT 0
);

-- ============ 播放队列（持久化） ============
CREATE TABLE IF NOT EXISTS queue_item (
    position      INTEGER PRIMARY KEY,
    track_id      INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE
);

-- ============ 播放器状态（单行） ============
CREATE TABLE IF NOT EXISTS player_state (
    id              INTEGER PRIMARY KEY CHECK (id = 1),
    current_track_id INTEGER REFERENCES track(id) ON DELETE SET NULL,
    position_ms     INTEGER NOT NULL DEFAULT 0,
    play_mode       TEXT    NOT NULL DEFAULT 'sequence',
    volume          REAL    NOT NULL DEFAULT 0.8,
    muted           INTEGER NOT NULL DEFAULT 0,
    tempo           REAL    NOT NULL DEFAULT 1.0,
    normalize       INTEGER NOT NULL DEFAULT 0,
    eq_enabled      INTEGER NOT NULL DEFAULT 0,
    eq_preset       TEXT    NOT NULL DEFAULT 'flat',
    eq_bands        TEXT    NOT NULL DEFAULT '[0,0,0,0,0,0,0,0,0,0]',
    shuffle_seed    INTEGER NOT NULL DEFAULT 0,
    updated_at      INTEGER NOT NULL
);

-- ============ 设置 KV ============
CREATE TABLE IF NOT EXISTS setting (
    key           TEXT    PRIMARY KEY,
    value         TEXT    NOT NULL,
    updated_at    INTEGER NOT NULL
) WITHOUT ROWID;

-- ============ 全文索引 ============
CREATE VIRTUAL TABLE IF NOT EXISTS track_fts USING fts5(
    track_id UNINDEXED,
    title,
    artist,
    album,
    file_name,
    tokenize = 'trigram'
);

-- ============ 索引 ============
CREATE INDEX IF NOT EXISTS idx_track_artist      ON track(artist_id, title_sort, id);
CREATE INDEX IF NOT EXISTS idx_track_album       ON track(album_id, disc_no, track_no, id);
CREATE INDEX IF NOT EXISTS idx_track_title_sort  ON track(title_sort, id);
CREATE INDEX IF NOT EXISTS idx_track_added       ON track(added_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_last_played ON track(last_played_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_play_count  ON track(play_count DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_track_source      ON track(source_id);
CREATE INDEX IF NOT EXISTS idx_track_path_hash   ON track(path_hash);
CREATE INDEX IF NOT EXISTS idx_track_status      ON track(status) WHERE status <> 0;
CREATE INDEX IF NOT EXISTS idx_track_favorite    ON track(favorite, title_sort, id) WHERE favorite = 1;
CREATE INDEX IF NOT EXISTS idx_track_loudness    ON track(loudness_lufs) WHERE loudness_lufs IS NULL;
CREATE INDEX IF NOT EXISTS idx_track_file_hash   ON track(file_hash) WHERE file_hash IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_album_title_sort  ON album(title_sort, id);
CREATE INDEX IF NOT EXISTS idx_album_artist      ON album(artist_id, year, id);
CREATE INDEX IF NOT EXISTS idx_album_year        ON album(year, id);

CREATE INDEX IF NOT EXISTS idx_artist_name_sort  ON artist(name_sort, id);
CREATE INDEX IF NOT EXISTS idx_artist_pinyin     ON artist(name_pinyin, id);

CREATE INDEX IF NOT EXISTS idx_pt_order          ON playlist_track(playlist_id, position);
CREATE INDEX IF NOT EXISTS idx_pt_track          ON playlist_track(track_id);

CREATE INDEX IF NOT EXISTS idx_history_time      ON play_history(played_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_history_track     ON play_history(track_id);
"#;

/// 哨兵专辑行。
///
/// 架构 §4.1 的 `track.album_id INTEGER NOT NULL DEFAULT 1 REFERENCES album(id)`
/// 依赖 `album.id = 1` 必然存在（`foreign_keys = ON`），而 §4.1 的 DDL 只为
/// `artist` 提供了哨兵行。这里补一条**数据**种子（不改任何表结构），否则
/// 标签缺失的曲目无法入库。
pub const SEED_V1: &str = r#"
INSERT OR IGNORE INTO album (id, title, title_sort, artist_id, genre)
    VALUES (1, '未知专辑', '未知专辑', 1, '');
INSERT OR IGNORE INTO player_state (id, updated_at) VALUES (1, 0);
"#;

/// FTS5 索引合并（架构 §14.2 R11：定期 optimize 控制索引体积）。
pub const FTS_OPTIMIZE: &str = "INSERT INTO track_fts(track_fts) VALUES('optimize');";

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn ddl_contains_every_table_from_architecture() {
        for table in [
            "source_folder",
            "artist",
            "album",
            "track",
            "playlist",
            "playlist_track",
            "play_history",
            "queue_item",
            "player_state",
            "setting",
            "track_fts",
        ] {
            assert!(DDL_V1.contains(table), "DDL 缺少表 {table}");
        }
    }

    #[test]
    fn ddl_creates_every_index_from_architecture() {
        for index in [
            "idx_track_artist",
            "idx_track_album",
            "idx_track_title_sort",
            "idx_track_added",
            "idx_track_last_played",
            "idx_track_play_count",
            "idx_track_source",
            "idx_track_path_hash",
            "idx_track_status",
            "idx_track_favorite",
            "idx_track_loudness",
            "idx_track_file_hash",
            "idx_album_title_sort",
            "idx_album_artist",
            "idx_album_year",
            "idx_artist_name_sort",
            "idx_artist_pinyin",
            "idx_pt_order",
            "idx_pt_track",
            "idx_history_time",
            "idx_history_track",
        ] {
            assert!(DDL_V1.contains(index), "DDL 缺少索引 {index}");
        }
    }

    #[test]
    fn ddl_never_uses_offset_pagination_helpers() {
        // 架构红线 7：分页一律 keyset，DDL 中不应出现任何 OFFSET 相关结构。
        assert!(!DDL_V1.to_ascii_uppercase().contains("OFFSET"));
    }

    #[test]
    fn ddl_does_not_store_cover_binary() {
        // 架构红线 4：封面只存 cover_key（TEXT），绝不建 BLOB 图片列。
        assert!(!DDL_V1.contains("cover_blob"));
        assert!(!DDL_V1.contains("cover_data"));
    }

    #[test]
    fn pragma_enables_wal_and_foreign_keys() {
        assert!(PRAGMA_INIT.contains("journal_mode   = WAL"));
        assert!(PRAGMA_INIT.contains("foreign_keys   = ON"));
        assert!(PRAGMA_INIT.contains("busy_timeout   = 5000"));
    }

    #[test]
    fn fts_uses_trigram_tokenizer() {
        assert!(DDL_V1.contains("tokenize = 'trigram'"));
    }
}

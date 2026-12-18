//! 数据层入口（架构 §3.3 `db/mod.rs`）：`Db` 结构、打开、PRAGMA 初始化、迁移。
//!
//! 架构决策 D4：**单写线程 + WAL + 读连接池**。
//! - 写：`Db::write` 把闭包派发到唯一的写线程串行执行；
//! - 读：`Db::read` 从读池借连接，WAL 下与写并发不阻塞。
//!
//! 所有 repo（`track_repo` / `album_repo` / …）都是无状态函数，
//! 第一个参数是要使用的连接（`&Connection` 或 `&mut Transaction`）。

pub mod album_repo;
pub mod artist_repo;
pub mod history_repo;
pub mod migrations;
pub mod playlist_repo;
pub mod pool;
pub mod schema;
pub mod search_repo;
pub mod settings_repo;
pub mod source_repo;
pub mod track_repo;
pub mod view_repo;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, Transaction, TransactionBehavior};

use crate::error::AppResult;
use crate::library::tag_normalizer::TagNormalizer;

pub use pool::{open_connection, ReadPool, WriterHandle, READ_POOL_SIZE};

/// 写事务别名：repo 的批量写接口统一接收 `&mut WriteTx`（架构 §5.2）。
pub type WriteTx<'a> = Transaction<'a>;

/// 数据库句柄。克隆代价为 `Arc` 计数。
pub struct Db {
    path: PathBuf,
    readers: ReadPool,
    writer: WriterHandle,
}

impl Db {
    /// 打开（或创建）数据库，完成迁移后返回句柄。
    ///
    /// 架构 §8「冷启动 < 2s」：DB 打开与 PRAGMA 设置约 20ms，必须在首屏渲染前完成。
    pub fn open(path: &Path) -> AppResult<Arc<Self>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let writer = WriterHandle::spawn(path)?;
        // 迁移只在写线程上跑，保证 schema 变更单线程串行。
        writer.exec(|conn| migrations::run(conn))?;

        let db = Self {
            path: path.to_path_buf(),
            readers: ReadPool::new(path),
            writer,
        };
        Ok(Arc::new(db))
    }

    /// 数据库文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 数据库文件字节数（不存在时为 0）。
    pub fn file_size(&self) -> u64 {
        std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0)
    }

    /// 借一条读连接执行 `f`。
    pub fn read<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        self.readers.with_conn(f)
    }

    /// 在唯一写线程上执行 `f`（`f` 独占连接，自行决定是否开事务）。
    pub fn write<T, F>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
        T: Send + 'static,
    {
        self.writer.exec(f)
    }

    /// 在唯一写线程上开启 `IMMEDIATE` 事务并执行 `f`，成功提交、失败回滚。
    ///
    /// 架构 §2.5「写事务批量提交」：扫描期每 500 行一个事务，10 万行 = 200 次 fsync。
    pub fn write_tx<T, F>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut WriteTx<'_>) -> AppResult<T> + Send + 'static,
        T: Send + 'static,
    {
        self.writer.exec(move |conn| {
            let mut tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = f(&mut tx)?;
            tx.commit()?;
            Ok(out)
        })
    }

    /// `PRAGMA optimize` + FTS merge（架构 §2.6 扫描预算中的 optimize 5s）。
    pub fn optimize(&self) -> AppResult<()> {
        self.writer.exec(|conn| {
            conn.execute_batch("PRAGMA optimize;")?;
            conn.execute_batch(schema::FTS_OPTIMIZE)?;
            Ok(())
        })
    }
}

/// 把路径规范化为入库形式（架构 §11.4）：
/// 统一 `\` 分隔、小写盘符、去掉 `\\?\` 前缀。
pub fn normalize_path(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('/', "\\");
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string();

    let mut chars = raw.chars();
    match (chars.next(), chars.next()) {
        (Some(drive), Some(':')) if drive.is_ascii_alphabetic() => {
            let mut out = String::with_capacity(raw.len());
            out.push(drive.to_ascii_lowercase());
            out.push(':');
            out.push_str(chars.as_str());
            out
        }
        _ => raw,
    }
}

/// 计算 `path_hash` = blake3(path) 前 16 字节（架构 §4.1）。
pub fn path_hash(normalized: &str) -> [u8; 16] {
    let digest = blake3::hash(normalized.as_bytes());
    let mut out = [0u8; 16];
    out.copy_from_slice(&digest.as_bytes()[..16]);
    out
}

/// 统一 `title_sort` / `name_sort` 生成规则（架构 §2.4）。
pub fn sort_key(s: &str) -> String {
    TagNormalizer::sort_key(s)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn normalize_path_lowercases_drive_and_unifies_separators() {
        assert_eq!(
            normalize_path(Path::new("D:/Music/A.mp3")),
            "d:\\Music\\A.mp3"
        );
        assert_eq!(
            normalize_path(Path::new(r"D:\Music\A.mp3")),
            "d:\\Music\\A.mp3"
        );
        assert_eq!(
            normalize_path(Path::new(r"\\?\D:\Music\A.mp3")),
            "d:\\Music\\A.mp3"
        );
        // 无盘符路径原样返回（仅统一分隔符）。
        assert_eq!(
            normalize_path(Path::new("relative/a.mp3")),
            "relative\\a.mp3"
        );
    }

    #[test]
    fn path_hash_is_stable_and_16_bytes() {
        let a = path_hash("d:\\music\\a.mp3");
        let b = path_hash("d:\\music\\a.mp3");
        let c = path_hash("d:\\music\\b.mp3");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn db_opens_and_runs_migrations() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("library.db")).unwrap();
        let version: i32 = db
            .read(|conn| Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(version, migrations::CURRENT_VERSION);
        // 哨兵行存在。
        let artist: String = db
            .read(|conn| {
                Ok(conn.query_row("SELECT name FROM artist WHERE id = 1", [], |r| r.get(0))?)
            })
            .unwrap();
        assert_eq!(artist, "未知艺术家");
    }

    #[test]
    fn write_tx_commits_on_success_and_rolls_back_on_error() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("library.db")).unwrap();

        db.write_tx(|tx| {
            tx.execute(
                "INSERT INTO setting (key, value, updated_at) VALUES ('a', '1', 0)",
                [],
            )?;
            Ok(())
        })
        .unwrap();

        let failed = db.write_tx(|tx| {
            tx.execute(
                "INSERT INTO setting (key, value, updated_at) VALUES ('b', '2', 0)",
                [],
            )?;
            Err::<(), _>(crate::error::AppError::Internal("boom".into()))
        });
        assert!(failed.is_err());

        let keys: Vec<String> = db
            .read(|conn| {
                let mut stmt = conn.prepare("SELECT key FROM setting ORDER BY key")?;
                let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
                let mut acc = Vec::new();
                for row in rows {
                    acc.push(row?);
                }
                Ok(acc)
            })
            .unwrap();
        assert_eq!(keys, vec!["a".to_string()]);
    }
}

//! 读连接池 + 单写线程（架构 §3.3 `db/pool.rs`、决策 D4、§11.5 线程模型）。
//!
//! - **读**：自建连接池（架构 §2.5「自建读池 <40 行，零依赖风险」），
//!   用 `parking_lot::Mutex<Vec<Connection>>` 做空闲表，取不到就临时新建一条；
//! - **写**：所有写事务串行化到**唯一一个**写线程，通过 channel 派发闭包，
//!   调用方阻塞等待结果。SQLite 单写者最优，且避免 `SQLITE_BUSY` 抖动。

use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{bounded, Sender};
use parking_lot::Mutex;
use rusqlite::Connection;

use crate::db::schema::PRAGMA_INIT;
use crate::error::{AppError, AppResult};

/// 读连接池的空闲连接上限（架构 §2.5：4 个读连接）。
pub const READ_POOL_SIZE: usize = 4;

/// 写线程任务：拿到独占连接后自行开事务。
type WriteJob = Box<dyn FnOnce(&mut Connection) + Send + 'static>;

/// 打开一条连接并执行 PRAGMA 初始化（架构 §4.1 顶部）。
///
/// 读连接同样走读写模式打开：WAL 模式下只读连接无法创建/访问 `-shm` 文件，
/// 在扫描进行中会直接失败。
pub fn open_connection(path: &Path) -> AppResult<Connection> {
    let conn = Connection::open(path)?;
    init_pragmas(&conn)?;
    Ok(conn)
}

/// 对已打开的连接执行 PRAGMA 初始化。
pub fn init_pragmas(conn: &Connection) -> AppResult<()> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.execute_batch(PRAGMA_INIT)?;
    Ok(())
}

/// 读连接池。
pub struct ReadPool {
    path: PathBuf,
    idle: Mutex<Vec<Connection>>,
}

impl ReadPool {
    /// 以数据库路径构造读池（连接按需惰性建立）。
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_path_buf(),
            idle: Mutex::new(Vec::with_capacity(READ_POOL_SIZE)),
        }
    }

    /// 借出一条连接执行 `f`，结束后归还。
    pub fn with_conn<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        let conn = self.take()?;
        let result = f(&conn);
        self.give_back(conn);
        result
    }

    fn take(&self) -> AppResult<Connection> {
        if let Some(conn) = self.idle.lock().pop() {
            return Ok(conn);
        }
        open_connection(&self.path)
    }

    fn give_back(&self, conn: Connection) {
        let mut idle = self.idle.lock();
        if idle.len() < READ_POOL_SIZE {
            idle.push(conn);
        }
    }
}

/// 单写线程句柄。
pub struct WriterHandle {
    tx: Sender<WriteJob>,
    /// 仅用于保持线程存活；drop 时不 join（进程退出即结束）。
    _thread: Mutex<Option<JoinHandle<()>>>,
}

impl WriterHandle {
    /// 启动写线程并打开其独占连接。
    pub fn spawn(path: &Path) -> AppResult<Self> {
        let mut conn = open_connection(path)?;
        let (tx, rx) = bounded::<WriteJob>(256);
        let handle = thread::Builder::new()
            .name("lmp-db-writer".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    job(&mut conn);
                }
            })?;
        Ok(Self {
            tx,
            _thread: Mutex::new(Some(handle)),
        })
    }

    /// 在写线程上执行 `f` 并等待结果。`f` 独占连接，可自行开事务。
    pub fn exec<F, T>(&self, f: F) -> AppResult<T>
    where
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
        T: Send + 'static,
    {
        let (result_tx, result_rx) = bounded::<AppResult<T>>(1);
        let job: WriteJob = Box::new(move |conn| {
            let _ = result_tx.send(f(conn));
        });
        self.tx
            .send(job)
            .map_err(|_| AppError::Internal("数据库写线程已退出".to_string()))?;
        result_rx
            .recv()
            .map_err(|_| AppError::Internal("数据库写线程未返回结果".to_string()))?
    }
}

/// 测试用的一次性通道。
#[cfg(test)]
pub(crate) fn oneshot<T>() -> (Sender<T>, crossbeam_channel::Receiver<T>) {
    bounded::<T>(1)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn temp_db() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        (dir, path)
    }

    #[test]
    fn open_connection_applies_wal_and_foreign_keys() {
        let (_dir, path) = temp_db();
        let conn = open_connection(&path).unwrap();
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(journal.to_ascii_lowercase(), "wal");
        let fk: i64 = conn
            .query_row("PRAGMA foreign_keys", [], |row| row.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn read_pool_reuses_connections() {
        let (_dir, path) = temp_db();
        let pool = ReadPool::new(&path);
        let first = pool.with_conn(|c| Ok(c.last_insert_rowid())).unwrap();
        let second = pool.with_conn(|c| Ok(c.last_insert_rowid())).unwrap();
        assert_eq!(first, second);
        assert_eq!(pool.idle.lock().len(), 1);
    }

    #[test]
    fn read_pool_caps_idle_connections() {
        let (_dir, path) = temp_db();
        let pool = ReadPool::new(&path);
        // 连续借出多次后归还，空闲表不会超过上限。
        for _ in 0..(READ_POOL_SIZE + 3) {
            pool.with_conn(|_| Ok(())).unwrap();
        }
        assert!(pool.idle.lock().len() <= READ_POOL_SIZE);
    }

    #[test]
    fn writer_serializes_jobs_and_returns_results() {
        let (_dir, path) = temp_db();
        let writer = WriterHandle::spawn(&path).unwrap();
        writer
            .exec(|conn| {
                conn.execute_batch("CREATE TABLE t (v INTEGER NOT NULL);")?;
                Ok(())
            })
            .unwrap();
        let inserted = writer
            .exec(|conn| {
                conn.execute("INSERT INTO t (v) VALUES (7)", [])?;
                Ok(conn.last_insert_rowid())
            })
            .unwrap();
        assert!(inserted > 0);
        let sum: i64 = writer
            .exec(|conn| Ok(conn.query_row("SELECT SUM(v) FROM t", [], |r| r.get(0))?))
            .unwrap();
        assert_eq!(sum, 7);
    }

    #[test]
    fn writer_propagates_errors_without_killing_thread() {
        let (_dir, path) = temp_db();
        let writer = WriterHandle::spawn(&path).unwrap();
        let failed = writer.exec(|conn| {
            conn.execute_batch("SELECT * FROM does_not_exist;")?;
            Ok(())
        });
        assert!(failed.is_err());
        // 线程仍然可用。
        let ok = writer.exec(|conn| {
            conn.execute_batch("CREATE TABLE still_alive (v INTEGER);")?;
            Ok(())
        });
        assert!(ok.is_ok());
    }

    #[test]
    fn oneshot_helper_round_trips() {
        let (tx, rx) = oneshot::<u32>();
        tx.send(42).unwrap();
        assert_eq!(rx.recv().unwrap(), 42);
    }
}

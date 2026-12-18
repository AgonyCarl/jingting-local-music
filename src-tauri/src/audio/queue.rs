//! 播放队列与四种播放模式（架构 §3.3 `audio/queue.rs`、§4.3 `PlaybackQueue`）。
//!
//! ## 模式语义
//!
//! | 模式 | `next` | `prev` |
//! | --- | --- | --- |
//! | [`PlayMode::Sequence`] | 队尾返回 `None`（播完即停） | 队首返回 `None` |
//! | [`PlayMode::LoopAll`] | 队尾回绕到队首 | 队首回绕到队尾 |
//! | [`PlayMode::LoopOne`] | 恒为当前曲目 | 恒为当前曲目 |
//! | [`PlayMode::Shuffle`] | 按洗牌顺序前进，队尾回绕 | 按洗牌顺序后退，队首回绕 |
//!
//! ## 洗牌
//!
//! 洗牌顺序是 `0..len` 的一个排列，存在 `shuffle` 字段里，
//! `shuffle_pos` 指向当前曲目在排列中的位置。
//! **重新洗牌时当前曲目一定排在第一位**，保证「切到随机模式不会跳歌」。
//!
//! 随机数用内置 xorshift64*，**不引入 `rand` 依赖**（架构 §10.1 未声明）。
//! 种子可通过 [`PlaybackQueue::seed`] 读出、[`PlaybackQueue::with_seed`] 注入，
//! 供 T05 做「shuffle 顺序持久化」。

use crate::dto::PlayMode;

/// 队列最大长度（防止前端一次塞进几十万首）。
pub const MAX_QUEUE_LEN: usize = 100_000;

/// 洗牌随机数发生器（xorshift64*，无外部依赖）。
#[derive(Clone, Debug)]
struct Rng(u64);

impl Rng {
    /// 取下一个 64 位随机数。
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// 取 `[0, n)` 内的随机数；`n == 0` 时返回 0。
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        (self.next() % n as u64) as usize
    }
}

/// 由当前时间与进程内计数器混合出一个种子。
fn fresh_seed() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let tick = COUNTER.fetch_add(1, Ordering::Relaxed);
    let seed = nanos ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    if seed == 0 {
        0x9E37_79B9_7F4A_7C15
    } else {
        seed
    }
}

/// 播放队列。
#[derive(Clone, Debug)]
pub struct PlaybackQueue {
    /// 队列内容（按用户看到的顺序）。
    ids: Vec<i64>,
    /// 当前曲目在 `ids` 中的下标；空队列时恒为 0。
    cursor: usize,
    /// 播放模式。
    mode: PlayMode,
    /// 洗牌排列（`ids` 下标的排列）；非洗牌模式下保持为空。
    shuffle: Vec<usize>,
    /// 当前曲目在 `shuffle` 中的位置。
    shuffle_pos: usize,
    /// 最近一次洗牌使用的种子。
    seed: u64,
}

impl Default for PlaybackQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl PlaybackQueue {
    /// 构造一个空队列（顺序模式）。
    pub fn new() -> Self {
        Self {
            ids: Vec::new(),
            cursor: 0,
            mode: PlayMode::Sequence,
            shuffle: Vec::new(),
            shuffle_pos: 0,
            seed: fresh_seed(),
        }
    }

    /// 以指定洗牌种子构造空队列（T05 持久化恢复用）。
    pub fn with_seed(seed: u64) -> Self {
        let mut q = Self::new();
        q.seed = if seed == 0 { fresh_seed() } else { seed };
        q
    }

    /// 最近一次洗牌使用的种子。
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// 队列长度。
    pub fn len(&self) -> usize {
        self.ids.len()
    }

    /// 队列是否为空。
    pub fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    /// 当前曲目下标（空队列时为 0）。
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// 当前曲目 id（空队列时为 `None`）。
    pub fn current_id(&self) -> Option<i64> {
        self.ids.get(self.cursor).copied()
    }

    /// 全部曲目 id（只读）。
    pub fn ids(&self) -> &[i64] {
        &self.ids
    }

    /// 当前播放模式。
    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    /// 设置播放模式。
    ///
    /// 切到 [`PlayMode::Shuffle`] 时重新洗牌（当前曲目排第一）；
    /// 切走时保留 `cursor`，不影响正在播放的曲目。
    pub fn set_mode(&mut self, mode: PlayMode) {
        if self.mode == mode {
            return;
        }
        self.mode = mode;
        if mode == PlayMode::Shuffle {
            self.reshuffle();
        } else {
            self.shuffle.clear();
            self.shuffle_pos = 0;
        }
    }

    /// 替换整个队列，并把游标定位到 `start`。
    ///
    /// `start` 越界时钳制到最后一个元素；空队列时游标为 0。
    /// 返回实际游标。
    pub fn set(&mut self, ids: Vec<i64>, start: usize) -> usize {
        let mut ids = ids;
        if ids.len() > MAX_QUEUE_LEN {
            ids.truncate(MAX_QUEUE_LEN);
        }
        self.ids = ids;
        self.cursor = if self.ids.is_empty() {
            0
        } else {
            start.min(self.ids.len() - 1)
        };
        self.sync_shuffle();
        self.cursor
    }

    /// 把 `ids` 插到当前曲目之后（`enqueue_next`）。
    pub fn enqueue_next(&mut self, ids: Vec<i64>) {
        if ids.is_empty() || self.ids.is_empty() {
            self.append(ids);
            return;
        }
        let at = (self.cursor + 1).min(self.ids.len());
        self.insert_many(at, ids);
    }

    /// 把 `ids` 追加到队尾（`append_queue`）。
    pub fn append(&mut self, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        let at = self.ids.len();
        self.insert_many(at, ids);
    }

    /// 在 `at` 处插入一批 id（超长时截断）。
    fn insert_many(&mut self, at: usize, ids: Vec<i64>) {
        let room = MAX_QUEUE_LEN.saturating_sub(self.ids.len());
        if room == 0 {
            return;
        }
        let mut ids = ids;
        if ids.len() > room {
            ids.truncate(room);
        }
        let at = at.min(self.ids.len());
        if at <= self.cursor && !self.ids.is_empty() {
            self.cursor += ids.len();
        }
        self.ids.splice(at..at, ids);
        self.sync_shuffle();
    }

    /// 移除 `pos` 处的曲目。
    ///
    /// 返回 `(新游标, 被移除的是否就是当前曲目)`。
    /// 游标越界时钳制；队列被删空时游标归零。
    pub fn remove(&mut self, pos: usize) -> (usize, bool) {
        if pos >= self.ids.len() {
            return (self.cursor, false);
        }
        let removed_current = pos == self.cursor;
        self.ids.remove(pos);
        if pos < self.cursor {
            self.cursor -= 1;
        }
        if self.ids.is_empty() {
            self.cursor = 0;
        } else if self.cursor >= self.ids.len() {
            self.cursor = self.ids.len() - 1;
        }
        self.sync_shuffle();
        (self.cursor, removed_current)
    }

    /// 把 `from` 处的曲目移动到 `to`。
    ///
    /// 游标跟随「当前曲目」移动，因此正在播放的曲目不会被换掉。
    /// 返回移动后的游标。
    pub fn move_item(&mut self, from: usize, to: usize) -> usize {
        if from >= self.ids.len() {
            return self.cursor;
        }
        let to = to.min(self.ids.len() - 1);
        if from == to {
            return self.cursor;
        }
        let item = self.ids.remove(from);
        self.ids.insert(to, item);

        if self.cursor == from {
            self.cursor = to;
        } else if from < self.cursor && to >= self.cursor {
            self.cursor -= 1;
        } else if from > self.cursor && to <= self.cursor {
            self.cursor += 1;
        }
        self.sync_shuffle();
        self.cursor
    }

    /// 清空队列。
    pub fn clear(&mut self) {
        self.ids.clear();
        self.cursor = 0;
        self.shuffle.clear();
        self.shuffle_pos = 0;
    }

    /// 把游标直接定位到 `index`（越界时钳制）。返回实际游标。
    ///
    /// **不重新洗牌**：随机模式下只在现有排列里移动 `shuffle_pos`。
    /// 若这里重新洗牌，「下一首」每次都会换一张新排列，
    /// 结果是一轮播放里出现重复曲目并遗漏另一部分。
    pub fn set_cursor(&mut self, index: usize) -> usize {
        if self.ids.is_empty() {
            self.cursor = 0;
            return 0;
        }
        self.cursor = index.min(self.ids.len() - 1);
        self.locate_in_shuffle();
        self.cursor
    }

    /// 在现有洗牌排列里找到当前游标所在位置。
    ///
    /// 排列里找不到（说明队列内容变过）时退回重新洗牌。
    fn locate_in_shuffle(&mut self) {
        if self.mode != PlayMode::Shuffle {
            return;
        }
        if self.shuffle.is_empty() {
            self.reshuffle();
            return;
        }
        match self.shuffle.iter().position(|v| *v == self.cursor) {
            Some(pos) => self.shuffle_pos = pos,
            None => self.reshuffle(),
        }
    }

    /// 下一首的下标；`None` 表示「播完即停」。
    pub fn next_index(&self) -> Option<usize> {
        if self.ids.is_empty() {
            return None;
        }
        match self.mode {
            PlayMode::LoopOne => Some(self.cursor),
            PlayMode::Sequence => {
                if self.cursor + 1 < self.ids.len() {
                    Some(self.cursor + 1)
                } else {
                    None
                }
            }
            PlayMode::LoopAll => Some((self.cursor + 1) % self.ids.len()),
            PlayMode::Shuffle => {
                if self.shuffle.is_empty() {
                    return Some(self.cursor);
                }
                let next = (self.shuffle_pos + 1) % self.shuffle.len();
                self.shuffle.get(next).copied()
            }
        }
    }

    /// 上一首的下标；`None` 表示「已在队首」。
    pub fn prev_index(&self) -> Option<usize> {
        if self.ids.is_empty() {
            return None;
        }
        match self.mode {
            PlayMode::LoopOne => Some(self.cursor),
            PlayMode::Sequence => {
                if self.cursor > 0 {
                    Some(self.cursor - 1)
                } else {
                    None
                }
            }
            PlayMode::LoopAll => Some((self.cursor + self.ids.len() - 1) % self.ids.len()),
            PlayMode::Shuffle => {
                if self.shuffle.is_empty() {
                    return Some(self.cursor);
                }
                let len = self.shuffle.len();
                let prev = (self.shuffle_pos + len - 1) % len;
                self.shuffle.get(prev).copied()
            }
        }
    }

    /// 重新洗牌（Fisher–Yates），并保证当前曲目排在第一位。
    pub fn reshuffle(&mut self) {
        let seed = fresh_seed();
        self.reshuffle_with_fixed_seed(seed);
    }

    /// 以指定种子重新洗牌（当前曲目仍排第一位）。
    ///
    /// 供 [`PlaybackQueue::reshuffle`] 与 T05 的「洗牌顺序持久化恢复」共用，
    /// 保证同一 `seed` + 同一队列内容得到同一排列。
    pub fn reshuffle_with_fixed_seed(&mut self, seed: u64) {
        self.seed = if seed == 0 { fresh_seed() } else { seed };
        if self.ids.is_empty() {
            self.shuffle.clear();
            self.shuffle_pos = 0;
            return;
        }
        let mut rng = Rng(self.seed);
        let len = self.ids.len();
        let mut order: Vec<usize> = (0..len).collect();
        for i in (1..len).rev() {
            let j = rng.below(i + 1);
            order.swap(i, j);
        }
        // 当前曲目提到第一位，保证切到随机模式不会跳歌。
        if let Some(pos) = order.iter().position(|v| *v == self.cursor) {
            order.swap(0, pos);
        }
        self.shuffle = order;
        self.shuffle_pos = 0;
    }

    /// 队列内容变化后同步洗牌状态。
    fn sync_shuffle(&mut self) {
        if self.mode != PlayMode::Shuffle {
            self.shuffle.clear();
            self.shuffle_pos = 0;
            return;
        }
        self.reshuffle();
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    fn ids(n: i64) -> Vec<i64> {
        (1..=n).collect()
    }

    #[test]
    fn new_queue_is_empty_sequence() {
        let q = PlaybackQueue::new();
        assert!(q.is_empty());
        assert_eq!(q.len(), 0);
        assert_eq!(q.mode(), PlayMode::Sequence);
        assert_eq!(q.current_id(), None);
        assert_eq!(q.next_index(), None);
        assert_eq!(q.prev_index(), None);
    }

    #[test]
    fn set_clamps_start_index() {
        let mut q = PlaybackQueue::new();
        assert_eq!(q.set(ids(5), 2), 2);
        assert_eq!(q.current_id(), Some(3));
        assert_eq!(q.set(ids(5), 99), 4);
        assert_eq!(q.current_id(), Some(5));
        assert_eq!(q.set(Vec::new(), 3), 0);
        assert_eq!(q.current_id(), None);
    }

    #[test]
    fn set_truncates_oversized_queue() {
        let mut q = PlaybackQueue::new();
        let huge: Vec<i64> = (0..(MAX_QUEUE_LEN as i64 + 10)).collect();
        q.set(huge, 0);
        assert_eq!(q.len(), MAX_QUEUE_LEN);
    }

    #[test]
    fn sequence_next_stops_at_end() {
        let mut q = PlaybackQueue::new();
        q.set(ids(3), 0);
        assert_eq!(q.next_index(), Some(1));
        q.set_cursor(2);
        assert_eq!(q.next_index(), None, "顺序模式播完队尾即停");
        assert_eq!(q.prev_index(), Some(1));
        q.set_cursor(0);
        assert_eq!(q.prev_index(), None, "顺序模式已在队首");
    }

    #[test]
    fn loop_all_wraps_both_directions() {
        let mut q = PlaybackQueue::new();
        q.set(ids(3), 2);
        q.set_mode(PlayMode::LoopAll);
        assert_eq!(q.next_index(), Some(0));
        q.set_cursor(0);
        assert_eq!(q.prev_index(), Some(2));
    }

    #[test]
    fn loop_one_stays_on_current() {
        let mut q = PlaybackQueue::new();
        q.set(ids(4), 1);
        q.set_mode(PlayMode::LoopOne);
        assert_eq!(q.next_index(), Some(1));
        assert_eq!(q.prev_index(), Some(1));
    }

    #[test]
    fn shuffle_covers_every_index_exactly_once() {
        let mut q = PlaybackQueue::new();
        q.set(ids(8), 0);
        q.set_mode(PlayMode::Shuffle);
        assert_eq!(q.shuffle.len(), 8);
        let mut seen = q.shuffle.clone();
        seen.sort_unstable();
        assert_eq!(seen, (0..8).collect::<Vec<_>>(), "洗牌必须是不重复的排列");
        assert_eq!(q.shuffle[0], 0, "当前曲目必须排在洗牌顺序第一位");
    }

    #[test]
    fn shuffle_next_walks_permutation_without_repeats() {
        let mut q = PlaybackQueue::new();
        q.set(ids(5), 0);
        q.set_mode(PlayMode::Shuffle);

        let mut visited = Vec::new();
        let mut idx = q.cursor();
        for _ in 0..5 {
            visited.push(idx);
            match q.next_index() {
                Some(next) => {
                    q.set_cursor(next);
                    idx = next;
                }
                None => break,
            }
        }
        let mut sorted = visited.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, (0..5).collect::<Vec<_>>(), "一轮洗牌不重复不遗漏");
    }

    #[test]
    fn shuffle_prev_is_inverse_of_next() {
        let mut q = PlaybackQueue::new();
        q.set(ids(6), 0);
        q.set_mode(PlayMode::Shuffle);
        let start = q.cursor();
        let next = q.next_index().unwrap();
        q.set_cursor(next);
        assert_eq!(q.prev_index(), Some(start));
    }

    #[test]
    fn reshuffle_keeps_current_track_first() {
        let mut q = PlaybackQueue::new();
        q.set(ids(10), 4);
        q.set_mode(PlayMode::Shuffle);
        for _ in 0..5 {
            q.reshuffle();
            assert_eq!(q.shuffle[0], 4);
            assert_eq!(q.shuffle_pos, 0);
        }
    }

    #[test]
    fn leaving_shuffle_preserves_cursor() {
        let mut q = PlaybackQueue::new();
        q.set(ids(5), 3);
        q.set_mode(PlayMode::Shuffle);
        q.set_mode(PlayMode::LoopAll);
        assert_eq!(q.cursor(), 3);
        assert!(q.shuffle.is_empty());
    }

    #[test]
    fn enqueue_next_inserts_after_cursor() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3], 0);
        q.enqueue_next(vec![90, 91]);
        assert_eq!(q.ids(), &[1, 90, 91, 2, 3]);
        assert_eq!(q.cursor(), 0, "插入在游标之后不应移动游标");
    }

    #[test]
    fn enqueue_next_on_empty_queue_appends() {
        let mut q = PlaybackQueue::new();
        q.enqueue_next(vec![7, 8]);
        assert_eq!(q.ids(), &[7, 8]);
        assert_eq!(q.cursor(), 0);
    }

    #[test]
    fn append_keeps_cursor() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2], 1);
        q.append(vec![3, 4]);
        assert_eq!(q.ids(), &[1, 2, 3, 4]);
        assert_eq!(q.cursor(), 1);
    }

    #[test]
    fn append_respects_max_len() {
        let mut q = PlaybackQueue::new();
        q.set(ids(3), 0);
        let extra: Vec<i64> = (0..MAX_QUEUE_LEN as i64).collect();
        q.append(extra);
        assert_eq!(q.len(), MAX_QUEUE_LEN);
    }

    #[test]
    fn remove_before_cursor_shifts_cursor_back() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3, 4], 2);
        let (cursor, removed_current) = q.remove(0);
        assert_eq!(cursor, 1);
        assert!(!removed_current);
        assert_eq!(q.current_id(), Some(3));
    }

    #[test]
    fn remove_current_reports_and_keeps_index() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3], 1);
        let (cursor, removed_current) = q.remove(1);
        assert_eq!(cursor, 1);
        assert!(removed_current);
        assert_eq!(q.current_id(), Some(3), "删掉当前曲目后游标指向下一首");
    }

    #[test]
    fn remove_last_clamps_cursor() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3], 2);
        let (cursor, removed_current) = q.remove(2);
        assert_eq!(cursor, 1);
        assert!(removed_current);
        assert_eq!(q.current_id(), Some(2));
    }

    #[test]
    fn remove_out_of_range_is_noop() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2], 1);
        let (cursor, removed_current) = q.remove(9);
        assert_eq!(cursor, 1);
        assert!(!removed_current);
        assert_eq!(q.len(), 2);
    }

    #[test]
    fn remove_until_empty() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1], 0);
        let (cursor, removed_current) = q.remove(0);
        assert_eq!(cursor, 0);
        assert!(removed_current);
        assert!(q.is_empty());
    }

    #[test]
    fn move_item_forward_keeps_current_track() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3, 4, 5], 2); // 当前 = 3
        assert_eq!(q.move_item(0, 4), 1, "前面的元素移到后面，游标前移一位");
        assert_eq!(q.ids(), &[2, 3, 4, 5, 1]);
        assert_eq!(q.current_id(), Some(3));
    }

    #[test]
    fn move_item_backward_keeps_current_track() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3, 4, 5], 1); // 当前 = 2
        assert_eq!(q.move_item(4, 0), 2, "后面的元素移到前面，游标后移一位");
        assert_eq!(q.ids(), &[5, 1, 2, 3, 4]);
        assert_eq!(q.current_id(), Some(2));
    }

    #[test]
    fn move_current_item_moves_cursor() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3, 4], 0);
        assert_eq!(q.move_item(0, 3), 3);
        assert_eq!(q.ids(), &[2, 3, 4, 1]);
        assert_eq!(q.current_id(), Some(1));
    }

    #[test]
    fn move_item_noop_and_out_of_range() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3], 1);
        assert_eq!(q.move_item(1, 1), 1);
        assert_eq!(q.move_item(9, 0), 1);
        assert_eq!(q.ids(), &[1, 2, 3]);
    }

    #[test]
    fn move_item_clamps_target() {
        let mut q = PlaybackQueue::new();
        q.set(vec![1, 2, 3], 0);
        assert_eq!(q.move_item(0, 99), 2);
        assert_eq!(q.ids(), &[2, 3, 1]);
    }

    #[test]
    fn clear_resets_everything() {
        let mut q = PlaybackQueue::new();
        q.set(ids(4), 2);
        q.set_mode(PlayMode::Shuffle);
        q.clear();
        assert!(q.is_empty());
        assert_eq!(q.cursor(), 0);
        assert!(q.shuffle.is_empty());
        assert_eq!(q.next_index(), None);
    }

    #[test]
    fn seed_is_never_zero_and_with_seed_overrides() {
        let q = PlaybackQueue::new();
        assert_ne!(q.seed(), 0);
        let q2 = PlaybackQueue::with_seed(42);
        assert_eq!(q2.seed(), 42);
        let q3 = PlaybackQueue::with_seed(0);
        assert_ne!(q3.seed(), 0, "0 种子应回退到随机种子");
    }

    #[test]
    fn same_seed_gives_same_shuffle() {
        let mut a = PlaybackQueue::with_seed(12345);
        a.set(ids(20), 0);
        a.mode = PlayMode::Shuffle;
        a.reshuffle_with_fixed_seed(12345);
        let mut b = PlaybackQueue::with_seed(12345);
        b.set(ids(20), 0);
        b.mode = PlayMode::Shuffle;
        b.reshuffle_with_fixed_seed(12345);
        assert_eq!(a.shuffle, b.shuffle);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut r = Rng(0x1234_5678_9ABC_DEF0);
        let first = r.next();
        let mut r2 = Rng(0x1234_5678_9ABC_DEF0);
        assert_eq!(first, r2.next());
        for _ in 0..1000 {
            assert!(r.below(7) < 7);
        }
        assert_eq!(r.below(0), 0);
    }
}

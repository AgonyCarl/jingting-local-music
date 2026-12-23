//! 无锁 SPSC 环形缓冲（架构 §3.3 `audio/ring.rs`、§7 播放引擎内部管线）。
//!
//! 底层使用 `rtrb`（单生产者单消费者，读写均为 lock-free / wait-free）。
//! 生产者只有「解码线程」，消费者只有「音频回调线程」，二者永不加锁。
//!
//! 缓冲区在引擎启动时一次性分配，运行期不再分配堆内存。

use rtrb::{Consumer, Producer, RingBuffer};

/// 环形缓冲的生产端（解码线程独占）。
#[derive(Debug)]
pub struct RingProducer {
    inner: Producer<f32>,
}

impl RingProducer {
    /// 剩余可写样本数。
    pub fn available(&self) -> usize {
        self.inner.slots()
    }

    /// 消费者是否已被丢弃（输出流关闭时为 true）。
    pub fn is_abandoned(&self) -> bool {
        self.inner.is_abandoned()
    }

    /// 缓冲区总容量（样本数）。
    pub fn capacity(&self) -> usize {
        self.inner.buffer().capacity()
    }

    /// 尽可能写入样本，返回实际写入数量。
    ///
    /// 不阻塞、不分配；空间不足时只写入能放下的部分。
    pub fn push_slice(&mut self, samples: &[f32]) -> usize {
        let (pushed, _rest) = self.inner.push_partial_slice(samples);
        pushed.len()
    }
}

/// `discard_all` 每次弹出的块大小（样本数）。
///
/// 取 4096：ring 满载（2 秒 × 48kHz × 2 声道 = 192 000 样本）时循环次数从
/// 192 000 次降到 47 次，换源瞬间的回调耗时从「可闻的抖动」降到可忽略。
const DISCARD_CHUNK: usize = 4096;

/// 环形缓冲的消费端（音频回调线程独占）。
#[derive(Debug)]
pub struct RingConsumer {
    inner: Consumer<f32>,
    /// `discard_all` 用的预分配丢弃缓冲（创建时一次性分配，回调内零分配）。
    discard_scratch: Vec<f32>,
}

impl RingConsumer {
    /// 当前可读样本数。
    pub fn available(&self) -> usize {
        self.inner.slots()
    }

    /// 缓冲区是否为空。
    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    /// 尽可能填充 `dst`，返回实际填充的样本数。
    ///
    /// **实时安全**：不阻塞、不分配、不加锁。回调线程唯一允许的读路径。
    pub fn pop_into(&mut self, dst: &mut [f32]) -> usize {
        let (filled, _rest) = self.inner.pop_partial_slice(dst);
        filled.len()
    }

    /// 丢弃缓冲区内全部残留样本（generation 切换时用于作废在途音频）。
    ///
    /// **实时安全**：不阻塞、不分配、不加锁。实现是「分块弹出」——
    /// 每次用预分配的 `discard_scratch` 弹出一整块（最多 [`DISCARD_CHUNK`] 样本），
    /// 循环次数是 `O(n / DISCARD_CHUNK)` 而不是逐样本的 `O(n)`。
    ///
    /// 注意：`pop_partial_slice` 会**拷贝**样本到丢弃缓冲（rtrb 没有「只推进读指针」
    /// 的 API），因此注释里「只做指针推进、不拷贝」的说法是错的；这里保留拷贝，
    /// 但把它压到每块一次内存顺序写，代价可忽略。
    pub fn discard_all(&mut self) -> usize {
        let mut dropped = 0usize;
        loop {
            let (filled, _rest) = self.inner.pop_partial_slice(&mut self.discard_scratch);
            let n = filled.len();
            if n == 0 {
                break;
            }
            dropped += n;
        }
        dropped
    }
}

/// 创建一对生产者 / 消费者。
///
/// `capacity` 为样本数（交织样本，非帧）。
pub fn create(capacity: usize) -> (RingProducer, RingConsumer) {
    let capacity = capacity.max(1024);
    let (producer, consumer) = RingBuffer::<f32>::new(capacity);
    (
        RingProducer { inner: producer },
        RingConsumer {
            inner: consumer,
            discard_scratch: vec![0.0; DISCARD_CHUNK.min(capacity)],
        },
    )
}

/// 按「秒数 × 采样率 × 声道数」估算缓冲容量。
pub fn capacity_for(seconds: u32, sample_rate: u32, channels: u16) -> usize {
    let frames = seconds as u64 * sample_rate as u64;
    let samples = frames * channels.max(1) as u64;
    usize::try_from(samples).unwrap_or(1 << 20).max(1 << 16)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn push_and_pop_roundtrip() {
        let (mut p, mut c) = create(1024);
        let data: Vec<f32> = (0..100).map(|i| i as f32).collect();
        assert_eq!(p.push_slice(&data), 100);
        let mut out = vec![0.0f32; 100];
        assert_eq!(c.pop_into(&mut out), 100);
        assert_eq!(out, data);
    }

    #[test]
    fn pop_into_partial_when_not_enough_data() {
        let (mut p, mut c) = create(1024);
        assert_eq!(p.push_slice(&[1.0, 2.0, 3.0]), 3);
        let mut out = vec![0.0f32; 10];
        assert_eq!(c.pop_into(&mut out), 3);
        assert_eq!(&out[..3], &[1.0, 2.0, 3.0]);
        assert!(c.is_empty());
    }

    #[test]
    fn push_is_clamped_to_capacity() {
        let (mut p, _c) = create(1024);
        let data = vec![0.5f32; 4096];
        let pushed = p.push_slice(&data);
        assert!(pushed <= p.capacity());
        assert!(p.available() < 1024);
    }

    #[test]
    fn discard_all_clears_ring() {
        let (mut p, mut c) = create(1024);
        assert_eq!(p.push_slice(&[1.0; 512]), 512);
        assert_eq!(c.discard_all(), 512);
        assert!(c.is_empty());
        assert_eq!(c.available(), 0);
    }

    /// 覆盖 `discard_all` 的**分块**路径。
    ///
    /// [`discard_all_clears_ring`] 用的是 `create(1024)`，容量 < [`DISCARD_CHUNK`]，
    /// `discard_scratch` 只有 1024 样本，**永远走不到多块循环**。这里用
    /// `create(1 << 17)`（131 072 ≥ 100 000，`discard_scratch` 才是满 4096），
    /// 推入 100 000 样本：
    ///
    /// - 100 000 = 24 × 4096 + 1696 → 前 24 轮每轮弹满一整块，
    ///   最后一轮只剩 1696（< `DISCARD_CHUNK`），**两个边界都覆盖到**；
    /// - 断言返回值必须**精确等于** 100 000（少一块就是漏样本）。
    #[test]
    fn discard_all_handles_multiple_chunks() {
        let (mut p, mut c) = create(1 << 17);
        assert!(
            p.capacity() >= 100_000,
            "前提：ring 容量必须放得下 100 000 样本，实际 {}",
            p.capacity()
        );
        let data = vec![0.25_f32; 100_000];
        assert_eq!(p.push_slice(&data), 100_000, "前提：100 000 样本应全部推入");

        assert_eq!(
            c.discard_all(),
            100_000,
            "分块丢弃必须精确丢弃全部样本（100000 = 24×4096 + 1696）"
        );
        assert!(c.is_empty(), "ring 应被清空");
        assert_eq!(c.available(), 0);

        // 边界：ring 已空时再调一次应返回 0 且不死循环。
        assert_eq!(c.discard_all(), 0, "空 ring 上 discard_all 应返回 0");
    }

    /// `discard_scratch` 的长度必须恰好是 `min(DISCARD_CHUNK, capacity)`，
    /// 既保证分块路径可测，也保证不会为小 ring 白白分配 4096 样本。
    #[test]
    fn discard_scratch_is_capped_at_ring_capacity() {
        let (_p, c) = create(1024);
        assert_eq!(c.discard_scratch.len(), 1024, "小 ring 应按容量收缩");

        let (_p2, c2) = create(1 << 17);
        assert_eq!(
            c2.discard_scratch.len(),
            DISCARD_CHUNK,
            "大 ring 应取满块大小"
        );
    }

    #[test]
    fn capacity_for_has_floor() {
        assert!(capacity_for(2, 48_000, 2) >= 192_000);
        assert!(capacity_for(0, 8_000, 1) >= 1 << 16);
    }
}

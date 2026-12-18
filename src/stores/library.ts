/**
 * 库状态：当前服务端视图、滑动窗口（≤2000 行）、总数、扫描进度、音乐源。
 *
 * ## 滑动窗口（架构 §2.7 / §8 / 红线 1）
 *
 * 前端**永不持有全量曲库**：
 * - 服务端视图 `open_view(spec) → viewId`；
 * - 分页用 keyset 游标 `query_view(viewId, cursor, limit=200)`，**禁止 OFFSET**；
 * - 前端只保留一个 ≤ `WINDOW_MAX_ROWS` 行的滑动窗口，虚拟滚动的 `count` 来自 `total`；
 * - 滚动需要 `[a, b)` 区间而窗口未覆盖时，向最近的已知游标串联请求分页；
 * - 快速拖动滚动条时放弃过期的分页链（架构 §8「丢弃中间未命中的请求」）。
 *
 * 行数据用 `shallowRef` 持有，避免深层响应式代理（架构 §11.8）。
 */

import { computed, ref, shallowRef } from 'vue';
import type { ComputedRef, Ref, ShallowRef } from 'vue';
import { defineStore } from 'pinia';

import * as libraryApi from '@/api/library';
import { onLibraryChanged, onScanFinished, onScanProgress } from '@/api/events';
import type {
  Album,
  Artist,
  Cursor,
  ScanProgress,
  SourceFolder,
  SortKey,
  Track,
  ViewId,
  ViewKind,
  ViewSpec,
} from '@/types/models';

/** 单页行数（架构 §2.7：limit=200）。 */
export const PAGE_SIZE = 200;

/** 前端滑动窗口最大行数（架构 §2.7 / §8：≤2000）。 */
export const WINDOW_MAX_ROWS = 2000;

/** 默认排序。 */
export const DEFAULT_SORT: SortKey = 'title';

/* ===================== 滑动窗口 ===================== */

/** 单页响应。 */
export interface WindowPage<T> {
  rows: T[];
  nextCursor: Cursor | null;
  total: number;
}

/** 窗口请求器：给定游标与页大小，返回一页数据。 */
export type PageFetcher<T> = (cursor: Cursor | null, limit: number) => Promise<WindowPage<T>>;

/** 窗口需求区间。 */
interface DesiredRange {
  start: number;
  end: number;
}

/**
 * 通用滑动窗口：按「页」组织数据，页与页之间用 keyset 游标串联。
 *
 * - `rows` 是从 `windowStart` 开始的稠密数组，长度恒 ≤ `WINDOW_MAX_ROWS`；
 * - `anchors` 记录「请求第 P 页所需的游标」，只有拿到第 P-1 页才能知道，
 *   因此跳到远端页时必须从最近的已知游标顺序串联（keyset 无法跳页）；
 * - 串联过程中只把落在需求区间内的页并入窗口，其余页仅用于推进游标；
 * - 单一 worker 循环：`ensureRange` 只更新「需求区间」，真正的请求由一个
 *   串行循环执行，新需求会立刻中止旧需求（等价于 seq 取消）。
 */
export class SlidingWindow<T> {
  /** 窗口起始绝对下标。 */
  windowStart = 0;

  /** 窗口行数据（`shallowRef`，避免深层代理）。 */
  readonly rows: ShallowRef<(T | undefined)[]>;

  /** 总行数（服务端视图计数）。 */
  readonly total: Ref<number>;

  /** 是否正在加载。 */
  readonly loading: Ref<boolean>;

  /** 最近一次错误信息。 */
  readonly error: Ref<string | null>;

  private readonly fetcher: PageFetcher<T>;
  private readonly pageSize: number;
  private readonly maxRows: number;

  /** 页号 → 请求该页所需游标（页 0 恒为 null）。 */
  private anchors = new Map<number, Cursor | null>();

  /** 窗口代数：`reset` 时自增，用于中止在途的 worker 循环。 */
  private epoch = 0;

  private desired: DesiredRange | null = null;
  private running = false;

  constructor(fetcher: PageFetcher<T>, pageSize = PAGE_SIZE, maxRows = WINDOW_MAX_ROWS) {
    this.fetcher = fetcher;
    this.pageSize = pageSize;
    this.maxRows = maxRows;
    this.rows = shallowRef<(T | undefined)[]>([]);
    this.total = ref(0);
    this.loading = ref(false);
    this.error = ref(null);
    this.anchors.set(0, null);
  }

  /** 重置窗口（切换视图 / 排序时调用）。 */
  reset(total = 0): void {
    this.epoch += 1;
    this.desired = null;
    this.windowStart = 0;
    this.rows.value = [];
    this.total.value = total;
    this.loading.value = false;
    this.error.value = null;
    this.anchors = new Map<number, Cursor | null>([[0, null]]);
  }

  /** 读取绝对下标对应的行；未加载返回 `undefined`。 */
  get(index: number): T | undefined {
    const offset = index - this.windowStart;
    if (offset < 0 || offset >= this.rows.value.length) {
      return undefined;
    }
    return this.rows.value[offset];
  }

  /** 窗口是否已完整覆盖 `[start, end)`。 */
  covers(start: number, end: number): boolean {
    const total = this.total.value;
    if (total === 0) {
      return true;
    }
    const safeStart = Math.max(0, start);
    const safeEnd = Math.min(total, end);
    if (safeEnd <= safeStart) {
      return true;
    }
    if (safeStart < this.windowStart) {
      return false;
    }
    if (safeEnd > this.windowStart + this.rows.value.length) {
      return false;
    }
    const rows = this.rows.value;
    for (let i = safeStart; i < safeEnd; i += 1) {
      if (rows[i - this.windowStart] === undefined) {
        return false;
      }
    }
    return true;
  }

  /**
   * 确保窗口覆盖 `[start, end)`。
   *
   * 该方法**不阻塞**到数据全部到达：它只登记需求区间，由内部 worker 循环
   * 串行拉取。多次调用会自动合并为最新需求。
   *
   * @param start 视口起始绝对下标
   * @param end 视口结束绝对下标（不含）
   */
  ensureRange(start: number, end: number): void {
    const total = this.total.value;
    if (total === 0) {
      return;
    }
    const safeStart = Math.max(0, Math.min(total - 1, start));
    const safeEnd = Math.max(safeStart + 1, Math.min(total, end));
    if (this.covers(safeStart, safeEnd)) {
      return;
    }
    this.desired = { start: safeStart, end: safeEnd };
    if (!this.running) {
      void this.runWorker();
    }
  }

  /** 串行 worker：反复处理最新需求区间，直到没有新需求。 */
  private async runWorker(): Promise<void> {
    this.running = true;
    this.loading.value = true;
    const myEpoch = this.epoch;
    try {
      while (this.desired !== null && myEpoch === this.epoch) {
        const range = this.desired;
        this.desired = null;
        await this.fillRange(range, myEpoch);
      }
    } finally {
      this.running = false;
      if (myEpoch === this.epoch) {
        this.loading.value = false;
      }
    }
  }

  /** 填充一个需求区间。 */
  private async fillRange(range: DesiredRange, myEpoch: number): Promise<void> {
    const firstPage = Math.floor(range.start / this.pageSize);
    const lastPage = Math.floor((range.end - 1) / this.pageSize);
    for (let page = firstPage; page <= lastPage; page += 1) {
      if (myEpoch !== this.epoch || this.desired !== null) {
        return;
      }
      const pageStart = page * this.pageSize;
      const pageEnd = Math.min(this.total.value, pageStart + this.pageSize);
      if (this.covers(pageStart, pageEnd)) {
        continue;
      }
      await this.fetchChain(page, firstPage, lastPage, myEpoch);
    }
  }

  /**
   * 从最近的已知游标串联拉取到目标页。
   *
   * @param page 目标页号
   * @param keepFirst 需要并入窗口的最小页号
   * @param keepLast 需要并入窗口的最大页号
   * @param myEpoch 窗口代数
   */
  private async fetchChain(
    page: number,
    keepFirst: number,
    keepLast: number,
    myEpoch: number,
  ): Promise<void> {
    let start = page;
    while (start > 0 && !this.anchors.has(start)) {
      start -= 1;
    }

    for (let current = start; current <= page; current += 1) {
      if (myEpoch !== this.epoch || this.desired !== null) {
        return;
      }
      if (current > 0 && !this.anchors.has(current)) {
        // 游标链断裂（理论上不会发生）：放弃
        return;
      }
      const cursor = this.anchors.get(current) ?? null;
      const successorKnown = this.anchors.has(current + 1);
      const rowsPresent = this.pageLoaded(current);
      if (successorKnown && (current < page || rowsPresent)) {
        // 该页已取过，且不需要它的行数据（或行数据仍在窗口里）
        continue;
      }

      let result: WindowPage<T>;
      try {
        result = await this.fetcher(cursor, this.pageSize);
      } catch (err) {
        if (myEpoch === this.epoch) {
          this.error.value = err instanceof Error ? err.message : String(err);
        }
        return;
      }

      if (myEpoch !== this.epoch) {
        return;
      }

      this.total.value = result.total;
      this.anchors.set(current + 1, result.nextCursor);

      if (current >= keepFirst && current <= keepLast) {
        this.merge(current * this.pageSize, result.rows, page);
      }

      if (result.nextCursor === null) {
        // 已到末尾：后续页不存在
        this.total.value = Math.min(
          this.total.value,
          current * this.pageSize + result.rows.length,
        );
        return;
      }
    }
  }

  /** 某页的行数据是否完整存在于窗口内。 */
  private pageLoaded(page: number): boolean {
    const pageStart = page * this.pageSize;
    const pageEnd = Math.min(this.total.value, pageStart + this.pageSize);
    return this.covers(pageStart, pageEnd);
  }

  /**
   * 把一页数据并入窗口，并按 `WINDOW_MAX_ROWS` 裁剪。
   *
   * @param pageStart 该页首行绝对下标
   * @param rows 该页数据
   * @param focusPage 当前关注页（裁剪时尽量保留其附近）
   */
  private merge(pageStart: number, rows: T[], focusPage: number): void {
    const current = this.rows.value;
    const currentStart = this.windowStart;
    const currentEnd = currentStart + current.length;
    const pageEnd = pageStart + rows.length;

    let start: number;
    let merged: (T | undefined)[];

    if (current.length === 0 || pageEnd < currentStart || pageStart > currentEnd) {
      // 首次加载，或与当前窗口不相邻（快速拖动滚动条）：整窗替换
      start = pageStart;
      merged = rows.slice();
    } else {
      start = Math.min(currentStart, pageStart);
      const end = Math.max(currentEnd, pageEnd);
      merged = new Array<T | undefined>(end - start);
      for (let i = 0; i < current.length; i += 1) {
        merged[currentStart - start + i] = current[i];
      }
      for (let i = 0; i < rows.length; i += 1) {
        merged[pageStart - start + i] = rows[i];
      }
    }

    // 裁剪到 ≤ maxRows，优先丢弃离 focusPage 最远的一侧
    const focusIndex = focusPage * this.pageSize;
    while (merged.length > this.maxRows) {
      const distanceToStart = Math.abs(focusIndex - start);
      const distanceToEnd = Math.abs(focusIndex - (start + merged.length));
      if (distanceToStart >= distanceToEnd) {
        merged.shift();
        start += 1;
      } else {
        merged.pop();
      }
    }

    this.windowStart = start;
    this.rows.value = merged;
  }

  /** 窗口当前持有的行数（验收用：必须 ≤ 2000）。 */
  get windowSize(): number {
    return this.rows.value.length;
  }
}

/* ===================== Store ===================== */

/** 构造视图规格。 */
export function makeSpec(
  kind: ViewKind,
  ownerId: number | null = null,
  sort: SortKey = DEFAULT_SORT,
  desc = false,
): ViewSpec {
  return { kind, ownerId, sort, desc, onlyMissing: false };
}

export const useLibraryStore = defineStore('library', () => {
  /* ---------- 视图 ---------- */

  /** 当前视图规格。 */
  const spec = ref<ViewSpec>(makeSpec('songs'));

  /** 当前服务端视图句柄。 */
  const viewId = ref<ViewId | null>(null);

  /** 视图代数：每次 openView 自增，用于丢弃过期的响应。 */
  const generation = ref(0);

  /** 歌曲滑动窗口。 */
  const trackWindow = new SlidingWindow<Track>(async (cursor, limit) => {
    const id = viewId.value;
    if (id === null) {
      throw new Error('视图未打开');
    }
    const page = await libraryApi.queryView(id, cursor, limit);
    return { rows: page.rows, nextCursor: page.nextCursor, total: page.total };
  });

  /** 专辑滑动窗口。 */
  const albumWindow = new SlidingWindow<Album>(async (cursor, limit) => {
    const id = viewId.value;
    if (id === null) {
      throw new Error('视图未打开');
    }
    const page = await libraryApi.queryViewAlbums(id, cursor, limit);
    return { rows: page.rows, nextCursor: page.nextCursor, total: page.total };
  });

  /** 艺术家滑动窗口。 */
  const artistWindow = new SlidingWindow<Artist>(async (cursor, limit) => {
    const id = viewId.value;
    if (id === null) {
      throw new Error('视图未打开');
    }
    const page = await libraryApi.queryViewArtists(id, cursor, limit);
    return { rows: page.rows, nextCursor: page.nextCursor, total: page.total };
  });

  const trackRows = trackWindow.rows;
  const trackTotal: ComputedRef<number> = computed(() => trackWindow.total.value);
  const albumTotal: ComputedRef<number> = computed(() => albumWindow.total.value);
  const artistTotal: ComputedRef<number> = computed(() => artistWindow.total.value);
  const loading = computed(
    () => trackWindow.loading.value || albumWindow.loading.value || artistWindow.loading.value,
  );
  const error = computed(
    () => trackWindow.error.value ?? albumWindow.error.value ?? artistWindow.error.value,
  );

  /**
   * 打开（或切换）服务端视图。
   *
   * @param next 视图规格
   */
  async function openView(next: ViewSpec): Promise<void> {
    const previousId = viewId.value;
    generation.value += 1;
    const myGeneration = generation.value;

    spec.value = next;
    trackWindow.reset();
    albumWindow.reset();
    artistWindow.reset();
    viewId.value = null;

    const id = await libraryApi.openView(next);
    if (myGeneration !== generation.value) {
      void libraryApi.closeView(id);
      return;
    }
    viewId.value = id;

    if (previousId !== null) {
      void libraryApi.closeView(previousId);
    }

    const total = await libraryApi.viewCount(id);
    if (myGeneration !== generation.value) {
      return;
    }
    if (next.kind === 'albums') {
      albumWindow.total.value = total;
    } else if (next.kind === 'artists') {
      artistWindow.total.value = total;
    } else {
      trackWindow.total.value = total;
    }
  }

  /** 切换排序（重新打开视图）。 */
  async function setSort(sort: SortKey, desc: boolean): Promise<void> {
    await openView({ ...spec.value, sort, desc });
  }

  /** 重新打开当前视图（刷新）。 */
  async function refresh(): Promise<void> {
    await openView({ ...spec.value });
  }

  /** 关闭当前视图。 */
  async function closeCurrentView(): Promise<void> {
    if (viewId.value !== null) {
      await libraryApi.closeView(viewId.value);
      viewId.value = null;
    }
    trackWindow.reset();
    albumWindow.reset();
    artistWindow.reset();
  }

  /** 读取绝对下标对应的歌曲行。 */
  function trackAt(index: number): Track | undefined {
    return trackWindow.get(index);
  }

  /** 读取绝对下标对应的专辑行。 */
  function albumAt(index: number): Album | undefined {
    return albumWindow.get(index);
  }

  /** 读取绝对下标对应的艺术家行。 */
  function artistAt(index: number): Artist | undefined {
    return artistWindow.get(index);
  }

  /** 窗口当前持有的行数（性能验收用）。 */
  function windowRowCount(): number {
    return trackWindow.windowSize + albumWindow.windowSize + artistWindow.windowSize;
  }

  /* ---------- 窗口需求登记（虚拟滚动 range-change 调用） ---------- */

  /**
   * 登记歌曲窗口的需求区间 `[start, end)`。
   *
   * 非阻塞：真正的分页请求由 `SlidingWindow` 内部 worker 串行执行。
   *
   * @param start 视口起始绝对下标
   * @param end 视口结束绝对下标（不含）
   */
  function ensureTrackRange(start: number, end: number): void {
    trackWindow.ensureRange(start, end);
  }

  /** 登记专辑窗口的需求区间 `[start, end)`。 */
  function ensureAlbumRange(start: number, end: number): void {
    albumWindow.ensureRange(start, end);
  }

  /** 登记艺术家窗口的需求区间 `[start, end)`。 */
  function ensureArtistRange(start: number, end: number): void {
    artistWindow.ensureRange(start, end);
  }

  /** 当前窗口内已加载的曲目 id（「播放全部」等操作的兜底数据源）。 */
  function loadedTrackIds(): number[] {
    const ids: number[] = [];
    for (const row of trackWindow.rows.value) {
      if (row !== undefined) {
        ids.push(row.id);
      }
    }
    return ids;
  }

  /* ---------- 音乐源 ---------- */

  const folders = ref<SourceFolder[]>([]);
  const foldersLoading = ref(false);

  /** 拉取音乐源列表。 */
  async function loadFolders(): Promise<void> {
    foldersLoading.value = true;
    try {
      folders.value = await libraryApi.listSourceFolders();
    } finally {
      foldersLoading.value = false;
    }
  }

  /* ---------- 扫描 ---------- */

  const scanProgress = ref<ScanProgress | null>(null);
  const scanning = computed(() => {
    const progress = scanProgress.value;
    return progress !== null && progress.phase > 0 && progress.phase < 6;
  });

  let unsubscribers: (() => void)[] = [];

  /** 订阅后端事件（应用启动时调用一次）。 */
  function bindEvents(): void {
    if (unsubscribers.length > 0) {
      return;
    }
    unsubscribers = [
      onScanProgress((payload) => {
        scanProgress.value = payload;
      }),
      onScanFinished((payload) => {
        scanProgress.value = payload;
        void loadFolders();
      }),
      onLibraryChanged(() => {
        // 库变更：重新打开当前视图以反映最新数据（不重拉整表）
        void refresh();
      }),
    ];
  }

  /** 取消事件订阅。 */
  function unbindEvents(): void {
    for (const off of unsubscribers) {
      off();
    }
    unsubscribers = [];
  }

  /** 补拉一次扫描进度（页面刷新时用）。 */
  async function pullScanProgress(): Promise<void> {
    scanProgress.value = await libraryApi.getScanProgress();
  }

  /** 启动扫描。 */
  async function startScan(mode: 'full' | 'incremental'): Promise<void> {
    await libraryApi.startScan(mode);
    await pullScanProgress();
  }

  /** 取消扫描。 */
  async function cancelScan(): Promise<void> {
    await libraryApi.cancelScan();
    await pullScanProgress();
  }

  /** 添加音乐源文件夹，返回实际新增数量。 */
  async function addFolders(paths: string[]): Promise<number> {
    const result = await libraryApi.addSourceFolders(paths);
    await loadFolders();
    return result.added.length;
  }

  /** 移除音乐源文件夹。 */
  async function removeFolder(id: number, removeTracks: boolean): Promise<void> {
    await libraryApi.removeSourceFolder(id, removeTracks);
    await loadFolders();
  }

  /** 设置收藏（乐观更新窗口内已加载的行）。 */
  async function setFavorite(trackId: number, favorite: boolean): Promise<void> {
    await libraryApi.setFavorite(trackId, favorite);
    const rows = trackWindow.rows.value;
    let changed = false;
    const next = rows.map((row) => {
      if (row !== undefined && row.id === trackId && row.favorite !== favorite) {
        changed = true;
        return { ...row, favorite };
      }
      return row;
    });
    if (changed) {
      trackWindow.rows.value = next;
    }
  }

  return {
    // 视图
    spec,
    viewId,
    generation,
    trackRows,
    trackTotal,
    albumTotal,
    artistTotal,
    loading,
    error,
    openView,
    setSort,
    refresh,
    closeCurrentView,
    trackAt,
    albumAt,
    artistAt,
    ensureTrackRange,
    ensureAlbumRange,
    ensureArtistRange,
    loadedTrackIds,
    windowRowCount,
    trackWindow,
    albumWindow,
    artistWindow,
    // 音乐源
    folders,
    foldersLoading,
    loadFolders,
    addFolders,
    removeFolder,
    // 扫描
    scanProgress,
    scanning,
    bindEvents,
    unbindEvents,
    pullScanProgress,
    startScan,
    cancelScan,
    // 曲目操作
    setFavorite,
  };
});

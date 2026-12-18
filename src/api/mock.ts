/**
 * Mock 后端：在 Rust 命令（T02 / T03）尚未就绪时，用假数据驱动整个前端，
 * 便于 T04 自测界面与 1 万行虚拟滚动性能。
 *
 * ## 开关方式（三种，优先级从高到低）
 *
 * 1. **环境变量**（推荐，CI / 集成时用）：
 *    - `VITE_LMP_MOCK=1` → 强制使用 mock；
 *    - `VITE_LMP_MOCK=0` → 强制使用真实 IPC；
 *    - 不设置 → 自动判定（见 2）。
 * 2. **自动判定**：检测 `window.__TAURI_INTERNALS__`。不在 Tauri 容器内
 *    （即纯浏览器 `pnpm dev` / `pnpm preview`）时使用 mock；在 Tauri 容器内使用真实 IPC。
 * 3. **运行时覆盖**：`setMockEnabled(true | false)`，用于调试面板。
 *
 * ## 集成时的切换
 *
 * 真实 Tauri 环境下无需任何改动即走真实 IPC（自动判定）。若要在 Tauri 里
 * 强制 mock（例如后端命令只实现了一半），在 `pnpm tauri dev` 前设置
 * `VITE_LMP_MOCK=1` 即可。
 *
 * ## 数据规模
 *
 * `VITE_LMP_MOCK_TRACKS`（默认 10000）控制假曲库规模，用于复现
 * 「1 万行 ≥55FPS」验收场景。
 *
 * ⚠️ 本文件不含任何网络调用；全部数据在内存中生成。
 */

import type {
  AddFoldersResult,
  Album,
  AlbumDetail,
  AppInfo,
  Artist,
  ArtistDetail,
  Cursor,
  DeviceInfo,
  DuplicateGroup,
  EqConfig,
  ImportResult,
  LyricsPayload,
  Page,
  PlayMode,
  PlaybackSnapshot,
  Playlist,
  QueuePayload,
  ScanProgress,
  SearchResult,
  ShortcutBinding,
  SourceFolder,
  TagPatch,
  Track,
  ViewSpec,
  WebView2Status,
} from '@/types/models';
import type {
  CommandArgsMap,
  CommandName,
  CommandResultMap,
  EventName,
  EventPayloadMap,
} from '@/types/ipc';
import { IpcError } from '@/api/ipc';

/* ===================== 开关 ===================== */

function readEnvFlag(): '1' | '0' | null {
  const raw = import.meta.env.VITE_LMP_MOCK;
  if (raw === '1' || raw === true) {
    return '1';
  }
  if (raw === '0' || raw === false) {
    return '0';
  }
  return null;
}

/** 是否运行在 Tauri 容器内（Tauri 会注入 `__TAURI_INTERNALS__`）。 */
function inTauriRuntime(): boolean {
  return (
    typeof window !== 'undefined' &&
    typeof (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ !== 'undefined'
  );
}

let runtimeOverride: boolean | null = null;

/** 运行时强制开关 mock（传 `null` 恢复自动判定）。 */
export function setMockEnabled(enabled: boolean | null): void {
  runtimeOverride = enabled;
}

/** 当前是否使用 mock 后端。 */
export function isMockEnabled(): boolean {
  if (runtimeOverride !== null) {
    return runtimeOverride;
  }
  const flag = readEnvFlag();
  if (flag === '1') {
    return true;
  }
  if (flag === '0') {
    return false;
  }
  return !inTauriRuntime();
}

/** 假曲库曲目数量。 */
function mockTrackCount(): number {
  const raw = Number.parseInt(String(import.meta.env.VITE_LMP_MOCK_TRACKS ?? ''), 10);
  if (Number.isFinite(raw) && raw > 0) {
    return Math.min(raw, 200_000);
  }
  return 10_000;
}

/* ===================== 事件总线（mock 版） ===================== */

type MockListener = (payload: unknown) => void;
const listeners = new Map<string, Set<MockListener>>();

/** 订阅 mock 事件，返回取消订阅函数。 */
export function mockListen(event: string, handler: (payload: unknown) => void): () => void {
  let set = listeners.get(event);
  if (set === undefined) {
    set = new Set();
    listeners.set(event, set);
  }
  set.add(handler);
  return () => {
    set?.delete(handler);
  };
}

function emit<E extends EventName>(event: E, payload: EventPayloadMap[E]): void {
  const set = listeners.get(event);
  if (set === undefined) {
    return;
  }
  for (const handler of set) {
    handler(payload);
  }
}

/* ===================== 确定性伪随机 ===================== */

function mulberry32(seed: number): () => number {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = a;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

/* ===================== 假数据生成 ===================== */

const ARTIST_SEEDS = [
  '周杰伦', '陈奕迅', '林俊杰', '王菲', '李宗盛', '五月天', '苏打绿', '邓紫棋',
  '毛不易', '薛之谦', '许嵩', '孙燕姿', '梁静茹', '莫文蔚', '张学友', '刘若英',
  '朴树', '赵雷', '宋冬野', '万能青年旅店', '草东没有派对', '逃跑计划', '新裤子', '痛仰',
  'Radiohead', 'Coldplay', 'The Beatles', 'Pink Floyd', 'Daft Punk', 'Adele',
  'Taylor Swift', 'Ed Sheeran', 'Billie Eilish', 'Kendrick Lamar', 'Miles Davis', 'Nirvana',
  '椎名林檎', '米津玄師', 'YOASOBI', '宇多田ヒカル', '玉置浩二', '中岛美雪',
];

const ALBUM_WORDS = [
  '叶惠美', '魔杰座', '范特西', '八度空间', '依然范特西', '我很忙', '跨时代', '惊叹号',
  'U87', 'Life Continues', '认了吧', 'rice & shine', '天佑勇者', '幸福', '不想放手',
  '苏格拉没有底', '自定义', '寻宝游戏', '万能青年旅店', '丑奴儿', '世界', '生如夏花',
  'OK Computer', 'Kid A', 'In Rainbows', 'Parachutes', 'A Rush of Blood', 'Abbey Road',
  'The Dark Side of the Moon', 'Random Access Memories', 'Discovery', '21', '25',
  '1989', 'folklore', 'Divide', 'When We All Fall Asleep', 'To Pimp a Butterfly',
  'Kind of Blue', 'Nevermind', '无罪之罪', '本能', 'STRAY SHEEP', 'Lemon',
];

const TITLE_WORDS_A = [
  '晴天', '稻香', '七里香', '夜曲', '东风破', '青花瓷', '双截棍', '简单爱', '回到过去', '安静',
  '浮夸', '十年', '好久不见', '富士山下', '爱情转移', '你的背包', 'K歌之王', '明年今日',
  '江南', '曹操', '修炼爱情', '可惜没如果', '她说', '不为谁而作的歌', '学不会',
  '红豆', '匆匆那年', '人间', '暧昧', '传奇', '我愿意', '勇气', '可惜不是你',
  '平凡之路', '那些花儿', '生如夏花', '成都', '南方姑娘', '斑马斑马', '董小姐',
  '杀死那个石家庄人', '秦皇岛', '大象', '山雀', '你要跳舞吗', '没有理想的人不伤心',
  'Creep', 'Karma Police', 'No Surprises', 'Yellow', 'Fix You', 'Clocks',
  'Come Together', 'Here Comes the Sun', 'Let It Be', 'Hey Jude', 'Time',
  'Money', 'Comfortably Numb', 'Get Lucky', 'Instant Crush', 'Rolling in the Deep',
  'Someone Like You', 'Love Story', 'Blank Space', 'Cardigan', 'Shape of You',
  'Bad Guy', 'Happier Than Ever', 'Alright', 'So What', 'Blue in Green',
  'Smells Like Teen Spirit', 'Come as You Are', '椎名林檎の唄', '丸ノ内サディスティック',
  'Lemon', 'アイネクライネ', '夜に駆ける', 'First Love', 'Automatic', 'Plastic Love',
];

const GENRES = ['流行', '摇滚', '民谣', '电子', '爵士', '古典', '说唱', 'R&B', '独立', '原声'];
const FORMATS = ['mp3', 'flac', 'wav', 'ogg', 'm4a'];

interface MockLibrary {
  tracks: Track[];
  albums: Album[];
  artists: Artist[];
  tracksById: Map<number, Track>;
  albumsById: Map<number, Album>;
  artistsById: Map<number, Artist>;
  albumsByArtist: Map<number, number[]>;
  tracksByAlbum: Map<number, number[]>;
  tracksByArtist: Map<number, number[]>;
}

let libraryCache: MockLibrary | null = null;

function buildLibrary(): MockLibrary {
  const total = mockTrackCount();
  const random = mulberry32(20261218);

  const artistCount = Math.min(ARTIST_SEEDS.length, Math.max(8, Math.round(total / 70)));
  const artists: Artist[] = [];
  const artistsById = new Map<number, Artist>();
  for (let i = 0; i < artistCount; i += 1) {
    const name = ARTIST_SEEDS[i % ARTIST_SEEDS.length];
    const displayName = i < ARTIST_SEEDS.length ? name : `${name} ${Math.floor(i / ARTIST_SEEDS.length) + 1}`;
    const artist: Artist = {
      id: i + 1,
      name: displayName,
      nameSort: displayName.toLowerCase(),
      namePinyin: String.fromCharCode(65 + (i % 26)),
      coverKey: null,
      trackCount: 0,
      albumCount: 0,
    };
    artists.push(artist);
    artistsById.set(artist.id, artist);
  }

  const albumCount = Math.max(artistCount, Math.round(total / 14));
  const albums: Album[] = [];
  const albumsById = new Map<number, Album>();
  const albumsByArtist = new Map<number, number[]>();
  for (let i = 0; i < albumCount; i += 1) {
    const artist = artists[i % artistCount];
    const baseTitle = ALBUM_WORDS[i % ALBUM_WORDS.length];
    const title = i < ALBUM_WORDS.length ? baseTitle : `${baseTitle} · ${Math.floor(i / ALBUM_WORDS.length) + 1}`;
    const album: Album = {
      id: i + 1,
      title,
      titleSort: title.toLowerCase(),
      artistId: artist.id,
      artistName: artist.name,
      year: 1975 + Math.floor(random() * 50),
      genre: GENRES[i % GENRES.length],
      coverKey: null,
      trackCount: 0,
      durationMs: 0,
    };
    albums.push(album);
    albumsById.set(album.id, album);
    const list = albumsByArtist.get(artist.id);
    if (list === undefined) {
      albumsByArtist.set(artist.id, [album.id]);
    } else {
      list.push(album.id);
    }
    artist.albumCount += 1;
  }

  const tracks: Track[] = [];
  const tracksById = new Map<number, Track>();
  const tracksByAlbum = new Map<number, number[]>();
  const tracksByArtist = new Map<number, number[]>();
  const baseAddedAt = Date.UTC(2024, 0, 1);

  for (let i = 0; i < total; i += 1) {
    const album = albums[i % albumCount];
    const artist = artistsById.get(album.artistId) ?? artists[0];
    const titleBase = TITLE_WORDS_A[(i * 7) % TITLE_WORDS_A.length];
    const title = i < TITLE_WORDS_A.length ? titleBase : `${titleBase} (${Math.floor(i / TITLE_WORDS_A.length) + 1})`;
    const format = FORMATS[i % FORMATS.length];
    const trackNo = (i % 12) + 1;
    const track: Track = {
      id: i + 1,
      path: `D:\\Music\\${artist.name}\\${album.title}\\${String(trackNo).padStart(2, '0')} ${title}.${format}`,
      title,
      titleSort: title.toLowerCase(),
      artistId: artist.id,
      artistName: artist.name,
      albumId: album.id,
      albumTitle: album.title,
      genre: album.genre,
      year: album.year,
      trackNo,
      discNo: 1,
      durationMs: 120_000 + Math.floor(random() * 300_000),
      bitrate: format === 'flac' || format === 'wav' ? 1_000_000 : 320_000,
      sampleRate: format === 'flac' ? 96_000 : 44_100,
      channels: 2,
      format,
      coverKey: null,
      favorite: random() < 0.06,
      playCount: random() < 0.35 ? Math.floor(random() * 40) : 0,
      status: 0,
    };
    tracks.push(track);
    tracksById.set(track.id, track);

    const byAlbum = tracksByAlbum.get(album.id);
    if (byAlbum === undefined) {
      tracksByAlbum.set(album.id, [track.id]);
    } else {
      byAlbum.push(track.id);
    }
    const byArtist = tracksByArtist.get(artist.id);
    if (byArtist === undefined) {
      tracksByArtist.set(artist.id, [track.id]);
    } else {
      byArtist.push(track.id);
    }

    album.trackCount += 1;
    album.durationMs += track.durationMs;
    artist.trackCount += 1;
    void baseAddedAt;
  }

  return {
    tracks,
    albums,
    artists,
    tracksById,
    albumsById,
    artistsById,
    albumsByArtist,
    tracksByAlbum,
    tracksByArtist,
  };
}

function library(): MockLibrary {
  if (libraryCache === null) {
    libraryCache = buildLibrary();
  }
  return libraryCache;
}

/* ===================== 排序与 keyset 游标 ===================== */

function pad(value: number, width: number): string {
  const negative = value < 0;
  const text = Math.abs(Math.round(value)).toString();
  const padded = text.padStart(width, '0');
  return negative ? `-${padded}` : padded;
}

/** 取某排序键对应的字符串 sortKey（保证字典序 = 数值序）。 */
function sortKeyOf(track: Track, sort: ViewSpec['sort']): string {
  switch (sort) {
    case 'artist':
      return track.artistName.toLowerCase();
    case 'album':
      return track.albumTitle.toLowerCase();
    case 'duration':
      return pad(track.durationMs, 12);
    case 'addedAt':
      return pad(track.id, 12);
    case 'playCount':
      return pad(track.playCount, 10);
    case 'year':
      return pad(track.year ?? 0, 6);
    case 'trackNo':
      return pad(track.trackNo ?? 0, 6);
    case 'title':
    default:
      return track.titleSort;
  }
}

function albumSortKeyOf(album: Album, sort: ViewSpec['sort']): string {
  switch (sort) {
    case 'artist':
      return album.artistName.toLowerCase();
    case 'year':
      return pad(album.year ?? 0, 6);
    case 'duration':
      return pad(album.durationMs, 12);
    case 'addedAt':
      return pad(album.id, 12);
    default:
      return album.titleSort;
  }
}

function artistSortKeyOf(artist: Artist, sort: ViewSpec['sort']): string {
  switch (sort) {
    case 'addedAt':
      return pad(artist.id, 12);
    default:
      return artist.nameSort;
  }
}

interface SortableRow {
  sortKey: string;
  id: number;
}

function compareRows(a: SortableRow, b: SortableRow, desc: boolean): number {
  if (a.sortKey !== b.sortKey) {
    const result = a.sortKey < b.sortKey ? -1 : 1;
    return desc ? -result : result;
  }
  if (a.id !== b.id) {
    const result = a.id < b.id ? -1 : 1;
    return desc ? -result : result;
  }
  return 0;
}

/** 在已排序数组中用 keyset 游标二分定位起始下标（禁止 OFFSET）。 */
function locateStart<T extends SortableRow>(
  rows: T[],
  cursor: Cursor | null,
  desc: boolean,
): number {
  if (cursor === null) {
    return 0;
  }
  const target: SortableRow = { sortKey: cursor.sortKey, id: cursor.id };
  let low = 0;
  let high = rows.length;
  while (low < high) {
    const mid = (low + high) >> 1;
    if (compareRows(rows[mid], target, desc) <= 0) {
      low = mid + 1;
    } else {
      high = mid;
    }
  }
  return low;
}

function pageOf<T extends SortableRow>(rows: T[], cursor: Cursor | null, limit: number, desc: boolean): Page<T> {
  const start = locateStart(rows, cursor, desc);
  const slice = rows.slice(start, start + Math.max(1, limit));
  const hasMore = start + slice.length < rows.length;
  const last = slice.length > 0 ? slice[slice.length - 1] : null;
  return {
    total: rows.length,
    nextCursor: hasMore && last !== null ? { sortKey: last.sortKey, id: last.id } : null,
    rows: slice,
  };
}

/* ===================== 服务端视图（mock） ===================== */

interface MockView {
  id: number;
  spec: ViewSpec;
  trackRows: SortableRow[] | null;
  albumRows: SortableRow[] | null;
  artistRows: SortableRow[] | null;
}

const views = new Map<number, MockView>();
let nextViewId = 1;

function playlistTracks(playlistId: number): number[] {
  const lib = library();
  const ids: number[] = [];
  const step = 37;
  for (let i = playlistId * 3; ids.length < 40 && i < lib.tracks.length; i += step) {
    ids.push(lib.tracks[i].id);
  }
  return ids;
}

function tracksOfView(spec: ViewSpec): Track[] {
  const lib = library();
  switch (spec.kind) {
    case 'favorites':
      return lib.tracks.filter((t) => t.favorite);
    case 'history':
      return lib.tracks.filter((t) => t.playCount > 0);
    case 'albumDetail': {
      const ids = lib.tracksByAlbum.get(spec.ownerId ?? -1) ?? [];
      return ids.map((id) => lib.tracksById.get(id)).filter((t): t is Track => t !== undefined);
    }
    case 'artistDetail': {
      const ids = lib.tracksByArtist.get(spec.ownerId ?? -1) ?? [];
      return ids.map((id) => lib.tracksById.get(id)).filter((t): t is Track => t !== undefined);
    }
    case 'playlistDetail':
      return playlistTracks(spec.ownerId ?? -1)
        .map((id) => lib.tracksById.get(id))
        .filter((t): t is Track => t !== undefined);
    case 'songs':
    case 'albums':
    case 'artists':
    default:
      return spec.onlyMissing ? lib.tracks.filter((t) => t.status !== 0) : lib.tracks.slice();
  }
}

function sortedTrackRows(view: MockView): SortableRow[] {
  if (view.trackRows === null) {
    const rows = tracksOfView(view.spec).map((track) => ({
      sortKey: sortKeyOf(track, view.spec.sort),
      id: track.id,
    }));
    rows.sort((a, b) => compareRows(a, b, view.spec.desc));
    view.trackRows = rows;
  }
  return view.trackRows;
}

function sortedAlbumRows(view: MockView): SortableRow[] {
  if (view.albumRows === null) {
    const lib = library();
    const source =
      view.spec.kind === 'artistDetail'
        ? (lib.albumsByArtist.get(view.spec.ownerId ?? -1) ?? []).map(
            (id) => lib.albumsById.get(id),
          )
        : lib.albums.slice();
    const rows = source
      .filter((album): album is Album => album !== undefined)
      .map((album) => ({ sortKey: albumSortKeyOf(album, view.spec.sort), id: album.id }));
    rows.sort((a, b) => compareRows(a, b, view.spec.desc));
    view.albumRows = rows;
  }
  return view.albumRows;
}

function sortedArtistRows(view: MockView): SortableRow[] {
  if (view.artistRows === null) {
    const rows = library().artists.map((artist) => ({
      sortKey: artistSortKeyOf(artist, view.spec.sort),
      id: artist.id,
    }));
    rows.sort((a, b) => compareRows(a, b, view.spec.desc));
    view.artistRows = rows;
  }
  return view.artistRows;
}

function requireView(viewId: number): MockView {
  const view = views.get(viewId);
  if (view === undefined) {
    throw new IpcError('not_found', `视图 ${viewId} 不存在或已过期`);
  }
  return view;
}

/* ===================== 歌单（mock） ===================== */

const playlists: Playlist[] = [
  { id: 1, name: '通勤', description: '地铁上的陪伴', coverKey: null, trackCount: 40, durationMs: 0, sortOrder: 0 },
  { id: 2, name: '专注', description: '写代码时听', coverKey: null, trackCount: 40, durationMs: 0, sortOrder: 1 },
  { id: 3, name: '深夜', description: '一个人的时候', coverKey: null, trackCount: 40, durationMs: 0, sortOrder: 2 },
];
let nextPlaylistId = 4;

function refreshPlaylistCounts(): void {
  for (const playlist of playlists) {
    const ids = playlistTracks(playlist.id);
    playlist.trackCount = ids.length;
    playlist.durationMs = ids.reduce(
      (sum, id) => sum + (library().tracksById.get(id)?.durationMs ?? 0),
      0,
    );
  }
}
refreshPlaylistCounts();

/* ===================== 播放引擎（mock） ===================== */

interface MockPlaybackState {
  snapshot: PlaybackSnapshot;
  queue: number[];
  eq: EqConfig;
  deviceId: string | null;
  manualLyrics: Map<number, { text: string; offsetMs: number }>;
}

const playback: MockPlaybackState = {
  snapshot: {
    trackId: null,
    positionMs: 0,
    durationMs: 0,
    playing: false,
    volume: 0.8,
    muted: false,
    mode: 'sequence',
    queueLen: 0,
    queueCursor: 0,
    tempo: 1,
    eqEnabled: false,
    normalize: false,
  },
  queue: [],
  eq: { enabled: false, preset: 'flat', bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  deviceId: null,
  manualLyrics: new Map(),
};

let positionTimer: ReturnType<typeof setInterval> | null = null;
const POSITION_INTERVAL_MS = 250;

function emitState(): void {
  emit('playback://state', { ...playback.snapshot });
}

function stopPositionTimer(): void {
  if (positionTimer !== null) {
    clearInterval(positionTimer);
    positionTimer = null;
  }
}

function startPositionTimer(): void {
  if (positionTimer !== null) {
    return;
  }
  positionTimer = setInterval(() => {
    const snap = playback.snapshot;
    if (!snap.playing || snap.trackId === null) {
      stopPositionTimer();
      return;
    }
    snap.positionMs = Math.min(
      snap.durationMs,
      snap.positionMs + POSITION_INTERVAL_MS * snap.tempo,
    );
    if (snap.positionMs >= snap.durationMs) {
      const endedId = snap.trackId;
      emit('playback://ended', { trackId: endedId });
      advance(1);
      return;
    }
    emit('playback://position', { positionMs: snap.positionMs });
  }, POSITION_INTERVAL_MS);
}

function loadTrack(trackId: number, startMs = 0): void {
  const track = library().tracksById.get(trackId);
  const snap = playback.snapshot;
  snap.trackId = trackId;
  snap.durationMs = track?.durationMs ?? 0;
  snap.positionMs = startMs;
  emitState();
}

function advance(step: 1 | -1): void {
  const snap = playback.snapshot;
  if (playback.queue.length === 0) {
    snap.playing = false;
    stopPositionTimer();
    emitState();
    return;
  }
  let cursor = snap.queueCursor;
  if (snap.mode === 'shuffle') {
    cursor = Math.floor(Math.random() * playback.queue.length);
  } else if (snap.mode === 'loopone' && step === 1) {
    loadTrack(playback.queue[cursor], 0);
    snap.playing = true;
    startPositionTimer();
    return;
  } else {
    cursor = (cursor + step + playback.queue.length) % playback.queue.length;
  }
  snap.queueCursor = cursor;
  loadTrack(playback.queue[cursor], 0);
  snap.playing = true;
  startPositionTimer();
  emitState();
}

function setQueueInternal(ids: number[], startIndex: number): void {
  playback.queue = ids.slice();
  const snap = playback.snapshot;
  snap.queueLen = playback.queue.length;
  snap.queueCursor = Math.min(Math.max(0, startIndex), Math.max(0, playback.queue.length - 1));
}

/* ===================== 扫描（mock） ===================== */

let scanTimer: ReturnType<typeof setInterval> | null = null;
let scanIdCounter = 1;

const scanState: ScanProgress = {
  scanId: 0,
  phase: 0,
  discovered: 0,
  processed: 0,
  added: 0,
  updated: 0,
  removed: 0,
  failed: 0,
  elapsedMs: 0,
  currentPath: '',
};

function startMockScan(): number {
  if (scanTimer !== null) {
    throw new IpcError('scan_in_progress', '扫描进行中');
  }
  const scanId = scanIdCounter;
  scanIdCounter += 1;
  const total = library().tracks.length;
  Object.assign(scanState, {
    scanId,
    phase: 1,
    discovered: 0,
    processed: 0,
    added: 0,
    updated: 0,
    removed: 0,
    failed: 0,
    elapsedMs: 0,
    currentPath: '',
  });

  scanTimer = setInterval(() => {
    scanState.elapsedMs += 100;
    scanState.discovered = Math.min(total, scanState.discovered + Math.ceil(total / 25));
    if (scanState.phase === 1 && scanState.discovered >= total) {
      scanState.phase = 3;
    }
    if (scanState.phase >= 3) {
      scanState.processed = Math.min(total, scanState.processed + Math.ceil(total / 20));
      scanState.added = scanState.processed;
    }
    const sample = library().tracks[scanState.processed % library().tracks.length];
    scanState.currentPath = sample?.path ?? '';
    emit('scan://progress', { ...scanState });
    if (scanState.processed >= total) {
      scanState.phase = 6;
      stopMockScan();
      emit('scan://progress', { ...scanState });
      emit('scan://finished', { ...scanState });
      emit('library://changed', { added: [], updated: [], removed: [] });
    }
  }, 100);

  return scanId;
}

function stopMockScan(): void {
  if (scanTimer !== null) {
    clearInterval(scanTimer);
    scanTimer = null;
  }
}

/* ===================== 设置（mock） ===================== */

const settingsStore: Record<string, unknown> = {
  theme: 'dark',
  closeBehavior: 'tray',
  autostart: false,
  minimizeToTray: true,
  scanOnStartup: false,
  watchFolders: true,
  resumeOnStartup: true,
  volume: 0.8,
  muted: false,
  playMode: 'sequence',
  normalize: false,
  tempo: 1,
  eq: { enabled: false, preset: 'flat', bands: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0] },
  outputDevice: null,
  supportedExtensions: ['mp3', 'flac', 'wav', 'ogg', 'm4a'],
  fontSize: 14,
  coverRadius: 4,
  language: 'zh-CN',
};

const shortcutBindings: ShortcutBinding[] = [
  { action: 'playPause', accelerator: 'Space', defaultAccelerator: 'Space', description: '播放 / 暂停', global: false },
  { action: 'seekBackward', accelerator: 'Left', defaultAccelerator: 'Left', description: '快退 5 秒', global: false },
  { action: 'seekForward', accelerator: 'Right', defaultAccelerator: 'Right', description: '快进 5 秒', global: false },
  { action: 'previous', accelerator: 'Ctrl+Left', defaultAccelerator: 'Ctrl+Left', description: '上一首', global: false },
  { action: 'next', accelerator: 'Ctrl+Right', defaultAccelerator: 'Ctrl+Right', description: '下一首', global: false },
  { action: 'volumeUp', accelerator: 'Up', defaultAccelerator: 'Up', description: '音量 +5%', global: false },
  { action: 'volumeDown', accelerator: 'Down', defaultAccelerator: 'Down', description: '音量 -5%', global: false },
  { action: 'mute', accelerator: 'M', defaultAccelerator: 'M', description: '静音', global: false },
  { action: 'focusSearch', accelerator: 'Ctrl+F', defaultAccelerator: 'Ctrl+F', description: '聚焦搜索框', global: false },
  { action: 'toggleLyrics', accelerator: 'Ctrl+L', defaultAccelerator: 'Ctrl+L', description: '打开 / 关闭歌词面板', global: false },
  { action: 'toggleQueue', accelerator: 'Ctrl+Q', defaultAccelerator: 'Ctrl+Q', description: '打开 / 关闭队列', global: false },
  { action: 'newPlaylist', accelerator: 'Ctrl+N', defaultAccelerator: 'Ctrl+N', description: '新建歌单', global: false },
  { action: 'fullscreen', accelerator: 'F11', defaultAccelerator: 'F11', description: '全屏', global: false },
  { action: 'escape', accelerator: 'Escape', defaultAccelerator: 'Escape', description: '关闭弹层 / 退出全屏', global: false },
];

const sourceFolders: SourceFolder[] = [
  {
    id: 1,
    path: 'D:\\Music',
    enabled: true,
    addedAt: Date.UTC(2026, 0, 1),
    lastScanAt: Date.UTC(2026, 11, 18),
    trackCount: mockTrackCount(),
  },
];

/* ===================== 歌词（mock） ===================== */

function mockLyrics(track: Track): LyricsPayload {
  const manual = playback.manualLyrics.get(track.id);
  if (manual !== undefined) {
    return { source: 'manual', text: manual.text, offsetMs: manual.offsetMs, lrcPath: null };
  }
  const lines: string[] = [];
  const stepMs = Math.max(2000, Math.floor(track.durationMs / 24));
  for (let i = 0; i < 24; i += 1) {
    const ms = i * stepMs;
    const mm = String(Math.floor(ms / 60000)).padStart(2, '0');
    const ss = String(Math.floor((ms % 60000) / 1000)).padStart(2, '0');
    const xx = String(Math.floor((ms % 1000) / 10)).padStart(2, '0');
    const text = i === 0 ? track.title : `${track.title} · 第 ${i + 1} 行`;
    lines.push(`[${mm}:${ss}.${xx}]${text}`);
  }
  return {
    source: 'lrc',
    text: lines.join('\n'),
    offsetMs: 0,
    lrcPath: track.path.replace(/\.[^.]+$/, '.lrc'),
  };
}

/* ===================== 命令分发 ===================== */

function delay(ms: number): Promise<void> {
  return new Promise((resolve) => {
    setTimeout(resolve, ms);
  });
}

type AnyArgs = Record<string, unknown>;

function argsOf<A>(args: unknown): A {
  return (args ?? {}) as A;
}

/**
 * mock 命令实现表。未实现的命令抛 `not_found`，与真实后端「命令不存在」的行为一致。
 */
const handlers: Record<string, (args: AnyArgs) => unknown> = {
  /* ---------- 库管理 ---------- */
  get_app_info: (): AppInfo => ({
    version: '0.1.0',
    dataDir: 'C:\\Users\\Demo\\AppData\\Roaming\\LocalMusicPlayer',
    logDir: 'C:\\Users\\Demo\\AppData\\Roaming\\LocalMusicPlayer\\logs',
    coverDir: 'C:\\Users\\Demo\\AppData\\Roaming\\LocalMusicPlayer\\covers',
    exePath: 'C:\\Program Files\\LocalMusicPlayer\\LocalMusicPlayer.exe',
    portable: false,
    dbSizeBytes: 48 * 1024 * 1024,
  }),
  list_source_folders: (): SourceFolder[] => sourceFolders.slice(),
  add_source_folders: (raw): AddFoldersResult => {
    const { paths } = argsOf<{ paths: string[] }>(raw);
    const added: SourceFolder[] = [];
    const skipped: string[] = [];
    for (const path of paths) {
      if (sourceFolders.some((f) => f.path.toLowerCase() === path.toLowerCase())) {
        skipped.push(path);
        continue;
      }
      const folder: SourceFolder = {
        id: sourceFolders.length + 1,
        path,
        enabled: true,
        addedAt: Date.now(),
        lastScanAt: null,
        trackCount: 0,
      };
      sourceFolders.push(folder);
      added.push(folder);
    }
    return { added, skipped, scanId: added.length > 0 ? startMockScan() : null };
  },
  remove_source_folder: (raw): void => {
    const { id } = argsOf<{ id: number }>(raw);
    const index = sourceFolders.findIndex((f) => f.id === id);
    if (index >= 0) {
      sourceFolders.splice(index, 1);
    }
  },
  start_scan: (): number => startMockScan(),
  cancel_scan: (): void => {
    stopMockScan();
  },
  get_scan_progress: (): ScanProgress => ({ ...scanState }),
  open_view: (raw): number => {
    const { spec } = argsOf<{ spec: ViewSpec }>(raw);
    const id = nextViewId;
    nextViewId += 1;
    views.set(id, { id, spec, trackRows: null, albumRows: null, artistRows: null });
    return id;
  },
  close_view: (raw): void => {
    const { viewId } = argsOf<{ viewId: number }>(raw);
    views.delete(viewId);
  },
  view_count: (raw): number => {
    const { viewId } = argsOf<{ viewId: number }>(raw);
    const view = requireView(viewId);
    if (view.spec.kind === 'albums') {
      return sortedAlbumRows(view).length;
    }
    if (view.spec.kind === 'artists') {
      return sortedArtistRows(view).length;
    }
    return sortedTrackRows(view).length;
  },
  query_view: (raw): Page<Track> => {
    const { viewId, cursor, limit } = argsOf<{
      viewId: number;
      cursor: Cursor | null;
      limit: number;
    }>(raw);
    const view = requireView(viewId);
    const rows = sortedTrackRows(view);
    const page = pageOf(rows, cursor, limit, view.spec.desc);
    const lib = library();
    return {
      total: page.total,
      nextCursor: page.nextCursor,
      rows: page.rows
        .map((row) => lib.tracksById.get(row.id))
        .filter((t): t is Track => t !== undefined),
    };
  },
  query_view_albums: (raw): Page<Album> => {
    const { viewId, cursor, limit } = argsOf<{
      viewId: number;
      cursor: Cursor | null;
      limit: number;
    }>(raw);
    const view = requireView(viewId);
    const page = pageOf(sortedAlbumRows(view), cursor, limit, view.spec.desc);
    const lib = library();
    return {
      total: page.total,
      nextCursor: page.nextCursor,
      rows: page.rows
        .map((row) => lib.albumsById.get(row.id))
        .filter((a): a is Album => a !== undefined),
    };
  },
  query_view_artists: (raw): Page<Artist> => {
    const { viewId, cursor, limit } = argsOf<{
      viewId: number;
      cursor: Cursor | null;
      limit: number;
    }>(raw);
    const view = requireView(viewId);
    const page = pageOf(sortedArtistRows(view), cursor, limit, view.spec.desc);
    const lib = library();
    return {
      total: page.total,
      nextCursor: page.nextCursor,
      rows: page.rows
        .map((row) => lib.artistsById.get(row.id))
        .filter((a): a is Artist => a !== undefined),
    };
  },
  get_tracks: (raw): Track[] => {
    const { ids } = argsOf<{ ids: number[] }>(raw);
    const lib = library();
    return ids
      .map((id) => lib.tracksById.get(id))
      .filter((t): t is Track => t !== undefined);
  },
  get_album: (raw): AlbumDetail => {
    const { id } = argsOf<{ id: number }>(raw);
    const lib = library();
    const album = lib.albumsById.get(id);
    if (album === undefined) {
      throw new IpcError('not_found', `专辑 ${id} 不存在`);
    }
    const viewId = nextViewId;
    nextViewId += 1;
    const spec: ViewSpec = {
      kind: 'albumDetail',
      ownerId: id,
      sort: 'trackNo',
      desc: false,
      onlyMissing: false,
    };
    views.set(viewId, { id: viewId, spec, trackRows: null, albumRows: null, artistRows: null });
    const trackIds = lib.tracksByAlbum.get(id) ?? [];
    return {
      album,
      viewId,
      total: trackIds.length,
      tracks: trackIds
        .slice(0, 200)
        .map((trackId) => lib.tracksById.get(trackId))
        .filter((t): t is Track => t !== undefined),
    };
  },
  get_artist: (raw): ArtistDetail => {
    const { id } = argsOf<{ id: number }>(raw);
    const lib = library();
    const artist = lib.artistsById.get(id);
    if (artist === undefined) {
      throw new IpcError('not_found', `艺术家 ${id} 不存在`);
    }
    const viewId = nextViewId;
    nextViewId += 1;
    const spec: ViewSpec = {
      kind: 'artistDetail',
      ownerId: id,
      sort: 'title',
      desc: false,
      onlyMissing: false,
    };
    views.set(viewId, { id: viewId, spec, trackRows: null, albumRows: null, artistRows: null });
    const trackIds = lib.tracksByArtist.get(id) ?? [];
    const albumIds = lib.albumsByArtist.get(id) ?? [];
    return {
      artist,
      albums: albumIds
        .map((albumId) => lib.albumsById.get(albumId))
        .filter((a): a is Album => a !== undefined),
      viewId,
      total: trackIds.length,
      tracks: trackIds
        .slice(0, 200)
        .map((trackId) => lib.tracksById.get(trackId))
        .filter((t): t is Track => t !== undefined),
    };
  },
  set_favorite: (raw): void => {
    const { trackId, favorite } = argsOf<{ trackId: number; favorite: boolean }>(raw);
    const track = library().tracksById.get(trackId);
    if (track === undefined) {
      throw new IpcError('not_found', `曲目 ${trackId} 不存在`);
    }
    track.favorite = favorite;
    for (const view of views.values()) {
      view.trackRows = null;
      view.albumRows = null;
    }
    emit('library://changed', { added: [], updated: [trackId], removed: [] });
  },
  set_rating: (): void => {
    /* mock 不持久化评分 */
  },
  update_track_tags: (raw): Track => {
    const { trackId, patch } = argsOf<{ trackId: number; patch: TagPatch }>(raw);
    const track = library().tracksById.get(trackId);
    if (track === undefined) {
      throw new IpcError('not_found', `曲目 ${trackId} 不存在`);
    }
    applyPatch(track, patch);
    emit('library://changed', { added: [], updated: [trackId], removed: [] });
    return track;
  },
  batch_update_tags: (raw): number => {
    const { trackIds, patch } = argsOf<{ trackIds: number[]; patch: TagPatch }>(raw);
    const lib = library();
    let updated = 0;
    for (const id of trackIds) {
      const track = lib.tracksById.get(id);
      if (track !== undefined) {
        applyPatch(track, patch);
        updated += 1;
      }
    }
    emit('library://changed', { added: [], updated: trackIds, removed: [] });
    return updated;
  },
  rebuild_search_index: (): void => {
    /* mock 无索引 */
  },
  find_duplicates: (): DuplicateGroup[] => {
    const groups = new Map<string, Track[]>();
    for (const track of library().tracks) {
      const key = `${track.title}|${track.artistName}`;
      const list = groups.get(key);
      if (list === undefined) {
        groups.set(key, [track]);
      } else {
        list.push(track);
      }
    }
    const result: DuplicateGroup[] = [];
    for (const [signature, tracks] of groups) {
      if (tracks.length > 1) {
        result.push({
          signature,
          reason: 'tag',
          trackIds: tracks.map((t) => t.id),
          tracks,
        });
      }
      if (result.length >= 20) {
        break;
      }
    }
    return result;
  },
  mark_missing_files: (): number => 0,
  purge_missing_files: (): number => 0,
  get_lyrics: (raw): LyricsPayload | null => {
    const { trackId } = argsOf<{ trackId: number }>(raw);
    const track = library().tracksById.get(trackId);
    if (track === undefined) {
      return null;
    }
    return mockLyrics(track);
  },
  save_manual_lyrics: (raw): void => {
    const { trackId, text, offsetMs } = argsOf<{
      trackId: number;
      text: string;
      offsetMs: number;
    }>(raw);
    playback.manualLyrics.set(trackId, { text, offsetMs });
  },
  reveal_in_explorer: (): void => {
    /* mock 无资源管理器 */
  },

  /* ---------- 播放 ---------- */
  play_track: (raw): void => {
    const { trackId, queueIds, startIndex } = argsOf<{
      trackId: number;
      queueIds?: number[] | null;
      startIndex?: number | null;
    }>(raw);
    if (Array.isArray(queueIds) && queueIds.length > 0) {
      const index = queueIds.indexOf(trackId);
      setQueueInternal(queueIds, startIndex ?? (index >= 0 ? index : 0));
    } else if (playback.queue.length === 0) {
      setQueueInternal([trackId], 0);
    } else {
      const index = playback.queue.indexOf(trackId);
      if (index >= 0) {
        playback.snapshot.queueCursor = index;
      } else {
        setQueueInternal([trackId], 0);
      }
    }
    loadTrack(trackId, 0);
    playback.snapshot.playing = true;
    startPositionTimer();
    emitState();
  },
  play_pause: (): void => {
    const snap = playback.snapshot;
    if (snap.trackId === null) {
      return;
    }
    snap.playing = !snap.playing;
    if (snap.playing) {
      startPositionTimer();
    } else {
      stopPositionTimer();
    }
    emitState();
  },
  pause: (): void => {
    playback.snapshot.playing = false;
    stopPositionTimer();
    emitState();
  },
  resume: (): void => {
    playback.snapshot.playing = true;
    startPositionTimer();
    emitState();
  },
  stop: (): void => {
    playback.snapshot.playing = false;
    playback.snapshot.positionMs = 0;
    stopPositionTimer();
    emitState();
  },
  playback_seek: (raw): void => {
    const { positionMs } = argsOf<{ positionMs: number }>(raw);
    const snap = playback.snapshot;
    snap.positionMs = Math.min(snap.durationMs, Math.max(0, positionMs));
    emit('playback://position', { positionMs: snap.positionMs });
    emitState();
  },
  playback_next: (): void => {
    advance(1);
  },
  playback_prev: (): void => {
    advance(-1);
  },
  set_volume: (raw): void => {
    const { volume } = argsOf<{ volume: number }>(raw);
    playback.snapshot.volume = Math.min(1, Math.max(0, volume));
    settingsStore.volume = playback.snapshot.volume;
    emitState();
  },
  set_muted: (raw): void => {
    const { muted } = argsOf<{ muted: boolean }>(raw);
    playback.snapshot.muted = muted;
    settingsStore.muted = muted;
    emitState();
  },
  set_play_mode: (raw): void => {
    const { mode } = argsOf<{ mode: PlayMode }>(raw);
    playback.snapshot.mode = mode;
    settingsStore.playMode = mode;
    emitState();
  },
  get_playback_snapshot: (): PlaybackSnapshot => ({ ...playback.snapshot }),
  set_queue: (raw): void => {
    const { trackIds, startIndex } = argsOf<{ trackIds: number[]; startIndex: number }>(raw);
    setQueueInternal(trackIds, startIndex);
    if (trackIds.length > 0) {
      loadTrack(trackIds[playback.snapshot.queueCursor], 0);
    }
    emitState();
  },
  enqueue_next: (raw): void => {
    const { trackIds } = argsOf<{ trackIds: number[] }>(raw);
    const at = playback.snapshot.queueCursor + 1;
    playback.queue.splice(at, 0, ...trackIds);
    playback.snapshot.queueLen = playback.queue.length;
    emitState();
  },
  append_queue: (raw): void => {
    const { trackIds } = argsOf<{ trackIds: number[] }>(raw);
    playback.queue.push(...trackIds);
    playback.snapshot.queueLen = playback.queue.length;
    emitState();
  },
  remove_from_queue: (raw): void => {
    const { position } = argsOf<{ position: number }>(raw);
    if (position < 0 || position >= playback.queue.length) {
      return;
    }
    playback.queue.splice(position, 1);
    const snap = playback.snapshot;
    snap.queueLen = playback.queue.length;
    if (position < snap.queueCursor) {
      snap.queueCursor -= 1;
    } else if (snap.queueCursor >= playback.queue.length) {
      snap.queueCursor = Math.max(0, playback.queue.length - 1);
    }
    emitState();
  },
  move_queue_item: (raw): void => {
    const { from, to } = argsOf<{ from: number; to: number }>(raw);
    if (
      from < 0 ||
      from >= playback.queue.length ||
      to < 0 ||
      to >= playback.queue.length ||
      from === to
    ) {
      return;
    }
    const [moved] = playback.queue.splice(from, 1);
    playback.queue.splice(to, 0, moved);
    emitState();
  },
  clear_queue: (): void => {
    playback.queue = [];
    const snap = playback.snapshot;
    snap.queueLen = 0;
    snap.queueCursor = 0;
    snap.trackId = null;
    snap.playing = false;
    snap.positionMs = 0;
    snap.durationMs = 0;
    stopPositionTimer();
    emitState();
  },
  get_queue: (): QueuePayload => {
    const lib = library();
    const ids = playback.queue.slice(0, 500);
    return {
      trackIds: ids,
      tracks: ids
        .map((id) => lib.tracksById.get(id))
        .filter((t): t is Track => t !== undefined),
      cursor: playback.snapshot.queueCursor,
      total: playback.queue.length,
      offset: 0,
      mode: playback.snapshot.mode,
    };
  },
  set_equalizer: (raw): void => {
    const { config } = argsOf<{ config: EqConfig }>(raw);
    playback.eq = config;
    playback.snapshot.eqEnabled = config.enabled;
    settingsStore.eq = config;
    emitState();
  },
  set_tempo: (raw): void => {
    const { tempo } = argsOf<{ tempo: number }>(raw);
    playback.snapshot.tempo = Math.min(2, Math.max(0.5, tempo));
    settingsStore.tempo = playback.snapshot.tempo;
    emitState();
  },
  set_normalize: (raw): void => {
    const { enabled } = argsOf<{ enabled: boolean }>(raw);
    playback.snapshot.normalize = enabled;
    settingsStore.normalize = enabled;
    emitState();
  },
  list_audio_devices: (): DeviceInfo[] => [
    { id: 'default', name: '扬声器（Realtek High Definition Audio）', isDefault: true },
    { id: 'usb-dac', name: 'USB DAC（模拟输出）', isDefault: false },
  ],
  set_audio_device: (raw): void => {
    const { deviceId } = argsOf<{ deviceId: string | null }>(raw);
    playback.deviceId = deviceId;
    settingsStore.outputDevice = deviceId;
  },
  get_play_history: (raw): Track[] => {
    const { limit } = argsOf<{ limit: number }>(raw);
    return library()
      .tracks.filter((t) => t.playCount > 0)
      .sort((a, b) => b.playCount - a.playCount)
      .slice(0, Math.max(1, limit));
  },
  clear_play_history: (): void => {
    for (const track of library().tracks) {
      track.playCount = 0;
    }
  },

  /* ---------- 歌单 ---------- */
  list_playlists: (): Playlist[] => playlists.slice(),
  create_playlist: (raw): Playlist => {
    const { name, description } = argsOf<{ name: string; description: string }>(raw);
    const playlist: Playlist = {
      id: nextPlaylistId,
      name,
      description,
      coverKey: null,
      trackCount: 0,
      durationMs: 0,
      sortOrder: playlists.length,
    };
    nextPlaylistId += 1;
    playlists.push(playlist);
    return playlist;
  },
  rename_playlist: (raw): void => {
    const { id, name, description } = argsOf<{
      id: number;
      name: string;
      description: string;
    }>(raw);
    const playlist = playlists.find((p) => p.id === id);
    if (playlist === undefined) {
      throw new IpcError('not_found', `歌单 ${id} 不存在`);
    }
    playlist.name = name;
    playlist.description = description;
  },
  delete_playlist: (raw): void => {
    const { id } = argsOf<{ id: number }>(raw);
    const index = playlists.findIndex((p) => p.id === id);
    if (index >= 0) {
      playlists.splice(index, 1);
    }
  },
  add_tracks_to_playlist: (raw): number => {
    const { trackIds } = argsOf<{ id: number; trackIds: number[] }>(raw);
    refreshPlaylistCounts();
    return trackIds.length;
  },
  remove_track_from_playlist: (): void => {
    refreshPlaylistCounts();
  },
  reorder_playlist_track: (): void => {
    /* mock 不改顺序 */
  },
  export_playlist_m3u: (): void => {
    /* mock 无文件系统 */
  },
  import_playlist_m3u: (raw): Playlist => {
    const { name } = argsOf<{ path: string; name?: string | null }>(raw);
    const playlist: Playlist = {
      id: nextPlaylistId,
      name: name ?? '导入的歌单',
      description: '从 M3U 导入',
      coverKey: null,
      trackCount: 0,
      durationMs: 0,
      sortOrder: playlists.length,
    };
    nextPlaylistId += 1;
    playlists.push(playlist);
    return playlist;
  },

  /* ---------- 搜索 ---------- */
  search: (raw): SearchResult => {
    const { query, limit } = argsOf<{ query: string; limit: number; seq: number }>(raw);
    const started = performance.now();
    const needle = query.trim().toLowerCase();
    const lib = library();
    if (needle.length === 0) {
      return {
        tracks: [],
        artists: [],
        albums: [],
        playlists: [],
        totalTracks: 0,
        elapsedMs: 0,
      };
    }
    const cap = Math.max(1, Math.min(200, limit));
    const tracks = lib.tracks
      .filter(
        (t) =>
          t.title.toLowerCase().includes(needle) ||
          t.artistName.toLowerCase().includes(needle) ||
          t.albumTitle.toLowerCase().includes(needle),
      )
      .slice(0, cap);
    return {
      tracks,
      artists: lib.artists
        .filter((a) => a.name.toLowerCase().includes(needle))
        .slice(0, 5),
      albums: lib.albums
        .filter((a) => a.title.toLowerCase().includes(needle))
        .slice(0, 5),
      playlists: playlists.filter((p) => p.name.toLowerCase().includes(needle)).slice(0, 5),
      totalTracks: tracks.length,
      elapsedMs: Math.max(1, Math.round(performance.now() - started)),
    };
  },

  /* ---------- 设置 ---------- */
  get_settings: (): Record<string, unknown> => ({ ...settingsStore }),
  set_setting: (raw): void => {
    const { key, value } = argsOf<{ key: string; value: unknown }>(raw);
    settingsStore[key] = value;
    emit('settings://changed', { key, value });
  },
  set_theme: (raw): void => {
    const { theme } = argsOf<{ theme: string }>(raw);
    settingsStore.theme = theme;
    emit('settings://changed', { key: 'theme', value: theme });
  },
  get_shortcuts: (): ShortcutBinding[] => shortcutBindings.map((s) => ({ ...s })),
  set_shortcut: (raw): void => {
    const { action, accelerator } = argsOf<{ action: string; accelerator: string | null }>(raw);
    const binding = shortcutBindings.find((s) => s.action === action);
    if (binding !== undefined) {
      binding.accelerator = accelerator;
    }
  },
  set_autostart: (raw): void => {
    const { enabled } = argsOf<{ enabled: boolean }>(raw);
    settingsStore.autostart = enabled;
    emit('settings://changed', { key: 'autostart', value: enabled });
  },
  set_close_behavior: (raw): void => {
    const { behavior } = argsOf<{ behavior: string }>(raw);
    settingsStore.closeBehavior = behavior;
    emit('settings://changed', { key: 'closeBehavior', value: behavior });
  },

  /* ---------- 系统 ---------- */
  get_version: (): string => '0.1.0',
  open_path_externally: (): void => {
    /* mock 无系统调用 */
  },
  import_dropped_paths: (raw): ImportResult => {
    const { paths } = argsOf<{ paths: string[]; playlistId?: number | null }>(raw);
    return {
      imported: paths.length,
      failed: 0,
      trackIds: library().tracks.slice(0, Math.min(paths.length, 50)).map((t) => t.id),
      scanId: startMockScan(),
      failures: [],
    };
  },
  take_launch_files: (): string[] => [],
  set_mini_mode: (): void => {
    /* mock 不切窗口 */
  },
  set_fullscreen: (): void => {
    /* mock 不切窗口 */
  },
  quit_app: (): void => {
    /* mock 不退出 */
  },
  check_webview2: (): WebView2Status => ({
    installed: true,
    version: '131.0.2903.86',
    path: 'C:\\Program Files (x86)\\Microsoft\\EdgeWebView\\Application',
  }),
};

function applyPatch(track: Track, patch: TagPatch): void {
  if (typeof patch.title === 'string') {
    track.title = patch.title;
    track.titleSort = patch.title.toLowerCase();
  }
  if (typeof patch.artist === 'string') {
    track.artistName = patch.artist;
  }
  if (typeof patch.album === 'string') {
    track.albumTitle = patch.album;
  }
  if (typeof patch.genre === 'string') {
    track.genre = patch.genre;
  }
  if (typeof patch.year === 'number') {
    track.year = patch.year;
  }
  if (typeof patch.trackNo === 'number') {
    track.trackNo = patch.trackNo;
  }
  if (typeof patch.discNo === 'number') {
    track.discNo = patch.discNo;
  }
  for (const view of views.values()) {
    view.trackRows = null;
  }
}

/** mock 版的命令调用入口。 */
export async function mockInvoke<K extends CommandName>(
  command: K,
  args?: CommandArgsMap[K],
): Promise<CommandResultMap[K]> {
  const handler = handlers[command];
  if (handler === undefined) {
    throw new IpcError('not_found', `mock 未实现命令：${command}`);
  }
  // 轻微延迟，模拟真实 IPC 往返，便于暴露竞态
  await delay(8);
  return handler(argsOf<AnyArgs>(args)) as CommandResultMap[K];
}

/** 供调试面板显示：当前 mock 数据规模。 */
export function mockStats(): { tracks: number; albums: number; artists: number } {
  const lib = library();
  return { tracks: lib.tracks.length, albums: lib.albums.length, artists: lib.artists.length };
}

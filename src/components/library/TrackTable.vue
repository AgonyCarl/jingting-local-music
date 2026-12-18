<script setup lang="ts">
/**
 * 歌曲表格（列头排序、多选、键盘导航）。
 *
 * ## 性能要点（架构 §8「1 万行 ≥55FPS」）
 * - 虚拟滚动 `count` 来自服务端 `total`，前端只持有 ≤2000 行滑动窗口；
 * - 行组件用 `v-memo="[trackId, selected, playing, favorite]"` 包裹，
 *   依赖未变时完全跳过 diff（架构 §11.8）；
 * - 固定行高 44px + `contain: strict` + 无过渡动画；
 * - 滚动时只在 `range-change` 里登记窗口需求，不做同步计算；
 * - 多选集合用 `Set<number>`，行级 `selected` 为布尔值，避免深层响应式。
 *
 * ## 交互
 * - 单击：选中（Ctrl 追加 / Shift 区间）；
 * - 双击 / 回车：播放；
 * - 上下键：移动焦点行（自动滚动到可见）；
 * - Delete：从歌单移除（仅 `removable` 模式）。
 */
import { computed, ref, watch } from 'vue';
import type { Ref } from 'vue';

import VirtualList from '@/components/library/VirtualList.vue';
import TrackRow from '@/components/library/TrackRow.vue';
import SortHeader from '@/components/library/SortHeader.vue';
import Skeleton from '@/components/common/Skeleton.vue';
import { useLibraryStore } from '@/stores/library';
import { usePlaybackStore } from '@/stores/playback';
import { useDragDrop } from '@/composables/useDragDrop';
import { useContextMenu, trackMenuItems } from '@/composables/useContextMenu';
import { usePlaylistStore } from '@/stores/playlist';
import { useUiStore } from '@/stores/ui';
import type { SortKey, Track } from '@/types/models';

/** 表格模式。 */
export type TrackTableMode = 'songs' | 'favorites' | 'album' | 'artist' | 'playlist' | 'history';

const props = withDefaults(
  defineProps<{
    /** 视图模式（决定右键菜单与可移除性）。 */
    mode?: TrackTableMode;
    /** 歌单 id（`playlist` 模式下的移除目标）。 */
    playlistId?: number | null;
    /** 是否显示位率 / 格式列。 */
    showFormat?: boolean;
  }>(),
  {
    mode: 'songs',
    playlistId: null,
    showFormat: false,
  },
);

const emit = defineEmits<{
  (event: 'play', tracks: Track[], startIndex: number): void;
  (event: 'remove', track: Track): void;
}>();

const libraryStore = useLibraryStore();
const playbackStore = usePlaybackStore();
const playlistStore = usePlaylistStore();
const uiStore = useUiStore();

const listRef = ref<InstanceType<typeof VirtualList> | null>(null);

/** 选中集合（trackId）。 */
const selected = ref<Set<number>>(new Set());
/** Shift 区间选择的锚点行号。 */
const anchorIndex = ref<number | null>(null);
/** 键盘焦点行号。 */
const focusIndex = ref<number | null>(null);
/** 已加载行的 id 快照，用于「全选」与区间选择。 */
const loadedIds = computed<number[]>(() => {
  const rows = libraryStore.trackRows;
  const start = libraryStore.trackWindow.windowStart;
  const ids: number[] = [];
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    if (row !== undefined) {
      ids.push(row.id);
    } else {
      ids.push(-(start + i) - 1);
    }
  }
  return ids;
});

const total: Ref<number> = computed(() => libraryStore.trackTotal);
const spec = computed(() => libraryStore.spec);
const playingId = computed(() => playbackStore.trackId);

const { writeInternal } = useDragDrop();
const contextMenu = useContextMenu();

/* ---------- 选择 ---------- */

function isSelected(id: number): boolean {
  return selected.value.has(id);
}

function setSelected(ids: number[]): void {
  selected.value = new Set(ids);
}

function onToggleSelect(track: Track, index: number, mouse: MouseEvent): void {
  const next = new Set(selected.value);
  if (mouse.shiftKey && anchorIndex.value !== null) {
    const from = Math.min(anchorIndex.value, index);
    const to = Math.max(anchorIndex.value, index);
    for (let i = from; i <= to; i += 1) {
      const row = libraryStore.trackAt(i);
      if (row !== undefined) {
        next.add(row.id);
      }
    }
  } else if (mouse.ctrlKey || mouse.metaKey) {
    if (next.has(track.id)) {
      next.delete(track.id);
    } else {
      next.add(track.id);
    }
    anchorIndex.value = index;
  } else {
    next.clear();
    next.add(track.id);
    anchorIndex.value = index;
  }
  selected.value = next;
  focusIndex.value = index;
}

function selectAllLoaded(): void {
  const rows = libraryStore.trackRows;
  const ids: number[] = [];
  for (const row of rows) {
    if (row !== undefined) {
      ids.push(row.id);
    }
  }
  setSelected(ids);
}

function clearSelection(): void {
  setSelected([]);
  anchorIndex.value = null;
}

watch(
  () => libraryStore.generation,
  () => {
    clearSelection();
    focusIndex.value = null;
  },
);

/* ---------- 播放 ---------- */

function onActivate(track: Track, index: number): void {
  const ids = loadedIds.value.filter((id) => id > 0);
  const startIndex = Math.max(0, ids.indexOf(track.id));
  emit('play', [track], startIndex);
  void playbackStore.play(track, ids.length > 0 ? ids : undefined, startIndex);
  void index;
}

/* ---------- 收藏 ---------- */

async function onToggleFavorite(track: Track): Promise<void> {
  try {
    await libraryStore.setFavorite(track.id, !track.favorite);
  } catch (err) {
    uiStore.toast(
      `操作失败：${err instanceof Error ? err.message : String(err)}`,
      'error',
    );
  }
}

/* ---------- 右键菜单 ---------- */

function openMenu(track: Track, index: number, mouse: MouseEvent): void {
  const ids = selected.value.has(track.id) ? Array.from(selected.value) : [track.id];
  contextMenu.open(
    mouse,
    trackMenuItems({
      favorite: track.favorite,
      playlists: playlistStore.playlists.map((p) => ({ id: p.id, name: p.name })),
      inPlaylist: props.mode === 'playlist',
    }),
  );
  contextMenu.onTrigger((key) => {
    void handleMenuAction(key, track, index, ids);
  });
}

async function handleMenuAction(
  key: string,
  track: Track,
  index: number,
  ids: number[],
): Promise<void> {
  if (key === 'play') {
    await playbackStore.playIds(ids, Math.max(0, ids.indexOf(track.id)));
    return;
  }
  if (key === 'play-next') {
    await playbackStore.enqueueNext(ids);
    uiStore.toast('已加入下一首播放', 'success');
    return;
  }
  if (key === 'append-queue') {
    await playbackStore.appendQueue(ids);
    uiStore.toast(`已加入队列 ${ids.length} 首`, 'success');
    return;
  }
  if (key === 'toggle-favorite') {
    await onToggleFavorite(track);
    return;
  }
  if (key.startsWith('add-to-playlist:')) {
    const playlistId = Number.parseInt(key.slice('add-to-playlist:'.length), 10);
    if (Number.isFinite(playlistId)) {
      const added = await playlistStore.addTracks(playlistId, ids);
      uiStore.toast(`已添加到歌单 ${added} 首`, 'success');
    }
    return;
  }
  if (key === 'edit-info') {
    uiStore.openModal('编辑信息', 'tag-editor', { trackIds: ids });
    return;
  }
  if (key === 'reveal') {
    const { revealInExplorer } = await import('@/api/library');
    await revealInExplorer(track.path);
    return;
  }
  if (key === 'remove-from-playlist') {
    emit('remove', track);
    return;
  }
  if (key === 'remove-from-library') {
    uiStore.toast('从库中移除需在「音乐库设置」中操作', 'info');
    void index;
  }
}

function onMore(track: Track, index: number, mouse: MouseEvent): void {
  openMenu(track, index, mouse);
}

/* ---------- 排序 ---------- */

async function onSort(key: SortKey): Promise<void> {
  if (spec.value.sort === key) {
    await libraryStore.setSort(key, !spec.value.desc);
    return;
  }
  await libraryStore.setSort(key, false);
}

/* ---------- 键盘导航 ---------- */

function onKeyDown(event: KeyboardEvent): void {
  if (total.value === 0) {
    return;
  }
  if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
    event.preventDefault();
    const delta = event.key === 'ArrowDown' ? 1 : -1;
    const current = focusIndex.value ?? 0;
    const next = Math.min(total.value - 1, Math.max(0, current + delta));
    focusIndex.value = next;
    listRef.value?.scrollToIndex(next, 'auto');
    const row = libraryStore.trackAt(next);
    if (row !== undefined) {
      const ids = event.ctrlKey || event.metaKey ? Array.from(selected.value) : [];
      ids.push(row.id);
      setSelected(ids);
    }
    return;
  }
  if (event.key === 'Enter') {
    const index = focusIndex.value;
    if (index === null) {
      return;
    }
    const row = libraryStore.trackAt(index);
    if (row !== undefined) {
      event.preventDefault();
      onActivate(row, index);
    }
    return;
  }
  if (event.key === 'Delete' && props.mode === 'playlist') {
    const index = focusIndex.value;
    if (index === null) {
      return;
    }
    const row = libraryStore.trackAt(index);
    if (row !== undefined) {
      event.preventDefault();
      emit('remove', row);
    }
    return;
  }
  if (event.key === 'a' && (event.ctrlKey || event.metaKey)) {
    event.preventDefault();
    selectAllLoaded();
  }
}

/* ---------- 拖拽 ---------- */

function onDragStart(track: Track, index: number, drag: DragEvent): void {
  const ids = selected.value.has(track.id) ? Array.from(selected.value) : [track.id];
  writeInternal(drag, { kind: 'track', trackIds: ids });
  void index;
}

function onRangeChange(start: number, end: number): void {
  libraryStore.ensureTrackRange(start, end + 1);
}

const showSkeleton = computed(
  () => total.value === 0 && libraryStore.loading,
);
</script>

<template>
  <div class="track-table" tabindex="0" role="grid" data-keynav="true" @keydown="onKeyDown">
    <div
      class="track-table__head"
      :class="{ 'track-table__head--with-format': showFormat }"
      role="row"
    >
      <span class="track-table__head-index">#</span>
      <span class="track-table__head-cover" />
      <SortHeader
        sort-key="title"
        label="标题"
        :active-key="spec.sort"
        :desc="spec.desc"
        @sort="onSort"
      />
      <SortHeader
        sort-key="artist"
        label="艺术家"
        :active-key="spec.sort"
        :desc="spec.desc"
        @sort="onSort"
      />
      <SortHeader
        sort-key="album"
        label="专辑"
        :active-key="spec.sort"
        :desc="spec.desc"
        @sort="onSort"
      />
      <span v-if="showFormat" class="track-table__head-format">格式</span>
      <SortHeader
        sort-key="duration"
        label="时长"
        align="right"
        :active-key="spec.sort"
        :desc="spec.desc"
        @sort="onSort"
      />
      <span class="track-table__head-fav" aria-label="收藏" />
      <span class="track-table__head-more" aria-label="更多" />
    </div>

    <Skeleton v-if="showSkeleton" :rows="10" :row-height="44" />

    <VirtualList
      v-else
      ref="listRef"
      :total="total"
      :row-height="44"
      :get-row="libraryStore.trackAt"
      @range-change="onRangeChange"
    >
      <template #row="{ index, item }">
        <TrackRow
          v-if="item !== undefined"
          v-memo="[
            (item as Track).id,
            isSelected((item as Track).id),
            playingId === (item as Track).id,
            (item as Track).favorite,
            showFormat,
          ]"
          :track="item as Track"
          :index="index"
          :selected="isSelected((item as Track).id)"
          :playing="playingId === (item as Track).id"
          :show-format="showFormat"
          @activate="onActivate"
          @toggle-select="onToggleSelect"
          @context-menu="openMenu"
          @toggle-favorite="onToggleFavorite"
          @more="onMore"
          @drag-start="onDragStart"
        />
        <div v-else class="track-table__placeholder">
          <span class="track-table__placeholder-bar" />
        </div>
      </template>
    </VirtualList>
  </div>
</template>

<style scoped>
.track-table {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
  outline: none;
}

.track-table__head {
  display: grid;
  grid-template-columns:
    44px
    44px
    minmax(160px, 2.4fr)
    minmax(120px, 1.4fr)
    minmax(120px, 1.4fr)
    72px
    40px
    40px;
  align-items: center;
  gap: var(--space-3);
  height: 36px;
  padding: 0 var(--space-4);
  border-bottom: 1px solid var(--color-border);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  flex: none;
}

.track-table__head--with-format {
  grid-template-columns:
    44px
    44px
    minmax(160px, 2.4fr)
    minmax(120px, 1.2fr)
    minmax(120px, 1.2fr)
    140px
    72px
    40px
    40px;
}

.track-table__head-index {
  text-align: right;
}

.track-table__head-format {
  font-size: var(--font-size-sm);
  letter-spacing: 0.04em;
  text-transform: uppercase;
}

.track-table__placeholder {
  display: flex;
  align-items: center;
  width: 100%;
  height: 100%;
  padding: 0 var(--space-4) 0 104px;
}

.track-table__placeholder-bar {
  width: 38%;
  height: 10px;
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  opacity: 0.6;
}

@media (max-width: 900px) {
  .track-table__head {
    grid-template-columns:
      40px
      44px
      minmax(140px, 1fr)
      minmax(100px, 1fr)
      64px
      36px
      36px;
  }

  .track-table__head > :nth-child(5) {
    display: none;
  }
}
</style>

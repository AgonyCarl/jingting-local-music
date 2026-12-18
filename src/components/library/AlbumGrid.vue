<script setup lang="ts">
/**
 * 专辑网格（每格 180×180，间距 24）。
 *
 * 用「行虚拟化」：把网格按列数切行，虚拟滚动只渲染可见行；
 * `count` 为行数（= ceil(total / columns)），数据来自滑动窗口。
 */
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue';

import AlbumCard from '@/components/library/AlbumCard.vue';
import { useLibraryStore } from '@/stores/library';
import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';
import { useContextMenu, albumMenuItems } from '@/composables/useContextMenu';
import { rafThrottle } from '@/utils/debounce';
import type { Album } from '@/types/models';

const props = withDefaults(
  defineProps<{
    /** 每行卡片数；不传则按容器宽度自适应。 */
    columns?: number | null;
    /** 封面边长（像素）。 */
    cardSize?: number;
  }>(),
  {
    columns: null,
    cardSize: 180,
  },
);

const emit = defineEmits<{
  (event: 'open', album: Album): void;
}>();

const libraryStore = useLibraryStore();
const playbackStore = usePlaybackStore();
const uiStore = useUiStore();
const contextMenu = useContextMenu();

/** 卡片间距（PRD §5.2：24）。 */
const GAP = 24;
/** 卡片总高 = 封面 + 文本区。 */
const TEXT_HEIGHT = 84;

const containerRef = ref<HTMLElement | null>(null);
const containerWidth = ref(1200);

const columnCount = computed(() => {
  if (props.columns !== null && props.columns > 0) {
    return props.columns;
  }
  const available = containerWidth.value - GAP;
  return Math.max(1, Math.floor(available / (props.cardSize + GAP)));
});

const rowHeight = computed(() => props.cardSize + TEXT_HEIGHT + GAP);

const rowCount = computed(() => {
  const total = libraryStore.albumTotal;
  return Math.ceil(total / columnCount.value);
});

const scrollTop = ref(0);
const viewportHeight = ref(800);

/** 可见行区间（含 overscan）。 */
const visibleRows = computed(() => {
  const total = rowCount.value;
  if (total === 0) {
    return { start: 0, end: 0 };
  }
  const first = Math.max(0, Math.floor(scrollTop.value / rowHeight.value) - 2);
  const visibleCount = Math.ceil(viewportHeight.value / rowHeight.value) + 4;
  return { start: first, end: Math.min(total, first + visibleCount) };
});

const totalHeight = computed(() => rowCount.value * rowHeight.value);

const onScroll = rafThrottle(() => {
  const el = containerRef.value;
  if (el === null) {
    return;
  }
  scrollTop.value = el.scrollTop;
  viewportHeight.value = el.clientHeight;
});

const onResize = rafThrottle(() => {
  const el = containerRef.value;
  if (el === null) {
    return;
  }
  containerWidth.value = el.clientWidth;
  viewportHeight.value = el.clientHeight;
});

/** 可见行内的卡片（按绝对下标从滑动窗口取）。 */
const visibleAlbums = computed(() => {
  const { start, end } = visibleRows.value;
  const columns = columnCount.value;
  const items: { album: Album | undefined; index: number }[] = [];
  for (let row = start; row < end; row += 1) {
    for (let col = 0; col < columns; col += 1) {
      const index = row * columns + col;
      if (index >= libraryStore.albumTotal) {
        break;
      }
      items.push({ album: libraryStore.albumAt(index), index });
    }
  }
  return items;
});

/** 可见行区间变化时登记窗口需求。 */
function syncRange(): void {
  const { start, end } = visibleRows.value;
  if (end <= start) {
    return;
  }
  const columns = columnCount.value;
  libraryStore.ensureAlbumRange(start * columns, end * columns);
}

/** 把窗口需求登记与滚动解耦到下一帧。 */
const scheduleSync = rafThrottle(syncRange);

/** 视图打开完成（total 变化）或列数变化后补登记一次需求。 */
watch([rowCount, columnCount], () => {
  scheduleSync();
});

function handleScroll(): void {
  onScroll();
  scheduleSync();
}

function handleResize(): void {
  onResize();
  scheduleSync();
}

onMounted(() => {
  const el = containerRef.value;
  if (el !== null) {
    containerWidth.value = el.clientWidth;
    viewportHeight.value = el.clientHeight;
  }
  window.addEventListener('resize', handleResize);
  syncRange();
});

onBeforeUnmount(() => {
  window.removeEventListener('resize', handleResize);
  onScroll.cancel();
  onResize.cancel();
  scheduleSync.cancel();
});

async function onPlay(album: Album): Promise<void> {
  try {
    const { openView, queryView } = await import('@/api/library');
    const viewId = await openView({
      kind: 'albumDetail',
      ownerId: album.id,
      sort: 'trackNo',
      desc: false,
      onlyMissing: false,
    });
    const page = await queryView(viewId, null, 200);
    const ids = page.rows.map((row) => row.id);
    if (ids.length === 0) {
      uiStore.toast('该专辑没有可播放的曲目', 'warning');
      return;
    }
    await playbackStore.playIds(ids, 0);
    void openView;
  } catch (err) {
    uiStore.toast(
      `播放失败：${err instanceof Error ? err.message : String(err)}`,
      'error',
    );
  }
}

function onContextMenu(album: Album, mouse: MouseEvent): void {
  contextMenu.open(mouse, albumMenuItems());
  contextMenu.onTrigger((key) => {
    if (key === 'play-album') {
      void onPlay(album);
      return;
    }
    if (key === 'append-album') {
      void (async () => {
        const { openView, queryView } = await import('@/api/library');
        const viewId = await openView({
          kind: 'albumDetail',
          ownerId: album.id,
          sort: 'trackNo',
          desc: false,
          onlyMissing: false,
        });
        const page = await queryView(viewId, null, 200);
        await playbackStore.appendQueue(page.rows.map((row) => row.id));
        uiStore.toast(`已加入队列 ${page.rows.length} 首`, 'success');
      })();
      return;
    }
    if (key === 'edit-album') {
      uiStore.toast('专辑信息编辑将在后续版本开放', 'info');
    }
  });
}
</script>

<template>
  <div ref="containerRef" class="album-grid" @scroll.passive="handleScroll">
    <div class="album-grid__inner" :style="{ height: `${totalHeight}px` }">
      <div
        v-for="row in visibleAlbums"
        :key="row.index"
        class="album-grid__cell"
        :style="{
          transform: `translate(${(row.index % columnCount) * (cardSize + GAP)}px, ${
            Math.floor(row.index / columnCount) * rowHeight
          }px)`,
          width: `${cardSize + GAP}px`,
          height: `${rowHeight}px`,
        }"
      >
        <AlbumCard
          v-if="row.album !== undefined"
          :album="row.album"
          :size="cardSize"
          @open="emit('open', $event)"
          @play="onPlay"
          @context-menu="onContextMenu"
        />
        <div v-else class="album-grid__placeholder" :style="{ width: `${cardSize}px` }" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.album-grid {
  position: relative;
  width: 100%;
  height: 100%;
  overflow-x: hidden;
  overflow-y: auto;
  padding: 0 var(--space-6);
}

.album-grid__inner {
  position: relative;
  width: 100%;
}

.album-grid__cell {
  position: absolute;
  top: 0;
  left: 0;
  padding-bottom: var(--space-6);
  contain: layout paint style;
}

.album-grid__placeholder {
  height: 180px;
  margin: var(--space-3);
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  opacity: 0.5;
}
</style>

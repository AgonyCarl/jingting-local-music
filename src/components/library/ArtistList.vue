<script setup lang="ts">
/**
 * 艺术家字母索引列表（虚拟滚动 + 右侧字母快速跳转）。
 *
 * - 行高固定 64px，`contain: strict`；
 * - `count` 来自服务端 `total`，前端只持有 ≤2000 行滑动窗口；
 * - 字母索引根据当前窗口内已加载行的拼音首字母动态生成。
 */
import { computed, ref } from 'vue';

import VirtualList from '@/components/library/VirtualList.vue';
import ArtistCard from '@/components/library/ArtistCard.vue';
import { useLibraryStore } from '@/stores/library';
import type { Artist } from '@/types/models';

const props = withDefaults(
  defineProps<{
    /** 行高（像素）。 */
    rowHeight?: number;
  }>(),
  {
    rowHeight: 64,
  },
);

const emit = defineEmits<{
  (event: 'open', artist: Artist): void;
}>();

const libraryStore = useLibraryStore();
const listRef = ref<InstanceType<typeof VirtualList> | null>(null);

const total = computed(() => libraryStore.artistTotal.value);

/** 当前窗口内已加载行里出现过的首字母（升序）。 */
const letters = computed(() => {
  const rows = libraryStore.artistWindow.rows.value;
  const set = new Set<string>();
  for (const row of rows) {
    if (row !== undefined) {
      const letter = (row.namePinyin || row.nameSort || '#').slice(0, 1).toUpperCase();
      set.add(letter.length > 0 ? letter : '#');
    }
  }
  return Array.from(set).sort();
});

function jumpToLetter(letter: string): void {
  const rows = libraryStore.artistWindow.rows.value;
  const start = libraryStore.artistWindow.windowStart;
  for (let i = 0; i < rows.length; i += 1) {
    const row = rows[i];
    if (row === undefined) {
      continue;
    }
    const rowLetter = (row.namePinyin || row.nameSort || '#').slice(0, 1).toUpperCase();
    if (rowLetter >= letter) {
      listRef.value?.scrollToIndex(start + i, 'start');
      return;
    }
  }
}

function onRangeChange(start: number, end: number): void {
  libraryStore.ensureArtistRange(start, end + 1);
}

function onContextMenu(artist: Artist, mouse: MouseEvent): void {
  void artist;
  void mouse;
}
</script>

<template>
  <div class="artist-list">
    <VirtualList
      ref="listRef"
      :total="total"
      :row-height="props.rowHeight"
      :get-row="libraryStore.artistAt"
      @range-change="onRangeChange"
    >
      <template #row="{ index, item }">
        <ArtistCard
          v-if="item !== undefined"
          v-memo="[(item as Artist).id]"
          :artist="item as Artist"
          @open="emit('open', $event)"
          @context-menu="onContextMenu"
        />
        <div v-else class="artist-list__placeholder" />
      </template>
    </VirtualList>

    <nav v-if="letters.length > 1" class="artist-list__index" aria-label="字母索引">
      <button
        v-for="letter in letters"
        :key="letter"
        type="button"
        class="artist-list__letter"
        @click="jumpToLetter(letter)"
      >
        {{ letter }}
      </button>
    </nav>
  </div>
</template>

<style scoped>
.artist-list {
  position: relative;
  height: 100%;
  min-height: 0;
}

.artist-list__placeholder {
  width: 100%;
  height: 100%;
  background-color: transparent;
}

.artist-list__index {
  position: absolute;
  top: var(--space-2);
  right: var(--space-1);
  bottom: var(--space-2);
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: 2px;
  z-index: var(--z-sticky);
}

.artist-list__letter {
  width: 20px;
  height: 18px;
  border-radius: var(--radius-sm);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  line-height: 18px;
  text-align: center;
}

.artist-list__letter:hover {
  background-color: var(--color-bg-hover);
  color: var(--color-accent);
}
</style>

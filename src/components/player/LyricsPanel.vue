<script setup lang="ts">
/**
 * 歌词面板（高亮滚动、点击跳转、偏移调整）。
 */
import { computed, nextTick, ref, watch } from 'vue';

import IconButton from '@/components/common/IconButton.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import { useLyrics } from '@/composables/useLyrics';
import { usePlaybackStore } from '@/stores/playback';
import { formatDuration } from '@/utils/format';

const props = withDefaults(
  defineProps<{
    /** 是否显示偏移调整工具条。 */
    showTools?: boolean;
  }>(),
  {
    showTools: true,
  },
);

const playbackStore = usePlaybackStore();
const lyrics = useLyrics();

const containerRef = ref<HTMLElement | null>(null);
const lineRefs = ref<HTMLElement[]>([]);

const hasTimeline = computed(() => lyrics.lines.value.length > 0);

const sourceLabel = computed(() => {
  switch (lyrics.source.value) {
    case 'lrc':
      return '外挂 LRC';
    case 'embedded':
      return '内嵌歌词';
    case 'manual':
      return '手动歌词';
    default:
      return '';
  }
});

/** 当前行变化时把高亮行滚到面板中部。 */
watch(
  () => lyrics.currentIndex.value,
  async (index) => {
    if (index < 0) {
      return;
    }
    await nextTick();
    const container = containerRef.value;
    const line = lineRefs.value[index];
    if (container === null || line === undefined) {
      return;
    }
    const target = line.offsetTop - container.clientHeight / 2 + line.clientHeight / 2;
    container.scrollTo({ top: Math.max(0, target), behavior: 'smooth' });
  },
);

watch(
  () => lyrics.lines.value,
  () => {
    lineRefs.value = [];
  },
);

function setLineRef(el: unknown, index: number): void {
  if (el instanceof HTMLElement) {
    lineRefs.value[index] = el;
  }
}
</script>

<template>
  <div class="lyrics-panel">
    <header v-if="props.showTools" class="lyrics-panel__tools">
      <span v-if="sourceLabel.length > 0" class="lyrics-panel__source">{{ sourceLabel }}</span>
      <span class="lyrics-panel__offset">偏移 {{ lyrics.offsetMs.value }} ms</span>
      <IconButton icon="chevron-left" label="歌词提前 100ms" size="sm" @click="lyrics.adjustOffset(100)" />
      <IconButton icon="chevron-right" label="歌词延后 100ms" size="sm" @click="lyrics.adjustOffset(-100)" />
    </header>

    <div v-if="lyrics.loading.value" class="lyrics-panel__loading">正在加载歌词…</div>

    <div v-else-if="!lyrics.hasLyrics.value" class="lyrics-panel__empty">
      <EmptyState
        icon="lyrics"
        title="暂无歌词"
        description="可在歌曲所在目录放置同名 .lrc 文件，或在「编辑信息」中手动填写歌词。"
      />
    </div>

    <div v-else ref="containerRef" class="lyrics-panel__body">
      <template v-if="hasTimeline">
        <p
          v-for="(line, index) in lyrics.lines.value"
          :key="`${line.timeMs}-${index}`"
          :ref="(el) => setLineRef(el, index)"
          class="lyrics-panel__line"
          :class="{ 'lyrics-panel__line--active': index === lyrics.currentIndex.value }"
          role="button"
          tabindex="0"
          @click="lyrics.seekToLine(line)"
          @keydown.enter.prevent="lyrics.seekToLine(line)"
        >
          <span class="lyrics-panel__time">{{ formatDuration(line.timeMs) }}</span>
          <span class="lyrics-panel__text">{{ line.text.length > 0 ? line.text : '♪' }}</span>
        </p>
      </template>
      <template v-else>
        <p
          v-for="(text, index) in lyrics.plainLines.value"
          :key="index"
          class="lyrics-panel__line lyrics-panel__line--plain"
        >
          {{ text }}
        </p>
      </template>
    </div>

    <footer v-if="props.showTools && playbackStore.hasTrack" class="lyrics-panel__footer">
      <span>{{ playbackStore.currentTrack?.title ?? '' }}</span>
    </footer>
  </div>
</template>

<style scoped>
.lyrics-panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}

.lyrics-panel__tools {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  padding: var(--space-2) var(--space-3);
  border-bottom: 1px solid var(--color-border);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  flex: none;
}

.lyrics-panel__source {
  padding: 1px var(--space-2);
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  color: var(--color-text-secondary);
}

.lyrics-panel__offset {
  margin-left: auto;
  font-variant-numeric: tabular-nums;
}

.lyrics-panel__loading,
.lyrics-panel__empty {
  flex: 1 1 auto;
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-base);
}

.lyrics-panel__body {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: var(--space-6) var(--space-4);
  display: flex;
  flex-direction: column;
  gap: var(--space-2);
}

.lyrics-panel__line {
  display: flex;
  align-items: baseline;
  gap: var(--space-3);
  padding: var(--space-1) var(--space-2);
  border-radius: var(--radius-sm);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-md);
  line-height: var(--line-height-base);
  cursor: pointer;
  transition: color var(--duration-fast) var(--easing-standard);
}

.lyrics-panel__line:hover {
  background-color: var(--color-bg-hover);
  color: var(--color-text-secondary);
}

.lyrics-panel__line--active {
  color: var(--color-text-primary);
  font-size: var(--font-size-lg);
  font-weight: 600;
}

.lyrics-panel__line--plain {
  cursor: default;
}

.lyrics-panel__time {
  flex: none;
  width: 44px;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  font-variant-numeric: tabular-nums;
}

.lyrics-panel__text {
  flex: 1 1 auto;
}

.lyrics-panel__footer {
  flex: none;
  padding: var(--space-2) var(--space-3);
  border-top: 1px solid var(--color-border);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>

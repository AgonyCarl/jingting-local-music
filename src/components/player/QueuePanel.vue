<script setup lang="ts">
/**
 * 播放队列（拖拽排序、点击跳转）。
 *
 * 队列数据来自后端 `get_queue`（limit 500），不持有全量曲库。
 */
import { ref } from 'vue';

import CoverArt from '@/components/player/CoverArt.vue';
import IconButton from '@/components/common/IconButton.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import { usePlaybackStore } from '@/stores/playback';
import { useDragDrop } from '@/composables/useDragDrop';
import { formatDuration } from '@/utils/format';
import type { Track } from '@/types/models';

const playbackStore = usePlaybackStore();
const { writeInternal, readInternal, isInternal } = useDragDrop();

const dragFrom = ref<number | null>(null);
const dragOver = ref<number | null>(null);

function onRowClick(index: number, track: Track): void {
  void playbackStore.playIds(
    playbackStore.queueTracks.map((t) => t.id),
    index,
  );
  void track;
}

function onDragStart(event: DragEvent, index: number): void {
  dragFrom.value = index;
  writeInternal(event, {
    kind: 'queue-item',
    trackIds: [playbackStore.queueTracks[index]?.id ?? -1],
    position: index,
  });
}

function onDragOver(event: DragEvent, index: number): void {
  if (!isInternal(event)) {
    return;
  }
  event.preventDefault();
  dragOver.value = index;
}

function onDrop(event: DragEvent, index: number): void {
  event.preventDefault();
  const payload = readInternal(event);
  const from = dragFrom.value ?? payload?.position ?? null;
  dragFrom.value = null;
  dragOver.value = null;
  if (from === null || from === index) {
    return;
  }
  void playbackStore.moveQueueItem(from, index);
}

function onDragEnd(): void {
  dragFrom.value = null;
  dragOver.value = null;
}
</script>

<template>
  <div class="queue-panel">
    <header class="queue-panel__head">
      <span class="queue-panel__title">播放队列</span>
      <span class="queue-panel__count">{{ playbackStore.queueLen }} 首</span>
      <IconButton
        icon="trash"
        label="清空队列"
        size="sm"
        :disabled="playbackStore.queueTracks.length === 0"
        @click="playbackStore.clearQueue()"
      />
    </header>

    <div v-if="playbackStore.queueTracks.length === 0" class="queue-panel__empty">
      <EmptyState
        icon="queue"
        title="队列为空"
        description="在歌曲列表中双击播放，或右键选择「加入队列」。"
      />
    </div>

    <ul v-else class="queue-panel__list">
      <li
        v-for="(track, index) in playbackStore.queueTracks"
        :key="`${track.id}-${index}`"
        class="queue-panel__item"
        :class="{
          'queue-panel__item--current': index === playbackStore.queueCursor,
          'queue-panel__item--over': dragOver === index,
        }"
        draggable="true"
        @click="onRowClick(index, track)"
        @dragstart="onDragStart($event, index)"
        @dragover="onDragOver($event, index)"
        @drop="onDrop($event, index)"
        @dragend="onDragEnd"
      >
        <span class="queue-panel__handle" aria-hidden="true">⋮⋮</span>
        <CoverArt :cover-key="track.coverKey" :seed="track.albumTitle" :size="32" />
        <span class="queue-panel__meta">
          <span class="queue-panel__name" :title="track.title">{{ track.title }}</span>
          <span class="queue-panel__artist" :title="track.artistName">{{ track.artistName }}</span>
        </span>
        <span class="queue-panel__duration">{{ formatDuration(track.durationMs) }}</span>
        <IconButton
          icon="close"
          label="从队列移除"
          size="sm"
          class="queue-panel__remove"
          @click.stop="playbackStore.removeFromQueue(index)"
        />
      </li>
    </ul>
  </div>
</template>

<style scoped>
.queue-panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}

.queue-panel__head {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2) var(--space-3);
  border-bottom: 1px solid var(--color-border);
  flex: none;
}

.queue-panel__title {
  font-size: var(--font-size-base);
  font-weight: 600;
}

.queue-panel__count {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  margin-right: auto;
}

.queue-panel__empty {
  flex: 1 1 auto;
  display: flex;
  align-items: center;
  justify-content: center;
}

.queue-panel__list {
  flex: 1 1 auto;
  overflow-y: auto;
  padding: var(--space-1) 0;
}

.queue-panel__item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  height: 44px;
  padding: 0 var(--space-2) 0 var(--space-1);
  cursor: pointer;
  transition: background-color var(--duration-fast) var(--easing-standard);
}

.queue-panel__item:hover {
  background-color: var(--color-bg-hover);
}

.queue-panel__item--current {
  background-color: var(--color-bg-selected);
}

.queue-panel__item--current .queue-panel__name {
  color: var(--color-accent);
}

.queue-panel__item--over {
  box-shadow: inset 0 2px 0 var(--color-accent);
}

.queue-panel__handle {
  flex: none;
  width: 16px;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  cursor: grab;
}

.queue-panel__meta {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1 1 auto;
}

.queue-panel__name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
}

.queue-panel__artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}

.queue-panel__duration {
  flex: none;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  font-variant-numeric: tabular-nums;
}

.queue-panel__remove {
  opacity: 0;
}

.queue-panel__item:hover .queue-panel__remove {
  opacity: 1;
}
</style>

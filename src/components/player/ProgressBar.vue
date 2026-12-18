<script setup lang="ts">
/**
 * 进度条（拖动、scrubbing 态）。
 *
 * 架构 §6.3：拖动期间**停止消费** `playback://position`，松手只发一次 seek。
 */
import { computed, onBeforeUnmount, ref } from 'vue';

import { usePlaybackStore } from '@/stores/playback';
import { formatDuration } from '@/utils/format';

const playbackStore = usePlaybackStore();

const barRef = ref<HTMLElement | null>(null);
const dragging = ref(false);
const dragValue = ref(0);

const duration = computed(() => playbackStore.durationMs);
const displayMs = computed(() =>
  dragging.value ? dragValue.value : playbackStore.positionMs,
);
const percent = computed(() => {
  if (duration.value <= 0) {
    return 0;
  }
  return Math.min(100, Math.max(0, (displayMs.value / duration.value) * 100));
});

const positionText = computed(() => formatDuration(displayMs.value));
const durationText = computed(() => formatDuration(duration.value));

function ratioFromEvent(event: PointerEvent): number {
  const el = barRef.value;
  if (el === null) {
    return 0;
  }
  const rect = el.getBoundingClientRect();
  if (rect.width <= 0) {
    return 0;
  }
  return Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
}

function onPointerDown(event: PointerEvent): void {
  if (duration.value <= 0) {
    return;
  }
  const el = barRef.value;
  el?.setPointerCapture(event.pointerId);
  dragging.value = true;
  dragValue.value = ratioFromEvent(event) * duration.value;
  playbackStore.beginScrub(dragValue.value);
}

function onPointerMove(event: PointerEvent): void {
  if (!dragging.value) {
    return;
  }
  dragValue.value = ratioFromEvent(event) * duration.value;
  playbackStore.updateScrub(dragValue.value);
}

function onPointerUp(event: PointerEvent): void {
  if (!dragging.value) {
    return;
  }
  const el = barRef.value;
  el?.releasePointerCapture(event.pointerId);
  dragging.value = false;
  void playbackStore.endScrub(ratioFromEvent(event) * duration.value);
}

const onGlobalPointerUp = (event: PointerEvent): void => {
  if (dragging.value) {
    onPointerUp(event);
  }
};

window.addEventListener('pointerup', onGlobalPointerUp);
onBeforeUnmount(() => {
  window.removeEventListener('pointerup', onGlobalPointerUp);
});
</script>

<template>
  <div class="progress-bar">
    <span class="progress-bar__time">{{ positionText }}</span>
    <div
      ref="barRef"
      class="progress-bar__track"
      role="slider"
      tabindex="0"
      aria-label="播放进度"
      :aria-valuemin="0"
      :aria-valuemax="duration"
      :aria-valuenow="displayMs"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
      @pointerup="onPointerUp"
    >
      <div class="progress-bar__fill" :style="{ width: `${percent}%` }" />
      <div class="progress-bar__thumb" :style="{ left: `${percent}%` }" />
    </div>
    <span class="progress-bar__time">{{ durationText }}</span>
  </div>
</template>

<style scoped>
.progress-bar {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  max-width: 520px;
}

.progress-bar__time {
  flex: none;
  min-width: 40px;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  font-variant-numeric: tabular-nums;
  text-align: center;
}

.progress-bar__track {
  position: relative;
  flex: 1 1 auto;
  height: 4px;
  border-radius: var(--radius-full);
  background-color: var(--color-bg-active);
  cursor: pointer;
  touch-action: none;
}

.progress-bar__track::before {
  /* 扩大可点击区域，不改变视觉高度 */
  content: '';
  position: absolute;
  inset: -8px 0;
}

.progress-bar__fill {
  height: 100%;
  border-radius: var(--radius-full);
  background-color: var(--color-text-primary);
}

.progress-bar__track:hover .progress-bar__fill,
.progress-bar__track:focus-visible .progress-bar__fill {
  background-color: var(--color-accent);
}

.progress-bar__thumb {
  position: absolute;
  top: 50%;
  width: 12px;
  height: 12px;
  margin-top: -6px;
  margin-left: -6px;
  border-radius: var(--radius-full);
  background-color: var(--color-text-primary);
  opacity: 0;
  transition: opacity var(--duration-fast) var(--easing-standard);
}

.progress-bar__track:hover .progress-bar__thumb,
.progress-bar__track:focus-visible .progress-bar__thumb {
  opacity: 1;
}
</style>

<script setup lang="ts">
/**
 * 音量滑块 + 静音。
 */
import { computed, ref } from 'vue';

import IconButton from '@/components/common/IconButton.vue';
import { usePlaybackStore } from '@/stores/playback';
import { formatVolume } from '@/utils/format';

const playbackStore = usePlaybackStore();
const trackRef = ref<HTMLElement | null>(null);
const dragging = ref(false);

const percent = computed(() => {
  if (playbackStore.muted) {
    return 0;
  }
  return Math.round(playbackStore.volume * 100);
});

const volumeIcon = computed(() => (playbackStore.muted || playbackStore.volume === 0 ? 'volume-mute' : 'volume'));

function ratioFromEvent(event: PointerEvent): number {
  const el = trackRef.value;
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
  trackRef.value?.setPointerCapture(event.pointerId);
  dragging.value = true;
  void playbackStore.setVolume(ratioFromEvent(event));
}

function onPointerMove(event: PointerEvent): void {
  if (!dragging.value) {
    return;
  }
  void playbackStore.setVolume(ratioFromEvent(event));
}

function onPointerUp(event: PointerEvent): void {
  if (!dragging.value) {
    return;
  }
  dragging.value = false;
  trackRef.value?.releasePointerCapture(event.pointerId);
  void playbackStore.setVolume(ratioFromEvent(event));
}
</script>

<template>
  <div class="volume-slider">
    <IconButton
      :icon="volumeIcon"
      :label="playbackStore.muted ? '取消静音' : '静音'"
      size="sm"
      @click="playbackStore.toggleMute()"
    />
    <div
      ref="trackRef"
      class="volume-slider__track"
      role="slider"
      tabindex="0"
      aria-label="音量"
      :aria-valuemin="0"
      :aria-valuemax="100"
      :aria-valuenow="percent"
      :title="formatVolume(playbackStore.volume)"
      @pointerdown="onPointerDown"
      @pointermove="onPointerMove"
      @pointerup="onPointerUp"
    >
      <div class="volume-slider__fill" :style="{ width: `${percent}%` }" />
      <div class="volume-slider__thumb" :style="{ left: `${percent}%` }" />
    </div>
  </div>
</template>

<style scoped>
.volume-slider {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  width: 120px;
}

.volume-slider__track {
  position: relative;
  flex: 1 1 auto;
  height: 4px;
  border-radius: var(--radius-full);
  background-color: var(--color-bg-active);
  cursor: pointer;
  touch-action: none;
}

.volume-slider__track::before {
  content: '';
  position: absolute;
  inset: -8px 0;
}

.volume-slider__fill {
  height: 100%;
  border-radius: var(--radius-full);
  background-color: var(--color-text-primary);
}

.volume-slider__track:hover .volume-slider__fill {
  background-color: var(--color-accent);
}

.volume-slider__thumb {
  position: absolute;
  top: 50%;
  width: 10px;
  height: 10px;
  margin-top: -5px;
  margin-left: -5px;
  border-radius: var(--radius-full);
  background-color: var(--color-text-primary);
  opacity: 0;
}

.volume-slider__track:hover .volume-slider__thumb {
  opacity: 1;
}
</style>

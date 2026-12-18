<script setup lang="ts">
/**
 * 播放控制：上一首 / 播放暂停 / 下一首。
 */
import IconButton from '@/components/common/IconButton.vue';
import { usePlaybackStore } from '@/stores/playback';

const playbackStore = usePlaybackStore();
</script>

<template>
  <div class="play-controls">
    <IconButton
      icon="prev"
      label="上一首"
      size="md"
      :disabled="!playbackStore.hasTrack"
      @click="playbackStore.prev()"
    />
    <button
      type="button"
      class="play-controls__main"
      :aria-label="playbackStore.playing ? '暂停' : '播放'"
      :disabled="!playbackStore.hasTrack"
      @click="playbackStore.togglePlay()"
    >
      <svg viewBox="0 0 24 24" width="20" height="20" fill="currentColor" aria-hidden="true">
        <path v-if="playbackStore.playing" d="M7 5h3.5v14H7zM13.5 5H17v14h-3.5z" />
        <path v-else d="M8 5.5v13l11-6.5-11-6.5z" />
      </svg>
    </button>
    <IconButton
      icon="next"
      label="下一首"
      size="md"
      :disabled="!playbackStore.hasTrack"
      @click="playbackStore.next()"
    />
  </div>
</template>

<style scoped>
.play-controls {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}

.play-controls__main {
  display: flex;
  align-items: center;
  justify-content: center;
  width: 36px;
  height: 36px;
  border-radius: var(--radius-full);
  background-color: var(--color-text-primary);
  color: var(--color-bg-app);
  transition: transform var(--duration-fast) var(--easing-standard);
}

.play-controls__main:hover:not(:disabled) {
  transform: scale(1.06);
}

.play-controls__main:disabled {
  opacity: 0.4;
}
</style>

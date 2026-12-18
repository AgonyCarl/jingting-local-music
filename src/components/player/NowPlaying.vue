<script setup lang="ts">
/**
 * 正在播放大图模式内容（PRD §5.2(6)）。
 *
 * 左侧大封面（圆角 + 阴影），右侧滚动歌词；背景使用封面主色的模糊渐变。
 * 封面主色提取走 Canvas，若跨域受限则回退到占位渐变。
 */
import { ref, watch } from 'vue';

import CoverArt from '@/components/player/CoverArt.vue';
import LyricsPanel from '@/components/player/LyricsPanel.vue';
import IconButton from '@/components/common/IconButton.vue';
import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';
import { ambientGradient, extractDominantColor } from '@/utils/color';

const playbackStore = usePlaybackStore();
const uiStore = useUiStore();

const dominant = ref<string | null>(null);

const seed = ref('静听');

watch(
  () => playbackStore.currentTrack,
  (track) => {
    dominant.value = null;
    seed.value = track === null ? '静听' : `${track.albumTitle}|${track.artistName}`;
  },
  { immediate: true },
);

function onCoverLoad(image: HTMLImageElement): void {
  const color = extractDominantColor(image);
  if (color !== null) {
    dominant.value = color;
  }
}
</script>

<template>
  <section
    class="now-playing"
    :style="{ background: ambientGradient(dominant, seed) }"
    aria-label="正在播放"
  >
    <div class="now-playing__cover">
      <CoverArt
        :cover-key="playbackStore.currentTrack?.coverKey ?? null"
        :seed="playbackStore.currentTrack?.albumTitle ?? '静听'"
        :size="360"
        :radius="8"
        :lazy="false"
        class="now-playing__art"
        @load="onCoverLoad"
      />
      <div class="now-playing__meta">
        <h2 class="now-playing__title">{{ playbackStore.currentTrack?.title ?? '未在播放' }}</h2>
        <p class="now-playing__artist">
          {{ playbackStore.currentTrack?.artistName ?? '—' }}
          <template v-if="playbackStore.currentTrack !== null">
            · {{ playbackStore.currentTrack.albumTitle }}
          </template>
        </p>
      </div>
    </div>

    <div class="now-playing__lyrics">
      <LyricsPanel :show-tools="true" />
    </div>

    <IconButton
      class="now-playing__close"
      icon="chevron-down"
      label="退出大图模式"
      size="lg"
      @click="uiStore.nowPlayingOpen = false"
    />
  </section>
</template>

<style scoped>
.now-playing {
  position: relative;
  display: grid;
  grid-template-columns: minmax(320px, 44%) 1fr;
  gap: var(--space-8);
  align-items: center;
  width: 100%;
  height: 100%;
  padding: var(--space-8) var(--space-10);
  overflow: hidden;
}

.now-playing__cover {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-6);
}

.now-playing__art {
  box-shadow: 0 24px 60px rgba(0, 0, 0, 0.5);
}

.now-playing__meta {
  text-align: center;
  max-width: 420px;
}

.now-playing__title {
  font-size: var(--font-size-2xl);
  font-weight: 700;
  color: var(--color-text-primary);
}

.now-playing__artist {
  margin-top: var(--space-2);
  color: var(--color-text-secondary);
  font-size: var(--font-size-md);
}

.now-playing__lyrics {
  height: 100%;
  min-height: 0;
  overflow: hidden;
}

.now-playing__close {
  position: absolute;
  top: var(--space-4);
  right: var(--space-4);
}

@media (max-width: 900px) {
  .now-playing {
    grid-template-columns: 1fr;
    padding: var(--space-6);
  }

  .now-playing__lyrics {
    display: none;
  }
}
</style>

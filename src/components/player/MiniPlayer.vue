<script setup lang="ts">
/**
 * 迷你模式窗口内容 `[P1]`。
 *
 * 精简版播放条：封面 + 歌名 + 播放控制。
 */
import CoverArt from '@/components/player/CoverArt.vue';
import IconButton from '@/components/common/IconButton.vue';
import { usePlaybackStore } from '@/stores/playback';
import { useSettingsStore } from '@/stores/settings';
import * as settingsApi from '@/api/settings';

const playbackStore = usePlaybackStore();
const settingsStore = useSettingsStore();

async function exitMini(): Promise<void> {
  await settingsApi.setMiniMode(false);
  void settingsStore;
}
</script>

<template>
  <div class="mini-player">
    <CoverArt
      :cover-key="playbackStore.currentTrack?.coverKey ?? null"
      :seed="playbackStore.currentTrack?.albumTitle ?? '静听'"
      :size="48"
    />
    <div class="mini-player__meta">
      <span class="mini-player__title">{{ playbackStore.currentTrack?.title ?? '未在播放' }}</span>
      <span class="mini-player__artist">{{ playbackStore.currentTrack?.artistName ?? '—' }}</span>
    </div>
    <IconButton icon="prev" label="上一首" size="sm" @click="playbackStore.prev()" />
    <IconButton
      :icon="playbackStore.playing ? 'pause' : 'play'"
      :label="playbackStore.playing ? '暂停' : '播放'"
      size="md"
      @click="playbackStore.togglePlay()"
    />
    <IconButton icon="next" label="下一首" size="sm" @click="playbackStore.next()" />
    <IconButton icon="expand" label="退出迷你模式" size="sm" @click="exitMini" />
  </div>
</template>

<style scoped>
.mini-player {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  height: 100%;
  padding: 0 var(--space-3);
  background-color: var(--color-bg-surface);
}

.mini-player__meta {
  display: flex;
  flex-direction: column;
  min-width: 0;
  flex: 1 1 auto;
}

.mini-player__title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  font-weight: 600;
}

.mini-player__artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}
</style>

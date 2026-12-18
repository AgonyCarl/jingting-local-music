<script setup lang="ts">
/**
 * 72px 底部播放条（PRD §5.1）。
 *
 * 左 = 当前歌曲封面 + 歌名 + 艺术家 + 红心；
 * 中 = 上一首 / 播放暂停 / 下一首 + 进度条 + 时间；
 * 右 = 播放模式、音量、歌词开关、队列展开按钮。
 */
import { useRouter } from 'vue-router';

import CoverArt from '@/components/player/CoverArt.vue';
import PlayControls from '@/components/player/PlayControls.vue';
import ProgressBar from '@/components/player/ProgressBar.vue';
import VolumeSlider from '@/components/player/VolumeSlider.vue';
import PlayModeButton from '@/components/player/PlayModeButton.vue';
import IconButton from '@/components/common/IconButton.vue';
import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';
import { formatBitrate, formatSampleRate } from '@/utils/format';

const router = useRouter();
const playbackStore = usePlaybackStore();
const uiStore = useUiStore();

function openArtist(): void {
  const track = playbackStore.currentTrack;
  if (track === null) {
    return;
  }
  void router.push({ name: 'artist', params: { id: track.artistId } });
}

function openAlbum(): void {
  const track = playbackStore.currentTrack;
  if (track === null) {
    return;
  }
  void router.push({ name: 'album', params: { id: track.albumId } });
}

const quality = (): string => {
  const track = playbackStore.currentTrack;
  if (track === null) {
    return '';
  }
  const parts = [track.format.toUpperCase()];
  if (track.bitrate !== null) {
    parts.push(formatBitrate(track.bitrate));
  }
  if (track.sampleRate !== null) {
    parts.push(formatSampleRate(track.sampleRate));
  }
  return parts.join(' · ');
};
</script>

<template>
  <footer class="player-bar">
    <div class="player-bar__left">
      <button
        type="button"
        class="player-bar__cover"
        :aria-label="playbackStore.currentTrack?.title ?? '未在播放'"
        @click="uiStore.nowPlayingOpen = true"
      >
        <CoverArt
          :cover-key="playbackStore.currentTrack?.coverKey ?? null"
          :seed="playbackStore.currentTrack?.albumTitle ?? '静听'"
          :size="48"
        />
      </button>
      <div class="player-bar__meta">
        <button type="button" class="player-bar__title" @click="uiStore.nowPlayingOpen = true">
          {{ playbackStore.currentTrack?.title ?? '未在播放' }}
        </button>
        <div class="player-bar__sub">
          <button type="button" class="player-bar__link" @click="openArtist">
            {{ playbackStore.currentTrack?.artistName ?? '—' }}
          </button>
          <span v-if="playbackStore.currentTrack !== null" class="player-bar__dot">·</span>
          <button
            v-if="playbackStore.currentTrack !== null"
            type="button"
            class="player-bar__link"
            @click="openAlbum"
          >
            {{ playbackStore.currentTrack.albumTitle }}
          </button>
        </div>
        <span v-if="playbackStore.currentTrack !== null" class="player-bar__quality">
          {{ quality() }}
        </span>
      </div>
      <IconButton
        :icon="playbackStore.currentTrack?.favorite === true ? 'heart-filled' : 'heart'"
        :label="playbackStore.currentTrack?.favorite === true ? '取消收藏' : '收藏'"
        size="sm"
        :active="playbackStore.currentTrack?.favorite === true"
        :disabled="!playbackStore.hasTrack"
        @click="playbackStore.toggleCurrentFavorite()"
      />
    </div>

    <div class="player-bar__center">
      <PlayControls />
      <ProgressBar />
    </div>

    <div class="player-bar__right">
      <PlayModeButton />
      <IconButton
        icon="lyrics"
        label="歌词面板"
        size="sm"
        :active="uiStore.drawerOpen && uiStore.drawerTab === 'lyrics'"
        @click="uiStore.toggleDrawer('lyrics')"
      />
      <IconButton
        icon="queue"
        label="播放队列"
        size="sm"
        :active="uiStore.drawerOpen && uiStore.drawerTab === 'queue'"
        @click="uiStore.toggleDrawer('queue')"
      />
      <VolumeSlider />
    </div>
  </footer>
</template>

<style scoped>
.player-bar {
  display: grid;
  grid-template-columns: minmax(220px, 1fr) minmax(320px, 2fr) minmax(220px, 1fr);
  align-items: center;
  gap: var(--space-4);
  height: var(--playerbar-height);
  padding: 0 var(--space-4);
  background-color: var(--color-bg-surface);
  border-top: 1px solid var(--color-border);
  flex: none;
}

.player-bar__left {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  min-width: 0;
}

.player-bar__cover {
  flex: none;
  padding: 0;
  border-radius: var(--radius-sm);
}

.player-bar__meta {
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 1px;
}

.player-bar__title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-md);
  font-weight: 600;
  text-align: left;
}

.player-bar__title:hover {
  color: var(--color-accent);
}

.player-bar__sub {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  min-width: 0;
}

.player-bar__link {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-secondary);
  font-size: var(--font-size-sm);
}

.player-bar__link:hover {
  color: var(--color-accent);
  text-decoration: underline;
}

.player-bar__dot {
  color: var(--color-text-tertiary);
}

.player-bar__quality {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}

.player-bar__center {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-1);
  min-width: 0;
}

.player-bar__right {
  display: flex;
  align-items: center;
  justify-content: flex-end;
  gap: var(--space-1);
}

@media (max-width: 900px) {
  .player-bar {
    grid-template-columns: 1fr auto;
  }

  .player-bar__right {
    display: none;
  }
}
</style>

<script setup lang="ts">
/**
 * 正在播放页（PRD §5.2(6)）：大封面 + 滚动歌词的独立路由版本。
 *
 * 与 `MainLayout` 中的全屏大图浮层共用 `NowPlaying` 组件，
 * 区别只是这里作为普通路由页面渲染（可直接通过 `/now-playing` 打开）。
 */
import { useRouter } from 'vue-router';

import NowPlaying from '@/components/player/NowPlaying.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import { usePlaybackStore } from '@/stores/playback';

const router = useRouter();
const playbackStore = usePlaybackStore();
</script>

<template>
  <section class="view">
    <div v-if="playbackStore.hasTrack" class="view__body">
      <NowPlaying />
    </div>
    <div v-else class="view__body">
      <EmptyState
        icon="disc"
        title="当前没有正在播放的曲目"
        description="从曲库或歌单里选一首开始播放。"
        action-label="去曲库"
        @action="router.push({ name: 'songs' })"
      />
    </div>
  </section>
</template>

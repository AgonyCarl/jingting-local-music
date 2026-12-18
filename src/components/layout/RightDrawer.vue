<script setup lang="ts">
/**
 * 320px 右侧抽屉（播放队列 / 歌词面板 / 歌曲详情 三 Tab 切换）。
 */
import { computed } from 'vue';

import QueuePanel from '@/components/player/QueuePanel.vue';
import LyricsPanel from '@/components/player/LyricsPanel.vue';
import IconButton from '@/components/common/IconButton.vue';
import { useUiStore } from '@/stores/ui';
import { usePlaybackStore } from '@/stores/playback';
import {
  formatBitrate,
  formatDuration,
  formatSampleRate,
} from '@/utils/format';
import type { DrawerTab } from '@/stores/ui';

const uiStore = useUiStore();
const playbackStore = usePlaybackStore();

const TABS: { key: DrawerTab; label: string }[] = [
  { key: 'queue', label: '队列' },
  { key: 'lyrics', label: '歌词' },
  { key: 'detail', label: '详情' },
];

const track = computed(() => playbackStore.currentTrack);

const detailRows = computed(() => {
  const value = track.value;
  if (value === null) {
    return [];
  }
  const rows: { label: string; value: string }[] = [
    { label: '标题', value: value.title },
    { label: '艺术家', value: value.artistName },
    { label: '专辑', value: value.albumTitle },
    { label: '流派', value: value.genre.length > 0 ? value.genre : '—' },
    { label: '年份', value: value.year === null ? '—' : String(value.year) },
    { label: '音轨', value: value.trackNo === null ? '—' : String(value.trackNo) },
    { label: '时长', value: formatDuration(value.durationMs) },
    { label: '格式', value: value.format.toUpperCase() },
    { label: '位率', value: formatBitrate(value.bitrate) },
    { label: '采样率', value: formatSampleRate(value.sampleRate) },
    { label: '声道', value: value.channels === null ? '—' : String(value.channels) },
    { label: '播放次数', value: String(value.playCount) },
    { label: '文件路径', value: value.path },
  ];
  return rows;
});
</script>

<template>
  <aside v-if="uiStore.drawerOpen" class="right-drawer" aria-label="侧边面板">
    <header class="right-drawer__tabs" role="tablist">
      <button
        v-for="tab in TABS"
        :key="tab.key"
        type="button"
        class="right-drawer__tab"
        :class="{ 'right-drawer__tab--active': uiStore.drawerTab === tab.key }"
        role="tab"
        :aria-selected="uiStore.drawerTab === tab.key"
        @click="uiStore.drawerTab = tab.key"
      >
        {{ tab.label }}
      </button>
      <IconButton
        class="right-drawer__close"
        icon="close"
        label="收起面板"
        size="sm"
        @click="uiStore.closeDrawer()"
      />
    </header>

    <div class="right-drawer__body">
      <QueuePanel v-if="uiStore.drawerTab === 'queue'" />
      <LyricsPanel v-else-if="uiStore.drawerTab === 'lyrics'" />
      <div v-else class="right-drawer__detail">
        <p v-if="track === null" class="right-drawer__empty">未在播放</p>
        <dl v-else class="right-drawer__dl">
          <template v-for="row in detailRows" :key="row.label">
            <dt>{{ row.label }}</dt>
            <dd :title="row.value">{{ row.value }}</dd>
          </template>
        </dl>
      </div>
    </div>
  </aside>
</template>

<style scoped>
.right-drawer {
  display: flex;
  flex-direction: column;
  width: var(--drawer-width);
  height: 100%;
  background-color: var(--color-bg-surface);
  border-left: 1px solid var(--color-border);
  flex: none;
}

.right-drawer__tabs {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  padding: 0 var(--space-2);
  height: 40px;
  border-bottom: 1px solid var(--color-border);
  flex: none;
}

.right-drawer__tab {
  height: 28px;
  padding: 0 var(--space-3);
  border-radius: var(--radius-sm);
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
  transition: background-color var(--duration-fast) var(--easing-standard),
    color var(--duration-fast) var(--easing-standard);
}

.right-drawer__tab:hover {
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
}

.right-drawer__tab--active {
  background-color: var(--color-bg-active);
  color: var(--color-text-primary);
  font-weight: 600;
}

.right-drawer__close {
  margin-left: auto;
}

.right-drawer__body {
  flex: 1 1 auto;
  min-height: 0;
  overflow: hidden;
}

.right-drawer__detail {
  height: 100%;
  overflow-y: auto;
  padding: var(--space-4);
}

.right-drawer__empty {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-base);
  text-align: center;
  padding: var(--space-8) 0;
}

.right-drawer__dl {
  display: grid;
  grid-template-columns: 72px 1fr;
  gap: var(--space-2) var(--space-3);
  font-size: var(--font-size-base);
}

.right-drawer__dl dt {
  color: var(--color-text-tertiary);
}

.right-drawer__dl dd {
  margin: 0;
  color: var(--color-text-primary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>

<script setup lang="ts">
/**
 * 200px 左侧导航（可折叠到 64px）。
 *
 * 分组：音乐库（歌曲 / 专辑 / 艺术家 / 收藏夹）、歌单（+ 新建）、正在播放。
 * 歌单项支持拖入曲目（PRD §5.3「拖到左侧某个歌单上直接加入」）。
 */
import { computed, ref } from 'vue';
import { useRoute, useRouter } from 'vue-router';

import IconButton from '@/components/common/IconButton.vue';
import { useUiStore } from '@/stores/ui';
import { usePlaylistStore } from '@/stores/playlist';
import { usePlaybackStore } from '@/stores/playback';
import { useDragDrop } from '@/composables/useDragDrop';
import type { IconName } from '@/components/common/icons';

const route = useRoute();
const router = useRouter();
const uiStore = useUiStore();
const playlistStore = usePlaylistStore();
const playbackStore = usePlaybackStore();
const { readInternal, isInternal } = useDragDrop();

interface NavItem {
  name: string;
  label: string;
  icon: IconName;
}

const LIBRARY_ITEMS: NavItem[] = [
  { name: 'songs', label: '歌曲', icon: 'music' },
  { name: 'albums', label: '专辑', icon: 'disc' },
  { name: 'artists', label: '艺术家', icon: 'user' },
  { name: 'favorites', label: '收藏夹', icon: 'heart' },
];

const collapsed = computed(() => uiStore.navCollapsed);
const dragOverPlaylist = ref<number | null>(null);

function go(name: string): void {
  void router.push({ name });
}

function openNowPlaying(): void {
  uiStore.nowPlayingOpen = true;
}

async function onDropToPlaylist(event: DragEvent, playlistId: number): Promise<void> {
  event.preventDefault();
  dragOverPlaylist.value = null;
  if (!isInternal(event)) {
    return;
  }
  const payload = readInternal(event);
  if (payload === null || payload.trackIds.length === 0) {
    return;
  }
  const added = await playlistStore.addTracks(playlistId, payload.trackIds);
  uiStore.toast(`已添加到歌单 ${added} 首`, 'success');
}
</script>

<template>
  <nav class="side-nav" :class="{ 'side-nav--collapsed': collapsed }" aria-label="主导航">
    <div class="side-nav__scroll">
      <p v-if="!collapsed" class="side-nav__group">音乐库</p>
      <button
        v-for="item in LIBRARY_ITEMS"
        :key="item.name"
        type="button"
        class="side-nav__item"
        :class="{ 'side-nav__item--active': route.name === item.name }"
        :title="collapsed ? item.label : undefined"
        @click="go(item.name)"
      >
        <IconButton :icon="item.icon" :label="item.label" size="sm" class="side-nav__icon" />
        <span v-if="!collapsed" class="side-nav__label">{{ item.label }}</span>
      </button>

      <div class="side-nav__divider" />

      <div class="side-nav__group-row">
        <p v-if="!collapsed" class="side-nav__group">歌单</p>
        <IconButton
          icon="plus"
          label="新建歌单"
          size="sm"
          @click="uiStore.openModal('新建歌单', 'create-playlist')"
        />
      </div>

      <button
        v-for="playlist in playlistStore.playlists"
        :key="playlist.id"
        type="button"
        class="side-nav__item"
        :class="{
          'side-nav__item--active': route.name === 'playlist' && route.params.id === String(playlist.id),
          'side-nav__item--drop': dragOverPlaylist === playlist.id,
        }"
        :title="collapsed ? playlist.name : undefined"
        @click="router.push({ name: 'playlist', params: { id: playlist.id } })"
        @dragover.prevent="dragOverPlaylist = playlist.id"
        @dragleave="dragOverPlaylist = null"
        @drop="onDropToPlaylist($event, playlist.id)"
      >
        <IconButton icon="queue" :label="playlist.name" size="sm" class="side-nav__icon" />
        <span v-if="!collapsed" class="side-nav__label">{{ playlist.name }}</span>
      </button>

      <div class="side-nav__divider" />

      <button
        type="button"
        class="side-nav__item"
        :class="{ 'side-nav__item--active': uiStore.nowPlayingOpen }"
        :title="collapsed ? '正在播放' : undefined"
        @click="openNowPlaying"
      >
        <IconButton icon="disc" label="正在播放" size="sm" class="side-nav__icon" />
        <span v-if="!collapsed" class="side-nav__label">正在播放</span>
      </button>
    </div>

    <footer class="side-nav__footer">
      <IconButton
        :icon="collapsed ? 'chevron-right' : 'chevron-left'"
        :label="collapsed ? '展开导航' : '折叠导航'"
        size="sm"
        @click="uiStore.toggleNav()"
      />
      <span v-if="!collapsed && playbackStore.hasTrack" class="side-nav__hint">
        {{ playbackStore.currentTrack?.title }}
      </span>
    </footer>
  </nav>
</template>

<style scoped>
.side-nav {
  display: flex;
  flex-direction: column;
  width: var(--sidenav-width);
  height: 100%;
  background-color: var(--color-bg-surface);
  border-right: 1px solid var(--color-border);
  flex: none;
  transition: width var(--duration-base) var(--easing-standard);
}

.side-nav--collapsed {
  width: var(--sidenav-width-collapsed);
}

.side-nav__scroll {
  flex: 1 1 auto;
  overflow-y: auto;
  overflow-x: hidden;
  padding: var(--space-3) var(--space-2);
}

.side-nav__group {
  padding: var(--space-2) var(--space-2) var(--space-1);
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  font-weight: 600;
  letter-spacing: 0.08em;
  text-transform: uppercase;
}

.side-nav__group-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.side-nav__item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  height: 36px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  color: var(--color-text-secondary);
  font-size: var(--font-size-md);
  text-align: left;
  transition: background-color var(--duration-fast) var(--easing-standard),
    color var(--duration-fast) var(--easing-standard);
}

.side-nav__item:hover {
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
}

.side-nav__item--active {
  background-color: var(--color-bg-active);
  color: var(--color-text-primary);
  font-weight: 600;
}

.side-nav__item--drop {
  box-shadow: inset 0 0 0 1px var(--color-accent);
  background-color: var(--color-accent-soft);
}

.side-nav__icon {
  pointer-events: none;
  flex: none;
}

.side-nav__label {
  flex: 1 1 auto;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.side-nav__divider {
  height: 1px;
  margin: var(--space-3) var(--space-2);
  background-color: var(--color-border);
}

.side-nav__footer {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  padding: var(--space-2);
  border-top: 1px solid var(--color-border);
  flex: none;
}

.side-nav__hint {
  flex: 1 1 auto;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}
</style>

<script setup lang="ts">
/**
 * 三段式主布局（PRD §5.1）。
 *
 * - 顶栏 48px（`TopBar`）+ 扫描进度条（按需）；
 * - 中部：左导航 200px（可折叠 64px）+ 内容区（`router-view`）+ 右抽屉 320px（按需）；
 * - 底部播放条 72px（`PlayerBar`）；
 * - 全屏大图模式（`ui.nowPlayingOpen`）与外部文件拖入高亮层。
 *
 * 内容区空白处右键 = 导入音乐 / 刷新 / 新建歌单（PRD §5.3）。
 * 行组件的右键菜单会 `stopPropagation`，不会误触发这里的空白菜单。
 */
import { RouterView } from 'vue-router';

import TopBar from '@/components/layout/TopBar.vue';
import SideNav from '@/components/layout/SideNav.vue';
import PlayerBar from '@/components/layout/PlayerBar.vue';
import RightDrawer from '@/components/layout/RightDrawer.vue';
import ScanProgress from '@/components/common/ScanProgress.vue';
import NowPlaying from '@/components/player/NowPlaying.vue';
import { useUiStore } from '@/stores/ui';
import { useLibraryStore } from '@/stores/library';
import { useDragDrop } from '@/composables/useDragDrop';
import { blankMenuItems, useContextMenu } from '@/composables/useContextMenu';

const uiStore = useUiStore();
const libraryStore = useLibraryStore();
const contextMenu = useContextMenu();
const { dropActive, pendingCount } = useDragDrop();

function onBlankContextMenu(event: MouseEvent): void {
  contextMenu.open(event, blankMenuItems());
  contextMenu.onTrigger((key) => {
    if (key === 'import-music') {
      uiStore.openModal('导入音乐', 'import-music');
      return;
    }
    if (key === 'refresh') {
      void libraryStore.refresh();
      return;
    }
    if (key === 'new-playlist') {
      uiStore.openModal('新建歌单', 'create-playlist');
    }
  });
}
</script>

<template>
  <div class="app-shell">
    <TopBar />
    <ScanProgress compact />

    <div class="app-shell__body">
      <SideNav />

      <main class="app-shell__content" @contextmenu="onBlankContextMenu">
        <RouterView />
      </main>

      <RightDrawer />
    </div>

    <PlayerBar />

    <div v-if="uiStore.nowPlayingOpen" class="app-shell__now-playing">
      <NowPlaying />
    </div>

    <div v-if="dropActive" class="app-shell__drop" aria-hidden="true">
      <div class="app-shell__drop-box">
        <p class="app-shell__drop-title">松开以导入音乐</p>
        <p v-if="pendingCount > 0" class="app-shell__drop-sub">
          共 {{ pendingCount }} 个文件 / 文件夹
        </p>
      </div>
    </div>
  </div>
</template>

<style scoped>
.app-shell {
  display: flex;
  flex-direction: column;
  width: 100%;
  height: 100%;
  overflow: hidden;
  background-color: var(--color-bg-app);
}

.app-shell__body {
  flex: 1 1 auto;
  display: flex;
  min-height: 0;
  overflow: hidden;
}

.app-shell__content {
  flex: 1 1 auto;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
  background-color: var(--color-bg-app);
}

.app-shell__now-playing {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  background-color: var(--color-bg-app);
}

.app-shell__drop {
  position: fixed;
  inset: 0;
  z-index: var(--z-modal);
  display: flex;
  align-items: center;
  justify-content: center;
  background-color: var(--color-overlay);
  pointer-events: none;
}

.app-shell__drop-box {
  padding: var(--space-8) var(--space-10);
  border: 2px dashed var(--color-accent);
  border-radius: var(--radius-lg);
  background-color: var(--color-bg-surface);
  text-align: center;
}

.app-shell__drop-title {
  color: var(--color-text-primary);
  font-size: var(--font-size-lg);
  font-weight: 600;
}

.app-shell__drop-sub {
  margin-top: var(--space-2);
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
}
</style>

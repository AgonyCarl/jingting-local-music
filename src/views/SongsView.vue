<script setup lang="ts">
/**
 * 音乐库 · 歌曲视图（PRD §5.2(1)）。
 *
 * 列表数据全部来自服务端视图（`open_view` + keyset 分页），
 * 前端只持有 ≤2000 行滑动窗口（架构红线 1）。
 */
import { computed, onMounted } from 'vue';

import PageHeader from '@/components/common/PageHeader.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import TrackTable from '@/components/library/TrackTable.vue';
import { makeSpec, useLibraryStore } from '@/stores/library';
import { useUiStore } from '@/stores/ui';
import { useViewActions } from '@/composables/useViewActions';
import { formatCount } from '@/utils/format';

const libraryStore = useLibraryStore();
const uiStore = useUiStore();
const { playAll, shufflePlay, appendAll } = useViewActions();

const total = computed(() => libraryStore.trackTotal);
const showEmpty = computed(() => total.value === 0 && !libraryStore.loading);

onMounted(() => {
  void libraryStore.openView(makeSpec('songs', null, 'title', false));
});

function openImport(): void {
  uiStore.openModal('导入音乐', 'import-music');
}
</script>

<template>
  <section class="view">
    <PageHeader title="歌曲" :subtitle="`共 ${formatCount(total)} 首`">
      <template #actions>
        <button type="button" class="btn btn--primary" :disabled="total === 0" @click="playAll()">
          播放全部
        </button>
        <button type="button" class="btn" :disabled="total === 0" @click="shufflePlay()">
          随机播放
        </button>
        <button type="button" class="btn" :disabled="total === 0" @click="appendAll()">
          加入队列
        </button>
        <button type="button" class="btn btn--ghost" @click="openImport">导入</button>
      </template>
    </PageHeader>

    <div class="view__body">
      <EmptyState
        v-if="showEmpty"
        icon="music"
        title="曲库还是空的"
        description="添加一个音乐文件夹，或直接把文件拖进窗口即可开始。"
        action-label="导入音乐"
        @action="openImport"
      />
      <TrackTable v-else mode="songs" />
    </div>
  </section>
</template>

<script setup lang="ts">
/**
 * 专辑视图（PRD §5.2(2)）：封面网格，点击进入专辑详情。
 */
import { computed, onMounted } from 'vue';
import { useRouter } from 'vue-router';

import PageHeader from '@/components/common/PageHeader.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import AlbumGrid from '@/components/library/AlbumGrid.vue';
import { makeSpec, useLibraryStore } from '@/stores/library';
import { useUiStore } from '@/stores/ui';
import { formatCount } from '@/utils/format';
import type { Album } from '@/types/models';

const router = useRouter();
const libraryStore = useLibraryStore();
const uiStore = useUiStore();

const total = computed(() => libraryStore.albumTotal);
const showEmpty = computed(() => total.value === 0 && !libraryStore.loading);

onMounted(() => {
  void libraryStore.openView(makeSpec('albums', null, 'title', false));
});

function openAlbum(album: Album): void {
  void router.push({ name: 'album', params: { id: album.id } });
}

function openImport(): void {
  uiStore.openModal('导入音乐', 'import-music');
}
</script>

<template>
  <section class="view">
    <PageHeader title="专辑" :subtitle="`共 ${formatCount(total)} 张`">
      <template #actions>
        <button type="button" class="btn btn--ghost" @click="libraryStore.refresh()">刷新</button>
        <button type="button" class="btn btn--ghost" @click="openImport">导入</button>
      </template>
    </PageHeader>

    <div class="view__body">
      <EmptyState
        v-if="showEmpty"
        icon="disc"
        title="还没有专辑"
        description="导入音乐后，这里会按专辑整理你的曲库。"
        action-label="导入音乐"
        @action="openImport"
      />
      <AlbumGrid v-else @open="openAlbum" />
    </div>
  </section>
</template>

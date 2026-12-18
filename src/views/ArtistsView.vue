<script setup lang="ts">
/**
 * 艺术家视图（PRD §5.2(3)）：按字母索引的列表，点击进入艺术家详情。
 */
import { computed, onMounted } from 'vue';
import { useRouter } from 'vue-router';

import PageHeader from '@/components/common/PageHeader.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import ArtistList from '@/components/library/ArtistList.vue';
import { makeSpec, useLibraryStore } from '@/stores/library';
import { useUiStore } from '@/stores/ui';
import { formatCount } from '@/utils/format';
import type { Artist } from '@/types/models';

const router = useRouter();
const libraryStore = useLibraryStore();
const uiStore = useUiStore();

const total = computed(() => libraryStore.artistTotal);
const showEmpty = computed(() => total.value === 0 && !libraryStore.loading);

onMounted(() => {
  void libraryStore.openView(makeSpec('artists', null, 'title', false));
});

function openArtist(artist: Artist): void {
  void router.push({ name: 'artist', params: { id: artist.id } });
}

function openImport(): void {
  uiStore.openModal('导入音乐', 'import-music');
}
</script>

<template>
  <section class="view">
    <PageHeader title="艺术家" :subtitle="`共 ${formatCount(total)} 位`">
      <template #actions>
        <button type="button" class="btn btn--ghost" @click="libraryStore.refresh()">刷新</button>
        <button type="button" class="btn btn--ghost" @click="openImport">导入</button>
      </template>
    </PageHeader>

    <div class="view__body">
      <EmptyState
        v-if="showEmpty"
        icon="user"
        title="还没有艺术家"
        description="导入音乐后，这里会按字母索引列出所有艺术家。"
        action-label="导入音乐"
        @action="openImport"
      />
      <ArtistList v-else @open="openArtist" />
    </div>
  </section>
</template>

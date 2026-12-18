<script setup lang="ts">
/**
 * 收藏夹视图。
 *
 * 复用歌曲表格，数据源是 `kind: 'favorites'` 的服务端视图。
 */
import { computed, onMounted } from 'vue';

import PageHeader from '@/components/common/PageHeader.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import TrackTable from '@/components/library/TrackTable.vue';
import { makeSpec, useLibraryStore } from '@/stores/library';
import { useViewActions } from '@/composables/useViewActions';
import { formatCount } from '@/utils/format';

const libraryStore = useLibraryStore();
const { playAll, shufflePlay, appendAll } = useViewActions();

const total = computed(() => libraryStore.trackTotal);
const showEmpty = computed(() => total.value === 0 && !libraryStore.loading);

onMounted(() => {
  void libraryStore.openView(makeSpec('favorites', null, 'title', false));
});
</script>

<template>
  <section class="view">
    <PageHeader title="收藏夹" :subtitle="`共 ${formatCount(total)} 首`">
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
      </template>
    </PageHeader>

    <div class="view__body">
      <EmptyState
        v-if="showEmpty"
        icon="heart"
        title="还没有收藏"
        description="在歌曲行右侧点击红心即可加入收藏夹。"
      />
      <TrackTable v-else mode="favorites" />
    </div>
  </section>
</template>

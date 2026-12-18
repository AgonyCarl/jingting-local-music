<script setup lang="ts">
/**
 * 专辑详情页（PRD §5.2(2)）。
 *
 * 头部信息来自 `get_album`；曲目列表走服务端视图 `albumDetail`（keyset 分页），
 * 前端只持有 ≤2000 行滑动窗口（架构红线 1）。
 */
import { computed, onMounted, ref, watch } from 'vue';

import CoverArt from '@/components/player/CoverArt.vue';
import TrackTable from '@/components/library/TrackTable.vue';
import Skeleton from '@/components/common/Skeleton.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import * as libraryApi from '@/api/library';
import { useLibraryStore } from '@/stores/library';
import { useViewActions } from '@/composables/useViewActions';
import { formatCount, formatDurationLong } from '@/utils/format';
import type { AlbumDetail } from '@/types/models';

const props = defineProps<{
  /** 路由参数：专辑 id。 */
  id: string;
}>();

const libraryStore = useLibraryStore();
const { playAll, appendAll } = useViewActions();

const albumId = computed(() => {
  const parsed = Number.parseInt(props.id, 10);
  return Number.isFinite(parsed) ? parsed : -1;
});

const detail = ref<AlbumDetail | null>(null);
const loading = ref(true);
const error = ref('');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  detail.value = null;
  try {
    detail.value = await libraryApi.getAlbum(albumId.value);
    await libraryStore.openView({
      kind: 'albumDetail',
      ownerId: albumId.value,
      sort: 'trackNo',
      desc: false,
      onlyMissing: false,
    });
  } catch (err) {
    error.value = messageOf(err);
  } finally {
    loading.value = false;
  }
}

onMounted(() => {
  void load();
});

watch(albumId, () => {
  void load();
});

const subtitle = computed(() => {
  const value = detail.value;
  if (value === null) {
    return '';
  }
  const parts = [value.album.artistName];
  if (value.album.year !== null) {
    parts.push(String(value.album.year));
  }
  if (value.album.genre.length > 0) {
    parts.push(value.album.genre);
  }
  parts.push(`${formatCount(value.album.trackCount)} 首`);
  parts.push(formatDurationLong(value.album.durationMs));
  return parts.join(' · ');
});

const trackTotal = computed(() => libraryStore.trackTotal);
</script>

<template>
  <section class="view">
    <header v-if="detail !== null" class="detail-head">
      <CoverArt
        :cover-key="detail.album.coverKey"
        :seed="detail.album.title"
        :size="180"
        :radius="4"
        :lazy="false"
      />
      <div class="detail-head__meta">
        <span class="detail-head__kind">专辑</span>
        <h1 class="detail-head__title" :title="detail.album.title">{{ detail.album.title }}</h1>
        <p class="detail-head__sub">{{ subtitle }}</p>
        <div class="detail-head__actions">
          <button type="button" class="btn btn--primary" @click="playAll()">播放全部</button>
          <button type="button" class="btn" @click="appendAll()">加入队列</button>
        </div>
      </div>
    </header>

    <div class="view__body">
      <div v-if="loading" class="view__state">
        <Skeleton :rows="8" :row-height="44" />
      </div>
      <EmptyState
        v-else-if="error.length > 0"
        icon="warning"
        title="无法打开专辑"
        :description="error"
        action-label="重试"
        @action="load"
      />
      <EmptyState
        v-else-if="trackTotal === 0"
        icon="disc"
        title="这张专辑没有曲目"
        description="可能对应文件已被移除，重新扫描音乐库后重试。"
      />
      <TrackTable v-else mode="album" />
    </div>
  </section>
</template>

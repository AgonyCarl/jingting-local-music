<script setup lang="ts">
/**
 * 歌单详情页（PRD §5.2(4)）。
 *
 * 曲目走服务端视图 `playlistDetail`（keyset 分页）；行内「从歌单移除」与
 * Delete 键都会回到本页的 `onRemoveTrack`。
 */
import { computed, onMounted, ref, watch } from 'vue';
import { useRouter } from 'vue-router';

import CoverArt from '@/components/player/CoverArt.vue';
import TrackTable from '@/components/library/TrackTable.vue';
import Skeleton from '@/components/common/Skeleton.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import { useLibraryStore } from '@/stores/library';
import { usePlaylistStore } from '@/stores/playlist';
import { useUiStore } from '@/stores/ui';
import { useViewActions } from '@/composables/useViewActions';
import { formatCount, formatDurationLong } from '@/utils/format';
import type { Track } from '@/types/models';

const props = defineProps<{
  /** 路由参数：歌单 id。 */
  id: string;
}>();

const router = useRouter();
const libraryStore = useLibraryStore();
const playlistStore = usePlaylistStore();
const uiStore = useUiStore();
const { playAll, shufflePlay, appendAll } = useViewActions();

const playlistId = computed(() => {
  const parsed = Number.parseInt(props.id, 10);
  return Number.isFinite(parsed) ? parsed : -1;
});

const playlist = computed(() => playlistStore.byId(playlistId.value) ?? null);
const loading = ref(true);
const error = ref('');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  try {
    if (playlistStore.playlists.length === 0) {
      await playlistStore.load();
    }
    await libraryStore.openView({
      kind: 'playlistDetail',
      ownerId: playlistId.value,
      sort: 'title',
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

watch(playlistId, () => {
  void load();
});

const trackTotal = computed(() => libraryStore.trackTotal);

const subtitle = computed(() => {
  const value = playlist.value;
  if (value === null) {
    return '';
  }
  return `${formatCount(value.trackCount)} 首 · ${formatDurationLong(value.durationMs)}`;
});

async function onRemoveTrack(track: Track): Promise<void> {
  try {
    await playlistStore.removeTrack(playlistId.value, track.id);
    await libraryStore.refresh();
    uiStore.toast(`已从歌单移除《${track.title}》`, 'success');
  } catch (err) {
    uiStore.toast(`移除失败：${messageOf(err)}`, 'error');
  }
}

function openEdit(): void {
  const value = playlist.value;
  if (value === null) {
    return;
  }
  uiStore.openModal('编辑歌单', 'create-playlist', {
    id: value.id,
    name: value.name,
    description: value.description,
  });
}

function confirmDelete(): void {
  const value = playlist.value;
  if (value === null) {
    return;
  }
  uiStore.openModal('删除歌单', 'confirm', {
    message: `确定删除歌单「${value.name}」吗？曲目本身不会被删除。`,
    confirmLabel: '删除',
    danger: true,
    onConfirm: async (): Promise<void> => {
      await playlistStore.remove(value.id);
      uiStore.toast('歌单已删除', 'success');
      await router.push({ name: 'songs' });
    },
  });
}
</script>

<template>
  <section class="view">
    <header v-if="playlist !== null" class="detail-head">
      <CoverArt
        :cover-key="playlist.coverKey"
        :seed="playlist.name"
        :size="180"
        :radius="8"
        :lazy="false"
      />
      <div class="detail-head__meta">
        <span class="detail-head__kind">歌单</span>
        <h1 class="detail-head__title" :title="playlist.name">{{ playlist.name }}</h1>
        <p class="detail-head__sub">{{ subtitle }}</p>
        <p v-if="playlist.description.length > 0" class="detail-head__desc">
          {{ playlist.description }}
        </p>
        <div class="detail-head__actions">
          <button type="button" class="btn btn--primary" @click="playAll()">播放全部</button>
          <button type="button" class="btn" @click="shufflePlay()">随机播放</button>
          <button type="button" class="btn" @click="appendAll()">加入队列</button>
          <button type="button" class="btn btn--ghost" @click="openEdit">编辑</button>
          <button type="button" class="btn btn--danger" @click="confirmDelete">删除</button>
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
        title="无法打开歌单"
        :description="error"
        action-label="重试"
        @action="load"
      />
      <EmptyState
        v-else-if="playlist === null"
        icon="queue"
        title="歌单不存在"
        description="它可能已被删除。"
        action-label="返回歌曲"
        @action="router.push({ name: 'songs' })"
      />
      <EmptyState
        v-else-if="trackTotal === 0"
        icon="queue"
        title="这个歌单还是空的"
        description="在歌曲行上右键选择「加入歌单」，或把歌曲拖到左侧的歌单上。"
      />
      <TrackTable
        v-else
        mode="playlist"
        :playlist-id="playlistId"
        @remove="onRemoveTrack"
      />
    </div>
  </section>
</template>

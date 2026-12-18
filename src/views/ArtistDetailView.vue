<script setup lang="ts">
/**
 * 艺术家详情页（PRD §5.2(3)）：顶部横幅 + 「全部歌曲 / 全部专辑」两个 Tab。
 *
 * 歌曲 Tab 走服务端视图 `artistDetail`（keyset 分页）；
 * 专辑 Tab 直接使用 `get_artist` 返回的专辑列表。
 */
import { computed, onMounted, ref, watch } from 'vue';
import { useRouter } from 'vue-router';

import CoverArt from '@/components/player/CoverArt.vue';
import TrackTable from '@/components/library/TrackTable.vue';
import AlbumCard from '@/components/library/AlbumCard.vue';
import Skeleton from '@/components/common/Skeleton.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import * as libraryApi from '@/api/library';
import { useLibraryStore } from '@/stores/library';
import { useViewActions } from '@/composables/useViewActions';
import { formatCount } from '@/utils/format';
import type { Album, ArtistDetail } from '@/types/models';

type ArtistTab = 'songs' | 'albums';

const props = defineProps<{
  /** 路由参数：艺术家 id。 */
  id: string;
}>();

const router = useRouter();
const libraryStore = useLibraryStore();
const { playAll, appendAll, playAlbum } = useViewActions();

const artistId = computed(() => {
  const parsed = Number.parseInt(props.id, 10);
  return Number.isFinite(parsed) ? parsed : -1;
});

const detail = ref<ArtistDetail | null>(null);
const loading = ref(true);
const error = ref('');
const activeTab = ref<ArtistTab>('songs');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function load(): Promise<void> {
  loading.value = true;
  error.value = '';
  detail.value = null;
  try {
    detail.value = await libraryApi.getArtist(artistId.value);
    await libraryStore.openView({
      kind: 'artistDetail',
      ownerId: artistId.value,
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

watch(artistId, () => {
  activeTab.value = 'songs';
  void load();
});

const trackTotal = computed(() => libraryStore.trackTotal);
const albums = computed<Album[]>(() => detail.value?.albums ?? []);

function openAlbum(album: Album): void {
  void router.push({ name: 'album', params: { id: album.id } });
}

const subtitle = computed(() => {
  const value = detail.value;
  if (value === null) {
    return '';
  }
  return `${formatCount(value.artist.trackCount)} 首 · ${formatCount(value.artist.albumCount)} 张专辑`;
});
</script>

<template>
  <section class="view">
    <header v-if="detail !== null" class="detail-head">
      <CoverArt
        :cover-key="detail.artist.coverKey"
        :seed="detail.artist.name"
        :size="160"
        :radius="80"
        :lazy="false"
      />
      <div class="detail-head__meta">
        <span class="detail-head__kind">艺术家</span>
        <h1 class="detail-head__title" :title="detail.artist.name">{{ detail.artist.name }}</h1>
        <p class="detail-head__sub">{{ subtitle }}</p>
        <div class="detail-head__actions">
          <button type="button" class="btn btn--primary" @click="playAll()">播放全部</button>
          <button type="button" class="btn" @click="appendAll()">加入队列</button>
        </div>
      </div>
    </header>

    <nav v-if="detail !== null" class="tabs" role="tablist">
      <button
        type="button"
        class="tabs__item"
        :class="{ 'tabs__item--active': activeTab === 'songs' }"
        role="tab"
        :aria-selected="activeTab === 'songs'"
        @click="activeTab = 'songs'"
      >
        全部歌曲
      </button>
      <button
        type="button"
        class="tabs__item"
        :class="{ 'tabs__item--active': activeTab === 'albums' }"
        role="tab"
        :aria-selected="activeTab === 'albums'"
        @click="activeTab = 'albums'"
      >
        全部专辑
      </button>
    </nav>

    <div class="view__body">
      <div v-if="loading" class="view__state">
        <Skeleton :rows="8" :row-height="44" />
      </div>
      <EmptyState
        v-else-if="error.length > 0"
        icon="warning"
        title="无法打开艺术家"
        :description="error"
        action-label="重试"
        @action="load"
      />
      <template v-else-if="activeTab === 'songs'">
        <EmptyState
          v-if="trackTotal === 0"
          icon="music"
          title="没有歌曲"
          description="该艺术家名下暂无曲目。"
        />
        <TrackTable v-else mode="artist" />
      </template>
      <div v-else class="view__scroll">
        <EmptyState
          v-if="albums.length === 0"
          icon="disc"
          title="没有专辑"
          description="该艺术家名下暂无专辑。"
        />
        <div v-else class="card-grid">
          <AlbumCard
            v-for="album in albums"
            :key="album.id"
            :album="album"
            @open="openAlbum"
            @play="playAlbum(album.id)"
          />
        </div>
      </div>
    </div>
  </section>
</template>

<script setup lang="ts">
/**
 * 搜索结果页（PRD §5.2(5)）。
 *
 * 分组展示 歌曲 / 艺术家 / 专辑 / 歌单，每组默认最多 5 条 +「查看全部」。
 * 搜索本身由 `stores/search.ts` 负责（120ms debounce + seq 取消）。
 */
import { computed, reactive, ref } from 'vue';
import { useRouter } from 'vue-router';

import PageHeader from '@/components/common/PageHeader.vue';
import EmptyState from '@/components/common/EmptyState.vue';
import CoverArt from '@/components/player/CoverArt.vue';
import IconButton from '@/components/common/IconButton.vue';
import { useSearchStore } from '@/stores/search';
import { usePlaybackStore } from '@/stores/playback';
import { useLibraryStore } from '@/stores/library';
import { formatDuration } from '@/utils/format';
import type { Album, Artist, Playlist, Track } from '@/types/models';

/** 每组默认展示条数（PRD §5.2(5)）。 */
const GROUP_LIMIT = 5;

const router = useRouter();
const searchStore = useSearchStore();
const playbackStore = usePlaybackStore();
const libraryStore = useLibraryStore();

const expanded = reactive({
  tracks: false,
  artists: false,
  albums: false,
  playlists: false,
});

/** 搜索结果整体由 `shallowRef` 持有，收藏状态改动用本地覆盖表驱动重渲染。 */
const favoriteOverrides = ref<Record<number, boolean>>({});

function favOf(track: Track): boolean {
  return favoriteOverrides.value[track.id] ?? track.favorite;
}

const result = computed(() => searchStore.result);

const tracks = computed<Track[]>(() =>
  expanded.tracks ? result.value.tracks : result.value.tracks.slice(0, GROUP_LIMIT),
);
const artists = computed<Artist[]>(() =>
  expanded.artists ? result.value.artists : result.value.artists.slice(0, GROUP_LIMIT),
);
const albums = computed<Album[]>(() =>
  expanded.albums ? result.value.albums : result.value.albums.slice(0, GROUP_LIMIT),
);
const playlists = computed<Playlist[]>(() =>
  expanded.playlists ? result.value.playlists : result.value.playlists.slice(0, GROUP_LIMIT),
);

const hasQuery = computed(() => searchStore.submitted.length > 0);
const hasResult = computed(
  () =>
    result.value.tracks.length > 0 ||
    result.value.artists.length > 0 ||
    result.value.albums.length > 0 ||
    result.value.playlists.length > 0,
);

const subtitle = computed(() => {
  if (!hasQuery.value) {
    return '在顶栏搜索框输入关键词';
  }
  if (searchStore.loading) {
    return `正在搜索「${searchStore.submitted}」…`;
  }
  return `「${searchStore.submitted}」· ${result.value.totalTracks} 首歌曲 · ${result.value.elapsedMs} ms`;
});

function playTrack(track: Track): void {
  const ids = result.value.tracks.map((item) => item.id);
  void playbackStore.playIds(ids, Math.max(0, ids.indexOf(track.id)));
}

async function toggleFavorite(track: Track): Promise<void> {
  const next = !favOf(track);
  try {
    await libraryStore.setFavorite(track.id, next);
    favoriteOverrides.value = { ...favoriteOverrides.value, [track.id]: next };
  } catch {
    // 失败时保持原状；错误提示由全局 Toast 负责
  }
}

function openArtist(artist: Artist): void {
  void router.push({ name: 'artist', params: { id: artist.id } });
}

function openAlbum(album: Album): void {
  void router.push({ name: 'album', params: { id: album.id } });
}

function openPlaylist(playlist: Playlist): void {
  void router.push({ name: 'playlist', params: { id: playlist.id } });
}

function rescan(): void {
  void libraryStore.startScan('incremental');
}
</script>

<template>
  <section class="view">
    <PageHeader title="搜索" :subtitle="subtitle" />

    <div class="view__body">
      <div v-if="!hasQuery" class="view__state">在顶栏搜索框输入歌曲、艺术家或专辑名称。</div>

      <EmptyState
        v-else-if="!hasResult && !searchStore.loading"
        icon="search"
        title="没有找到匹配的结果"
        description="请检查音乐文件夹是否已添加，或重新扫描音乐库后再试。"
        action-label="重新扫描"
        @action="rescan"
      />

      <div v-else class="view__scroll search-groups">
        <section v-if="result.tracks.length > 0" class="search-group">
          <header class="search-group__head">
            <h2 class="search-group__title">歌曲</h2>
            <button
              v-if="result.tracks.length > GROUP_LIMIT"
              type="button"
              class="btn btn--ghost btn--sm"
              @click="expanded.tracks = !expanded.tracks"
            >
              {{ expanded.tracks ? '收起' : `查看全部 ${result.tracks.length} 首` }}
            </button>
          </header>
          <div
            v-for="(track, index) in tracks"
            :key="track.id"
            class="search-row"
            role="button"
            tabindex="0"
            @dblclick="playTrack(track)"
            @keydown.enter.prevent="playTrack(track)"
          >
            <span class="search-row__index">{{ index + 1 }}</span>
            <CoverArt :cover-key="track.coverKey" :seed="track.albumTitle" :size="32" />
            <span class="search-row__main">
              <span class="search-row__title">{{ track.title }}</span>
              <span class="search-row__sub">{{ track.artistName }} · {{ track.albumTitle }}</span>
            </span>
            <span class="search-row__duration">{{ formatDuration(track.durationMs) }}</span>
            <IconButton
              :icon="favOf(track) ? 'heart-filled' : 'heart'"
              :label="favOf(track) ? '取消收藏' : '收藏'"
              size="sm"
              :active="favOf(track)"
              @click.stop="toggleFavorite(track)"
            />
            <IconButton icon="play" label="播放" size="sm" @click.stop="playTrack(track)" />
          </div>
        </section>

        <section v-if="result.artists.length > 0" class="search-group">
          <header class="search-group__head">
            <h2 class="search-group__title">艺术家</h2>
            <button
              v-if="result.artists.length > GROUP_LIMIT"
              type="button"
              class="btn btn--ghost btn--sm"
              @click="expanded.artists = !expanded.artists"
            >
              {{ expanded.artists ? '收起' : `查看全部 ${result.artists.length} 位` }}
            </button>
          </header>
          <div
            v-for="artist in artists"
            :key="artist.id"
            class="search-row"
            role="button"
            tabindex="0"
            @click="openArtist(artist)"
            @keydown.enter.prevent="openArtist(artist)"
          >
            <span class="search-row__index" />
            <span class="search-row__main">
              <span class="search-row__title">{{ artist.name }}</span>
              <span class="search-row__sub">{{ artist.trackCount }} 首 · {{ artist.albumCount }} 张专辑</span>
            </span>
          </div>
        </section>

        <section v-if="result.albums.length > 0" class="search-group">
          <header class="search-group__head">
            <h2 class="search-group__title">专辑</h2>
            <button
              v-if="result.albums.length > GROUP_LIMIT"
              type="button"
              class="btn btn--ghost btn--sm"
              @click="expanded.albums = !expanded.albums"
            >
              {{ expanded.albums ? '收起' : `查看全部 ${result.albums.length} 张` }}
            </button>
          </header>
          <div
            v-for="album in albums"
            :key="album.id"
            class="search-row"
            role="button"
            tabindex="0"
            @click="openAlbum(album)"
            @keydown.enter.prevent="openAlbum(album)"
          >
            <span class="search-row__index" />
            <CoverArt :cover-key="album.coverKey" :seed="album.title" :size="32" />
            <span class="search-row__main">
              <span class="search-row__title">{{ album.title }}</span>
              <span class="search-row__sub">
                {{ album.artistName }}{{ album.year === null ? '' : ` · ${album.year}` }}
              </span>
            </span>
          </div>
        </section>

        <section v-if="result.playlists.length > 0" class="search-group">
          <header class="search-group__head">
            <h2 class="search-group__title">歌单</h2>
            <button
              v-if="result.playlists.length > GROUP_LIMIT"
              type="button"
              class="btn btn--ghost btn--sm"
              @click="expanded.playlists = !expanded.playlists"
            >
              {{ expanded.playlists ? '收起' : `查看全部 ${result.playlists.length} 个` }}
            </button>
          </header>
          <div
            v-for="playlist in playlists"
            :key="playlist.id"
            class="search-row"
            role="button"
            tabindex="0"
            @click="openPlaylist(playlist)"
            @keydown.enter.prevent="openPlaylist(playlist)"
          >
            <span class="search-row__index" />
            <span class="search-row__main">
              <span class="search-row__title">{{ playlist.name }}</span>
              <span class="search-row__sub">{{ playlist.trackCount }} 首</span>
            </span>
          </div>
        </section>
      </div>
    </div>
  </section>
</template>

<style scoped>
.search-groups {
  display: flex;
  flex-direction: column;
  gap: var(--space-6);
  padding-top: var(--space-2);
}

.search-group {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
}

.search-group__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  padding-bottom: var(--space-2);
  border-bottom: 1px solid var(--color-border);
}

.search-group__title {
  color: var(--color-text-primary);
  font-size: var(--font-size-lg);
  font-weight: 600;
}

.search-row {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  height: 44px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  cursor: pointer;
}

.search-row:hover {
  background-color: var(--color-bg-hover);
}

.search-row__index {
  width: 24px;
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  text-align: right;
  font-variant-numeric: tabular-nums;
}

.search-row__main {
  flex: 1 1 auto;
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 1px;
}

.search-row__title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  font-weight: 500;
}

.search-row__sub {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-secondary);
  font-size: var(--font-size-sm);
}

.search-row__duration {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
  font-variant-numeric: tabular-nums;
}
</style>

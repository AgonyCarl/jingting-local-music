<script setup lang="ts">
/**
 * 专辑卡片（180×180 封面 + 专辑名 / 艺术家 / 年份）。
 *
 * PRD §5.2(2)：每格 180×180，间距 24；卡片圆角 8px，封面圆角 4px。
 */
import CoverArt from '@/components/player/CoverArt.vue';
import IconButton from '@/components/common/IconButton.vue';
import { formatCount } from '@/utils/format';
import type { Album } from '@/types/models';

const props = withDefaults(
  defineProps<{
    /** 专辑。 */
    album: Album;
    /** 封面边长（像素）。默认 180。 */
    size?: number;
  }>(),
  {
    size: 180,
  },
);

const emit = defineEmits<{
  (event: 'open', album: Album): void;
  (event: 'play', album: Album): void;
  (event: 'context-menu', album: Album, mouse: MouseEvent): void;
}>();

const meta = props.album.year !== null ? `${props.album.year}` : '';
const countText = `${formatCount(props.album.trackCount)} 首`;
</script>

<template>
  <div
    class="album-card"
    role="button"
    tabindex="0"
    :aria-label="`${album.title} - ${album.artistName}`"
    @click="emit('open', album)"
    @keydown.enter.prevent="emit('open', album)"
    @contextmenu.prevent="emit('context-menu', album, $event)"
  >
    <div class="album-card__cover" :style="{ width: `${size}px`, height: `${size}px` }">
      <CoverArt :cover-key="album.coverKey" :seed="album.title" :size="size" :radius="4" />
      <IconButton
        class="album-card__play"
        icon="play"
        :label="`播放 ${album.title}`"
        size="lg"
        primary
        @click.stop="emit('play', album)"
      />
    </div>
    <p class="album-card__title" :title="album.title">{{ album.title }}</p>
    <p class="album-card__artist" :title="album.artistName">{{ album.artistName }}</p>
    <p class="album-card__meta">{{ meta }} · {{ countText }}</p>
  </div>
</template>

<style scoped>
.album-card {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  padding: var(--space-3);
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: background-color var(--duration-fast) var(--easing-standard);
}

.album-card:hover {
  background-color: var(--color-bg-hover);
}

.album-card:focus-visible {
  outline: 2px solid var(--color-accent);
  outline-offset: 2px;
}

.album-card__cover {
  position: relative;
  margin-bottom: var(--space-2);
}

.album-card__play {
  position: absolute;
  right: var(--space-2);
  bottom: var(--space-2);
  width: 40px;
  height: 40px;
  border-radius: var(--radius-full);
  opacity: 0;
  box-shadow: 0 4px 12px var(--color-shadow);
  transition: opacity var(--duration-fast) var(--easing-standard);
}

.album-card:hover .album-card__play,
.album-card:focus-within .album-card__play {
  opacity: 1;
}

.album-card__title {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-md);
  font-weight: 600;
}

.album-card__artist {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
}

.album-card__meta {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}
</style>

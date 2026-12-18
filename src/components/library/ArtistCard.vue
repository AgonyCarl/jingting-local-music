<script setup lang="ts">
/**
 * 艺术家条目（首字母色块头像 + 名称 + 曲目数）。
 *
 * PRD §5.2(3)：无头像时用首字母色块；按字母索引分组。
 */
import { computed } from 'vue';

import { placeholderColor } from '@/utils/color';
import { formatCount } from '@/utils/format';
import type { Artist } from '@/types/models';

const props = defineProps<{
  /** 艺术家。 */
  artist: Artist;
}>();

const emit = defineEmits<{
  (event: 'open', artist: Artist): void;
  (event: 'context-menu', artist: Artist, mouse: MouseEvent): void;
}>();

const initial = computed(() => {
  const text = props.artist.name.trim();
  return text.length === 0 ? '?' : Array.from(text)[0].toUpperCase();
});

const avatarColor = computed(() => placeholderColor(props.artist.name, 46, 40));

const meta = computed(
  () =>
    `${formatCount(props.artist.trackCount)} 首 · ${formatCount(props.artist.albumCount)} 张专辑`,
);
</script>

<template>
  <div
    class="artist-card"
    role="button"
    tabindex="0"
    :aria-label="artist.name"
    @click="emit('open', artist)"
    @keydown.enter.prevent="emit('open', artist)"
    @contextmenu.prevent="emit('context-menu', artist, $event)"
  >
    <span class="artist-card__avatar" :style="{ backgroundColor: avatarColor }">
      {{ initial }}
    </span>
    <span class="artist-card__body">
      <span class="artist-card__name" :title="artist.name">{{ artist.name }}</span>
      <span class="artist-card__meta">{{ meta }}</span>
    </span>
  </div>
</template>

<style scoped>
.artist-card {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  width: 100%;
  height: 100%;
  padding: 0 var(--space-4);
  border-radius: var(--radius-md);
  cursor: pointer;
  transition: background-color var(--duration-fast) var(--easing-standard);
}

.artist-card:hover {
  background-color: var(--color-bg-hover);
}

.artist-card:focus-visible {
  outline: 2px solid var(--color-accent);
  outline-offset: 2px;
}

.artist-card__avatar {
  flex: none;
  display: flex;
  align-items: center;
  justify-content: center;
  width: 48px;
  height: 48px;
  border-radius: var(--radius-full);
  color: rgba(255, 255, 255, 0.9);
  font-size: var(--font-size-lg);
  font-weight: 600;
}

.artist-card__body {
  display: flex;
  flex-direction: column;
  min-width: 0;
  gap: 2px;
}

.artist-card__name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-size: var(--font-size-md);
  font-weight: 600;
}

.artist-card__meta {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}
</style>

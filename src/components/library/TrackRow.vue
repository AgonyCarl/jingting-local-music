<script setup lang="ts">
/**
 * 单行（封面缩略图 + 各列 + 收藏 + 更多）。
 *
 * ## 性能要点（架构 §8 / §11.8）
 * - props 全部为基本类型或 `Track` 浅对象，父级用 `v-memo` 包裹本组件；
 * - 行高固定 44px，`contain: strict`；
 * - **不写任何 transition**（hover 背景立即生效）；
 * - 封面 `loading="lazy"` + 固定尺寸，无 layout shift；
 * - 不使用深层响应式（`Track` 由 `shallowRef` 数组持有）。
 */
import { computed } from 'vue';

import CoverArt from '@/components/player/CoverArt.vue';
import IconButton from '@/components/common/IconButton.vue';
import { formatBitrate, formatDuration } from '@/utils/format';
import type { Track } from '@/types/models';

const props = withDefaults(
  defineProps<{
    /** 曲目。 */
    track: Track;
    /** 绝对行号（0 起）。 */
    index: number;
    /** 是否选中（多选）。 */
    selected?: boolean;
    /** 是否为当前播放曲目。 */
    playing?: boolean;
    /** 是否显示序号列。 */
    showIndex?: boolean;
    /** 是否显示「更多」按钮。 */
    showMore?: boolean;
    /** 是否显示位率 / 格式列（宽屏）。 */
    showFormat?: boolean;
  }>(),
  {
    selected: false,
    playing: false,
    showIndex: true,
    showMore: true,
    showFormat: false,
  },
);

const emit = defineEmits<{
  (event: 'activate', track: Track, index: number): void;
  (event: 'toggle-select', track: Track, index: number, mouse: MouseEvent): void;
  (event: 'context-menu', track: Track, index: number, mouse: MouseEvent): void;
  (event: 'toggle-favorite', track: Track): void;
  (event: 'more', track: Track, index: number, mouse: MouseEvent): void;
  (event: 'drag-start', track: Track, index: number, drag: DragEvent): void;
}>();

const duration = computed(() => formatDuration(props.track.durationMs));
const formatText = computed(
  () => `${props.track.format.toUpperCase()} · ${formatBitrate(props.track.bitrate)}`,
);
const isMissing = computed(() => props.track.status !== 0);
</script>

<template>
  <div
    class="track-row"
    :class="{
      'track-row--selected': selected,
      'track-row--playing': playing,
      'track-row--missing': isMissing,
      'track-row--with-format': showFormat,
    }"
    role="row"
    :aria-rowindex="index + 1"
    :aria-selected="selected"
    draggable="true"
    @dblclick="emit('activate', track, index)"
    @click="emit('toggle-select', track, index, $event)"
    @contextmenu.prevent="emit('context-menu', track, index, $event)"
    @dragstart="emit('drag-start', track, index, $event)"
  >
    <span v-if="showIndex" class="track-row__index" role="cell">
      <span v-if="playing" class="track-row__playing" aria-label="正在播放">▶</span>
      <template v-else>{{ index + 1 }}</template>
    </span>

    <span class="track-row__cover" role="cell">
      <CoverArt :cover-key="track.coverKey" :seed="track.albumTitle" :size="32" />
    </span>

    <span class="track-row__title" role="cell">
      <span class="track-row__title-text" :title="track.title">{{ track.title }}</span>
      <span v-if="isMissing" class="track-row__badge">文件缺失</span>
    </span>

    <span class="track-row__artist" role="cell" :title="track.artistName">
      {{ track.artistName }}
    </span>

    <span class="track-row__album" role="cell" :title="track.albumTitle">
      {{ track.albumTitle }}
    </span>

    <span v-if="showFormat" class="track-row__format" role="cell">{{ formatText }}</span>

    <span class="track-row__duration" role="cell">{{ duration }}</span>

    <span class="track-row__favorite" role="cell">
      <IconButton
        :icon="track.favorite ? 'heart-filled' : 'heart'"
        :label="track.favorite ? '取消收藏' : '收藏'"
        size="sm"
        :active="track.favorite"
        @click.stop="emit('toggle-favorite', track)"
      />
    </span>

    <span v-if="showMore" class="track-row__more" role="cell">
      <IconButton
        icon="more"
        label="更多操作"
        size="sm"
        @click.stop="emit('more', track, index, $event)"
      />
    </span>
  </div>
</template>

<style scoped>
.track-row {
  display: grid;
  grid-template-columns:
    44px
    44px
    minmax(160px, 2.4fr)
    minmax(120px, 1.4fr)
    minmax(120px, 1.4fr)
    72px
    40px
    40px;
  align-items: center;
  gap: var(--space-3);
  width: 100%;
  height: 100%;
  padding: 0 var(--space-4);
  border-bottom: 1px solid transparent;
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
  cursor: default;
  /* 架构 §8：关闭行过渡动画 */
  transition: none;
}

.track-row--with-format {
  grid-template-columns:
    44px
    44px
    minmax(160px, 2.4fr)
    minmax(120px, 1.2fr)
    minmax(120px, 1.2fr)
    140px
    72px
    40px
    40px;
}

.track-row:hover {
  background-color: var(--color-bg-hover);
}

.track-row--selected {
  background-color: var(--color-bg-selected);
}

.track-row--playing {
  color: var(--color-text-primary);
}

.track-row--playing .track-row__title-text {
  color: var(--color-accent);
}

.track-row--missing {
  opacity: 0.55;
}

.track-row__index {
  text-align: right;
  color: var(--color-text-tertiary);
  font-variant-numeric: tabular-nums;
}

.track-row__playing {
  color: var(--color-accent);
  font-size: var(--font-size-sm);
}

.track-row__cover {
  display: flex;
  align-items: center;
}

.track-row__title {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  min-width: 0;
}

.track-row__title-text {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
  color: var(--color-text-primary);
  font-weight: 500;
}

.track-row__badge {
  flex: none;
  padding: 1px var(--space-1);
  border-radius: var(--radius-sm);
  background-color: var(--color-danger-soft);
  color: var(--color-danger);
  font-size: var(--font-size-xs);
}

.track-row__artist,
.track-row__album,
.track-row__format {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.track-row__format {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}

.track-row__duration {
  text-align: right;
  color: var(--color-text-tertiary);
  font-variant-numeric: tabular-nums;
}

.track-row__favorite,
.track-row__more {
  display: flex;
  align-items: center;
  justify-content: center;
}

/* 窄屏：隐藏专辑列，保证标题列有足够宽度 */
@media (max-width: 900px) {
  .track-row {
    grid-template-columns:
      40px
      44px
      minmax(140px, 1fr)
      minmax(100px, 1fr)
      64px
      36px
      36px;
  }

  .track-row__album {
    display: none;
  }
}
</style>

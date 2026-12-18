<script setup lang="ts">
/**
 * 封面（自定义协议 URL + 占位色块）。
 *
 * - 有 `coverKey` 时用 `cover://` 协议地址渲染（架构 §2.7：不经过 IPC）；
 * - 无封面 / 加载失败时回退到「首字母 + 稳定占位色」色块；
 * - 固定尺寸 + `loading="lazy"`，避免 layout shift（架构 §8）。
 */
import { computed, ref, watch } from 'vue';

import { coverUrl } from '@/api/cover';
import { placeholderColor } from '@/utils/color';

const props = withDefaults(
  defineProps<{
    /** 封面键。 */
    coverKey?: string | null;
    /** 无封面时用于生成占位色与首字母的文本。 */
    seed: string;
    /** 渲染尺寸（像素，正方形）。 */
    size?: number;
    /** 圆角（像素）。默认 4（PRD §5.4）。 */
    radius?: number;
    /** 是否懒加载（列表内应为 true）。 */
    lazy?: boolean;
  }>(),
  {
    coverKey: null,
    size: 40,
    radius: 4,
    lazy: true,
  },
);

const emit = defineEmits<{
  (event: 'load', image: HTMLImageElement): void;
}>();

const failed = ref(false);

const src = computed(() => (failed.value ? null : coverUrl(props.coverKey)));

const bgColor = computed(() => placeholderColor(props.seed));

const initial = computed(() => {
  const text = props.seed.trim();
  if (text.length === 0) {
    return '♪';
  }
  return Array.from(text)[0].toUpperCase();
});

const fontSize = computed(() => Math.max(11, Math.round(props.size * 0.42)));

watch(
  () => props.coverKey,
  () => {
    failed.value = false;
  },
);

function onError(): void {
  failed.value = true;
}

function onLoad(event: Event): void {
  const target = event.target;
  if (target instanceof HTMLImageElement) {
    emit('load', target);
  }
}
</script>

<template>
  <div
    class="cover-art"
    :style="{
      width: `${size}px`,
      height: `${size}px`,
      borderRadius: `var(--cover-radius, ${radius}px)`,
      backgroundColor: bgColor,
    }"
  >
    <img
      v-if="src !== null"
      class="cover-art__img"
      :src="src"
      alt=""
      :width="size"
      :height="size"
      :loading="lazy ? 'lazy' : 'eager'"
      decoding="async"
      draggable="false"
      @error="onError"
      @load="onLoad"
    />
    <span v-else class="cover-art__initial" :style="{ fontSize: `${fontSize}px` }">
      {{ initial }}
    </span>
  </div>
</template>

<style scoped>
.cover-art {
  position: relative;
  flex: none;
  overflow: hidden;
  display: flex;
  align-items: center;
  justify-content: center;
  /* 固定尺寸，避免图片加载造成 layout shift */
  contain: layout paint style;
}

.cover-art__img {
  width: 100%;
  height: 100%;
  object-fit: cover;
}

.cover-art__initial {
  color: rgba(255, 255, 255, 0.86);
  font-weight: 600;
  line-height: 1;
  user-select: none;
}
</style>

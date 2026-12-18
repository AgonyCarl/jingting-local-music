<script setup lang="ts">
/**
 * 搜索输入框（Ctrl+F 聚焦）。
 *
 * 输入即触发 120ms debounce 的搜索（架构 §6.4），回车立即搜索。
 */
import { onBeforeUnmount, ref, watch } from 'vue';

import IconButton from '@/components/common/IconButton.vue';
import { useSearchStore } from '@/stores/search';
import { useUiStore } from '@/stores/ui';
import { useRouter } from 'vue-router';

const searchStore = useSearchStore();
const uiStore = useUiStore();
const router = useRouter();

const inputRef = ref<HTMLInputElement | null>(null);

watch(
  () => uiStore.searchFocusTick,
  () => {
    inputRef.value?.focus();
    inputRef.value?.select();
  },
);

function onInput(event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  searchStore.setQuery(target.value);
  if (target.value.trim().length > 0 && router.currentRoute.value.name !== 'search') {
    void router.push({ name: 'search' });
  }
}

function onSubmit(): void {
  void searchStore.run(searchStore.query);
  if (router.currentRoute.value.name !== 'search') {
    void router.push({ name: 'search' });
  }
}

function onClear(): void {
  searchStore.clear();
  inputRef.value?.focus();
}

onBeforeUnmount(() => {
  inputRef.value?.blur();
});
</script>

<template>
  <form class="search-box" role="search" @submit.prevent="onSubmit">
    <IconButton icon="search" label="搜索" size="sm" class="search-box__icon" />
    <input
      ref="inputRef"
      class="search-box__input"
      type="search"
      :value="searchStore.query"
      placeholder="搜索歌曲 / 艺术家 / 专辑"
      autocomplete="off"
      spellcheck="false"
      aria-label="搜索歌曲、艺术家或专辑"
      @input="onInput"
    />
    <IconButton
      v-if="searchStore.query.length > 0"
      icon="close"
      label="清空搜索"
      size="sm"
      @click="onClear"
    />
  </form>
</template>

<style scoped>
.search-box {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  width: 100%;
  max-width: 420px;
  height: 32px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-full);
  background-color: var(--color-bg-input);
  border: 1px solid transparent;
  transition: border-color var(--duration-fast) var(--easing-standard);
}

.search-box:focus-within {
  border-color: var(--color-accent);
}

.search-box__icon {
  pointer-events: none;
}

.search-box__input {
  flex: 1 1 auto;
  min-width: 0;
  height: 100%;
  background: transparent;
  border: none;
  outline: none;
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
}

.search-box__input::placeholder {
  color: var(--color-text-tertiary);
}

.search-box__input::-webkit-search-cancel-button {
  display: none;
}
</style>

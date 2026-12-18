<script setup lang="ts">
/**
 * 外观设置（PRD §5.2(7) / §5.4）：主题、字体大小、封面圆角。
 *
 * 主题切换走 `useTheme`（写 `<html data-theme>` + 持久化到后端）；
 * 字体大小写 `html { font-size }`（所有字号 token 以此为基准）；
 * 封面圆角写 CSS 变量 `--cover-radius`，由 `CoverArt` 读取。
 */
import { computed, watch } from 'vue';

import { useTheme } from '@/composables/useTheme';
import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import type { Theme } from '@/types/models';

const settingsStore = useSettingsStore();
const uiStore = useUiStore();
const theme = useTheme();

const THEMES: { value: Theme; label: string }[] = [
  { value: 'dark', label: '深色' },
  { value: 'light', label: '浅色' },
  { value: 'system', label: '跟随系统' },
];

const fontSize = computed(() => settingsStore.settings.fontSize);
const coverRadius = computed(() => settingsStore.settings.coverRadius);

watch(
  fontSize,
  (value) => {
    if (typeof document !== 'undefined') {
      document.documentElement.style.fontSize = `${value}px`;
    }
  },
  { immediate: true },
);

watch(
  coverRadius,
  (value) => {
    if (typeof document !== 'undefined') {
      document.documentElement.style.setProperty('--cover-radius', `${value}px`);
    }
  },
  { immediate: true },
);

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function onThemeChange(next: Theme): Promise<void> {
  try {
    await theme.setTheme(next);
  } catch (err) {
    uiStore.toast(`主题切换失败：${messageOf(err)}`, 'error');
  }
}

async function onFontSize(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  const value = Number.parseInt(target.value, 10);
  if (!Number.isFinite(value)) {
    return;
  }
  try {
    await settingsStore.update('fontSize', value);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function onCoverRadius(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  const value = Number.parseInt(target.value, 10);
  if (!Number.isFinite(value)) {
    return;
  }
  try {
    await settingsStore.update('coverRadius', value);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">外观</h2>

    <div class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">主题</span>
          <span class="row__hint">当前生效：{{ theme.resolved.value === 'dark' ? '深色' : '浅色' }}</span>
        </div>
        <div class="row__control">
          <button
            v-for="item in THEMES"
            :key="item.value"
            type="button"
            class="btn btn--sm"
            :class="{ 'btn--primary': theme.theme.value === item.value }"
            @click="onThemeChange(item.value)"
          >
            {{ item.label }}
          </button>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">字体大小</span>
          <span class="row__hint">基础字号，默认 14px</span>
        </div>
        <div class="row__control">
          <input
            type="range"
            min="12"
            max="18"
            step="1"
            :value="fontSize"
            aria-label="字体大小"
            @input="onFontSize"
          />
          <span class="row__value">{{ fontSize }}px</span>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">封面圆角</span>
          <span class="row__hint">默认 4px</span>
        </div>
        <div class="row__control">
          <input
            type="range"
            min="0"
            max="16"
            step="1"
            :value="coverRadius"
            aria-label="封面圆角"
            @input="onCoverRadius"
          />
          <span class="row__value">{{ coverRadius }}px</span>
        </div>
      </div>
    </div>
  </div>
</template>

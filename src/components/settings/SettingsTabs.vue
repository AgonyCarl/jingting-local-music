<script setup lang="ts">
/**
 * 设置页左侧标签栏（PRD §5.2(7) 的 7 个分组）。
 */
import { SETTINGS_TABS } from '@/components/settings/tabs';
import type { SettingsTabKey } from '@/components/settings/tabs';

const props = defineProps<{
  /** 当前激活的标签。 */
  modelValue: SettingsTabKey;
}>();

const emit = defineEmits<{
  (event: 'update:modelValue', value: SettingsTabKey): void;
}>();

function select(key: SettingsTabKey): void {
  if (key !== props.modelValue) {
    emit('update:modelValue', key);
  }
}
</script>

<template>
  <nav class="settings-tabs" role="tablist" aria-label="设置分组">
    <button
      v-for="tab in SETTINGS_TABS"
      :key="tab.key"
      type="button"
      class="settings-tabs__item"
      :class="{ 'settings-tabs__item--active': modelValue === tab.key }"
      role="tab"
      :aria-selected="modelValue === tab.key"
      @click="select(tab.key)"
    >
      {{ tab.label }}
    </button>
  </nav>
</template>

<style scoped>
.settings-tabs {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  width: 160px;
  padding: var(--space-4) var(--space-3);
  border-right: 1px solid var(--color-border);
  flex: none;
  overflow-y: auto;
}

.settings-tabs__item {
  height: 34px;
  padding: 0 var(--space-3);
  border-radius: var(--radius-sm);
  color: var(--color-text-secondary);
  font-size: var(--font-size-md);
  text-align: left;
  transition: background-color var(--duration-fast) var(--easing-standard),
    color var(--duration-fast) var(--easing-standard);
}

.settings-tabs__item:hover {
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
}

.settings-tabs__item--active {
  background-color: var(--color-bg-active);
  color: var(--color-text-primary);
  font-weight: 600;
}
</style>

<script setup lang="ts">
/**
 * 快捷键设置（PRD §5.2(7)）：列表 + 自定义。
 *
 * 绑定来自后端 `get_shortcuts`；点击「自定义」后按下组合键即可录入，
 * 「恢复默认」写回 `defaultAccelerator`。
 */
import { computed, ref } from 'vue';

import { SHORTCUT_TABLE } from '@/composables/useShortcuts';
import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import type { ShortcutBinding } from '@/types/models';

const settingsStore = useSettingsStore();
const uiStore = useUiStore();

/** 正在录入的 action；`null` 表示未在录入。 */
const recording = ref<string | null>(null);

const bindings = computed<ShortcutBinding[]>(() => settingsStore.shortcuts);
const hasBindings = computed(() => bindings.value.length > 0);

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function normalizeKey(key: string): string {
  switch (key) {
    case ' ':
    case 'Spacebar':
      return 'Space';
    case 'ArrowLeft':
      return 'Left';
    case 'ArrowRight':
      return 'Right';
    case 'ArrowUp':
      return 'Up';
    case 'ArrowDown':
      return 'Down';
    case 'Escape':
      return 'Esc';
    default:
      return key.length === 1 ? key.toUpperCase() : key;
  }
}

function isModifier(key: string): boolean {
  return key === 'Control' || key === 'Shift' || key === 'Alt' || key === 'Meta';
}

async function save(action: string, accelerator: string | null): Promise<void> {
  try {
    await settingsStore.setShortcut(action, accelerator);
    uiStore.toast('快捷键已保存', 'success');
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

function startRecording(action: string): void {
  recording.value = action;
}

function cancelRecording(): void {
  recording.value = null;
}

function onRecordKey(event: KeyboardEvent, binding: ShortcutBinding): void {
  event.preventDefault();
  event.stopPropagation();
  if (event.key === 'Escape') {
    cancelRecording();
    return;
  }
  if (isModifier(event.key)) {
    return;
  }
  const parts: string[] = [];
  if (event.ctrlKey || event.metaKey) {
    parts.push('Ctrl');
  }
  if (event.altKey) {
    parts.push('Alt');
  }
  if (event.shiftKey) {
    parts.push('Shift');
  }
  parts.push(normalizeKey(event.key));
  recording.value = null;
  void save(binding.action, parts.join('+'));
}

function reset(binding: ShortcutBinding): void {
  void save(binding.action, binding.defaultAccelerator);
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">快捷键</h2>
    <p class="panel__desc">
      点击「自定义」后按下新的组合键；按 Esc 取消。标记为「全局」的快捷键在窗口未激活时也生效。
    </p>

    <div v-if="hasBindings" class="panel__group">
      <div v-for="binding in bindings" :key="binding.action" class="row">
        <div class="row__label">
          <span class="row__title">
            {{ binding.description }}
            <span v-if="binding.global" class="row__hint">（全局）</span>
          </span>
          <span class="row__hint">
            当前：{{ binding.accelerator ?? '未绑定' }} · 默认：{{ binding.defaultAccelerator ?? '无' }}
          </span>
        </div>
        <div class="row__control">
          <button
            v-if="recording === binding.action"
            type="button"
            class="btn btn--primary btn--sm"
            @keydown="onRecordKey($event, binding)"
            @blur="cancelRecording"
          >
            按下组合键…
          </button>
          <template v-else>
            <button type="button" class="btn btn--sm" @click="startRecording(binding.action)">
              自定义
            </button>
            <button
              type="button"
              class="btn btn--sm btn--ghost"
              :disabled="binding.defaultAccelerator === binding.accelerator"
              @click="reset(binding)"
            >
              恢复默认
            </button>
          </template>
        </div>
      </div>
    </div>

    <div v-else class="panel__group">
      <div v-for="item in SHORTCUT_TABLE" :key="item.action" class="row">
        <div class="row__label">
          <span class="row__title">{{ item.description }}</span>
        </div>
        <div class="row__control">
          <span class="row__value">{{ item.keys }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

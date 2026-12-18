<script setup lang="ts">
/**
 * 通用设置（PRD §5.2(7)）：开机自启、语言、关闭行为、启动行为。
 */
import { computed } from 'vue';

import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import type { UiSettings } from '@/stores/settings';
import type { CloseBehavior } from '@/types/models';

const settingsStore = useSettingsStore();
const uiStore = useUiStore();

const settings = computed(() => settingsStore.settings);

const CLOSE_BEHAVIORS: { value: CloseBehavior; label: string }[] = [
  { value: 'tray', label: '最小化到托盘' },
  { value: 'quit', label: '直接退出' },
  { value: 'ask', label: '每次询问' },
];

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

async function update<K extends keyof UiSettings>(key: K, value: UiSettings[K]): Promise<void> {
  try {
    await settingsStore.update(key, value);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function onAutostart(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  try {
    await settingsStore.setAutostart(target.checked);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function onCloseBehavior(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) {
    return;
  }
  try {
    await settingsStore.setCloseBehavior(target.value as CloseBehavior);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

function onCheckbox(key: 'minimizeToTray' | 'scanOnStartup' | 'resumeOnStartup', event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  void update(key, target.checked);
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">通用</h2>

    <div class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">开机自动启动</span>
          <span class="row__hint">登录 Windows 后自动运行静听</span>
        </div>
        <div class="row__control">
          <label class="checkbox">
            <input type="checkbox" :checked="settings.autostart" @change="onAutostart" />
          </label>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">点击关闭按钮时</span>
          <span class="row__hint">选择「每次询问」时首次会弹出选择并记住</span>
        </div>
        <div class="row__control">
          <select class="select" :value="settings.closeBehavior" @change="onCloseBehavior">
            <option v-for="item in CLOSE_BEHAVIORS" :key="item.value" :value="item.value">
              {{ item.label }}
            </option>
          </select>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">最小化时隐藏到托盘</span>
        </div>
        <div class="row__control">
          <label class="checkbox">
            <input
              type="checkbox"
              :checked="settings.minimizeToTray"
              @change="onCheckbox('minimizeToTray', $event)"
            />
          </label>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">启动时扫描音乐库</span>
          <span class="row__hint">仅做增量扫描，不会重新解析未变化的文件</span>
        </div>
        <div class="row__control">
          <label class="checkbox">
            <input
              type="checkbox"
              :checked="settings.scanOnStartup"
              @change="onCheckbox('scanOnStartup', $event)"
            />
          </label>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">恢复上次播放状态</span>
          <span class="row__hint">启动后回到上次的队列与播放位置</span>
        </div>
        <div class="row__control">
          <label class="checkbox">
            <input
              type="checkbox"
              :checked="settings.resumeOnStartup"
              @change="onCheckbox('resumeOnStartup', $event)"
            />
          </label>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">语言</span>
          <span class="row__hint">当前版本仅提供简体中文</span>
        </div>
        <div class="row__control">
          <select class="select" :value="settings.language" disabled>
            <option value="zh-CN">简体中文</option>
          </select>
        </div>
      </div>
    </div>
  </div>
</template>

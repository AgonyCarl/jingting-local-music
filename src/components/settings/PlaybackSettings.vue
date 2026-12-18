<script setup lang="ts">
/**
 * 播放设置（PRD §5.2(7)）：输出设备、响度归一化、变速、播放模式。
 */
import { onMounted, ref } from 'vue';

import * as playbackApi from '@/api/playback';
import * as settingsApi from '@/api/settings';
import { PLAY_MODE_LABEL, PLAY_MODES, usePlaybackStore } from '@/stores/playback';
import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import type { DeviceInfo, PlayMode } from '@/types/models';

const playbackStore = usePlaybackStore();
const settingsStore = useSettingsStore();
const uiStore = useUiStore();

const devices = ref<DeviceInfo[]>([]);
const deviceId = ref<string>(settingsStore.settings.outputDevice ?? '');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

onMounted(async () => {
  try {
    devices.value = await playbackApi.listAudioDevices();
  } catch (err) {
    uiStore.toast(`读取音频设备失败：${messageOf(err)}`, 'warning');
  }
});

async function onDeviceChange(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) {
    return;
  }
  const next = target.value.length > 0 ? target.value : null;
  deviceId.value = target.value;
  try {
    await playbackApi.setAudioDevice(next);
    await settingsStore.update('outputDevice', next);
    uiStore.toast('输出设备已切换', 'success');
  } catch (err) {
    uiStore.toast(`切换失败：${messageOf(err)}`, 'error');
  }
}

async function onNormalize(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  try {
    await playbackStore.setNormalize(target.checked);
    await settingsApi.setSetting('normalize', target.checked);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function onTempo(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  const value = Number.parseFloat(target.value);
  if (!Number.isFinite(value)) {
    return;
  }
  try {
    await playbackStore.setTempo(value);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function onMode(event: Event): Promise<void> {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) {
    return;
  }
  try {
    await playbackStore.setMode(target.value as PlayMode);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">播放</h2>

    <div class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">音频输出设备</span>
          <span class="row__hint">切换后立即生效</span>
        </div>
        <div class="row__control">
          <select class="select" :value="deviceId" @change="onDeviceChange">
            <option value="">系统默认</option>
            <option v-for="device in devices" :key="device.id" :value="device.id">
              {{ device.name }}{{ device.isDefault ? '（默认）' : '' }}
            </option>
          </select>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">播放模式</span>
        </div>
        <div class="row__control">
          <select class="select" :value="playbackStore.mode" @change="onMode">
            <option v-for="mode in PLAY_MODES" :key="mode" :value="mode">
              {{ PLAY_MODE_LABEL[mode] }}
            </option>
          </select>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">响度归一化</span>
          <span class="row__hint">平衡不同歌曲之间的音量差异</span>
        </div>
        <div class="row__control">
          <label class="checkbox">
            <input
              type="checkbox"
              :checked="playbackStore.normalize"
              @change="onNormalize"
            />
          </label>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">变速不变调</span>
          <span class="row__hint">0.5x ~ 2.0x</span>
        </div>
        <div class="row__control">
          <input
            type="range"
            min="0.5"
            max="2"
            step="0.05"
            :value="playbackStore.tempo"
            aria-label="变速倍率"
            @input="onTempo"
          />
          <span class="row__value">{{ playbackStore.tempo.toFixed(2) }}x</span>
        </div>
      </div>
    </div>
  </div>
</template>

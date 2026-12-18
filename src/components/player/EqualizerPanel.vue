<script setup lang="ts">
/**
 * 10 段均衡器面板 `[P1]`。
 *
 * 频段：31 / 62 / 125 / 250 / 500 / 1k / 2k / 4k / 8k / 16k Hz（架构 §4.3 `EQ_FREQS`）。
 * 增益范围 ±12 dB；预设来自 `stores/settings.ts` 的 `EQ_PRESETS`。
 */
import { computed } from 'vue';

import { EQ_FREQS, EQ_PRESETS, useSettingsStore } from '@/stores/settings';
import { usePlaybackStore } from '@/stores/playback';
import { useUiStore } from '@/stores/ui';
import type { EqConfig } from '@/types/models';

const settingsStore = useSettingsStore();
const playbackStore = usePlaybackStore();
const uiStore = useUiStore();

const bands = computed(() => settingsStore.eq.bands);
const enabled = computed(() => settingsStore.eq.enabled);
const presetNames = Object.keys(EQ_PRESETS);

async function apply(next: EqConfig): Promise<void> {
  try {
    await settingsStore.saveEq(next);
    await playbackStore.applyEq(next);
  } catch (err) {
    uiStore.toast(
      `均衡器设置失败：${err instanceof Error ? err.message : String(err)}`,
      'error',
    );
  }
}

function onToggle(event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  void apply({ ...settingsStore.eq, enabled: target.checked });
}

function onPreset(event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLSelectElement)) {
    return;
  }
  const preset = target.value;
  const presetBands = EQ_PRESETS[preset];
  if (presetBands === undefined) {
    return;
  }
  void apply({ enabled: enabled.value, preset, bands: presetBands.slice() });
}

function onBand(index: number, event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  const nextBands = bands.value.slice();
  nextBands[index] = Number.parseFloat(target.value);
  void apply({ enabled: enabled.value, preset: 'custom', bands: nextBands });
}

function onReset(): void {
  void apply({ enabled: enabled.value, preset: 'flat', bands: EQ_PRESETS.flat.slice() });
}
</script>

<template>
  <section class="eq-panel">
    <header class="eq-panel__head">
      <label class="eq-panel__switch">
        <input type="checkbox" :checked="enabled" @change="onToggle" />
        <span>启用均衡器</span>
      </label>
      <select class="eq-panel__preset" :value="settingsStore.eq.preset" @change="onPreset">
        <option v-for="name in presetNames" :key="name" :value="name">{{ name }}</option>
        <option value="custom">custom</option>
      </select>
      <button type="button" class="eq-panel__reset" @click="onReset">重置</button>
    </header>

    <div class="eq-panel__bands">
      <div v-for="(freq, index) in EQ_FREQS" :key="freq" class="eq-panel__band">
        <span class="eq-panel__gain">{{ bands[index]?.toFixed(1) ?? '0.0' }}</span>
        <input
          class="eq-panel__slider"
          type="range"
          min="-12"
          max="12"
          step="0.5"
          :value="bands[index] ?? 0"
          :aria-label="`${freq} Hz 增益`"
          @input="onBand(index, $event)"
        />
        <span class="eq-panel__freq">{{ freq }}</span>
      </div>
    </div>
  </section>
</template>

<style scoped>
.eq-panel {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
  padding: var(--space-4);
}

.eq-panel__head {
  display: flex;
  align-items: center;
  gap: var(--space-3);
}

.eq-panel__switch {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  font-size: var(--font-size-base);
  cursor: pointer;
}

.eq-panel__preset {
  height: 30px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-input);
  border: 1px solid var(--color-border);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
}

.eq-panel__reset {
  margin-left: auto;
  height: 30px;
  padding: 0 var(--space-3);
  border-radius: var(--radius-sm);
  background-color: var(--color-bg-hover);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
}

.eq-panel__reset:hover {
  background-color: var(--color-bg-active);
}

.eq-panel__bands {
  display: grid;
  grid-template-columns: repeat(10, 1fr);
  gap: var(--space-2);
  align-items: end;
}

.eq-panel__band {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: var(--space-1);
}

.eq-panel__gain {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
  font-variant-numeric: tabular-nums;
}

.eq-panel__slider {
  width: 120px;
  height: 20px;
  transform: rotate(-90deg);
  margin: 56px 0;
  accent-color: var(--color-accent);
}

.eq-panel__freq {
  color: var(--color-text-secondary);
  font-size: var(--font-size-xs);
}
</style>

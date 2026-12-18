<script setup lang="ts">
/**
 * 均衡器设置（PRD §5.2(7)）：复用播放器的 10 段均衡器面板。
 */
import EqualizerPanel from '@/components/player/EqualizerPanel.vue';
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">均衡器</h2>
    <p class="panel__desc">
      10 段图形均衡器（31 Hz ~ 16 kHz），增益范围 ±12 dB。修改后立即作用于当前播放。
    </p>
    <div class="panel__group">
      <EqualizerPanel />
    </div>
  </div>
</template>

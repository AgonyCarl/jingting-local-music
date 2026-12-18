<script setup lang="ts">
/**
 * 播放模式切换（顺序 → 列表循环 → 单曲循环 → 随机）。
 */
import { computed } from 'vue';

import IconButton from '@/components/common/IconButton.vue';
import { PLAY_MODE_LABEL, usePlaybackStore } from '@/stores/playback';
import type { PlayMode } from '@/types/models';
import type { IconName } from '@/components/common/icons';

const playbackStore = usePlaybackStore();

const MODE_ICON: Record<PlayMode, IconName> = {
  sequence: 'sequence',
  loopall: 'repeat',
  loopone: 'repeat-one',
  shuffle: 'shuffle',
};

const icon = computed(() => MODE_ICON[playbackStore.mode]);
const label = computed(() => PLAY_MODE_LABEL[playbackStore.mode]);
</script>

<template>
  <IconButton
    :icon="icon"
    :label="`播放模式：${label}`"
    size="sm"
    :active="playbackStore.mode !== 'sequence'"
    @click="playbackStore.cycleMode()"
  />
</template>

<script setup lang="ts">
/**
 * 扫描进度条（顶栏下方 / 设置页共用）。
 *
 * 阶段（架构 §4.3 `ScanProgress.phase`）：
 * 0 idle / 1 walk 遍历 / 2 index 对比索引 / 3 parse 解析标签 / 4 write 写库 / 5 cover 封面 / 6 done。
 */
import { computed } from 'vue';

import { useLibraryStore } from '@/stores/library';
import { formatCount, formatDuration } from '@/utils/format';

const props = withDefaults(
  defineProps<{
    /** 是否显示取消按钮。 */
    cancellable?: boolean;
    /** 紧凑模式（顶栏内嵌）。 */
    compact?: boolean;
  }>(),
  {
    cancellable: true,
    compact: false,
  },
);

const libraryStore = useLibraryStore();

const PHASE_LABEL = ['空闲', '遍历目录', '对比索引', '解析标签', '写入数据库', '提取封面', '完成'];

const progress = computed(() => libraryStore.scanProgress);

const visible = computed(() => {
  const value = progress.value;
  return value !== null && value.phase > 0;
});

const percent = computed(() => {
  const value = progress.value;
  if (value === null || value.discovered <= 0) {
    return 0;
  }
  if (value.phase >= 6) {
    return 100;
  }
  return Math.min(100, Math.round((value.processed / value.discovered) * 100));
});

const phaseText = computed(() => {
  const value = progress.value;
  if (value === null) {
    return '';
  }
  return PHASE_LABEL[value.phase] ?? '处理中';
});

const detail = computed(() => {
  const value = progress.value;
  if (value === null) {
    return '';
  }
  return `已处理 ${formatCount(value.processed)} / 发现 ${formatCount(value.discovered)}`;
});

const stats = computed(() => {
  const value = progress.value;
  if (value === null) {
    return '';
  }
  const parts = [
    `新增 ${formatCount(value.added)}`,
    `更新 ${formatCount(value.updated)}`,
    `移除 ${formatCount(value.removed)}`,
  ];
  if (value.failed > 0) {
    parts.push(`跳过 ${formatCount(value.failed)}`);
  }
  parts.push(`耗时 ${formatDuration(value.elapsedMs)}`);
  return parts.join(' · ');
});

const running = computed(() => libraryStore.scanning);
</script>

<template>
  <div v-if="visible" class="scan-progress" :class="{ 'scan-progress--compact': compact }">
    <div class="scan-progress__head">
      <span class="scan-progress__phase">{{ phaseText }}</span>
      <span class="scan-progress__detail">{{ detail }}</span>
      <span class="scan-progress__percent">{{ percent }}%</span>
      <button
        v-if="props.cancellable && running"
        type="button"
        class="scan-progress__cancel"
        @click="libraryStore.cancelScan()"
      >
        取消
      </button>
    </div>
    <div class="scan-progress__track" role="progressbar" :aria-valuenow="percent">
      <div class="scan-progress__fill" :style="{ width: `${percent}%` }" />
    </div>
    <p v-if="!compact" class="scan-progress__stats">{{ stats }}</p>
  </div>
</template>

<style scoped>
.scan-progress {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  padding: var(--space-2) var(--space-4);
  background-color: var(--color-bg-surface);
  border-bottom: 1px solid var(--color-border);
}

.scan-progress--compact {
  padding: var(--space-1) var(--space-4);
}

.scan-progress__head {
  display: flex;
  align-items: center;
  gap: var(--space-3);
  font-size: var(--font-size-sm);
}

.scan-progress__phase {
  font-weight: 600;
  color: var(--color-text-primary);
}

.scan-progress__detail {
  color: var(--color-text-secondary);
}

.scan-progress__percent {
  margin-left: auto;
  color: var(--color-text-secondary);
  font-variant-numeric: tabular-nums;
}

.scan-progress__cancel {
  height: 22px;
  padding: 0 var(--space-2);
  border-radius: var(--radius-sm);
  color: var(--color-danger);
  font-size: var(--font-size-sm);
}

.scan-progress__cancel:hover {
  background-color: var(--color-danger-soft);
}

.scan-progress__track {
  height: 4px;
  border-radius: var(--radius-full);
  background-color: var(--color-bg-hover);
  overflow: hidden;
}

.scan-progress__fill {
  height: 100%;
  background-color: var(--color-accent);
  transition: width var(--duration-base) var(--easing-standard);
}

.scan-progress__stats {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}
</style>

<script setup lang="ts">
/**
 * 视图页头：标题 + 副标题（数量 / 说明）+ 右侧操作区。
 *
 * 统一内容区顶部样式（PRD §5.1「顶部为视图标题与操作区」）。
 */

withDefaults(
  defineProps<{
    /** 主标题。 */
    title: string;
    /** 副标题（数量、说明）。 */
    subtitle?: string;
  }>(),
  {
    subtitle: '',
  },
);
</script>

<template>
  <header class="page-header">
    <div class="page-header__main">
      <h1 class="page-header__title">{{ title }}</h1>
      <p v-if="subtitle.length > 0" class="page-header__subtitle">{{ subtitle }}</p>
    </div>
    <div class="page-header__actions">
      <slot name="actions" />
    </div>
  </header>
</template>

<style scoped>
.page-header {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: var(--space-4);
  padding: var(--space-5) var(--space-6) var(--space-3);
  flex: none;
}

.page-header__main {
  display: flex;
  flex-direction: column;
  gap: var(--space-1);
  min-width: 0;
}

.page-header__title {
  color: var(--color-text-primary);
  font-size: var(--font-size-xl);
  font-weight: 700;
  line-height: var(--line-height-tight);
}

.page-header__subtitle {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-sm);
}

.page-header__actions {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: var(--space-2);
}
</style>

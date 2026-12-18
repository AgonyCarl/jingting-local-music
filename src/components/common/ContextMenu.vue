<script setup lang="ts">
/**
 * 通用右键菜单。
 *
 * - 位置由 `ui.contextMenu.x / y` 给定，渲染时做视口越界修正；
 * - 支持子菜单（"加入歌单"）；
 * - 触发动作后由 `useContextMenu().trigger` 分发。
 */
import { computed, nextTick, ref, watch } from 'vue';

import { useUiStore } from '@/stores/ui';
import type { ContextMenuItem } from '@/stores/ui';

const props = withDefaults(
  defineProps<{
    /** 菜单宽度（像素），用于越界修正。 */
    width?: number;
  }>(),
  {
    width: 200,
  },
);

const emit = defineEmits<{
  (event: 'trigger', item: ContextMenuItem): void;
}>();

const uiStore = useUiStore();
const menuRef = ref<HTMLElement | null>(null);
const openSubmenuKey = ref<string | null>(null);

const menu = computed(() => uiStore.contextMenu);

const position = computed(() => {
  const viewportWidth = typeof window === 'undefined' ? 1280 : window.innerWidth;
  const viewportHeight = typeof window === 'undefined' ? 800 : window.innerHeight;
  const estimatedHeight = Math.min(360, menu.value.items.length * 34 + 16);
  let x = menu.value.x;
  let y = menu.value.y;
  if (x + props.width > viewportWidth - 8) {
    x = Math.max(8, viewportWidth - props.width - 8);
  }
  if (y + estimatedHeight > viewportHeight - 8) {
    y = Math.max(8, viewportHeight - estimatedHeight - 8);
  }
  return { x, y };
});

watch(
  () => menu.value.visible,
  async (visible) => {
    openSubmenuKey.value = null;
    if (visible) {
      await nextTick();
      menuRef.value?.focus();
    }
  },
);

function onItemClick(item: ContextMenuItem): void {
  if (item.disabled === true || item.separator === true) {
    return;
  }
  if (item.children !== undefined && item.children.length > 0) {
    openSubmenuKey.value = openSubmenuKey.value === item.key ? null : item.key;
    return;
  }
  emit('trigger', item);
  uiStore.closeContextMenu();
}

function onSubItemClick(item: ContextMenuItem): void {
  if (item.disabled === true) {
    return;
  }
  emit('trigger', item);
  uiStore.closeContextMenu();
}
</script>

<template>
  <Teleport to="body">
    <div
      v-if="menu.visible"
      ref="menuRef"
      class="context-menu"
      data-context-menu="true"
      tabindex="-1"
      role="menu"
      :style="{ left: `${position.x}px`, top: `${position.y}px`, width: `${width}px` }"
    >
      <template v-for="item in menu.items" :key="item.key">
        <div v-if="item.separator === true" class="context-menu__separator" role="separator" />
        <div v-else class="context-menu__group">
          <button
            type="button"
            class="context-menu__item"
            :class="{ 'context-menu__item--danger': item.danger === true }"
            :disabled="item.disabled === true"
            role="menuitem"
            @click="onItemClick(item)"
          >
            <span class="context-menu__label">{{ item.label }}</span>
            <span v-if="item.hint !== undefined" class="context-menu__hint">{{ item.hint }}</span>
            <span v-if="item.children !== undefined && item.children.length > 0" class="context-menu__arrow">
              ›
            </span>
          </button>
          <div
            v-if="
              item.children !== undefined &&
              item.children.length > 0 &&
              openSubmenuKey === item.key
            "
            class="context-menu__submenu"
          >
            <button
              v-for="child in item.children"
              :key="child.key"
              type="button"
              class="context-menu__item"
              :disabled="child.disabled === true"
              role="menuitem"
              @click="onSubItemClick(child)"
            >
              <span class="context-menu__label">{{ child.label }}</span>
            </button>
          </div>
        </div>
      </template>
    </div>
  </Teleport>
</template>

<style scoped>
.context-menu {
  position: fixed;
  z-index: var(--z-tooltip);
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background-color: var(--color-bg-elevated);
  border: 1px solid var(--color-border);
  box-shadow: 0 10px 30px var(--color-shadow);
  outline: none;
}

.context-menu__group {
  position: relative;
}

.context-menu__item {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  width: 100%;
  height: 32px;
  padding: 0 var(--space-3);
  border-radius: var(--radius-sm);
  color: var(--color-text-primary);
  font-size: var(--font-size-base);
  text-align: left;
  transition: background-color var(--duration-fast) var(--easing-standard);
}

.context-menu__item:hover:not(:disabled) {
  background-color: var(--color-bg-hover);
}

.context-menu__item:disabled {
  opacity: 0.4;
}

.context-menu__item--danger {
  color: var(--color-danger);
}

.context-menu__label {
  flex: 1 1 auto;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.context-menu__hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-size-xs);
}

.context-menu__arrow {
  color: var(--color-text-tertiary);
}

.context-menu__separator {
  height: 1px;
  margin: var(--space-1) var(--space-2);
  background-color: var(--color-border);
}

.context-menu__submenu {
  position: absolute;
  left: calc(100% - 4px);
  top: 0;
  min-width: 160px;
  padding: var(--space-1);
  border-radius: var(--radius-md);
  background-color: var(--color-bg-elevated);
  border: 1px solid var(--color-border);
  box-shadow: 0 10px 30px var(--color-shadow);
}
</style>

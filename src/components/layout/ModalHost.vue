<script setup lang="ts">
/**
 * 全局弹层宿主：按 `ui.modal.component` 名称渲染对应的弹层内容组件。
 *
 * 弹层内容组件统一接收 `payload`（`ui.openModal(title, component, payload)`）。
 * 组件名 → 组件的映射表在此集中维护（架构 §11.6：组件不得直接 invoke）。
 */
import { computed } from 'vue';
import type { Component } from 'vue';

import Modal from '@/components/common/Modal.vue';
import ImportMusicModal from '@/components/modals/ImportMusicModal.vue';
import CreatePlaylistModal from '@/components/modals/CreatePlaylistModal.vue';
import TagEditorModal from '@/components/modals/TagEditorModal.vue';
import ConfirmModal from '@/components/modals/ConfirmModal.vue';
import { useUiStore } from '@/stores/ui';

const uiStore = useUiStore();

const REGISTRY: Record<string, Component> = {
  'import-music': ImportMusicModal,
  'create-playlist': CreatePlaylistModal,
  'tag-editor': TagEditorModal,
  confirm: ConfirmModal,
};

const current = computed<Component | null>(() => {
  const name = uiStore.modal.component;
  if (name === null) {
    return null;
  }
  return REGISTRY[name] ?? null;
});
</script>

<template>
  <Modal
    :visible="uiStore.modal.visible && current !== null"
    :title="uiStore.modal.title"
    @close="uiStore.closeModal()"
  >
    <component :is="current" v-if="current !== null" :payload="uiStore.modal.payload" />
  </Modal>
</template>

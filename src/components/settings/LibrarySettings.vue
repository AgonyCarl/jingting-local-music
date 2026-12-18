<script setup lang="ts">
/**
 * 音乐库设置（PRD §5.2(7)）：音乐文件夹、扫描、文件类型过滤、维护操作。
 */
import { computed, onMounted } from 'vue';

import ScanProgress from '@/components/common/ScanProgress.vue';
import * as libraryApi from '@/api/library';
import { useLibraryStore } from '@/stores/library';
import { useSettingsStore } from '@/stores/settings';
import { useUiStore } from '@/stores/ui';
import { formatCount, formatDateTime } from '@/utils/format';
import type { SourceFolder } from '@/types/models';

/** 支持的扩展名候选（勾选后写入 `supportedExtensions`）。 */
const KNOWN_EXTENSIONS = ['mp3', 'flac', 'wav', 'ogg', 'm4a', 'aac', 'wma', 'ape', 'opus'];

const libraryStore = useLibraryStore();
const settingsStore = useSettingsStore();
const uiStore = useUiStore();

const folders = computed(() => libraryStore.folders);
const extensions = computed(() => settingsStore.settings.supportedExtensions);

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

onMounted(() => {
  void libraryStore.loadFolders();
  void libraryStore.pullScanProgress();
});

function folderMeta(folder: SourceFolder): string {
  const parts = [`${formatCount(folder.trackCount)} 首`];
  parts.push(folder.enabled ? '已启用' : '已停用');
  parts.push(folder.lastScanAt === null ? '尚未扫描' : `上次扫描 ${formatDateTime(folder.lastScanAt)}`);
  return parts.join(' · ');
}

function confirmRemove(folder: SourceFolder, removeTracks: boolean): void {
  uiStore.openModal(removeTracks ? '移除音乐源并删除曲目' : '移除音乐源', 'confirm', {
    message: removeTracks
      ? `确定移除「${folder.path}」并从曲库删除其曲目吗？磁盘上的文件不会被删除。`
      : `确定移除「${folder.path}」吗？已入库的曲目会保留。`,
    confirmLabel: '移除',
    danger: true,
    onConfirm: async (): Promise<void> => {
      await libraryStore.removeFolder(folder.id, removeTracks);
      uiStore.toast('音乐源已移除', 'success');
    },
  });
}

async function runScan(mode: 'full' | 'incremental'): Promise<void> {
  try {
    await libraryStore.startScan(mode);
  } catch (err) {
    uiStore.toast(`扫描失败：${messageOf(err)}`, 'error');
  }
}

async function toggleExtension(ext: string, checked: boolean): Promise<void> {
  const current = extensions.value;
  const next = checked
    ? Array.from(new Set([...current, ext]))
    : current.filter((item) => item !== ext);
  try {
    await settingsStore.update('supportedExtensions', next);
  } catch (err) {
    uiStore.toast(`保存失败：${messageOf(err)}`, 'error');
  }
}

async function maintenance(action: 'rebuild' | 'mark' | 'purge'): Promise<void> {
  try {
    if (action === 'rebuild') {
      await libraryApi.rebuildSearchIndex();
      uiStore.toast('搜索索引已重建', 'success');
      return;
    }
    if (action === 'mark') {
      const count = await libraryApi.markMissingFiles();
      uiStore.toast(`已标记 ${count} 个缺失文件`, 'success');
      await libraryStore.refresh();
      return;
    }
    const count = await libraryApi.purgeMissingFiles();
    uiStore.toast(`已清理 ${count} 个缺失文件`, 'success');
    await libraryStore.refresh();
  } catch (err) {
    uiStore.toast(`操作失败：${messageOf(err)}`, 'error');
  }
}

function onExtensionChange(ext: string, event: Event): void {
  const target = event.target;
  if (!(target instanceof HTMLInputElement)) {
    return;
  }
  void toggleExtension(ext, target.checked);
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">音乐库</h2>

    <section class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">音乐文件夹</span>
          <span class="row__hint">扫描会递归所有子目录</span>
        </div>
        <div class="row__control">
          <button
            type="button"
            class="btn btn--primary"
            @click="uiStore.openModal('导入音乐', 'import-music')"
          >
            添加文件夹
          </button>
        </div>
      </div>

      <div class="row">
        <div v-if="folders.length === 0" class="row__label">
          <span class="row__hint">还没有音乐源。</span>
        </div>
        <div v-else class="folder-list" style="width: 100%">
          <div v-for="folder in folders" :key="folder.id" class="folder-item">
            <span class="folder-item__path" :title="folder.path">{{ folder.path }}</span>
            <span class="folder-item__meta">{{ folderMeta(folder) }}</span>
            <button type="button" class="btn btn--sm" @click="confirmRemove(folder, false)">
              移除
            </button>
            <button
              type="button"
              class="btn btn--sm btn--danger"
              @click="confirmRemove(folder, true)"
            >
              移除并删曲目
            </button>
          </div>
        </div>
      </div>
    </section>

    <section class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">扫描</span>
          <span class="row__hint">增量扫描只处理新增与变化的文件</span>
        </div>
        <div class="row__control">
          <button
            type="button"
            class="btn"
            :disabled="libraryStore.scanning"
            @click="runScan('incremental')"
          >
            增量扫描
          </button>
          <button
            type="button"
            class="btn"
            :disabled="libraryStore.scanning"
            @click="runScan('full')"
          >
            全量扫描
          </button>
          <button
            type="button"
            class="btn btn--ghost"
            :disabled="!libraryStore.scanning"
            @click="libraryStore.cancelScan()"
          >
            取消
          </button>
        </div>
      </div>
      <div class="row">
        <ScanProgress :cancellable="false" />
      </div>
    </section>

    <section class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">文件类型过滤</span>
          <span class="row__hint">只扫描勾选的扩展名</span>
        </div>
        <div class="row__control">
          <div class="chip-group">
            <label v-for="ext in KNOWN_EXTENSIONS" :key="ext" class="checkbox">
              <input
                type="checkbox"
                :checked="extensions.includes(ext)"
                @change="onExtensionChange(ext, $event)"
              />
              <span>{{ ext }}</span>
            </label>
          </div>
        </div>
      </div>
    </section>

    <section class="panel__group">
      <div class="row">
        <div class="row__label">
          <span class="row__title">维护</span>
          <span class="row__hint">重建索引 / 处理被移动或删除的文件</span>
        </div>
        <div class="row__control">
          <button type="button" class="btn" @click="maintenance('rebuild')">重建搜索索引</button>
          <button type="button" class="btn" @click="maintenance('mark')">标记缺失文件</button>
          <button type="button" class="btn btn--danger" @click="maintenance('purge')">
            清理缺失文件
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

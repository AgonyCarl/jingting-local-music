<script setup lang="ts">
/**
 * 关于（PRD §5.2(7)）：版本、目录、便携模式、WebView2 状态、开源许可。
 *
 * 全部信息来自本地后端命令，不含任何联网行为。
 */
import { onMounted, ref } from 'vue';

import * as libraryApi from '@/api/library';
import * as settingsApi from '@/api/settings';
import { useUiStore } from '@/stores/ui';
import { formatFileSize } from '@/utils/format';
import type { AppInfo, WebView2Status } from '@/types/models';

/** 第三方组件许可（仅列名称与许可类型，不含任何外链）。 */
const LICENSES: { name: string; license: string }[] = [
  { name: 'Tauri', license: 'MIT / Apache-2.0' },
  { name: 'Vue', license: 'MIT' },
  { name: 'Vue Router', license: 'MIT' },
  { name: 'Pinia', license: 'MIT' },
  { name: 'TanStack Virtual', license: 'MIT' },
  { name: 'Vite', license: 'MIT' },
];

const uiStore = useUiStore();

const info = ref<AppInfo | null>(null);
const webview = ref<WebView2Status | null>(null);
const loading = ref(true);

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

onMounted(async () => {
  loading.value = true;
  try {
    info.value = await libraryApi.getAppInfo();
  } catch (err) {
    uiStore.toast(`读取应用信息失败：${messageOf(err)}`, 'warning');
  }
  try {
    webview.value = await settingsApi.checkWebview2();
  } catch {
    webview.value = null;
  } finally {
    loading.value = false;
  }
});

async function openPath(path: string): Promise<void> {
  try {
    await settingsApi.openPathExternally(path);
  } catch (err) {
    uiStore.toast(`打开失败：${messageOf(err)}`, 'error');
  }
}
</script>

<template>
  <div class="panel">
    <h2 class="panel__title">关于</h2>
    <p class="panel__desc">静听 · 纯本地、零联网的 Windows 桌面音乐播放器。</p>

    <div class="panel__group">
      <div class="row">
        <dl v-if="info !== null" class="definition-list" style="width: 100%">
          <dt>版本</dt>
          <dd>{{ info.version }}</dd>
          <dt>运行模式</dt>
          <dd>{{ info.portable ? '便携模式' : '安装模式' }}</dd>
          <dt>数据目录</dt>
          <dd :title="info.dataDir">{{ info.dataDir }}</dd>
          <dt>日志目录</dt>
          <dd :title="info.logDir">{{ info.logDir }}</dd>
          <dt>封面缓存</dt>
          <dd :title="info.coverDir">{{ info.coverDir }}</dd>
          <dt>数据库大小</dt>
          <dd>{{ formatFileSize(info.dbSizeBytes) }}</dd>
          <dt>可执行文件</dt>
          <dd :title="info.exePath">{{ info.exePath }}</dd>
        </dl>
        <p v-else class="row__hint">{{ loading ? '正在读取…' : '无法读取应用信息' }}</p>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">目录快捷入口</span>
          <span class="row__hint">用系统默认程序打开</span>
        </div>
        <div class="row__control">
          <button
            type="button"
            class="btn btn--sm"
            :disabled="info === null"
            @click="info !== null && openPath(info.dataDir)"
          >
            数据目录
          </button>
          <button
            type="button"
            class="btn btn--sm"
            :disabled="info === null"
            @click="info !== null && openPath(info.logDir)"
          >
            日志目录
          </button>
        </div>
      </div>

      <div class="row">
        <div class="row__label">
          <span class="row__title">WebView2 运行时</span>
          <span class="row__hint">界面渲染所需的系统组件</span>
        </div>
        <div class="row__control">
          <span class="row__value">
            {{
              webview === null
                ? '未知'
                : webview.installed
                  ? `已安装 ${webview.version ?? ''}`
                  : '未安装'
            }}
          </span>
        </div>
      </div>
    </div>

    <h3 class="panel__title">开源许可</h3>
    <div class="panel__group">
      <div v-for="item in LICENSES" :key="item.name" class="row">
        <div class="row__label">
          <span class="row__title">{{ item.name }}</span>
        </div>
        <div class="row__control">
          <span class="row__value">{{ item.license }}</span>
        </div>
      </div>
    </div>
  </div>
</template>

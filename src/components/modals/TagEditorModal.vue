<script setup lang="ts">
/**
 * 编辑曲目信息弹层（单曲 / 批量）。
 *
 * `payload = { trackIds: number[] }`。
 * - 单曲：预填现有标签，可清空字段（空串按「清空」提交）；
 * - 批量：留空的字段不改，只提交填写了的字段。
 */
import { computed, onMounted, ref } from 'vue';

import * as libraryApi from '@/api/library';
import { useLibraryStore } from '@/stores/library';
import { useUiStore } from '@/stores/ui';
import type { TagPatch, Track } from '@/types/models';

interface TagEditorPayload {
  trackIds?: number[];
}

const props = defineProps<{
  /** 弹层载荷。 */
  payload?: unknown;
}>();

const libraryStore = useLibraryStore();
const uiStore = useUiStore();

const payload = computed<TagEditorPayload>(() => {
  const raw = props.payload;
  if (raw !== null && typeof raw === 'object') {
    return raw as TagEditorPayload;
  }
  return {};
});

const trackIds = computed<number[]>(() => payload.value.trackIds ?? []);
const single = computed(() => trackIds.value.length === 1);

const title = ref('');
const artist = ref('');
const album = ref('');
const genre = ref('');
const year = ref('');
const trackNo = ref('');
const discNo = ref('');
const writeToFile = ref(false);

const busy = ref(false);
const error = ref('');

function messageOf(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

function fill(track: Track): void {
  title.value = track.title;
  artist.value = track.artistName;
  album.value = track.albumTitle;
  genre.value = track.genre;
  year.value = track.year === null ? '' : String(track.year);
  trackNo.value = track.trackNo === null ? '' : String(track.trackNo);
  discNo.value = track.discNo === null ? '' : String(track.discNo);
}

onMounted(async () => {
  if (!single.value) {
    return;
  }
  try {
    const tracks = await libraryApi.getTracks(trackIds.value);
    const first = tracks[0];
    if (first !== undefined) {
      fill(first);
    }
  } catch (err) {
    error.value = messageOf(err);
  }
});

function parseIntOrNull(text: string): number | null {
  const trimmed = text.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const value = Number.parseInt(trimmed, 10);
  return Number.isFinite(value) ? value : null;
}

/** 构造补丁：单曲提交全部字段；批量只提交非空字段。 */
function buildPatch(): TagPatch {
  const patch: TagPatch = { writeToFile: writeToFile.value };
  const assignText = (key: 'title' | 'artist' | 'album' | 'genre', value: string): void => {
    if (single.value || value.trim().length > 0) {
      patch[key] = value.trim();
    }
  };
  assignText('title', title.value);
  assignText('artist', artist.value);
  assignText('album', album.value);
  assignText('genre', genre.value);

  const assignNumber = (key: 'year' | 'trackNo' | 'discNo', value: string): void => {
    const parsed = parseIntOrNull(value);
    if (single.value || value.trim().length > 0) {
      patch[key] = parsed;
    }
  };
  assignNumber('year', year.value);
  assignNumber('trackNo', trackNo.value);
  assignNumber('discNo', discNo.value);

  return patch;
}

async function submit(): Promise<void> {
  if (trackIds.value.length === 0) {
    error.value = '没有选中任何曲目';
    return;
  }
  error.value = '';
  busy.value = true;
  try {
    const patch = buildPatch();
    if (single.value) {
      await libraryApi.updateTrackTags(trackIds.value[0], patch);
      uiStore.toast('曲目信息已更新', 'success');
    } else {
      const updated = await libraryApi.batchUpdateTags(trackIds.value, patch);
      uiStore.toast(`已更新 ${updated} 首曲目`, 'success');
    }
    await libraryStore.refresh();
    uiStore.closeModal();
  } catch (err) {
    error.value = messageOf(err);
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <form class="tag-editor" @submit.prevent="submit">
    <p class="tag-editor__hint">
      {{
        single
          ? '修改会立即写入曲库。'
          : `已选中 ${trackIds.length} 首曲目：留空的字段保持不变。`
      }}
    </p>

    <div class="tag-editor__grid">
      <label class="field">
        <span class="field__label">标题</span>
        <input v-model="title" class="input" type="text" maxlength="300" />
      </label>
      <label class="field">
        <span class="field__label">艺术家</span>
        <input v-model="artist" class="input" type="text" maxlength="300" />
      </label>
      <label class="field">
        <span class="field__label">专辑</span>
        <input v-model="album" class="input" type="text" maxlength="300" />
      </label>
      <label class="field">
        <span class="field__label">流派</span>
        <input v-model="genre" class="input" type="text" maxlength="120" />
      </label>
      <label class="field">
        <span class="field__label">年份</span>
        <input v-model="year" class="input" type="number" inputmode="numeric" />
      </label>
      <label class="field">
        <span class="field__label">音轨号</span>
        <input v-model="trackNo" class="input" type="number" inputmode="numeric" />
      </label>
      <label class="field">
        <span class="field__label">碟片号</span>
        <input v-model="discNo" class="input" type="number" inputmode="numeric" />
      </label>
    </div>

    <label class="checkbox">
      <input v-model="writeToFile" type="checkbox" />
      <span>同时写回文件标签（会修改磁盘上的音频文件）</span>
    </label>

    <p v-if="error.length > 0" class="tag-editor__error">{{ error }}</p>

    <div class="tag-editor__actions">
      <button type="submit" class="btn btn--primary" :disabled="busy">保存</button>
      <button type="button" class="btn btn--ghost" @click="uiStore.closeModal()">取消</button>
    </div>
  </form>
</template>

<style scoped>
.tag-editor {
  display: flex;
  flex-direction: column;
  gap: var(--space-4);
}

.tag-editor__hint {
  color: var(--color-text-secondary);
  font-size: var(--font-size-base);
}

.tag-editor__grid {
  display: grid;
  grid-template-columns: repeat(2, minmax(0, 1fr));
  gap: var(--space-3);
}

.tag-editor__error {
  color: var(--color-danger);
  font-size: var(--font-size-sm);
}

.tag-editor__actions {
  display: flex;
  gap: var(--space-2);
}
</style>

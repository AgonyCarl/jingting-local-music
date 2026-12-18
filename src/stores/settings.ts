/**
 * 设置状态：主题、关闭行为、播放偏好、均衡器、快捷键、外观。
 *
 * 持久化全部走后端 `set_setting` / `set_theme`（重启后由后端恢复）。
 * 主题的即时生效由 `composables/useTheme.ts` 负责。
 */

import { computed, ref } from 'vue';
import { defineStore } from 'pinia';

import * as settingsApi from '@/api/settings';
import { onSettingsChanged } from '@/api/events';
import type {
  CloseBehavior,
  EqConfig,
  ShortcutBinding,
  Theme,
} from '@/types/models';

/** 前端关心的设置项（后端 `get_settings` 返回 KV，这里做类型化映射）。 */
export interface UiSettings {
  theme: Theme;
  closeBehavior: CloseBehavior;
  autostart: boolean;
  minimizeToTray: boolean;
  scanOnStartup: boolean;
  watchFolders: boolean;
  resumeOnStartup: boolean;
  supportedExtensions: string[];
  fontSize: number;
  coverRadius: number;
  language: string;
  outputDevice: string | null;
}

/** 默认设置。 */
export function defaultSettings(): UiSettings {
  return {
    theme: 'dark',
    closeBehavior: 'tray',
    autostart: false,
    minimizeToTray: true,
    scanOnStartup: false,
    watchFolders: true,
    resumeOnStartup: true,
    supportedExtensions: ['mp3', 'flac', 'wav', 'ogg', 'm4a'],
    fontSize: 14,
    coverRadius: 4,
    language: 'zh-CN',
    outputDevice: null,
  };
}

/** 均衡器预设（dB，10 段：31/62/125/250/500/1k/2k/4k/8k/16k）。 */
export const EQ_PRESETS: Record<string, number[]> = {
  flat: [0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  pop: [-1, 0, 2, 4, 3, 1, -1, -1, 1, 2],
  rock: [5, 4, 2, -1, -2, 0, 2, 4, 5, 5],
  jazz: [3, 2, 1, 2, -1, -1, 0, 1, 3, 4],
  classical: [4, 3, 2, 1, -1, -1, 0, 2, 3, 4],
  bass: [6, 5, 3, 1, 0, 0, 0, 0, 0, 0],
  treble: [0, 0, 0, 0, 0, 1, 3, 5, 6, 7],
  vocal: [-2, -1, 1, 3, 4, 3, 1, 0, -1, -2],
};

/** 均衡器频段标签。 */
export const EQ_FREQS = ['31', '62', '125', '250', '500', '1k', '2k', '4k', '8k', '16k'];

function asBool(value: unknown, fallback: boolean): boolean {
  return typeof value === 'boolean' ? value : fallback;
}

function asNumber(value: unknown, fallback: number): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function asString<T extends string>(value: unknown, fallback: T): T {
  return typeof value === 'string' ? (value as T) : fallback;
}

export const useSettingsStore = defineStore('settings', () => {
  /** 类型化后的设置。 */
  const settings = ref<UiSettings>(defaultSettings());

  /** 快捷键绑定。 */
  const shortcuts = ref<ShortcutBinding[]>([]);

  /** 均衡器配置。 */
  const eq = ref<EqConfig>({ enabled: false, preset: 'flat', bands: EQ_PRESETS.flat.slice() });

  /** 是否已加载。 */
  const loaded = ref(false);

  /** 最近一次错误。 */
  const error = ref<string | null>(null);

  const theme = computed(() => settings.value.theme);

  /** 把后端 KV 映射为类型化设置。 */
  function applyRaw(raw: Record<string, unknown>): void {
    const base = defaultSettings();
    settings.value = {
      theme: asString<Theme>(raw.theme, base.theme),
      closeBehavior: asString<CloseBehavior>(raw.closeBehavior, base.closeBehavior),
      autostart: asBool(raw.autostart, base.autostart),
      minimizeToTray: asBool(raw.minimizeToTray, base.minimizeToTray),
      scanOnStartup: asBool(raw.scanOnStartup, base.scanOnStartup),
      watchFolders: asBool(raw.watchFolders, base.watchFolders),
      resumeOnStartup: asBool(raw.resumeOnStartup, base.resumeOnStartup),
      supportedExtensions: Array.isArray(raw.supportedExtensions)
        ? (raw.supportedExtensions as string[])
        : base.supportedExtensions,
      fontSize: asNumber(raw.fontSize, base.fontSize),
      coverRadius: asNumber(raw.coverRadius, base.coverRadius),
      language: asString(raw.language, base.language),
      outputDevice: typeof raw.outputDevice === 'string' ? raw.outputDevice : null,
    };
    if (raw.eq !== null && typeof raw.eq === 'object') {
      const rawEq = raw.eq as Partial<EqConfig>;
      eq.value = {
        enabled: asBool(rawEq.enabled, false),
        preset: asString(rawEq.preset, 'flat'),
        bands: Array.isArray(rawEq.bands) && rawEq.bands.length === 10
          ? (rawEq.bands as number[])
          : EQ_PRESETS.flat.slice(),
      };
    }
  }

  /** 拉取全部设置与快捷键。 */
  async function load(): Promise<void> {
    error.value = null;
    try {
      const [raw, bindings] = await Promise.all([
        settingsApi.getSettings(),
        settingsApi.getShortcuts(),
      ]);
      applyRaw(raw);
      shortcuts.value = bindings;
      loaded.value = true;
    } catch (err) {
      error.value = err instanceof Error ? err.message : String(err);
    }
  }

  /** 写入单项设置（乐观更新 + 持久化）。 */
  async function update<K extends keyof UiSettings>(key: K, value: UiSettings[K]): Promise<void> {
    settings.value = { ...settings.value, [key]: value };
    await settingsApi.setSetting(key, value);
  }

  /** 切换主题。 */
  async function setTheme(next: Theme): Promise<void> {
    settings.value = { ...settings.value, theme: next };
    await settingsApi.setTheme(next);
  }

  /** 切换开机自启。 */
  async function setAutostart(enabled: boolean): Promise<void> {
    settings.value = { ...settings.value, autostart: enabled };
    await settingsApi.setAutostart(enabled);
  }

  /** 切换关闭行为。 */
  async function setCloseBehavior(behavior: CloseBehavior): Promise<void> {
    settings.value = { ...settings.value, closeBehavior: behavior };
    await settingsApi.setCloseBehavior(behavior);
  }

  /** 保存均衡器配置。 */
  async function saveEq(config: EqConfig): Promise<void> {
    eq.value = config;
    await settingsApi.setSetting('eq', config);
  }

  /** 自定义快捷键 `[P1]`。 */
  async function setShortcut(action: string, accelerator: string | null): Promise<void> {
    await settingsApi.setShortcut(action, accelerator);
    shortcuts.value = shortcuts.value.map((item) =>
      item.action === action ? { ...item, accelerator } : item,
    );
  }

  let unsubscribe: (() => void) | null = null;

  /** 订阅设置变更事件（托盘 / 后端侧改动）。 */
  function bindEvents(): void {
    if (unsubscribe !== null) {
      return;
    }
    unsubscribe = onSettingsChanged(({ key, value }) => {
      if (key in settings.value) {
        settings.value = { ...settings.value, [key]: value } as UiSettings;
      }
    });
  }

  /** 取消订阅。 */
  function unbindEvents(): void {
    if (unsubscribe !== null) {
      unsubscribe();
      unsubscribe = null;
    }
  }

  return {
    settings,
    shortcuts,
    eq,
    loaded,
    error,
    theme,
    load,
    update,
    setTheme,
    setAutostart,
    setCloseBehavior,
    saveEq,
    setShortcut,
    bindEvents,
    unbindEvents,
  };
});

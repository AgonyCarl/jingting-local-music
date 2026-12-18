/**
 * 主题切换与持久化（PRD §5.4）。
 *
 * - `theme = 'dark' | 'light' | 'system'`；
 * - `system` 时跟随 `prefers-color-scheme`，并监听系统变化；
 * - 生效方式：给 `<html>` 写 `data-theme`（`styles/themes.css` 据此覆盖 CSS 变量）；
 * - 持久化：后端 `set_theme`（重启后由 `get_settings` 恢复）。
 */

import { computed, onBeforeUnmount, onMounted, watch } from 'vue';
import type { ComputedRef } from 'vue';

import { useSettingsStore } from '@/stores/settings';
import type { Theme } from '@/types/models';

/** 实际生效的主题（`system` 会被解析为 `dark` / `light`）。 */
export type ResolvedTheme = 'dark' | 'light';

/** `useTheme` 的返回值。 */
export interface ThemeApi {
  /** 用户选择的主题。 */
  theme: ComputedRef<Theme>;
  /** 实际生效的主题。 */
  resolved: ComputedRef<ResolvedTheme>;
  /** 切换到指定主题。 */
  setTheme: (theme: Theme) => Promise<void>;
  /** 在深 / 浅之间一键切换。 */
  toggle: () => Promise<void>;
}

const mediaQuery = '(prefers-color-scheme: dark)';

/** 把主题写到 DOM。 */
function applyToDom(resolved: ResolvedTheme): void {
  if (typeof document === 'undefined') {
    return;
  }
  document.documentElement.setAttribute('data-theme', resolved);
}

/**
 * 主题管理。在应用根组件调用一次即可（内部写 DOM，全局生效）。
 */
export function useTheme(): ThemeApi {
  const settingsStore = useSettingsStore();

  const prefersDark =
    typeof window !== 'undefined' && typeof window.matchMedia === 'function'
      ? window.matchMedia(mediaQuery)
      : null;

  const systemDark = computed<boolean>(() => prefersDark?.matches ?? true);

  const theme = computed<Theme>(() => settingsStore.settings.theme);

  const resolved = computed<ResolvedTheme>(() => {
    if (theme.value === 'system') {
      return systemDark.value ? 'dark' : 'light';
    }
    return theme.value;
  });

  watch(
    resolved,
    (value) => {
      applyToDom(value);
    },
    { immediate: true },
  );

  const onSystemChange = (): void => {
    // systemDark 依赖 matchMedia 的 matches，这里只需触发一次依赖刷新
    applyToDom(resolved.value);
  };

  onMounted(() => {
    prefersDark?.addEventListener('change', onSystemChange);
  });

  onBeforeUnmount(() => {
    prefersDark?.removeEventListener('change', onSystemChange);
  });

  async function setTheme(next: Theme): Promise<void> {
    applyToDom(next === 'system' ? (systemDark.value ? 'dark' : 'light') : next);
    await settingsStore.setTheme(next);
  }

  async function toggle(): Promise<void> {
    await setTheme(resolved.value === 'dark' ? 'light' : 'dark');
  }

  return { theme, resolved, setTheme, toggle };
}

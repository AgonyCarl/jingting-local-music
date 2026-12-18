/**
 * 设置与系统命令封装。
 */

import { call } from '@/api/gateway';
import type {
  CloseBehavior,
  ImportResult,
  ShortcutBinding,
  Theme,
  WebView2Status,
} from '@/types/models';

/* ---------- 设置 ---------- */

/** 读取全部设置（KV）。 */
export function getSettings(): Promise<Record<string, unknown>> {
  return call('get_settings');
}

/** 写入单项设置。 */
export function setSetting(key: string, value: unknown): Promise<void> {
  return call('set_setting', { key, value });
}

/** 切换主题。 */
export function setTheme(theme: Theme): Promise<void> {
  return call('set_theme', { theme });
}

/** 读取快捷键绑定。 */
export function getShortcuts(): Promise<ShortcutBinding[]> {
  return call('get_shortcuts');
}

/** 自定义快捷键 `[P1]`。 */
export function setShortcut(action: string, accelerator: string | null): Promise<void> {
  return call('set_shortcut', { action, accelerator });
}

/** 开机自启。 */
export function setAutostart(enabled: boolean): Promise<void> {
  return call('set_autostart', { enabled });
}

/** 关闭按钮行为。 */
export function setCloseBehavior(behavior: CloseBehavior): Promise<void> {
  return call('set_close_behavior', { behavior });
}

/* ---------- 系统 ---------- */

/** 应用版本号。 */
export function getVersion(): Promise<string> {
  return call('get_version');
}

/** 用系统默认程序打开路径。 */
export function openPathExternally(path: string): Promise<void> {
  return call('open_path_externally', { path });
}

/** 导入拖入 / 文件关联传入的路径。 */
export function importDroppedPaths(
  paths: string[],
  playlistId?: number | null,
): Promise<ImportResult> {
  return call('import_dropped_paths', { paths, playlistId: playlistId ?? null });
}

/** 取走启动时由文件关联 / 命令行传入的路径（前端启动时取一次）。 */
export function takeLaunchFiles(): Promise<string[]> {
  return call('take_launch_files');
}

/** 切换迷你模式窗口 `[P1]`。 */
export function setMiniMode(enabled: boolean): Promise<void> {
  return call('set_mini_mode', { enabled });
}

/** 切换全屏。 */
export function setFullscreen(enabled: boolean): Promise<void> {
  return call('set_fullscreen', { enabled });
}

/** 退出应用。 */
export function quitApp(): Promise<void> {
  return call('quit_app');
}

/** 检测 WebView2 运行时（诊断用，不联网）。 */
export function checkWebview2(): Promise<WebView2Status> {
  return call('check_webview2');
}

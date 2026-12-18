/**
 * 设置页标签页定义（PRD §5.2(7)）。
 *
 * 单独放一个 `.ts`，避免在 `.vue` 里跨文件导出类型时受 SFC 编译限制。
 */

/** 设置页标签键。 */
export type SettingsTabKey =
  | 'general'
  | 'library'
  | 'playback'
  | 'equalizer'
  | 'shortcut'
  | 'appearance'
  | 'about';

/** 标签项。 */
export interface SettingsTabItem {
  key: SettingsTabKey;
  label: string;
}

/** 标签列表（顺序即展示顺序）。 */
export const SETTINGS_TABS: SettingsTabItem[] = [
  { key: 'general', label: '通用' },
  { key: 'library', label: '音乐库' },
  { key: 'playback', label: '播放' },
  { key: 'equalizer', label: '均衡器' },
  { key: 'shortcut', label: '快捷键' },
  { key: 'appearance', label: '外观' },
  { key: 'about', label: '关于' },
];

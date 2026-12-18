/**
 * 内联 SVG 图标路径表（24×24 viewBox，stroke 风格）。
 *
 * ⚠️ 零联网（架构 §11.7 / §12.6）：不引入图标字体、不引用任何外部资源，
 * 全部图标以路径常量形式本地打包。
 */

/** 图标名。 */
export type IconName =
  | 'play'
  | 'pause'
  | 'prev'
  | 'next'
  | 'volume'
  | 'volume-mute'
  | 'heart'
  | 'heart-filled'
  | 'queue'
  | 'lyrics'
  | 'search'
  | 'settings'
  | 'sun'
  | 'moon'
  | 'plus'
  | 'close'
  | 'more'
  | 'chevron-left'
  | 'chevron-right'
  | 'chevron-down'
  | 'chevron-up'
  | 'folder'
  | 'music'
  | 'disc'
  | 'user'
  | 'refresh'
  | 'trash'
  | 'edit'
  | 'shuffle'
  | 'repeat'
  | 'repeat-one'
  | 'sequence'
  | 'check'
  | 'info'
  | 'warning'
  | 'import'
  | 'sort-asc'
  | 'sort-desc'
  | 'menu'
  | 'panel-right'
  | 'expand'
  | 'collapse'
  | 'drag'
  | 'clock'
  | 'filter'
  | 'mini';

/** 图标名 → SVG path `d` 列表。 */
export const ICON_PATHS: Record<IconName, string[]> = {
  play: ['M8 5.5v13l11-6.5-11-6.5z'],
  pause: ['M8 5v14', 'M16 5v14'],
  prev: ['M19 5v14l-10-7 10-7z', 'M6 5v14'],
  next: ['M5 5v14l10-7-10-7z', 'M18 5v14'],
  volume: ['M4 9v6h4l5 4V5L8 9H4z', 'M16.5 8.5a5 5 0 0 1 0 7', 'M19 6a8.5 8.5 0 0 1 0 12'],
  'volume-mute': ['M4 9v6h4l5 4V5L8 9H4z', 'M17 9l5 6', 'M22 9l-5 6'],
  heart: ['M12 20.5s-7.5-4.6-7.5-10A4.5 4.5 0 0 1 12 7.6a4.5 4.5 0 0 1 7.5 2.9c0 5.4-7.5 10-7.5 10z'],
  'heart-filled': ['M12 20.5s-7.5-4.6-7.5-10A4.5 4.5 0 0 1 12 7.6a4.5 4.5 0 0 1 7.5 2.9c0 5.4-7.5 10-7.5 10z'],
  queue: ['M4 6h16', 'M4 12h16', 'M4 18h10'],
  lyrics: ['M5 5h14', 'M5 10h14', 'M5 15h9', 'M5 20h6'],
  search: ['M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14z', 'M16.5 16.5L21 21'],
  settings: [
    'M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7z',
    'M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-2.9 1.2v.3a2 2 0 1 1-4 0v-.2a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.9.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0-1.2-2.9h-.3a2 2 0 1 1 0-4h.2a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.9l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3h.1a1.7 1.7 0 0 0 1-1.5v-.3a2 2 0 1 1 4 0v.2a1.7 1.7 0 0 0 2.9 1.2l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8v.1a1.7 1.7 0 0 0 1.5 1h.3a2 2 0 1 1 0 4h-.2a1.7 1.7 0 0 0-1.5 1z',
  ],
  sun: [
    'M12 17a5 5 0 1 0 0-10 5 5 0 0 0 0 10z',
    'M12 2v2',
    'M12 20v2',
    'M4.9 4.9l1.4 1.4',
    'M17.7 17.7l1.4 1.4',
    'M2 12h2',
    'M20 12h2',
    'M4.9 19.1l1.4-1.4',
    'M17.7 6.3l1.4-1.4',
  ],
  moon: ['M20 14.5A8.5 8.5 0 1 1 9.5 4a7 7 0 0 0 10.5 10.5z'],
  plus: ['M12 5v14', 'M5 12h14'],
  close: ['M6 6l12 12', 'M18 6L6 18'],
  more: ['M6 12h.01', 'M12 12h.01', 'M18 12h.01'],
  'chevron-left': ['M15 6l-6 6 6 6'],
  'chevron-right': ['M9 6l6 6-6 6'],
  'chevron-down': ['M6 9l6 6 6-6'],
  'chevron-up': ['M6 15l6-6 6 6'],
  folder: ['M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z'],
  music: ['M9 18V6l11-2v12', 'M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z', 'M20 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z'],
  disc: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 14a2 2 0 1 0 0-4 2 2 0 0 0 0 4z'],
  user: ['M12 12a4 4 0 1 0 0-8 4 4 0 0 0 0 8z', 'M4 20a8 8 0 0 1 16 0'],
  refresh: ['M20 11a8 8 0 1 0-2.3 6', 'M20 5v6h-6'],
  trash: ['M4 7h16', 'M9 7V5h6v2', 'M6 7l1 13h10l1-13', 'M10 11v6', 'M14 11v6'],
  edit: ['M4 20h4L19 9l-4-4L4 16v4z', 'M14 6l4 4'],
  shuffle: ['M4 7h3l10 10h3', 'M4 17h3l3-3', 'M14 10l3-3h3', 'M18 4l3 3-3 3', 'M18 14l3 3-3 3'],
  repeat: ['M4 9V7a2 2 0 0 1 2-2h12l-3-3', 'M20 15v2a2 2 0 0 1-2 2H6l3 3'],
  'repeat-one': ['M4 9V7a2 2 0 0 1 2-2h12l-3-3', 'M20 15v2a2 2 0 0 1-2 2H6l3 3', 'M11 10l2-1v6'],
  sequence: ['M4 7h10', 'M4 12h10', 'M4 17h7', 'M17 8l3 4-3 4'],
  check: ['M5 12.5l4.5 4.5L19 7.5'],
  info: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 11v5', 'M12 8h.01'],
  warning: ['M12 3l10 18H2L12 3z', 'M12 10v5', 'M12 18h.01'],
  import: ['M12 4v11', 'M7 11l5 5 5-5', 'M4 20h16'],
  'sort-asc': ['M7 16V4', 'M4 7l3-3 3 3', 'M13 6h8', 'M13 11h6', 'M13 16h4'],
  'sort-desc': ['M7 4v12', 'M4 13l3 3 3-3', 'M13 6h8', 'M13 11h6', 'M13 16h4'],
  menu: ['M4 7h16', 'M4 12h16', 'M4 17h16'],
  'panel-right': ['M4 5h16v14H4z', 'M15 5v14'],
  expand: ['M4 9V4h5', 'M20 9V4h-5', 'M4 15v5h5', 'M20 15v5h-5'],
  collapse: ['M9 4v5H4', 'M15 4v5h5', 'M9 20v-5H4', 'M15 20v-5h5'],
  drag: ['M9 6h.01', 'M9 12h.01', 'M9 18h.01', 'M15 6h.01', 'M15 12h.01', 'M15 18h.01'],
  clock: ['M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18z', 'M12 7v5l3 2'],
  filter: ['M4 5h16l-6 7v6l-4 2v-8L4 5z'],
  mini: ['M5 7h14v10H5z', 'M8 11h8', 'M8 14h5'],
};

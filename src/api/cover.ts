/**
 * 封面向前端暴露的 URL 解析。
 *
 * 架构 §2.7：封面走自定义协议 `cover://localhost/<key>`，完全不经过 IPC；
 * 前端用 `convertFileSrc(key, 'cover')` 得到可用的 `src`。
 *
 * mock 环境没有真实封面文件，统一返回 `null`，由 `CoverArt` 渲染占位色块。
 */

import { convertFileSrc } from '@tauri-apps/api/core';

import { isMockEnabled } from '@/api/mock';

/**
 * 把 coverKey 转换为可直接用于 `<img src>` 的地址。
 *
 * @param coverKey 封面键；`null` 表示无封面
 * @returns 图片地址；无封面或 mock 环境时返回 `null`
 */
export function coverUrl(coverKey: string | null | undefined): string | null {
  if (coverKey === null || coverKey === undefined || coverKey.length === 0) {
    return null;
  }
  if (isMockEnabled()) {
    return null;
  }
  return convertFileSrc(coverKey, 'cover');
}

/**
 * 命令网关：**所有** `src/api/*.ts` 的统一调用入口（架构 §11.6「唯一 IPC 出口」）。
 *
 * 职责：
 * 1. 真实后端可用时，转发到 `src/api/ipc.ts` 的 `invokeCommand`；
 * 2. 后端命令尚未实现（T02 / T03 并行开发中）或处于纯浏览器环境时，
 *    自动切到 `src/api/mock.ts` 的假数据实现；
 * 3. 统一超时策略：扫描 / 索引重建等长耗时命令使用 `LONG_TIMEOUT_MS`。
 *
 * 组件**禁止**直接 `import { invoke }`，也禁止绕过本文件直接调用 `invokeCommand`。
 *
 * ## mock 开关
 * 见 `src/api/mock.ts` 文件头。集成真实后端时无需改动本文件：
 * 在 Tauri 容器内会自动走真实 IPC；如需强制 mock，设置 `VITE_LMP_MOCK=1`。
 */

import { DEFAULT_TIMEOUT_MS, LONG_TIMEOUT_MS, invokeCommand } from '@/api/ipc';
import type { CallOptions } from '@/api/ipc';
import { isMockEnabled, mockInvoke } from '@/api/mock';
import type { CommandArgsMap, CommandName, CommandResultMap } from '@/types/ipc';

/** 需要长超时的命令集合。 */
const LONG_RUNNING_COMMANDS = new Set<string>([
  'start_scan',
  'add_source_folders',
  'rebuild_search_index',
  'find_duplicates',
  'mark_missing_files',
  'purge_missing_files',
  'import_dropped_paths',
  'import_playlist_m3u',
]);

/**
 * 调用一个后端命令。
 *
 * @param command 命令名（snake_case）
 * @param args 参数；无参数命令可省略
 * @param options 额外调用选项（覆盖默认超时）
 * @throws {IpcError} 命令失败 / 超时 / 命令不存在
 */
export async function call<K extends CommandName>(
  command: K,
  args?: CommandArgsMap[K],
  options: CallOptions = {},
): Promise<CommandResultMap[K]> {
  if (isMockEnabled()) {
    return mockInvoke(command, args);
  }
  const timeoutMs =
    options.timeoutMs ??
    (LONG_RUNNING_COMMANDS.has(command) ? LONG_TIMEOUT_MS : DEFAULT_TIMEOUT_MS);
  return invokeCommand(command, args, { timeoutMs });
}

/** 当前是否走 mock 后端（供 UI 调试标识使用）。 */
export function usingMockBackend(): boolean {
  return isMockEnabled();
}

export { IpcError, isErrorCode, normalizeError, SeqGuard } from '@/api/ipc';

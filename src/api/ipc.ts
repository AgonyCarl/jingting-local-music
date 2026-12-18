/**
 * 唯一 IPC 出口（架构 §11.6）。
 *
 * 组件内**禁止**直接 `import { invoke } from '@tauri-apps/api/core'`，
 * 必须经由本文件，以统一获得：
 * 1. 编译期命令名 / 参数 / 返回值类型约束（来自 `src/types/ipc.ts`）；
 * 2. 错误归一化：Rust 的 `{ code, message }` → `IpcError`；
 * 3. 超时保护（仅放弃前端等待，不中断 Rust 侧执行）；
 * 4. `seq` 序号取消：响应回来先校验 `seq` 再应用。
 *
 * 本文件不含任何网络调用；`@tauri-apps/api` 内部走 Tauri 注入的
 * `window.__TAURI_INTERNALS__.postMessage`（本地 IPC，非网络）。
 */

import { invoke } from '@tauri-apps/api/core';

import type {
  AppErrorCode,
  CommandArgsMap,
  CommandName,
  CommandResultMap,
} from '@/types/ipc';

/** 默认命令超时（毫秒）。长耗时命令（扫描编排）由调用方覆盖。 */
export const DEFAULT_TIMEOUT_MS = 15_000;

/** 扫描 / 索引重建等长耗时命令的超时。 */
export const LONG_TIMEOUT_MS = 10 * 60 * 1_000;

/**
 * 归一化后的 IPC 错误。组件只应关心 `code`，`message` 仅用于展示。
 */
export class IpcError extends Error {
  readonly code: AppErrorCode | string;

  constructor(code: AppErrorCode | string, message: string) {
    super(message);
    this.name = 'IpcError';
    this.code = code;
  }
}

/** 判断错误是否为指定 code。 */
export function isErrorCode(err: unknown, code: AppErrorCode | string): boolean {
  return err instanceof IpcError && err.code === code;
}

/**
 * 把任意 catch 到的值归一化为 `IpcError`。
 *
 * Rust 侧 `AppError` 序列化为 `{ code, message }`；其余情况（字符串、
 * `Error`、未知对象）统一落到 `code = 'unknown'`。
 */
export function normalizeError(raw: unknown): IpcError {
  if (raw instanceof IpcError) {
    return raw;
  }
  if (raw !== null && typeof raw === 'object') {
    const record = raw as { code?: unknown; message?: unknown };
    if (typeof record.code === 'string' && typeof record.message === 'string') {
      return new IpcError(record.code, record.message);
    }
  }
  if (typeof raw === 'string' && raw.length > 0) {
    return new IpcError('unknown', raw);
  }
  if (raw instanceof Error) {
    return new IpcError('unknown', raw.message);
  }
  return new IpcError('unknown', '未知错误');
}

/** 调用选项。 */
export interface CallOptions {
  /** 超时毫秒数；`0` 表示不启用超时。默认 `DEFAULT_TIMEOUT_MS`。 */
  timeoutMs?: number;
}

/**
 * 调用一个 Tauri 命令。
 *
 * @param command 命令名（snake_case）
 * @param args 参数；无参数命令可省略
 * @param options 调用选项
 * @returns 命令返回值
 * @throws {IpcError} 命令失败 / 超时 / 命令不存在
 */
export async function invokeCommand<K extends CommandName>(
  command: K,
  args?: CommandArgsMap[K],
  options: CallOptions = {},
): Promise<CommandResultMap[K]> {
  const timeoutMs = options.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  const invokeArgs = (args ?? {}) as Record<string, unknown>;

  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    const pending = invoke<CommandResultMap[K]>(command, invokeArgs);

    if (timeoutMs <= 0) {
      return await pending;
    }

    const timeout = new Promise<never>((_resolve, reject) => {
      timer = setTimeout(() => {
        reject(
          new IpcError('timeout', `命令 ${command} 超时（${timeoutMs} ms 未返回）`),
        );
      }, timeoutMs);
    });

    return await Promise.race([pending, timeout]);
  } catch (raw) {
    throw normalizeError(raw);
  } finally {
    if (timer !== undefined) {
      clearTimeout(timer);
    }
  }
}

/**
 * `seq` 序号守卫（架构 §11.6「请求取消」）。
 *
 * 用法：
 * ```ts
 * const guard = new SeqGuard();
 * const seq = guard.next();
 * const result = await invokeCommand('search', { query, limit, seq });
 * if (!guard.isCurrent(seq)) return; // 已有更新的请求，丢弃本次响应
 * ```
 */
export class SeqGuard {
  private current = 0;

  /** 分配下一个序号。 */
  next(): number {
    this.current += 1;
    return this.current;
  }

  /** 判断某序号是否仍是最新请求。 */
  isCurrent(seq: number): boolean {
    return seq === this.current;
  }

  /** 作废所有在途请求。 */
  invalidate(): void {
    this.current += 1;
  }
}

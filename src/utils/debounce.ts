/**
 * 节流 / 防抖工具（架构 §6.4「前端 120ms debounce」、§8「丢弃中间未命中的请求」）。
 */

/** 被包装后的可取消函数。 */
export interface Cancelable<A extends unknown[]> {
  (...args: A): void;
  /** 取消尚未执行的调用。 */
  cancel(): void;
  /** 立即执行一次待处理的调用（若存在）。 */
  flush(): void;
}

/**
 * 防抖：连续调用只在停止 `waitMs` 后执行一次。
 *
 * @param fn 目标函数
 * @param waitMs 等待毫秒数
 */
export function debounce<A extends unknown[]>(
  fn: (...args: A) => void,
  waitMs: number,
): Cancelable<A> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pendingArgs: A | null = null;

  const run = (): void => {
    timer = null;
    const args = pendingArgs;
    pendingArgs = null;
    if (args !== null) {
      fn(...args);
    }
  };

  const wrapped = (...args: A): void => {
    pendingArgs = args;
    if (timer !== null) {
      clearTimeout(timer);
    }
    timer = setTimeout(run, waitMs);
  };

  wrapped.cancel = (): void => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    pendingArgs = null;
  };

  wrapped.flush = (): void => {
    if (timer !== null) {
      clearTimeout(timer);
      run();
    }
  };

  return wrapped;
}

/**
 * 节流：固定间隔内最多执行一次，尾部调用会被补执行一次。
 *
 * @param fn 目标函数
 * @param waitMs 最小间隔毫秒数
 */
export function throttle<A extends unknown[]>(
  fn: (...args: A) => void,
  waitMs: number,
): Cancelable<A> {
  let lastRunAt = 0;
  let timer: ReturnType<typeof setTimeout> | null = null;
  let pendingArgs: A | null = null;

  const run = (): void => {
    timer = null;
    lastRunAt = Date.now();
    const args = pendingArgs;
    pendingArgs = null;
    if (args !== null) {
      fn(...args);
    }
  };

  const wrapped = (...args: A): void => {
    pendingArgs = args;
    const elapsed = Date.now() - lastRunAt;
    if (elapsed >= waitMs && timer === null) {
      run();
      return;
    }
    if (timer === null) {
      timer = setTimeout(run, Math.max(0, waitMs - elapsed));
    }
  };

  wrapped.cancel = (): void => {
    if (timer !== null) {
      clearTimeout(timer);
      timer = null;
    }
    pendingArgs = null;
  };

  wrapped.flush = (): void => {
    if (timer !== null) {
      clearTimeout(timer);
      run();
    }
  };

  return wrapped;
}

/**
 * 基于 `requestAnimationFrame` 的合并调度：同一帧内多次调用只执行一次。
 * 用于滚动 / 尺寸变化回调，避免 layout thrash（架构 §8）。
 */
export function rafThrottle<A extends unknown[]>(fn: (...args: A) => void): Cancelable<A> {
  let handle: number | null = null;
  let pendingArgs: A | null = null;

  const run = (): void => {
    handle = null;
    const args = pendingArgs;
    pendingArgs = null;
    if (args !== null) {
      fn(...args);
    }
  };

  const wrapped = (...args: A): void => {
    pendingArgs = args;
    if (handle === null) {
      handle = requestAnimationFrame(run);
    }
  };

  wrapped.cancel = (): void => {
    if (handle !== null) {
      cancelAnimationFrame(handle);
      handle = null;
    }
    pendingArgs = null;
  };

  wrapped.flush = (): void => {
    if (handle !== null) {
      cancelAnimationFrame(handle);
      run();
    }
  };

  return wrapped;
}

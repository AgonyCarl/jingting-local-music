/**
 * 格式化工具：时长 / 文件大小 / 位率 / 采样率 / 日期 / 数量。
 *
 * 约定（架构 §11.4）：
 * - 时长统一毫秒；
 * - 位率字段存 bps，展示时除以 1000 显示为 kbps；
 * - 时间戳统一 Unix 毫秒。
 */

/** 把数字补齐为两位字符串。 */
export function pad2(value: number): string {
  return value < 10 ? `0${value}` : String(value);
}

/**
 * 把毫秒时长格式化为 `mm:ss` 或 `h:mm:ss`。
 *
 * @param ms 毫秒时长（负数按 0 处理）
 */
export function formatDuration(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '00:00';
  }
  const totalSeconds = Math.floor(ms / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  if (hours > 0) {
    return `${hours}:${pad2(minutes)}:${pad2(seconds)}`;
  }
  return `${pad2(minutes)}:${pad2(seconds)}`;
}

/**
 * 把毫秒时长格式化为「x 小时 y 分」这类可读文本，用于专辑/歌单汇总。
 */
export function formatDurationLong(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) {
    return '0 分钟';
  }
  const totalMinutes = Math.round(ms / 60000);
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours > 0) {
    return minutes > 0 ? `${hours} 小时 ${minutes} 分钟` : `${hours} 小时`;
  }
  return `${minutes} 分钟`;
}

/** 格式化文件大小（字节 → B / KB / MB / GB）。 */
export function formatFileSize(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return '0 B';
  }
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const fractionDigits = unitIndex === 0 ? 0 : 1;
  return `${value.toFixed(fractionDigits)} ${units[unitIndex]}`;
}

/** 格式化位率（bps → kbps）。 */
export function formatBitrate(bps: number | null): string {
  if (bps === null || !Number.isFinite(bps) || bps <= 0) {
    return '—';
  }
  return `${Math.round(bps / 1000)} kbps`;
}

/** 格式化采样率（Hz → kHz）。 */
export function formatSampleRate(hz: number | null): string {
  if (hz === null || !Number.isFinite(hz) || hz <= 0) {
    return '—';
  }
  const khz = hz / 1000;
  return Number.isInteger(khz) ? `${khz} kHz` : `${khz.toFixed(1)} kHz`;
}

/** 格式化 Unix 毫秒时间戳为 `YYYY-MM-DD`。 */
export function formatDate(timestampMs: number | null): string {
  if (timestampMs === null || !Number.isFinite(timestampMs) || timestampMs <= 0) {
    return '—';
  }
  const date = new Date(timestampMs);
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())}`;
}

/** 格式化 Unix 毫秒时间戳为 `YYYY-MM-DD HH:mm`。 */
export function formatDateTime(timestampMs: number | null): string {
  if (timestampMs === null || !Number.isFinite(timestampMs) || timestampMs <= 0) {
    return '—';
  }
  const date = new Date(timestampMs);
  return (
    `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ` +
    `${pad2(date.getHours())}:${pad2(date.getMinutes())}`
  );
}

/** 把数量格式化为带千分位的字符串。 */
export function formatCount(count: number): string {
  if (!Number.isFinite(count)) {
    return '0';
  }
  return Math.round(count).toLocaleString('zh-CN');
}

/** 把 0~1 的音量格式化为百分比文本。 */
export function formatVolume(volume: number): string {
  const clamped = Math.min(1, Math.max(0, volume));
  return `${Math.round(clamped * 100)}%`;
}

/** 把秒数格式化为 `mm:ss`，用于 LRC 时间标签。 */
export function formatLrcTime(ms: number): string {
  const safe = Math.max(0, Math.floor(ms));
  const minutes = Math.floor(safe / 60000);
  const seconds = Math.floor((safe % 60000) / 1000);
  const hundredths = Math.floor((safe % 1000) / 10);
  return `[${pad2(minutes)}:${pad2(seconds)}.${pad2(hundredths)}]`;
}

/** 把数值限制在 [min, max] 区间。 */
export function clamp(value: number, min: number, max: number): number {
  if (value < min) {
    return min;
  }
  if (value > max) {
    return max;
  }
  return value;
}

/**
 * 取文件名（不含扩展名）。标签缺失时回退显示用（架构 §2.4）。
 *
 * @param path 完整路径，Windows 统一 `\` 分隔
 */
export function fileNameWithoutExt(path: string): string {
  const normalized = path.replace(/\\/g, '/');
  const lastSlash = normalized.lastIndexOf('/');
  const name = lastSlash === -1 ? normalized : normalized.slice(lastSlash + 1);
  const dot = name.lastIndexOf('.');
  return dot <= 0 ? name : name.slice(0, dot);
}

/** 取扩展名（小写，不含点）。 */
export function fileExtension(path: string): string {
  const normalized = path.replace(/\\/g, '/');
  const lastSlash = normalized.lastIndexOf('/');
  const name = lastSlash === -1 ? normalized : normalized.slice(lastSlash + 1);
  const dot = name.lastIndexOf('.');
  return dot <= 0 ? '' : name.slice(dot + 1).toLowerCase();
}

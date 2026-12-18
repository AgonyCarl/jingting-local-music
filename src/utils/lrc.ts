/**
 * LRC 歌词解析（行级；逐字 A2 扩展留待 P2）。
 *
 * 支持：
 * - `[mm:ss.xx]` / `[mm:ss.xxx]` / `[mm:ss]` 多种时间精度；
 * - 一行多个时间标签（重复歌词）；
 * - `[offset:+500]` / `[offset:-500]` 偏移标签；
 * - `[ti:]` `[ar:]` `[al:]` 等元信息标签（忽略但保留在 meta 中）；
 * - 无时间标签的纯文本行（作为「无时间轴」歌词保留）。
 */

/** 单行歌词。 */
export interface LrcLine {
  /** 行起始时间（毫秒，已含 offset 之前的原始时间）。 */
  timeMs: number;
  /** 歌词文本。 */
  text: string;
}

/** 解析结果。 */
export interface LrcDocument {
  /** 按时间升序排列的带时间轴行。 */
  lines: LrcLine[];
  /** `[offset:]` 标签值（毫秒，正数表示歌词提前）。 */
  offsetMs: number;
  /** 元信息标签（ti / ar / al / by 等）。 */
  meta: Record<string, string>;
  /** 无时间轴的纯文本行。 */
  plainLines: string[];
}

const TIME_TAG = /\[(\d{1,3}):(\d{1,2})(?:[.:](\d{1,3}))?\]/g;
const META_TAG = /^\[(ti|ar|al|by|length|offset|re|ve):(.*)\]$/i;

/**
 * 解析 LRC 文本。
 *
 * @param text 原始歌词文本
 */
export function parseLrc(text: string): LrcDocument {
  const doc: LrcDocument = {
    lines: [],
    offsetMs: 0,
    meta: {},
    plainLines: [],
  };

  if (typeof text !== 'string' || text.length === 0) {
    return doc;
  }

  const rawLines = text.replace(/\r\n?/g, '\n').split('\n');

  for (const rawLine of rawLines) {
    const line = rawLine.trim();
    if (line.length === 0) {
      continue;
    }

    const metaMatch = META_TAG.exec(line);
    if (metaMatch !== null) {
      const key = metaMatch[1].toLowerCase();
      const value = metaMatch[2].trim();
      if (key === 'offset') {
        const parsed = Number.parseInt(value, 10);
        if (Number.isFinite(parsed)) {
          doc.offsetMs = parsed;
        }
      } else {
        doc.meta[key] = value;
      }
      continue;
    }

    TIME_TAG.lastIndex = 0;
    const times: number[] = [];
    let cursor = 0;
    let match = TIME_TAG.exec(line);
    while (match !== null) {
      times.push(toMillis(match[1], match[2], match[3]));
      cursor = match.index + match[0].length;
      match = TIME_TAG.exec(line);
    }

    if (times.length === 0) {
      doc.plainLines.push(line);
      continue;
    }

    const content = line.slice(cursor).trim();
    for (const timeMs of times) {
      doc.lines.push({ timeMs, text: content });
    }
  }

  doc.lines.sort((a, b) => a.timeMs - b.timeMs);
  return doc;
}

/** 把 `[mm:ss.xxx]` 的各段转换为毫秒。 */
function toMillis(minutes: string, seconds: string, fraction: string | undefined): number {
  const min = Number.parseInt(minutes, 10);
  const sec = Number.parseInt(seconds, 10);
  let ms = 0;
  if (fraction !== undefined && fraction.length > 0) {
    const value = Number.parseInt(fraction, 10);
    // 两位 = 百分之一秒，三位 = 毫秒
    ms = fraction.length === 1 ? value * 100 : fraction.length === 2 ? value * 10 : value;
  }
  return min * 60_000 + sec * 1000 + ms;
}

/**
 * 计算给定播放位置对应的歌词行下标（未命中返回 -1）。
 *
 * @param lines 已排序的歌词行
 * @param positionMs 播放位置（毫秒）
 * @param offsetMs 额外偏移（毫秒，正数表示歌词提前显示）
 */
export function findLineIndex(lines: LrcLine[], positionMs: number, offsetMs = 0): number {
  if (lines.length === 0) {
    return -1;
  }
  const target = positionMs + offsetMs;
  let low = 0;
  let high = lines.length - 1;
  let result = -1;
  while (low <= high) {
    const mid = (low + high) >> 1;
    if (lines[mid].timeMs <= target) {
      result = mid;
      low = mid + 1;
    } else {
      high = mid - 1;
    }
  }
  return result;
}

/**
 * 把歌词行序列化为标准 LRC 文本（用于「保存手动歌词」）。
 *
 * @param lines 歌词行
 * @param offsetMs 偏移（毫秒）
 */
export function stringifyLrc(lines: LrcLine[], offsetMs = 0): string {
  const header = offsetMs !== 0 ? `[offset:${offsetMs}]\n` : '';
  const body = lines
    .map((line) => {
      const safe = Math.max(0, Math.floor(line.timeMs));
      const minutes = Math.floor(safe / 60000);
      const seconds = Math.floor((safe % 60000) / 1000);
      const hundredths = Math.floor((safe % 1000) / 10);
      const mm = minutes < 10 ? `0${minutes}` : String(minutes);
      const ss = seconds < 10 ? `0${seconds}` : String(seconds);
      const xx = hundredths < 10 ? `0${hundredths}` : String(hundredths);
      return `[${mm}:${ss}.${xx}]${line.text}`;
    })
    .join('\n');
  return header + body;
}

/**
 * 颜色工具：封面占位色生成 + 封面主色提取（Canvas）。
 *
 * 说明：
 * - 占位色用于「无封面」时的色块，保证列表不出现空白；
 * - 主色提取走 Canvas `getImageData`。若封面来自 `cover://` 自定义协议且
 *   响应未带 CORS 头，浏览器会抛 `SecurityError`；此时必须静默回退到占位色，
 *   绝不能让「正在播放」页背景崩掉。
 */

/** 字符串哈希（FNV-1a 32 位），用于生成稳定的占位色。 */
export function hashString(input: string): number {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193);
  }
  return hash >>> 0;
}

/**
 * 根据种子字符串生成稳定的占位色（HSL）。
 *
 * @param seed 种子（通常用专辑名 / 艺术家名 / coverKey）
 * @param saturation 饱和度百分比，默认 42
 * @param lightness 亮度百分比，默认 34
 */
export function placeholderColor(seed: string, saturation = 42, lightness = 34): string {
  const hue = hashString(seed) % 360;
  return `hsl(${hue}deg ${saturation}% ${lightness}%)`;
}

/**
 * 根据种子字符串生成占位渐变（用于「正在播放」页背景兜底）。
 */
export function placeholderGradient(seed: string): string {
  const base = hashString(seed);
  const hue = base % 360;
  const hue2 = (hue + 38) % 360;
  return (
    `linear-gradient(135deg, hsl(${hue}deg 46% 26%) 0%, ` +
    `hsl(${hue2}deg 40% 16%) 100%)`
  );
}

/** 把 `#rrggbb` / `#rgb` 解析为 `[r, g, b]`，失败返回 null。 */
export function hexToRgb(hex: string): [number, number, number] | null {
  const clean = hex.trim().replace(/^#/, '');
  if (clean.length === 3) {
    const r = Number.parseInt(clean[0] + clean[0], 16);
    const g = Number.parseInt(clean[1] + clean[1], 16);
    const b = Number.parseInt(clean[2] + clean[2], 16);
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) {
      return null;
    }
    return [r, g, b];
  }
  if (clean.length === 6) {
    const r = Number.parseInt(clean.slice(0, 2), 16);
    const g = Number.parseInt(clean.slice(2, 4), 16);
    const b = Number.parseInt(clean.slice(4, 6), 16);
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b)) {
      return null;
    }
    return [r, g, b];
  }
  return null;
}

/** 把 `[r, g, b]` 转成 `#rrggbb`。 */
export function rgbToHex(r: number, g: number, b: number): string {
  const toHex = (value: number): string => {
    const clamped = Math.min(255, Math.max(0, Math.round(value)));
    const text = clamped.toString(16);
    return text.length === 1 ? `0${text}` : text;
  };
  return `#${toHex(r)}${toHex(g)}${toHex(b)}`;
}

/**
 * 从已加载完成的 `<img>` 提取主色。
 *
 * 失败（跨域污染、Canvas 不可用、解码失败）时返回 `null`，调用方必须回退到占位色。
 *
 * @param image 已完成加载的图片元素
 */
export function extractDominantColor(image: HTMLImageElement): string | null {
  try {
    const size = 16;
    const canvas = document.createElement('canvas');
    canvas.width = size;
    canvas.height = size;
    const context = canvas.getContext('2d', { willReadFrequently: true });
    if (context === null) {
      return null;
    }
    context.drawImage(image, 0, 0, size, size);
    const data = context.getImageData(0, 0, size, size).data;

    let rSum = 0;
    let gSum = 0;
    let bSum = 0;
    let weightSum = 0;

    for (let i = 0; i < data.length; i += 4) {
      const alpha = data[i + 3];
      if (alpha < 128) {
        continue;
      }
      const r = data[i];
      const g = data[i + 1];
      const b = data[i + 2];
      const max = Math.max(r, g, b);
      const min = Math.min(r, g, b);
      const saturation = max === 0 ? 0 : (max - min) / max;
      // 过滤接近纯黑 / 纯白的像素，避免背景发灰
      if (max < 24 || min > 232) {
        continue;
      }
      const weight = 1 + saturation * 2;
      rSum += r * weight;
      gSum += g * weight;
      bSum += b * weight;
      weightSum += weight;
    }

    if (weightSum === 0) {
      return null;
    }
    return rgbToHex(rSum / weightSum, gSum / weightSum, bSum / weightSum);
  } catch {
    // 跨域污染（SecurityError）等情况：静默回退
    return null;
  }
}

/**
 * 把主色与黑色混合，得到适合做「正在播放」背景的暗色。
 *
 * @param hex 主色
 * @param ratio 黑色占比（0~1）
 */
export function darken(hex: string, ratio: number): string {
  const rgb = hexToRgb(hex);
  if (rgb === null) {
    return '#121212';
  }
  const k = 1 - Math.min(1, Math.max(0, ratio));
  return rgbToHex(rgb[0] * k, rgb[1] * k, rgb[2] * k);
}

/** 生成「正在播放」页背景渐变。 */
export function ambientGradient(hex: string | null, seed: string): string {
  if (hex === null) {
    return placeholderGradient(seed);
  }
  const deep = darken(hex, 0.72);
  const mid = darken(hex, 0.45);
  return `linear-gradient(160deg, ${mid} 0%, ${deep} 55%, #121212 100%)`;
}

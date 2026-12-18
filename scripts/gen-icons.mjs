#!/usr/bin/env node
/**
 * 图标生成器（架构 §3.1 `scripts/gen-icons.mjs`）。
 *
 * 纯 Node 实现（只用 `node:zlib` / `node:fs` / `node:path`），不依赖任何第三方包：
 *  - PNG 解码（8 位、非隔行，灰度/灰度+A/RGB/RGBA/调色板）；
 *  - PNG 编码（RGBA8）；
 *  - 区域平均（预乘 alpha）缩放；
 *  - ICO 编码（32bpp BMP + AND 掩码，rc.exe / 资源管理器最兼容的格式）。
 *
 * 用法：
 *   node scripts/gen-icons.mjs                       # 用内置程序化源图生成全部图标
 *   node scripts/gen-icons.mjs --input logo.png      # 用单张 PNG 作为源图
 *   node scripts/gen-icons.mjs --out src-tauri/icons # 指定输出目录
 *   node scripts/gen-icons.mjs --check               # 只校验已提交的图标是否齐全、尺寸是否正确
 *
 * 产出：32x32.png / 128x128.png / 128x128@2x.png / icon.png / icon.ico
 * （`icon.ico` 是 tauri-build 在 Windows 上的强制要求，缺失会直接构建失败。）
 */

import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deflateSync, inflateSync } from 'node:zlib';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, '..');

/** 源图边长（像素）。 */
const SOURCE_SIZE = 1024;

/** 需要产出的 PNG 及其尺寸。 */
const PNG_TARGETS = [
  { file: '32x32.png', size: 32 },
  { file: '128x128.png', size: 128 },
  { file: '128x128@2x.png', size: 256 },
  { file: 'icon.png', size: 512 },
];

/** ICO 内含的各尺寸。 */
const ICO_SIZES = [16, 32, 48, 64, 128, 256];

/* ------------------------------------------------------------------ */
/* CRC32                                                                */
/* ------------------------------------------------------------------ */

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

/* ------------------------------------------------------------------ */
/* PNG 编码 / 解码                                                      */
/* ------------------------------------------------------------------ */

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, 'ascii');
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([typeBuf, data])), 0);
  return Buffer.concat([length, typeBuf, data, crc]);
}

/** 把 RGBA（自上而下）编码为 PNG。 */
function encodePng(width, height, rgba) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type: RGBA
  ihdr[10] = 0; // compression
  ihdr[11] = 0; // filter
  ihdr[12] = 0; // interlace

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y += 1) {
    const rowStart = y * (stride + 1);
    raw[rowStart] = 0; // filter: None
    rgba.copy(raw, rowStart + 1, y * stride, (y + 1) * stride);
  }

  return Buffer.concat([
    signature,
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', deflateSync(raw, { level: 9 })),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
}

/** 解析 PNG，返回 `{ width, height, data }`（data 为自上而下的 RGBA）。 */
function decodePng(buf) {
  const signature = [137, 80, 78, 71, 13, 10, 26, 10];
  for (let i = 0; i < signature.length; i += 1) {
    if (buf[i] !== signature[i]) {
      throw new Error('不是合法的 PNG 文件');
    }
  }

  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  let interlace = 0;
  let palette = null;
  let transparency = null;
  const idatParts = [];

  let offset = 8;
  while (offset + 8 <= buf.length) {
    const length = buf.readUInt32BE(offset);
    const type = buf.toString('ascii', offset + 4, offset + 8);
    const data = buf.subarray(offset + 8, offset + 8 + length);

    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      interlace = data[12];
    } else if (type === 'PLTE') {
      palette = Buffer.from(data);
    } else if (type === 'tRNS') {
      transparency = Buffer.from(data);
    } else if (type === 'IDAT') {
      idatParts.push(Buffer.from(data));
    } else if (type === 'IEND') {
      break;
    }
    offset += 12 + length;
  }

  if (width === 0 || height === 0) {
    throw new Error('PNG 缺少 IHDR');
  }
  if (bitDepth !== 8) {
    throw new Error(`仅支持 8 位深度 PNG，当前为 ${bitDepth}`);
  }
  if (interlace !== 0) {
    throw new Error('不支持隔行扫描（interlaced）PNG');
  }

  const channelsByType = { 0: 1, 2: 3, 3: 1, 4: 2, 6: 4 };
  const channels = channelsByType[colorType];
  if (!channels) {
    throw new Error(`不支持的 PNG 颜色类型 ${colorType}`);
  }

  const raw = inflateSync(Buffer.concat(idatParts));
  const stride = width * channels;
  const out = Buffer.alloc(width * height * 4);

  let prev = Buffer.alloc(stride);
  let pos = 0;

  for (let y = 0; y < height; y += 1) {
    const filter = raw[pos];
    pos += 1;
    const cur = Buffer.from(raw.subarray(pos, pos + stride));
    pos += stride;

    for (let i = 0; i < stride; i += 1) {
      const a = i >= channels ? cur[i - channels] : 0;
      const b = prev[i];
      const c = i >= channels ? prev[i - channels] : 0;
      let value = cur[i];
      if (filter === 0) {
        // None
      } else if (filter === 1) {
        value = (value + a) & 0xff;
      } else if (filter === 2) {
        value = (value + b) & 0xff;
      } else if (filter === 3) {
        value = (value + ((a + b) >> 1)) & 0xff;
      } else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        const predictor = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
        value = (value + predictor) & 0xff;
      } else {
        throw new Error(`未知的 PNG 行过滤器 ${filter}`);
      }
      cur[i] = value;
    }

    for (let x = 0; x < width; x += 1) {
      const o = (y * width + x) * 4;
      let r = 0;
      let g = 0;
      let b = 0;
      let alpha = 255;

      if (colorType === 0) {
        r = g = b = cur[x];
      } else if (colorType === 2) {
        r = cur[x * 3];
        g = cur[x * 3 + 1];
        b = cur[x * 3 + 2];
      } else if (colorType === 3) {
        const index = cur[x];
        if (!palette) {
          throw new Error('PNG 使用调色板但缺少 PLTE 块');
        }
        r = palette[index * 3];
        g = palette[index * 3 + 1];
        b = palette[index * 3 + 2];
        if (transparency && index < transparency.length) {
          alpha = transparency[index];
        }
      } else if (colorType === 4) {
        r = g = b = cur[x * 2];
        alpha = cur[x * 2 + 1];
      } else {
        r = cur[x * 4];
        g = cur[x * 4 + 1];
        b = cur[x * 4 + 2];
        alpha = cur[x * 4 + 3];
      }

      out[o] = r;
      out[o + 1] = g;
      out[o + 2] = b;
      out[o + 3] = alpha;
    }

    prev = cur;
  }

  return { width, height, data: out };
}

/* ------------------------------------------------------------------ */
/* 缩放（区域平均 + 预乘 alpha）                                         */
/* ------------------------------------------------------------------ */

function resize(src, srcWidth, srcHeight, dstWidth, dstHeight) {
  const out = Buffer.alloc(dstWidth * dstHeight * 4);
  const xRatio = srcWidth / dstWidth;
  const yRatio = srcHeight / dstHeight;

  for (let y = 0; y < dstHeight; y += 1) {
    const sy0 = Math.floor(y * yRatio);
    const sy1 = Math.min(srcHeight, Math.max(sy0 + 1, Math.floor((y + 1) * yRatio)));
    for (let x = 0; x < dstWidth; x += 1) {
      const sx0 = Math.floor(x * xRatio);
      const sx1 = Math.min(srcWidth, Math.max(sx0 + 1, Math.floor((x + 1) * xRatio)));

      let r = 0;
      let g = 0;
      let b = 0;
      let alphaSum = 0;
      let count = 0;

      for (let yy = sy0; yy < sy1; yy += 1) {
        for (let xx = sx0; xx < sx1; xx += 1) {
          const i = (yy * srcWidth + xx) * 4;
          const a = src[i + 3] / 255;
          r += src[i] * a;
          g += src[i + 1] * a;
          b += src[i + 2] * a;
          alphaSum += a;
          count += 1;
        }
      }

      const o = (y * dstWidth + x) * 4;
      if (alphaSum > 0 && count > 0) {
        out[o] = Math.round(r / alphaSum);
        out[o + 1] = Math.round(g / alphaSum);
        out[o + 2] = Math.round(b / alphaSum);
      }
      out[o + 3] = count > 0 ? Math.round((alphaSum / count) * 255) : 0;
    }
  }

  return out;
}

/* ------------------------------------------------------------------ */
/* ICO 编码                                                             */
/* ------------------------------------------------------------------ */

/** 编码单张 32bpp BMP（BITMAPINFOHEADER + XOR + AND）。 */
function encodeBmp(size, rgba) {
  const rowBytes = size * 4;
  const xorSize = rowBytes * size;
  const maskRowBytes = Math.ceil(size / 32) * 4;
  const maskSize = maskRowBytes * size;
  const headerSize = 40;

  const buf = Buffer.alloc(headerSize + xorSize + maskSize);
  buf.writeUInt32LE(headerSize, 0);
  buf.writeInt32LE(size, 4); // width
  buf.writeInt32LE(size * 2, 8); // height = XOR + AND
  buf.writeUInt16LE(1, 12); // planes
  buf.writeUInt16LE(32, 14); // bit count
  buf.writeUInt32LE(0, 16); // BI_RGB
  buf.writeUInt32LE(xorSize + maskSize, 20);
  buf.writeInt32LE(2835, 24); // 72 DPI
  buf.writeInt32LE(2835, 28);
  buf.writeUInt32LE(0, 32); // colors used
  buf.writeUInt32LE(0, 36); // important colors

  // XOR：自下而上，BGRA
  let cursor = headerSize;
  for (let y = size - 1; y >= 0; y -= 1) {
    for (let x = 0; x < size; x += 1) {
      const i = (y * size + x) * 4;
      buf[cursor] = rgba[i + 2];
      buf[cursor + 1] = rgba[i + 1];
      buf[cursor + 2] = rgba[i];
      buf[cursor + 3] = rgba[i + 3];
      cursor += 4;
    }
  }

  // AND：自下而上，1 表示透明
  const maskStart = headerSize + xorSize;
  for (let y = size - 1; y >= 0; y -= 1) {
    const rowStart = maskStart + (size - 1 - y) * maskRowBytes;
    for (let x = 0; x < size; x += 1) {
      const i = (y * size + x) * 4;
      if (rgba[i + 3] < 128) {
        buf[rowStart + (x >> 3)] |= 0x80 >> (x & 7);
      }
    }
  }

  return buf;
}

/** 编码 ICO。`images` 为 `[{ size, data }]`，data 为自上而下 RGBA。 */
function encodeIco(images) {
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0); // reserved
  header.writeUInt16LE(1, 2); // type: icon
  header.writeUInt16LE(images.length, 4);

  const entries = [];
  const blobs = [];
  let offset = 6 + images.length * 16;

  for (const image of images) {
    const bmp = encodeBmp(image.size, image.data);
    const entry = Buffer.alloc(16);
    entry[0] = image.size >= 256 ? 0 : image.size; // 0 表示 256
    entry[1] = image.size >= 256 ? 0 : image.size;
    entry[2] = 0; // color count
    entry[3] = 0; // reserved
    entry.writeUInt16LE(1, 4); // planes
    entry.writeUInt16LE(32, 6); // bit count
    entry.writeUInt32LE(bmp.length, 8);
    entry.writeUInt32LE(offset, 12);
    offset += bmp.length;
    entries.push(entry);
    blobs.push(bmp);
  }

  return Buffer.concat([header, ...entries, ...blobs]);
}

/** 读取 ICO 的尺寸列表（用于 `--check`）。 */
function readIcoSizes(buf) {
  if (buf.length < 6 || buf.readUInt16LE(2) !== 1) {
    throw new Error('不是合法的 ICO 文件');
  }
  const count = buf.readUInt16LE(4);
  const sizes = [];
  for (let i = 0; i < count; i += 1) {
    const base = 6 + i * 16;
    const raw = buf[base];
    sizes.push(raw === 0 ? 256 : raw);
  }
  return sizes;
}

/* ------------------------------------------------------------------ */
/* 程序化源图                                                           */
/* ------------------------------------------------------------------ */

const TOP_COLOR = [79, 70, 229]; // #4F46E5
const BOTTOM_COLOR = [147, 51, 234]; // #9333EA
const NOTE_COLOR = [255, 255, 255];
const CORNER_RATIO = 0.22;
const SUPERSAMPLE = 3;

/** 音符（双八分音符连梁）内部判定，坐标归一化到 [0,1]。 */
function noteInside(u, v) {
  const head1 = ((u - 0.3) / 0.105) ** 2 + ((v - 0.69) / 0.082) ** 2 <= 1;
  const head2 = ((u - 0.66) / 0.105) ** 2 + ((v - 0.63) / 0.082) ** 2 <= 1;
  const stem1 = u >= 0.385 && u <= 0.425 && v >= 0.3 && v <= 0.7;
  const stem2 = u >= 0.745 && u <= 0.785 && v >= 0.24 && v <= 0.64;
  const beamTop = 0.3 + ((u - 0.385) / 0.4) * (0.24 - 0.3);
  const beam = u >= 0.385 && u <= 0.785 && v >= beamTop && v <= beamTop + 0.085;
  return head1 || head2 || stem1 || stem2 || beam;
}

/** 圆角矩形的有符号距离（负值表示在内部）。 */
function roundedRectDistance(px, py, half, radius) {
  const qx = Math.abs(px) - (half - radius);
  const qy = Math.abs(py) - (half - radius);
  const outside = Math.hypot(Math.max(qx, 0), Math.max(qy, 0));
  const inside = Math.min(Math.max(qx, qy), 0);
  return outside + inside - radius;
}

/** 生成默认源图：圆角渐变底 + 白色双八分音符。 */
function generateSourceImage(size) {
  const data = Buffer.alloc(size * size * 4);
  const half = size / 2;
  const radius = size * CORNER_RATIO;
  const samples = SUPERSAMPLE * SUPERSAMPLE;

  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      const distance = roundedRectDistance(x + 0.5 - half, y + 0.5 - half, half, radius);
      const bgCoverage = Math.min(1, Math.max(0, 0.5 - distance));

      let noteHits = 0;
      for (let sy = 0; sy < SUPERSAMPLE; sy += 1) {
        for (let sx = 0; sx < SUPERSAMPLE; sx += 1) {
          const u = (x + (sx + 0.5) / SUPERSAMPLE) / size;
          const v = (y + (sy + 0.5) / SUPERSAMPLE) / size;
          if (noteInside(u, v)) {
            noteHits += 1;
          }
        }
      }
      const noteCoverage = noteHits / samples;

      const t = (y + 0.5) / size;
      const bgR = TOP_COLOR[0] + (BOTTOM_COLOR[0] - TOP_COLOR[0]) * t;
      const bgG = TOP_COLOR[1] + (BOTTOM_COLOR[1] - TOP_COLOR[1]) * t;
      const bgB = TOP_COLOR[2] + (BOTTOM_COLOR[2] - TOP_COLOR[2]) * t;

      const o = (y * size + x) * 4;
      data[o] = Math.round(bgR * (1 - noteCoverage) + NOTE_COLOR[0] * noteCoverage);
      data[o + 1] = Math.round(bgG * (1 - noteCoverage) + NOTE_COLOR[1] * noteCoverage);
      data[o + 2] = Math.round(bgB * (1 - noteCoverage) + NOTE_COLOR[2] * noteCoverage);
      data[o + 3] = Math.round(bgCoverage * 255);
    }
  }

  return { width: size, height: size, data };
}

/* ------------------------------------------------------------------ */
/* 主流程                                                               */
/* ------------------------------------------------------------------ */

function parseArgs(argv) {
  const options = { input: null, out: join(REPO_ROOT, 'src-tauri', 'icons'), check: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--check') {
      options.check = true;
    } else if (arg === '--input') {
      options.input = argv[i + 1] ?? null;
      i += 1;
    } else if (arg === '--out') {
      options.out = resolve(argv[i + 1] ?? options.out);
      i += 1;
    } else {
      throw new Error(`未知参数：${arg}`);
    }
  }
  return options;
}

function readPngSize(buf) {
  if (buf.length < 24 || buf.toString('ascii', 12, 16) !== 'IHDR') {
    throw new Error('不是合法的 PNG 文件');
  }
  return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
}

function runCheck(outDir) {
  const problems = [];

  for (const target of PNG_TARGETS) {
    const path = join(outDir, target.file);
    if (!existsSync(path)) {
      problems.push(`缺少 ${target.file}`);
      continue;
    }
    try {
      const { width, height } = readPngSize(readFileSync(path));
      if (width !== target.size || height !== target.size) {
        problems.push(`${target.file} 尺寸为 ${width}x${height}，应为 ${target.size}x${target.size}`);
      }
    } catch (err) {
      problems.push(`${target.file} 无法解析：${err.message}`);
    }
  }

  const icoPath = join(outDir, 'icon.ico');
  if (!existsSync(icoPath)) {
    problems.push('缺少 icon.ico（tauri-build 在 Windows 上强制要求）');
  } else {
    try {
      const sizes = readIcoSizes(readFileSync(icoPath));
      for (const expected of ICO_SIZES) {
        if (!sizes.includes(expected)) {
          problems.push(`icon.ico 缺少 ${expected}x${expected} 尺寸`);
        }
      }
    } catch (err) {
      problems.push(`icon.ico 无法解析：${err.message}`);
    }
  }

  if (problems.length > 0) {
    console.error('图标校验失败：');
    for (const problem of problems) {
      console.error(`  - ${problem}`);
    }
    process.exit(1);
  }

  console.log(`图标校验通过：${PNG_TARGETS.length} 个 PNG + icon.ico（${ICO_SIZES.join('/')}）`);
}

function main() {
  const options = parseArgs(process.argv.slice(2));

  if (options.check) {
    runCheck(options.out);
    return;
  }

  let source;
  if (options.input) {
    const path = resolve(options.input);
    if (!existsSync(path)) {
      throw new Error(`源图不存在：${path}`);
    }
    source = decodePng(readFileSync(path));
    console.log(`使用源图 ${path}（${source.width}x${source.height}）`);
  } else {
    source = generateSourceImage(SOURCE_SIZE);
    console.log(`使用内置程序化源图（${SOURCE_SIZE}x${SOURCE_SIZE}）`);
  }

  mkdirSync(options.out, { recursive: true });

  for (const target of PNG_TARGETS) {
    const data = resize(source.data, source.width, source.height, target.size, target.size);
    const path = join(options.out, target.file);
    writeFileSync(path, encodePng(target.size, target.size, data));
    console.log(`  写出 ${target.file}（${target.size}x${target.size}）`);
  }

  const icoImages = ICO_SIZES.map((size) => ({
    size,
    data: resize(source.data, source.width, source.height, size, size),
  }));
  writeFileSync(join(options.out, 'icon.ico'), encodeIco(icoImages));
  console.log(`  写出 icon.ico（${ICO_SIZES.join('/')}）`);

  const icoSize = statSync(join(options.out, 'icon.ico')).size;
  console.log(`完成，输出目录：${options.out}（icon.ico ${(icoSize / 1024).toFixed(1)} KB）`);
}

try {
  main();
} catch (err) {
  console.error(`图标生成失败：${err.message}`);
  process.exit(1);
}

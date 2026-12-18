#!/usr/bin/env node
/**
 * 绿色版打包（架构 §12.2 步骤 11 / §12.3）。
 *
 * 从 `src-tauri/target/release` 取 `LocalMusicPlayer.exe`，组装成
 * `dist-release/LocalMusicPlayer-<ver>-windows-x64-portable.zip`：
 *   - `LocalMusicPlayer.exe`（静态链接 CRT，用户无需安装 VC++ 运行库）
 *   - 同目录的顶层 `*.dll`（若构建产物带附属 DLL，一并带上）
 *   - `使用说明.txt`（SmartScreen 放行步骤，架构 §12.5）
 *   - `portable.flag`（决策 D-04：存在即启用便携模式，数据写在 exe 同目录 `data\`）
 *
 * 纯 Node 实现最小 ZIP writer（deflate + 自实现 CRC32 + UTF-8 文件名标志），
 * 不依赖任何第三方包，也不需要系统 `zip` 命令。
 *
 * 用法：
 *   node scripts/build-portable.mjs
 *   node scripts/build-portable.mjs --exe <path> --out <dir>
 */

import {
  existsSync,
  mkdirSync,
  readFileSync,
  readdirSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { deflateRawSync } from 'node:zlib';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, '..');

const APP_EXE_NAME = 'LocalMusicPlayer.exe';
const README_NAME = '使用说明.txt';
const PORTABLE_FLAG_NAME = 'portable.flag';
const SIZE_BUDGET_BYTES = 30 * 1024 * 1024; // 架构 §12.3：绿色版 ≤ 30 MB

/* ------------------------------- CRC32 ------------------------------- */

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

/* ------------------------------ ZIP 写入 ----------------------------- */

function dosDateTime(date) {
  const year = Math.max(1980, date.getFullYear());
  const dosDate = ((year - 1980) << 9) | ((date.getMonth() + 1) << 5) | date.getDate();
  const dosTime =
    (date.getHours() << 11) | (date.getMinutes() << 5) | (date.getSeconds() >> 1);
  return { dosDate, dosTime };
}

/**
 * 写一个 ZIP。
 * @param {{name: string, data: Buffer}[]} entries
 */
function createZip(entries) {
  const now = new Date();
  const { dosDate, dosTime } = dosDateTime(now);

  const localParts = [];
  const centralParts = [];
  let offset = 0;

  for (const entry of entries) {
    const nameBuf = Buffer.from(entry.name, 'utf8');
    const raw = entry.data;
    const deflated = deflateRawSync(raw, { level: 9 });
    const useDeflate = deflated.length < raw.length;
    const payload = useDeflate ? deflated : raw;
    const method = useDeflate ? 8 : 0;
    const crc = crc32(raw);

    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); // local file header signature
    local.writeUInt16LE(20, 4); // version needed
    local.writeUInt16LE(0x0800, 6); // flags: UTF-8 filename
    local.writeUInt16LE(method, 8);
    local.writeUInt16LE(dosTime, 10);
    local.writeUInt16LE(dosDate, 12);
    local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(payload.length, 18);
    local.writeUInt32LE(raw.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28); // extra length

    const central = Buffer.alloc(46);
    central.writeUInt32LE(0x02014b50, 0); // central directory signature
    central.writeUInt16LE(20, 4); // version made by
    central.writeUInt16LE(20, 6); // version needed
    central.writeUInt16LE(0x0800, 8); // flags: UTF-8 filename
    central.writeUInt16LE(method, 10);
    central.writeUInt16LE(dosTime, 12);
    central.writeUInt16LE(dosDate, 14);
    central.writeUInt32LE(crc, 16);
    central.writeUInt32LE(payload.length, 20);
    central.writeUInt32LE(raw.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30); // extra length
    central.writeUInt16LE(0, 32); // comment length
    central.writeUInt16LE(0, 34); // disk number start
    central.writeUInt16LE(0, 36); // internal attrs
    central.writeUInt32LE(0, 38); // external attrs
    central.writeUInt32LE(offset, 42); // local header offset

    localParts.push(local, nameBuf, payload);
    centralParts.push(central, nameBuf);

    offset += local.length + nameBuf.length + payload.length;
  }

  const centralDir = Buffer.concat(centralParts);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0); // EOCD signature
  eocd.writeUInt16LE(0, 4); // disk number
  eocd.writeUInt16LE(0, 6); // disk with central directory
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralDir.length, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20); // comment length

  return Buffer.concat([...localParts, centralDir, eocd]);
}

/** 读回 ZIP 的中央目录做自检。 */
function listZipEntries(buf) {
  let eocdOffset = -1;
  for (let i = buf.length - 22; i >= 0; i -= 1) {
    if (buf.readUInt32LE(i) === 0x06054b50) {
      eocdOffset = i;
      break;
    }
  }
  if (eocdOffset === -1) {
    throw new Error('ZIP 缺少 EOCD 记录');
  }
  const count = buf.readUInt16LE(eocdOffset + 10);
  let cursor = buf.readUInt32LE(eocdOffset + 16);
  const result = [];
  for (let i = 0; i < count; i += 1) {
    if (buf.readUInt32LE(cursor) !== 0x02014b50) {
      throw new Error(`中央目录第 ${i} 项签名错误`);
    }
    const compressedSize = buf.readUInt32LE(cursor + 20);
    const uncompressedSize = buf.readUInt32LE(cursor + 24);
    const nameLength = buf.readUInt16LE(cursor + 28);
    const extraLength = buf.readUInt16LE(cursor + 30);
    const commentLength = buf.readUInt16LE(cursor + 32);
    const name = buf.toString('utf8', cursor + 46, cursor + 46 + nameLength);
    result.push({ name, compressedSize, uncompressedSize });
    cursor += 46 + nameLength + extraLength + commentLength;
  }
  return result;
}

/* ------------------------------ 说明文案 ----------------------------- */

function buildReadme(version) {
  const lines = [
    '静听（LocalMusicPlayer）使用说明',
    '====================================',
    '',
    `版本：${version}`,
    '形态：绿色便携版（解压即用，无需安装）',
    '',
    '【怎么用】',
    '1. 把整个压缩包解压到任意目录（建议路径不含特殊字符）。',
    '2. 双击 LocalMusicPlayer.exe 即可启动。',
    '3. 本压缩包自带 portable.flag：所有数据（曲库、封面、日志）都写在',
    '   exe 同目录的 data\\ 文件夹里，删除该文件夹即可彻底清理。',
    '   如果你想改成"安装版"数据位置（%APPDATA%\\LocalMusicPlayer），',
    '   删掉同目录下的 portable.flag 再启动即可。',
    '',
    '【首次运行提示】',
    'Windows 可能弹出"Windows 已保护你的电脑 / 未知发布者"。',
    '这是因为本程序未购买商业代码签名证书，属于正常现象。',
    '',
    '放行步骤：',
    '1. 点击弹窗左下角的"更多信息"',
    '2. 点击右下角的"仍要运行"',
    '',
    '其他可能的情况：',
    '· 浏览器拦截下载 → 在下载记录中选择"保留"',
    '· 文件属性显示"此文件来自其他计算机" → 右键 → 属性 → 勾选"解除锁定" → 确定',
    '· Windows 11"智能应用控制"阻止运行 → 设置 → 隐私和安全性 → Windows 安全中心',
    '  → 应用和浏览器控制 → 智能应用控制 → 临时关闭（安装后可重新开启）',
    '',
    '【零联网承诺】',
    '本程序运行期间不发起任何网络请求：曲库、封面、歌词全部来自本机文件，',
    '不联网上传、不在线更新、不加载任何在线资源。',
    '',
    '【已知限制】',
    '· 需要 Microsoft Edge WebView2 运行时。Windows 11 与已更新的 Windows 10',
    '  均已预装；若提示缺失，请手动安装 WebView2 运行时（程序自身不会下载）。',
    '· 不需要安装 Rust / Node / VC++ 运行库 / .NET。',
    '',
  ];
  // 加 BOM，保证旧版记事本也能正确显示中文
  return Buffer.from(`\uFEFF${lines.join('\r\n')}`, 'utf8');
}

/* -------------------------------- 主流程 ----------------------------- */

function parseArgs(argv) {
  const options = {
    exe: join(REPO_ROOT, 'src-tauri', 'target', 'release', APP_EXE_NAME),
    out: join(REPO_ROOT, 'dist-release'),
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--exe') {
      options.exe = resolve(argv[i + 1] ?? options.exe);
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

function formatSize(bytes) {
  return `${(bytes / 1024 / 1024).toFixed(2)} MB`;
}

function main() {
  const options = parseArgs(process.argv.slice(2));

  const pkgPath = join(REPO_ROOT, 'package.json');
  const version = JSON.parse(readFileSync(pkgPath, 'utf8')).version;

  if (!existsSync(options.exe)) {
    throw new Error(
      `找不到可执行文件：${options.exe}\n` +
        '请先执行 `pnpm tauri build --bundles nsis`（或 `cargo build --release`）。',
    );
  }

  const exeDir = dirname(options.exe);
  const entries = [
    { name: APP_EXE_NAME, data: readFileSync(options.exe) },
  ];

  // 附带 exe 同目录的顶层 DLL（若存在），保证绿色版不缺运行库
  for (const name of readdirSync(exeDir).sort()) {
    if (!name.toLowerCase().endsWith('.dll')) {
      continue;
    }
    const path = join(exeDir, name);
    if (statSync(path).isFile()) {
      entries.push({ name, data: readFileSync(path) });
      console.log(`  附带 DLL：${name}`);
    }
  }

  entries.push({ name: README_NAME, data: buildReadme(version) });
  entries.push({
    name: PORTABLE_FLAG_NAME,
    data: Buffer.from('静听便携模式标记文件。删除本文件即可改用 %APPDATA% 数据目录。\r\n', 'utf8'),
  });

  const zip = createZip(entries);
  const verified = listZipEntries(zip);

  mkdirSync(options.out, { recursive: true });
  const zipName = `LocalMusicPlayer-${version}-windows-x64-portable.zip`;
  const zipPath = join(options.out, zipName);
  writeFileSync(zipPath, zip);

  console.log(`绿色版已生成：${zipPath}`);
  for (const item of verified) {
    console.log(
      `  - ${item.name}（原始 ${formatSize(item.uncompressedSize)} → 压缩 ${formatSize(
        item.compressedSize,
      )}）`,
    );
  }
  console.log(`zip 体积：${formatSize(zip.length)}（预算 ${formatSize(SIZE_BUDGET_BYTES)}）`);

  if (zip.length > SIZE_BUDGET_BYTES) {
    console.warn('⚠️ 超出架构 §12.3 的 30 MB 体积预算，请检查是否误打包了多余文件。');
  }
}

try {
  main();
} catch (err) {
  console.error(`绿色版打包失败：${err.message}`);
  process.exit(1);
}

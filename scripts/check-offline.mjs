#!/usr/bin/env node
/**
 * 零联网静态检查（架构 §2.9 / §11.7）。
 *
 * 扫描范围：前端源码、Rust 源码、入口 HTML、依赖清单、Tauri 配置。
 * 规则：
 *  1. 前端禁止 `fetch(` / `XMLHttpRequest` / `WebSocket` / `EventSource` /
 *     `navigator.sendBeacon` / `importScripts(`；
 *  2. Rust 禁止任何 HTTP/WebSocket 客户端 crate 与 socket API；
 *  3. 任何 `http://` / `https://` / `ws://` / `wss://` 字面量必须命中白名单
 *     （仅 Tauri IPC、封面自定义协议、本机回环、配置 schema）；
 *  4. `package.json` / `Cargo.toml` 的直接依赖不得出现网络客户端。
 *
 * ⚠️ 有意**不扫描** `Cargo.lock`：锁文件包含所有目标平台的依赖，
 * 而 `tauri` 在 android/ios 目标下会引入 HTTP 客户端，锁文件里出现它们是正常的。
 * 依赖层的真实把关交给 CI 的
 * `cargo tree -e normal --target x86_64-pc-windows-msvc`。
 *
 * 用法：node scripts/check-offline.mjs   （无违规时退出码 0）
 */

import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, extname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const SCRIPT_DIR = dirname(fileURLToPath(import.meta.url));
const REPO_ROOT = resolve(SCRIPT_DIR, '..');

/* ----------------------------- 扫描范围 ----------------------------- */

const SCAN_DIRS = [
  { dir: 'src', exts: ['.ts', '.tsx', '.vue', '.css', '.html', '.json'] },
  { dir: 'src-tauri/src', exts: ['.rs'] },
];

const SCAN_FILES = [
  'index.html',
  'package.json',
  'vite.config.ts',
  'tsconfig.json',
  'tsconfig.node.json',
  'src-tauri/build.rs',
  'src-tauri/Cargo.toml',
  'src-tauri/tauri.conf.json',
  'src-tauri/tauri.windows.conf.json',
  'src-tauri/capabilities/default.json',
];

const FRONTEND_EXTS = new Set(['.ts', '.tsx', '.vue', '.html']);

/* ------------------------------ 规则表 ------------------------------ */

const FRONTEND_FORBIDDEN = [
  { pattern: /\bfetch\s*\(/, label: 'fetch(' },
  { pattern: /\bXMLHttpRequest\b/, label: 'XMLHttpRequest' },
  { pattern: /\bWebSocket\b/, label: 'WebSocket' },
  { pattern: /\bEventSource\b/, label: 'EventSource' },
  { pattern: /\bnavigator\s*\.\s*sendBeacon\b/, label: 'navigator.sendBeacon' },
  { pattern: /\bimportScripts\s*\(/, label: 'importScripts(' },
];

const RUST_FORBIDDEN = [
  { pattern: /\breqwest\b/, label: 'reqwest' },
  { pattern: /\bhyper\b/, label: 'hyper' },
  { pattern: /\bureq\b/, label: 'ureq' },
  { pattern: /\bcurl\b/, label: 'curl' },
  { pattern: /\btokio[_-]tungstenite\b/, label: 'tokio-tungstenite' },
  { pattern: /\bawc\b/, label: 'awc' },
  { pattern: /\bsurf\b/, label: 'surf' },
  { pattern: /\bstd\s*::\s*net\s*::\s*TcpStream\b/, label: 'std::net::TcpStream' },
  { pattern: /\bstd\s*::\s*net\s*::\s*UdpSocket\b/, label: 'std::net::UdpSocket' },
  { pattern: /\btauri_plugin_http\b/, label: 'tauri_plugin_http' },
  { pattern: /\btauri_plugin_updater\b/, label: 'tauri_plugin_updater' },
];

const URL_PATTERN = /\b(?:https?|wss?):\/\/[^\s'"`)<>\\]+/g;

/** 允许出现的 URL 前缀（全部为本机回环 / Tauri 协议 / 配置 schema）。 */
const URL_ALLOWLIST = [
  'http://ipc.localhost',
  'http://cover.localhost',
  'http://localhost',
  'https://localhost',
  'ws://localhost',
  'wss://localhost',
  'http://127.0.0.1',
  'https://127.0.0.1',
  'ws://127.0.0.1',
  'http://[::1]',
  'https://schema.tauri.app',
  'http://www.w3.org',
];

const NPM_FORBIDDEN = new Set([
  'axios',
  'node-fetch',
  'isomorphic-fetch',
  'cross-fetch',
  'undici',
  'got',
  'superagent',
  'ws',
  'socket.io-client',
  '@tauri-apps/plugin-http',
  '@tauri-apps/plugin-updater',
]);

const CARGO_FORBIDDEN = new Set([
  'reqwest',
  'hyper',
  'ureq',
  'curl',
  'tokio-tungstenite',
  'awc',
  'surf',
  'tauri-plugin-http',
  'tauri-plugin-updater',
  'openssl',
]);

/* --------------------------- 注释剥离工具 --------------------------- */

/**
 * 剥离块注释（C 风格块注释与 HTML 注释），返回按行数组。
 * 用于避免把文档注释里的说明文字当成违规。
 */
function stripBlockComments(text, isHtml) {
  let out = '';
  let i = 0;
  while (i < text.length) {
    if (!isHtml && text[i] === '/' && text[i + 1] === '*') {
      const end = text.indexOf('*/', i + 2);
      const slice = end === -1 ? text.slice(i) : text.slice(i, end + 2);
      out += slice.replace(/[^\n]/g, ' ');
      i = end === -1 ? text.length : end + 2;
      continue;
    }
    if (isHtml && text.startsWith('<!--', i)) {
      const end = text.indexOf('-->', i + 4);
      const slice = end === -1 ? text.slice(i) : text.slice(i, end + 3);
      out += slice.replace(/[^\n]/g, ' ');
      i = end === -1 ? text.length : end + 3;
      continue;
    }
    out += text[i];
    i += 1;
  }
  return out;
}

/** 剥离行尾 `//` 与 `#` 注释（感知引号，避免误伤字符串里的 URL）。 */
function stripLineComment(line, hashIsComment) {
  let inSingle = false;
  let inDouble = false;
  let inTemplate = false;

  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (ch === '\\') {
      i += 1;
      continue;
    }
    if (!inDouble && !inTemplate && ch === "'") {
      inSingle = !inSingle;
    } else if (!inSingle && !inTemplate && ch === '"') {
      inDouble = !inDouble;
    } else if (!inSingle && !inDouble && ch === '`') {
      inTemplate = !inTemplate;
    } else if (!inSingle && !inDouble && !inTemplate) {
      if (ch === '/' && line[i + 1] === '/') {
        return line.slice(0, i);
      }
      if (hashIsComment && ch === '#') {
        return line.slice(0, i);
      }
    }
  }
  return line;
}

/** 返回剥离注释后的行数组。 */
function codeLines(text, ext) {
  const isHtml = ext === '.html' || ext === '.vue';
  const hashIsComment = ext === '.toml';
  const stripped = stripBlockComments(text, isHtml);
  return stripped.split(/\r?\n/).map((line) => stripLineComment(line, hashIsComment));
}

/* ------------------------------ 文件枚举 ----------------------------- */

function collectFiles() {
  const files = new Set();

  for (const entry of SCAN_FILES) {
    const path = join(REPO_ROOT, entry);
    if (existsSync(path) && statSync(path).isFile()) {
      files.add(path);
    }
  }

  for (const { dir, exts } of SCAN_DIRS) {
    const root = join(REPO_ROOT, dir);
    if (!existsSync(root)) {
      continue;
    }
    walk(root, exts, files);
  }

  return [...files].sort();
}

function walk(dir, exts, acc) {
  for (const name of readdirSync(dir)) {
    const path = join(dir, name);
    const stat = statSync(path);
    if (stat.isDirectory()) {
      walk(path, exts, acc);
    } else if (exts.includes(extname(path).toLowerCase())) {
      acc.add(path);
    }
  }
}

/* -------------------------------- 检查 ------------------------------- */

function isAllowedUrl(url) {
  return URL_ALLOWLIST.some((prefix) => url.startsWith(prefix));
}

function scanSourceFile(path, violations) {
  const ext = extname(path).toLowerCase();
  const rel = relative(REPO_ROOT, path).replace(/\\/g, '/');
  const text = readFileSync(path, 'utf8');
  const lines = codeLines(text, ext);

  const isFrontend = FRONTEND_EXTS.has(ext);
  const isRust = ext === '.rs';

  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (line.trim().length === 0) {
      continue;
    }
    const lineNo = index + 1;

    if (isFrontend) {
      for (const rule of FRONTEND_FORBIDDEN) {
        if (rule.pattern.test(line)) {
          violations.push(`${rel}:${lineNo} 前端禁止使用 ${rule.label}`);
        }
      }
    }

    if (isRust) {
      for (const rule of RUST_FORBIDDEN) {
        if (rule.pattern.test(line)) {
          violations.push(`${rel}:${lineNo} Rust 禁止使用 ${rule.label}`);
        }
      }
    }

    for (const match of line.matchAll(URL_PATTERN)) {
      const url = match[0];
      if (!isAllowedUrl(url)) {
        violations.push(`${rel}:${lineNo} 出现未加白名单的 URL 字面量：${url}`);
      }
    }
  }
}

function checkPackageJson(violations) {
  const path = join(REPO_ROOT, 'package.json');
  if (!existsSync(path)) {
    return;
  }
  let pkg;
  try {
    pkg = JSON.parse(readFileSync(path, 'utf8'));
  } catch (err) {
    violations.push(`package.json 解析失败：${err.message}`);
    return;
  }
  const groups = [pkg.dependencies, pkg.devDependencies, pkg.optionalDependencies];
  for (const group of groups) {
    if (!group) {
      continue;
    }
    for (const name of Object.keys(group)) {
      if (NPM_FORBIDDEN.has(name)) {
        violations.push(`package.json 依赖中出现网络客户端：${name}`);
      }
    }
  }
}

function checkCargoToml(violations) {
  const path = join(REPO_ROOT, 'src-tauri', 'Cargo.toml');
  if (!existsSync(path)) {
    return;
  }
  const lines = codeLines(readFileSync(path, 'utf8'), '.toml');
  const depSections = new Set([
    'dependencies',
    'build-dependencies',
    'dev-dependencies',
    'target',
  ]);

  let inDepSection = false;
  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (line.length === 0) {
      continue;
    }
    const sectionMatch = /^\[([^\]]+)\]$/.exec(line);
    if (sectionMatch) {
      const section = sectionMatch[1];
      inDepSection =
        depSections.has(section) ||
        section.endsWith('.dependencies') ||
        section.endsWith('.dev-dependencies') ||
        section.endsWith('.build-dependencies');
      continue;
    }
    if (!inDepSection) {
      continue;
    }
    const nameMatch = /^([A-Za-z0-9_-]+)\s*=/.exec(line);
    if (nameMatch && CARGO_FORBIDDEN.has(nameMatch[1])) {
      violations.push(`src-tauri/Cargo.toml 依赖中出现网络客户端：${nameMatch[1]}`);
    }
  }
}

/* -------------------------------- 主流程 ----------------------------- */

function main() {
  const files = collectFiles();
  const violations = [];

  for (const file of files) {
    const rel = relative(REPO_ROOT, file).replace(/\\/g, '/');
    if (rel === 'package.json' || rel === 'src-tauri/Cargo.toml') {
      // 这两个文件由专门的依赖解析器检查（JSON/TOML 语义），不走文本扫描。
      continue;
    }
    scanSourceFile(file, violations);
  }

  checkPackageJson(violations);
  checkCargoToml(violations);

  if (violations.length > 0) {
    console.error(`零联网检查失败，共 ${violations.length} 处违规：`);
    for (const violation of violations) {
      console.error(`  - ${violation}`);
    }
    process.exit(1);
  }

  console.log(`零联网检查通过：扫描 ${files.length} 个文件，未发现任何网络访问痕迹。`);
}

main();

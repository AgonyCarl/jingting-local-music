//! `cover://` 自定义协议（架构 §3.3 `desktop/cover_protocol.rs`、§2.7）。
//!
//! ## 为什么需要它
//!
//! 架构 §11.6：>64KB 的二进制数据一律走自定义协议，不走 JSON。封面是 JPEG，
//! 因此前端 `CoverArt.vue` 用 `convertFileSrc(coverKey, 'cover')` 生成地址，
//! 由 WebView 直接向本进程请求，**完全不经过 IPC**（架构红线 4：封面不入库、
//! 不常驻前端内存）。
//!
//! ## URL 形态
//!
//! 前端 `src/api/cover.ts` 调用 `convertFileSrc(coverKey, 'cover')`，在 Windows 上
//! 得到 `http://cover.localhost/<coverKey>`（其它平台为 `cover://localhost/<coverKey>`）。
//! 两种形态的 `uri().path()` 都是 `/<coverKey>`，因此这里只解析 path，
//! 并额外兼容 path 里带 `localhost/` 前缀的写法。
//!
//! ## 尺寸选择
//!
//! 前端 `<img>` 的 URL 里**不带尺寸**，所以默认返回中档 [`DEFAULT_SIZE`]（320px，
//! 列表 32px / 播放页 360px 都够用，且解码内存是 640px 的 1/4）。
//! 需要精确尺寸时可以在 query 里写 `?size=180|320|640`；请求的尺寸不存在时
//! 自动回退到任意可用尺寸。

use tauri::http::{header, Request, Response, StatusCode};
use tauri::{Manager, UriSchemeContext, Wry};

use crate::library::cover_store::{CoverStore, ALLOWED_SIZES};
use crate::state::AppState;

/// 协议名（与前端 `convertFileSrc(key, 'cover')` 及 CSP 的 `cover:` 一致）。
pub const SCHEME: &str = "cover";

/// 未指定尺寸时使用的档位。
pub const DEFAULT_SIZE: u32 = 320;

/// `cover_key` 允许的最小长度（blake3 hex 前 32 字符，远大于此）。
const MIN_KEY_LEN: usize = 8;

/// `cover_key` 允许的最大长度（防御性上限，防止超长 path）。
const MAX_KEY_LEN: usize = 64;

/// 浏览器缓存封面多久（秒）。封面内容按 key 寻址，key 变了就是新图。
const CACHE_MAX_AGE_SECONDS: u32 = 86_400;

/// 协议处理器：`Builder::register_uri_scheme_protocol(SCHEME, handle)`。
pub fn handle(context: UriSchemeContext<'_, Wry>, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let app = context.app_handle();
    let Some(state) = app.try_state::<AppState>() else {
        return empty(StatusCode::SERVICE_UNAVAILABLE);
    };

    let uri = request.uri();
    let key = extract_key(uri.path());
    if !is_valid_key(&key) {
        return empty(StatusCode::BAD_REQUEST);
    }

    let wanted = parse_size(uri.query().unwrap_or_default()).unwrap_or(DEFAULT_SIZE);
    match load_cover(&state.cover_store, &key, wanted) {
        Some(bytes) => jpeg(bytes),
        None => empty(StatusCode::NOT_FOUND),
    }
}

/// 从 path 里取出 `cover_key`（去掉前导 `/`、可选的 `localhost/` 与百分号编码）。
fn extract_key(path: &str) -> String {
    let trimmed = path.trim_start_matches('/');
    let without_host = trimmed.strip_prefix("localhost/").unwrap_or(trimmed);
    percent_decode(without_host)
}

/// `cover_key` 必须是纯十六进制（blake3 hex），借此彻底挡住路径穿越。
fn is_valid_key(key: &str) -> bool {
    (MIN_KEY_LEN..=MAX_KEY_LEN).contains(&key.len()) && key.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// 解析 `?size=NNN`；非法或不在允许档位时返回 `None`。
fn parse_size(query: &str) -> Option<u32> {
    for pair in query.split('&') {
        let mut parts = pair.splitn(2, '=');
        let Some(name) = parts.next() else {
            continue;
        };
        if name != "size" {
            continue;
        }
        let Some(raw) = parts.next() else {
            continue;
        };
        if let Ok(value) = raw.parse::<u32>() {
            if ALLOWED_SIZES.contains(&value) {
                return Some(value);
            }
        }
    }
    None
}

/// 取封面字节：优先请求的尺寸，缺失时回退到任意可用档位。
fn load_cover(store: &CoverStore, key: &str, wanted: u32) -> Option<Vec<u8>> {
    if let Ok(bytes) = store.thumb(key, wanted) {
        return Some(bytes);
    }
    for size in ALLOWED_SIZES {
        if size == wanted {
            continue;
        }
        if let Ok(bytes) = store.thumb(key, size) {
            return Some(bytes);
        }
    }
    None
}

/// 百分号解码（只用于 path 段；封面键本身是 hex，这里只是防御）。
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let high = (bytes[index + 1] as char).to_digit(16);
            let low = (bytes[index + 2] as char).to_digit(16);
            if let (Some(high), Some(low)) = (high, low) {
                let value = (high * 16 + low) as u8;
                out.push(value);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// 200 + JPEG 字节。
fn jpeg(bytes: Vec<u8>) -> Response<Vec<u8>> {
    build(StatusCode::OK, "image/jpeg", bytes)
}

/// 空响应（状态码即语义）。
fn empty(status: StatusCode) -> Response<Vec<u8>> {
    build(status, "text/plain", Vec::new())
}

/// 构造响应（`Response::builder` 失败时退化为空 200，绝不 panic）。
fn build(status: StatusCode, content_type: &'static str, body: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .header(
            header::CACHE_CONTROL,
            format!("public, max-age={CACHE_MAX_AGE_SECONDS}"),
        )
        .body(body)
        .unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn key_is_extracted_from_both_url_shapes() {
        let key = "0123456789abcdef0123456789abcdef";
        assert_eq!(extract_key(&format!("/{key}")), key);
        assert_eq!(extract_key(&format!("/localhost/{key}")), key);
        assert_eq!(extract_key(key), key);
    }

    #[test]
    fn percent_encoded_key_is_decoded() {
        assert_eq!(percent_decode("%61%62"), "ab");
        assert_eq!(percent_decode("a%2Fb"), "a/b");
        assert_eq!(percent_decode("plain"), "plain");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("trailing%"), "trailing%");
    }

    #[test]
    fn only_hex_keys_pass_validation() {
        assert!(is_valid_key("0123456789abcdef0123456789abcdef"));
        assert!(!is_valid_key("short"));
        assert!(!is_valid_key("../../etc/passwd"));
        assert!(!is_valid_key("0123456789abcdef0123456789abcdefZZ"));
        assert!(!is_valid_key(&"a".repeat(MAX_KEY_LEN + 1)));
    }

    #[test]
    fn size_query_is_parsed_and_validated() {
        assert_eq!(parse_size("size=180"), Some(180));
        assert_eq!(parse_size("a=1&size=640"), Some(640));
        assert_eq!(parse_size("size=999"), None);
        assert_eq!(parse_size("size=abc"), None);
        assert_eq!(parse_size(""), None);
        assert_eq!(parse_size("size"), None);
    }

    #[test]
    fn default_size_is_an_allowed_bucket() {
        assert!(ALLOWED_SIZES.contains(&DEFAULT_SIZE));
    }
}

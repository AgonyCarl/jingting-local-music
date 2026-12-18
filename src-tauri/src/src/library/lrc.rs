//! LRC 歌词加载与解析（架构 §3.3 `library/lrc.rs`）。
//!
//! - [`find_sidecar`]：按「同目录 + 同名 + `.lrc`」定位外挂歌词；
//! - [`read_lrc`]：读取并做编码探测（UTF-8 优先，回退 GB18030 / Big5）；
//! - [`parse`]：解析时间标签、`[offset:]` 与元数据标签。
//!
//! 解析结果只在 Rust 侧使用；跨边界仍传原始文本 + `offset_ms`
//! （见 [`crate::dto::LyricsPayload`]），由前端 `src/utils/lrc.ts` 负责渲染。

use std::path::{Path, PathBuf};

use crate::error::AppResult;
use crate::library::tag_normalizer::TagNormalizer;

/// 单行歌词。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LrcLine {
    /// 行起始时间（毫秒，已叠加 `[offset:]`）。
    pub time_ms: i64,
    /// 歌词文本（可为空串，表示间奏）。
    pub text: String,
}

/// 解析后的 LRC。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedLrc {
    /// `[offset:]` 声明的偏移（毫秒，可为负）。
    pub offset_ms: i64,
    /// 按时间升序排列的歌词行。
    pub lines: Vec<LrcLine>,
    /// 元数据标签（`ti` / `ar` / `al` / `by` 等），键为小写。
    pub meta: Vec<(String, String)>,
}

/// 定位外挂 `.lrc` 文件：同目录、同文件名（不含扩展名）、扩展名大小写不敏感。
pub fn find_sidecar(track_path: &Path) -> Option<PathBuf> {
    let dir = track_path.parent()?;
    let stem = track_path.file_stem()?;
    let mut name = stem.to_os_string();
    name.push(".lrc");
    let candidate = dir.join(&name);
    if candidate.is_file() {
        return Some(candidate);
    }

    // Windows 文件系统大小写不敏感，但为兼容其它情况再试一次大写扩展名。
    let mut upper = stem.to_os_string();
    upper.push(".LRC");
    let upper_candidate = dir.join(&upper);
    if upper_candidate.is_file() {
        return Some(upper_candidate);
    }

    None
}

/// 读取 LRC 文本，做编码探测。
pub fn read_lrc(path: &Path) -> AppResult<String> {
    let bytes = std::fs::read(path)?;
    if let Ok(text) = String::from_utf8(bytes.clone()) {
        return Ok(text);
    }
    for encoding in [encoding_rs::GB18030, encoding_rs::BIG5] {
        if let Some(text) = TagNormalizer::try_decode(&bytes, encoding) {
            return Ok(text);
        }
    }
    // 全部失败时退回有损解码，保证 UI 至少能显示内容。
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// 解析形如 `[mm:ss]` / `[mm:ss.xx]` / `[mm:ss.xxx]` 的时间标签。
///
/// 返回毫秒数；格式不合法时返回 `None`。
fn parse_time_tag(raw: &str) -> Option<i64> {
    let (minutes, rest) = raw.split_once(':')?;
    let minutes = minutes.trim().parse::<i64>().ok()?;
    let (seconds, fraction) = match rest.split_once('.') {
        Some((sec, frac)) => (sec, Some(frac)),
        None => (rest, None),
    };
    let seconds = seconds.trim().parse::<i64>().ok()?;

    let millis = match fraction {
        Some(frac) => {
            let digits: String = frac.chars().filter(char::is_ascii_digit).collect();
            if digits.is_empty() {
                0
            } else {
                // 两位 = 百分之一秒，三位 = 毫秒；统一按前三位补齐。
                let mut normalized = digits;
                while normalized.len() < 3 {
                    normalized.push('0');
                }
                normalized[..3].parse::<i64>().ok()?
            }
        }
        None => 0,
    };

    Some(minutes * 60_000 + seconds * 1_000 + millis)
}

/// 解析 LRC 文本。
pub fn parse(text: &str) -> ParsedLrc {
    let mut offset_ms: i64 = 0;
    let mut meta: Vec<(String, String)> = Vec::new();
    // 先收集原始行（未加 offset），offset 标签可能出现在任意位置。
    let mut raw_lines: Vec<(i64, String)> = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let mut rest = trimmed;
        let mut times: Vec<i64> = Vec::new();

        // 一行可以有多个时间标签：`[00:01.00][00:05.00]文本`。
        while let Some(stripped) = rest.strip_prefix('[') {
            let Some(end) = stripped.find(']') else {
                break;
            };
            let tag = &stripped[..end];
            rest = &stripped[end + 1..];

            if let Some(time) = parse_time_tag(tag) {
                times.push(time);
                continue;
            }

            let lower = tag.to_ascii_lowercase();
            if let Some(value) = lower.strip_prefix("offset:") {
                if let Ok(parsed) = value.trim().parse::<i64>() {
                    offset_ms = parsed;
                }
                continue;
            }

            if let Some((key, value)) = tag.split_once(':') {
                let key = key.trim().to_ascii_lowercase();
                if !key.is_empty() && key.chars().all(|ch| ch.is_ascii_alphabetic()) {
                    meta.push((key, value.trim().to_string()));
                }
            }
        }

        let content = rest.trim().to_string();
        for time in times {
            raw_lines.push((time, content.clone()));
        }
    }

    raw_lines.sort_by_key(|(time, _)| *time);

    let lines = raw_lines
        .into_iter()
        .map(|(time, text)| LrcLine {
            time_ms: time + offset_ms,
            text,
        })
        .collect();

    ParsedLrc {
        offset_ms,
        lines,
        meta,
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn parses_basic_lrc() {
        let text = "[00:01.00]第一句\n[00:05.50]第二句\n";
        let parsed = parse(text);
        assert_eq!(parsed.offset_ms, 0);
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].time_ms, 1_000);
        assert_eq!(parsed.lines[0].text, "第一句");
        assert_eq!(parsed.lines[1].time_ms, 5_500);
    }

    #[test]
    fn parses_three_digit_fraction() {
        let parsed = parse("[00:02.123]x");
        assert_eq!(parsed.lines[0].time_ms, 2_123);
    }

    #[test]
    fn parses_two_digit_fraction_as_centiseconds() {
        let parsed = parse("[00:02.50]x");
        assert_eq!(parsed.lines[0].time_ms, 2_500);
    }

    #[test]
    fn applies_offset() {
        let parsed = parse("[offset:+500]\n[00:01.00]x");
        assert_eq!(parsed.offset_ms, 500);
        assert_eq!(parsed.lines[0].time_ms, 1_500);
    }

    #[test]
    fn applies_negative_offset() {
        let parsed = parse("[offset:-200]\n[00:01.00]x");
        assert_eq!(parsed.lines[0].time_ms, 800);
    }

    #[test]
    fn expands_multiple_time_tags() {
        let parsed = parse("[00:01.00][00:03.00]重复");
        assert_eq!(parsed.lines.len(), 2);
        assert_eq!(parsed.lines[0].time_ms, 1_000);
        assert_eq!(parsed.lines[1].time_ms, 3_000);
        assert!(parsed.lines.iter().all(|line| line.text == "重复"));
    }

    #[test]
    fn collects_metadata_tags() {
        let parsed = parse("[ti:晴天]\n[ar:周杰伦]\n[al:叶惠美]\n[00:01.00]x");
        assert_eq!(parsed.meta.len(), 3);
        assert_eq!(parsed.meta[0], ("ti".to_string(), "晴天".to_string()));
        assert_eq!(parsed.meta[1], ("ar".to_string(), "周杰伦".to_string()));
    }

    #[test]
    fn sorts_lines_by_time() {
        let parsed = parse("[00:09.00]后\n[00:02.00]前");
        assert_eq!(parsed.lines[0].text, "前");
        assert_eq!(parsed.lines[1].text, "后");
    }

    #[test]
    fn ignores_malformed_lines() {
        let parsed = parse("[bad]x\n[00:01.00]ok\n没有标签");
        assert_eq!(parsed.lines.len(), 1);
        assert_eq!(parsed.lines[0].text, "ok");
    }

    #[test]
    fn empty_input_yields_empty_result() {
        let parsed = parse("");
        assert!(parsed.lines.is_empty());
        assert!(parsed.meta.is_empty());
        assert_eq!(parsed.offset_ms, 0);
    }

    #[test]
    fn find_sidecar_locates_lrc() {
        let dir = tempfile::tempdir().unwrap();
        let track = dir.path().join("song.mp3");
        std::fs::write(&track, b"x").unwrap();
        assert!(find_sidecar(&track).is_none());

        let lrc = dir.path().join("song.lrc");
        std::fs::write(&lrc, b"[00:01.00]x").unwrap();
        assert_eq!(find_sidecar(&track), Some(lrc));
    }

    #[test]
    fn read_lrc_decodes_utf8_and_gbk() {
        let dir = tempfile::tempdir().unwrap();
        let utf8 = dir.path().join("a.lrc");
        std::fs::write(&utf8, "[00:01.00]晴天".as_bytes()).unwrap();
        assert_eq!(read_lrc(&utf8).unwrap(), "[00:01.00]晴天");

        let gbk = dir.path().join("b.lrc");
        let (bytes, _enc, _unmappable) = encoding_rs::GBK.encode("[00:01.00]晴天");
        std::fs::write(&gbk, bytes.as_ref()).unwrap();
        assert_eq!(read_lrc(&gbk).unwrap(), "[00:01.00]晴天");
    }

    #[test]
    fn read_lrc_fails_on_missing_file() {
        let err = read_lrc(Path::new("Z:\\missing\\a.lrc")).unwrap_err();
        assert_eq!(err.code(), "io");
    }
}

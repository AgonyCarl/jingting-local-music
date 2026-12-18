//! 标签规范化（架构 §3.3 `library/tag_normalizer.rs`、§2.4、§14.2 R12）。
//!
//! 职责：
//! 1. **中文乱码修复** [`TagNormalizer::fix_mojibake`]：ID3v1 / 部分 ID3v2 帧按
//!    Latin-1 解码，GBK / Big5 字节会变成「全是 U+0080..U+00FF」的假字符串。
//!    这里把字符还原成原始字节，再用 `encoding_rs` 试 GB18030 / Big5。
//! 2. **排序键** [`TagNormalizer::sort_key`]：去冠词 → ASCII 小写 → 汉字按拼音首字母分组。
//! 3. **拼音首字母** [`TagNormalizer::pinyin_initials`]：供艺术家字母索引使用。

use encoding_rs::Encoding;

use crate::library::pinyin;

/// 标签规范化工具（无状态）。
pub struct TagNormalizer;

/// 需要尝试的候选编码，按优先级排列。
///
/// GB18030 是 GBK 的超集，放在首位；Big5 用于繁体标签。
const CANDIDATE_ENCODINGS: [&Encoding; 2] = [encoding_rs::GB18030, encoding_rs::BIG5];

/// 判定一个字符是否「可能是中文标签里会出现的非 ASCII 字符」。
///
/// 只放行 CJK 统一表意文字（及扩展 A / 兼容区）、CJK 标点与全角形式；
/// 私用区（U+E000..U+F8FF）、拉丁扩展、未分配码位一律视为**误码特征**。
fn is_plausible_cjk_punctuation_or_ideograph(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F      // CJK 符号与标点
        | 0x3400..=0x4DBF    // CJK 扩展 A
        | 0x4E00..=0x9FFF    // CJK 统一表意文字
        | 0xF900..=0xFAFF    // CJK 兼容表意文字
        | 0xFF00..=0xFFEF    // 半角 / 全角形式
    )
}

/// 判定一次解码结果是否「像正常的中文标签」。
///
/// 这是区分 GB18030 与 Big5 的关键：**GB18030 是 GBK 的超集，几乎任何
/// `0xA1..=0xFE` 双字节序列都能被它「成功」解码**，把 Big5 字节喂给它会得到
/// 一串看似中文、实则包含私用区 / 拉丁扩展字符的错字（实测 Big5 的「陳奕迅」
/// 会被解成 `朝\u{E070}ǔ`）。因此除「无替换符」（由严格解码保证）之外，还要求：
///
/// - 所有非 ASCII 字符都落在「中文标签可能出现」的码位区间内；
/// - 非 ASCII 字符里 CJK 统一表意文字占比 > 30%。
fn looks_like_chinese(decoded: &str) -> bool {
    let mut non_ascii: usize = 0;
    let mut ideographs: usize = 0;

    for ch in decoded.chars() {
        if ch.is_ascii() || ch.is_whitespace() {
            continue;
        }
        non_ascii += 1;
        if !is_plausible_cjk_punctuation_or_ideograph(ch) {
            // 私用区 / 拉丁扩展 / 未分配码位：几乎可以断定选错了编码。
            return false;
        }
        if pinyin::is_cjk(ch) {
            ideographs += 1;
        }
    }

    if non_ascii == 0 {
        return false;
    }
    // 占比用整数运算避免浮点：ideographs / non_ascii > 0.3 ⟺ ideographs * 10 > non_ascii * 3
    ideographs * 10 > non_ascii * 3
}

impl TagNormalizer {
    /// 修复乱码。
    ///
    /// 返回 `(修复后的字符串, 编码标识)`。无需修复时编码标识为 `"utf8"`。
    ///
    /// 只在「非 ASCII 字符全部落在 Latin-1 补充平面（U+0080..U+00FF）」时才尝试修复，
    /// 这正是「多字节编码被按 Latin-1 解码」的典型特征；已经是正确 UTF-8 的中文
    /// 不会命中，因此不会被误伤。
    pub fn fix_mojibake(s: &str) -> (String, &'static str) {
        if s.is_empty() || s.is_ascii() {
            return (s.to_string(), "utf8");
        }

        // 含有 Latin-1 之外的字符（真正的中文 / emoji）说明解码已经正确。
        if !s.chars().all(|ch| (ch as u32) < 0x100) {
            return (s.to_string(), "utf8");
        }

        let bytes: Vec<u8> = s.chars().map(|ch| ch as u8).collect();
        if bytes.iter().all(|byte| *byte < 0x80) {
            return (s.to_string(), "utf8");
        }

        for encoding in CANDIDATE_ENCODINGS {
            if let Some(decoded) = Self::try_decode(&bytes, encoding) {
                if looks_like_chinese(&decoded) {
                    return (decoded, encoding.name());
                }
            }
        }

        (s.to_string(), "utf8")
    }

    /// 用指定编码严格解码（遇到非法序列返回 `None`，不做替换）。
    pub fn try_decode(bytes: &[u8], enc: &'static Encoding) -> Option<String> {
        enc.decode_without_bom_handling_and_without_replacement(bytes)
            .map(|cow| cow.into_owned())
    }

    /// 去掉开头的英文冠词（`the` / `a` / `an`），用于排序键。
    pub fn strip_leading_article(s: &str) -> &str {
        let trimmed = s.trim_start();
        let bytes = trimmed.as_bytes();
        for article in [b"the ".as_slice(), b"a ".as_slice(), b"an ".as_slice()] {
            if bytes.len() > article.len() && bytes[..article.len()].eq_ignore_ascii_case(article) {
                // 冠词是纯 ASCII，匹配成功即保证 article.len() 落在字符边界上。
                return trimmed[article.len()..].trim_start();
            }
        }
        trimmed
    }

    /// 生成排序键（架构 §14.2 R12）。
    ///
    /// 规则：去冠词 → ASCII 转小写 → 汉字替换为「拼音首字母 + 原字」
    /// （既按首字母分组，又保留同组内的稳定次序）→ 连续空白折叠为单个空格。
    pub fn sort_key(s: &str) -> String {
        let base = Self::strip_leading_article(s);
        let mut out = String::with_capacity(base.len());
        let mut pending_space = false;

        for ch in base.chars() {
            if ch.is_whitespace() {
                pending_space = !out.is_empty();
                continue;
            }
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            if ch.is_ascii() {
                out.push(ch.to_ascii_lowercase());
            } else if let Some(initial) = pinyin::initial_of(ch) {
                out.push(initial.to_ascii_lowercase());
                out.push(ch);
            } else {
                out.push(ch);
            }
        }

        out
    }

    /// 取拼音首字母（大写），供艺术家字母索引与搜索使用。
    pub fn pinyin_initials(s: &str) -> String {
        pinyin::initials(s)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    /// 把字符串编码为指定编码的字节，再按 Latin-1 解码，模拟乱码。
    fn mojibake(s: &str, encoding: &'static Encoding) -> String {
        let (bytes, _enc, unmappable) = encoding.encode(s);
        assert!(!unmappable, "测试样本必须可编码");
        bytes.iter().map(|byte| *byte as char).collect()
    }

    #[test]
    fn fixes_gbk_mojibake() {
        let broken = mojibake("周杰伦", encoding_rs::GBK);
        let (fixed, label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "周杰伦");
        assert_eq!(label, encoding_rs::GB18030.name());
    }

    #[test]
    fn fixes_gb18030_mojibake() {
        let broken = mojibake("范特西", encoding_rs::GB18030);
        let (fixed, label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "范特西");
        assert_eq!(label, encoding_rs::GB18030.name());
    }

    #[test]
    fn fixes_big5_mojibake() {
        let broken = mojibake("陳奕迅", encoding_rs::BIG5);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "陳奕迅");
    }

    #[test]
    fn fixes_mixed_ascii_and_cjk() {
        let broken = mojibake("晴天 - 周杰伦", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "晴天 - 周杰伦");
    }

    #[test]
    fn fixes_gbk_with_digits_and_punctuation() {
        let broken = mojibake("第1张专辑 (2001)", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "第1张专辑 (2001)");
    }

    #[test]
    fn fixes_gbk_sentence() {
        let broken = mojibake("故事的小黄花", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "故事的小黄花");
    }

    #[test]
    fn fixes_gbk_album_name() {
        let broken = mojibake("叶惠美", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "叶惠美");
    }

    #[test]
    fn fixes_gbk_with_fullwidth_punctuation() {
        let broken = mojibake("七里香（现场版）", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "七里香（现场版）");
    }

    #[test]
    fn fixes_gbk_two_char_title() {
        let broken = mojibake("安静", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "安静");
    }

    #[test]
    fn fixes_gbk_long_title() {
        let broken = mojibake("不能说的秘密电影原声带", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "不能说的秘密电影原声带");
    }

    #[test]
    fn fixes_gbk_artist_with_dot() {
        let broken = mojibake("林俊杰.JJ", encoding_rs::GBK);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "林俊杰.JJ");
    }

    #[test]
    fn fixes_gb18030_rare_char() {
        let broken = mojibake("曹操", encoding_rs::GB18030);
        let (fixed, _label) = TagNormalizer::fix_mojibake(&broken);
        assert_eq!(fixed, "曹操");
    }

    #[test]
    fn leaves_correct_utf8_untouched() {
        let (fixed, label) = TagNormalizer::fix_mojibake("周杰伦");
        assert_eq!(fixed, "周杰伦");
        assert_eq!(label, "utf8");
    }

    #[test]
    fn leaves_ascii_untouched() {
        let (fixed, label) = TagNormalizer::fix_mojibake("The Beatles");
        assert_eq!(fixed, "The Beatles");
        assert_eq!(label, "utf8");
    }

    #[test]
    fn leaves_empty_untouched() {
        let (fixed, label) = TagNormalizer::fix_mojibake("");
        assert_eq!(fixed, "");
        assert_eq!(label, "utf8");
    }

    #[test]
    fn leaves_latin1_text_untouched() {
        // 真正的 Latin-1 文本（无 CJK）不应被改写。
        let (fixed, label) = TagNormalizer::fix_mojibake("Café");
        assert_eq!(fixed, "Café");
        assert_eq!(label, "utf8");
    }

    #[test]
    fn leaves_emoji_untouched() {
        let (fixed, label) = TagNormalizer::fix_mojibake("晴天 🎵");
        assert_eq!(fixed, "晴天 🎵");
        assert_eq!(label, "utf8");
    }

    #[test]
    fn try_decode_rejects_invalid_sequences() {
        // 孤立的 0xFF 不是合法 GB18030 序列。
        assert!(TagNormalizer::try_decode(&[0xFF, 0xFF, 0xFF], encoding_rs::GB18030).is_none());
    }

    #[test]
    fn try_decode_accepts_valid_bytes() {
        let (bytes, _enc, _unmappable) = encoding_rs::GBK.encode("晴天");
        let decoded = TagNormalizer::try_decode(&bytes, encoding_rs::GB18030).unwrap();
        assert_eq!(decoded, "晴天");
    }

    #[test]
    fn sort_key_strips_articles() {
        assert_eq!(TagNormalizer::sort_key("The Beatles"), "beatles");
        assert_eq!(
            TagNormalizer::sort_key("A Perfect Circle"),
            "perfect circle"
        );
        assert_eq!(TagNormalizer::sort_key("An Awesome Wave"), "awesome wave");
        assert_eq!(TagNormalizer::sort_key("Theatre"), "theatre");
    }

    #[test]
    fn sort_key_lowercases_and_collapses_spaces() {
        assert_eq!(TagNormalizer::sort_key("  Hello   World "), "hello world");
    }

    #[test]
    fn sort_key_groups_cjk_by_pinyin_initial() {
        assert_eq!(TagNormalizer::sort_key("周杰伦"), "z周j杰l伦");
        assert!(TagNormalizer::sort_key("王") < TagNormalizer::sort_key("周"));
    }

    #[test]
    fn pinyin_initials_are_uppercase() {
        assert_eq!(TagNormalizer::pinyin_initials("周杰伦"), "ZJL");
        assert_eq!(TagNormalizer::pinyin_initials("The Beatles"), "THEBEATLES");
    }
}

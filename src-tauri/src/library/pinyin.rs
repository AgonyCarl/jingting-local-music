//! 汉字拼音首字母（架构 §3.3 `library/pinyin.rs`、§2.4）。
//!
//! ## 方案
//!
//! 不引入任何拼音词典（零依赖、零联网），而是利用 **GB2312 区位码按拼音排序** 这一
//! 事实：把汉字用 `encoding_rs::GBK` 编码回双字节区位码，再用一张 23 项的边界表
//! 二分定位首字母。表覆盖 GB2312 一级汉字（`0xB0A1..=0xD7F9`）。
//!
//! 该方案对 GB2312 内的常用字准确；GBK 扩展区（生僻字）无法编码时返回 `None`，
//! 由调用方跳过（排序时保留原字符）。

/// GB2312 一级汉字起始区位码。
const GB2312_FIRST: u16 = 0xB0A1;

/// GB2312 一级汉字结束区位码。
const GB2312_LAST: u16 = 0xD7F9;

/// 拼音首字母边界表：`(起始区位码, 首字母)`，按区位码升序。
///
/// 来源：GB2312 一级汉字按拼音字母顺序排列，各字母的起始区位码为业界通用常量。
const BOUNDARIES: [(u16, char); 23] = [
    (0xB0A1, 'A'),
    (0xB0C5, 'B'),
    (0xB2C1, 'C'),
    (0xB4EE, 'D'),
    (0xB6EA, 'E'),
    (0xB7A2, 'F'),
    (0xB8C1, 'G'),
    (0xB9FE, 'H'),
    (0xBBF7, 'J'),
    (0xBFA6, 'K'),
    (0xC0AC, 'L'),
    (0xC2E8, 'M'),
    (0xC4C3, 'N'),
    (0xC5B6, 'O'),
    (0xC5BE, 'P'),
    (0xC6DA, 'Q'),
    (0xC8BB, 'R'),
    (0xC8F6, 'S'),
    (0xCBFA, 'T'),
    (0xCDDA, 'W'),
    (0xCEF4, 'X'),
    (0xD1B9, 'Y'),
    (0xD4D1, 'Z'),
];

/// 取单个字符的拼音首字母（大写）。
///
/// - ASCII 字母数字：直接大写返回；
/// - GB2312 一级汉字：按区位码二分返回首字母；
/// - 其他字符（生僻字、假名、标点等）：返回 `None`。
pub fn initial_of(ch: char) -> Option<char> {
    if ch.is_ascii() {
        return if ch.is_ascii_alphanumeric() {
            Some(ch.to_ascii_uppercase())
        } else {
            None
        };
    }
    if !('\u{4E00}'..='\u{9FFF}').contains(&ch) {
        return None;
    }

    let mut buf = [0u8; 4];
    let encoded = ch.encode_utf8(&mut buf);
    let (bytes, _enc, unmappable) = encoding_rs::GBK.encode(encoded);
    if unmappable || bytes.len() != 2 {
        return None;
    }

    let code = (u16::from(bytes[0]) << 8) | u16::from(bytes[1]);
    if !(GB2312_FIRST..=GB2312_LAST).contains(&code) {
        return None;
    }

    let idx = BOUNDARIES.partition_point(|(start, _)| *start <= code);
    if idx == 0 {
        return None;
    }
    Some(BOUNDARIES[idx - 1].1)
}

/// 取整串的拼音首字母（大写，跳过无法映射的字符）。
pub fn initials(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if let Some(initial) = initial_of(ch) {
            out.push(initial);
        }
    }
    out
}

/// 是否为 CJK 统一表意文字。
pub fn is_cjk(ch: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&ch)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn common_surnames_map_to_expected_initials() {
        assert_eq!(initial_of('周'), Some('Z'));
        assert_eq!(initial_of('杰'), Some('J'));
        assert_eq!(initial_of('伦'), Some('L'));
        assert_eq!(initial_of('王'), Some('W'));
        assert_eq!(initial_of('李'), Some('L'));
        assert_eq!(initial_of('张'), Some('Z'));
        assert_eq!(initial_of('刘'), Some('L'));
        assert_eq!(initial_of('陈'), Some('C'));
    }

    #[test]
    fn initials_of_a_name() {
        assert_eq!(initials("周杰伦"), "ZJL");
        // 未 wèi / 知 zhī / 艺 yì / 术 shù / 家 jiā → W Z Y S J
        assert_eq!(initials("未知艺术家"), "WZYSJ");
    }

    #[test]
    fn ascii_is_uppercased_and_punctuation_skipped() {
        assert_eq!(initials("the beatles"), "THEBEATLES");
        assert_eq!(initials("a-b_c 1"), "ABC1");
        assert_eq!(initial_of(' '), None);
        assert_eq!(initial_of('-'), None);
    }

    #[test]
    fn non_cjk_returns_none() {
        assert_eq!(initial_of('あ'), None);
        assert_eq!(initial_of('😀'), None);
    }

    #[test]
    fn boundaries_are_sorted() {
        for pair in BOUNDARIES.windows(2) {
            assert!(pair[0].0 < pair[1].0, "边界表必须按区位码升序");
        }
    }
}

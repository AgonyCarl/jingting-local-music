//! 标签读写封装（架构 §3.3 `library/tagger.rs`、§2.4）。
//!
//! 基于 `lofty 0.26`。**扫描期一律 `ParseOptions::read_cover_art(false)`**
//! （架构红线 6 / §14.2 R14），封面提取只在扫描完成后的后台任务里做
//! （见 [`crate::library::cover_store`]）。
//!
//! 标签里的中文字段统一过一遍 [`TagNormalizer::fix_mojibake`]。

use std::path::{Path, PathBuf};

use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{ItemKey, Tag};

use crate::db::{normalize_path, path_hash, sort_key};
use crate::dto::{TagPatch, TrackRow};
use crate::error::{AppError, AppResult};
use crate::library::tag_normalizer::TagNormalizer;
use crate::library::walker::extension_of;

/// 扫描期解析选项：**不读封面**（架构红线 6）。
fn scan_parse_options() -> ParseOptions {
    ParseOptions::new().read_cover_art(false)
}

/// 封面提取用解析选项：读封面。
fn cover_parse_options() -> ParseOptions {
    ParseOptions::new().read_cover_art(true)
}

/// 把 lofty 的解析错误转为 `AppError::Tag`。
fn tag_err(err: impl std::fmt::Display) -> AppError {
    AppError::Tag(err.to_string())
}

/// 读取文件并返回 [`TaggedFile`]。
fn read_tagged(path: &Path, options: ParseOptions) -> AppResult<TaggedFile> {
    Probe::open(path)
        .map_err(tag_err)?
        .options(options)
        .read()
        .map_err(tag_err)
}

/// 把 lofty [`FileType`] 映射为稳定的小写编码标识。
fn codec_of(file_type: FileType) -> String {
    let name = match file_type {
        FileType::Aac => "aac",
        FileType::Aiff => "aiff",
        FileType::Ape => "ape",
        FileType::Dff => "dff",
        FileType::Dsf => "dsf",
        FileType::Flac => "flac",
        FileType::Mpeg => "mp3",
        FileType::Mp4 => "mp4",
        FileType::Mpc => "mpc",
        FileType::Opus => "opus",
        FileType::Vorbis => "vorbis",
        FileType::Speex => "speex",
        FileType::Wav => "wav",
        FileType::WavPack => "wavpack",
        FileType::Custom(name) => name,
        // lofty 把 `FileType` 标记为 non_exhaustive：未来新增变体时这里必须兜底，
        // 统一落到稳定的 "unknown"，避免新格式被误报成某种已知编码。
        _ => "unknown",
    };
    name.to_string()
}

/// 取第一个可用的标签（优先主标签）。
fn pick_tag(tagged: &TaggedFile) -> Option<&Tag> {
    tagged.primary_tag().or_else(|| tagged.first_tag())
}

/// 读取字符串项并做乱码修复。
fn read_text(tag: &Tag, key: ItemKey) -> (String, Option<&'static str>) {
    match tag.get_string(key) {
        Some(raw) => {
            let (fixed, encoding) = TagNormalizer::fix_mojibake(raw);
            if encoding == "utf8" {
                (fixed, None)
            } else {
                (fixed, Some(encoding))
            }
        }
        None => (String::new(), None),
    }
}

/// 解析形如 `"3"` / `"3/12"` 的编号，取斜杠前的数字。
fn parse_number(raw: &str) -> Option<u32> {
    let head = raw.split('/').next().unwrap_or(raw).trim();
    head.parse::<u32>().ok()
}

/// 从日期字符串（`2020` / `2020-01-02`）里取年份。
fn parse_year(raw: &str) -> Option<i32> {
    let head = raw.trim();
    let digits: String = head.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() == 4 {
        digits.parse::<i32>().ok()
    } else {
        None
    }
}

/// 记录本文件出现过的第一个非 UTF-8 标签编码。
fn merge_encoding(current: &mut Option<&'static str>, candidate: Option<&'static str>) {
    if current.is_none() {
        *current = candidate;
    }
}

/// 读取文件元数据，产出写库用的 [`TrackRow`]。
///
/// `source_id` 由调用方（扫描器）填入；`file_size` / `mtime` / `ctime` 来自
/// [`crate::library::walker::FileEntry`]，这里不重复 stat。
///
/// 标签缺失时标题回退为文件名（不含扩展名），艺术家/专辑回退为空串
/// （由 repo 层落到哨兵行）。
pub fn read_metadata(
    path: &Path,
    source_id: Option<i64>,
    file_size: u64,
    mtime: i64,
    ctime: i64,
) -> AppResult<TrackRow> {
    let tagged = read_tagged(path, scan_parse_options())?;
    let properties = tagged.properties();

    let format = extension_of(path).unwrap_or_else(|| "unknown".to_string());
    let codec = codec_of(tagged.file_type());

    let duration_ms = u64::try_from(properties.duration().as_millis()).unwrap_or(u64::MAX);
    // lofty 的 bitrate 单位是 kbps，架构 §11.4 要求入库为 bps。
    let bitrate = properties
        .audio_bitrate()
        .map(|kbps| kbps.saturating_mul(1000));
    let sample_rate = properties.sample_rate();
    let channels = properties.channels().map(u16::from);
    let bits_per_sample = properties.bit_depth().map(u16::from);

    let mut tag_encoding: Option<&'static str> = None;

    let (title, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::TrackTitle),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (artist_name, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::TrackArtist),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (album_title, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::AlbumTitle),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (album_artist_name, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::AlbumArtist),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (genre, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::Genre),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (composer, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::Composer),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (comment, enc) = match pick_tag(&tagged) {
        Some(tag) => read_text(tag, ItemKey::Comment),
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let (lyrics_raw, enc) = match pick_tag(&tagged) {
        Some(tag) => {
            let (text, encoding) = read_text(tag, ItemKey::Lyrics);
            if text.is_empty() {
                read_text(tag, ItemKey::UnsyncLyrics)
            } else {
                (text, encoding)
            }
        }
        None => (String::new(), None),
    };
    merge_encoding(&mut tag_encoding, enc);

    let track_no = pick_tag(&tagged)
        .and_then(|tag| tag.get_string(ItemKey::TrackNumber))
        .and_then(parse_number);
    let disc_no = pick_tag(&tagged)
        .and_then(|tag| tag.get_string(ItemKey::DiscNumber))
        .and_then(parse_number);
    let year = pick_tag(&tagged)
        .and_then(|tag| {
            tag.get_string(ItemKey::RecordingDate)
                .or_else(|| tag.get_string(ItemKey::Year))
        })
        .and_then(parse_year);

    // 标题缺失时回退到文件名（不含扩展名）。
    let title = if title.trim().is_empty() {
        path.file_stem()
            .and_then(|stem| stem.to_str())
            .map(|stem| TagNormalizer::fix_mojibake(stem).0)
            .unwrap_or_default()
    } else {
        title
    };
    let title_sort = sort_key(&title);

    let lyrics_embedded = if lyrics_raw.trim().is_empty() {
        None
    } else {
        Some(lyrics_raw)
    };

    Ok(TrackRow {
        source_id,
        path: PathBuf::from(normalize_path(path)),
        path_hash: path_hash(&normalize_path(path)),
        file_size,
        mtime,
        ctime,
        format,
        codec,
        duration_ms,
        bitrate,
        sample_rate,
        channels,
        bits_per_sample,
        title,
        title_sort,
        artist_name,
        album_title,
        album_artist_name,
        genre,
        year,
        track_no,
        disc_no,
        composer,
        comment,
        lyrics_embedded,
        lrc_path: crate::library::lrc::find_sidecar(path),
        // 扫描期不解析封面（架构红线 6），由扫描完成后的后台任务补齐。
        cover_key: None,
        cover_source: None,
        loudness_lufs: None,
        tag_encoding: tag_encoding.unwrap_or("utf8").to_string(),
    })
}

/// 提取文件内嵌封面字节（仅封面后台任务调用，**不在扫描期**）。
///
/// 返回 `(图片字节, 来源标识)`；无内嵌封面时返回 `None`。
pub fn extract_embedded_cover(path: &Path) -> AppResult<Option<Vec<u8>>> {
    let tagged = read_tagged(path, cover_parse_options())?;
    let Some(tag) = pick_tag(&tagged) else {
        return Ok(None);
    };
    let Some(picture) = tag.pictures().first() else {
        return Ok(None);
    };
    let data = picture.data();
    if data.is_empty() {
        return Ok(None);
    }
    Ok(Some(data.to_vec()))
}

/// 把 [`TagPatch`] 写回文件标签（`TagPatch::write_to_file == true` 时调用）。
///
/// 只写补丁里出现的字段；未出现的字段保持原值。
pub fn write_tags(path: &Path, patch: &TagPatch) -> AppResult<()> {
    let mut tagged = read_tagged(path, cover_parse_options())?;

    if tagged.primary_tag_mut().is_none() && tagged.first_tag_mut().is_none() {
        let tag_type = tagged.primary_tag_type();
        tagged.insert_tag(Tag::new(tag_type));
    }

    {
        // 不能写成 `primary_tag_mut().or_else(|| first_tag_mut())`：`or_else` 的
        // 闭包会再次捕获 `tagged`，与前一次可变借用冲突（E0499）。
        // 先用一次不可变借用判断，再在互斥的两个分支里各取一次可变借用。
        let has_primary = tagged.primary_tag().is_some();
        let writable = if has_primary {
            tagged.primary_tag_mut()
        } else {
            tagged.first_tag_mut()
        };
        let Some(tag) = writable else {
            return Err(AppError::Tag("无法获取可写标签".to_string()));
        };

        apply_patch_to_tag(tag, patch);
    }

    tagged
        .save_to_path(path, WriteOptions::new())
        .map_err(tag_err)?;
    Ok(())
}

/// 把补丁应用到通用标签对象上。
fn apply_patch_to_tag(tag: &mut Tag, patch: &TagPatch) {
    if let Some(value) = &patch.title {
        set_or_remove(tag, ItemKey::TrackTitle, value);
    }
    if let Some(value) = &patch.artist {
        set_or_remove(tag, ItemKey::TrackArtist, value);
    }
    if let Some(value) = &patch.album {
        set_or_remove(tag, ItemKey::AlbumTitle, value);
    }
    if let Some(value) = &patch.album_artist {
        set_or_remove(tag, ItemKey::AlbumArtist, value);
    }
    if let Some(value) = &patch.genre {
        set_or_remove(tag, ItemKey::Genre, value);
    }
    if let Some(value) = &patch.composer {
        set_or_remove(tag, ItemKey::Composer, value);
    }
    if let Some(value) = &patch.comment {
        set_or_remove(tag, ItemKey::Comment, value);
    }
    if let Some(value) = &patch.lyrics {
        set_or_remove(tag, ItemKey::UnsyncLyrics, value);
    }
    if let Some(year) = patch.year {
        set_or_remove(tag, ItemKey::RecordingDate, &year.to_string());
    }
    if let Some(track_no) = patch.track_no {
        set_or_remove(tag, ItemKey::TrackNumber, &track_no.to_string());
    }
    if let Some(disc_no) = patch.disc_no {
        set_or_remove(tag, ItemKey::DiscNumber, &disc_no.to_string());
    }
}

/// 写入文本项；空串表示删除该项。
fn set_or_remove(tag: &mut Tag, key: ItemKey, value: &str) {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        tag.remove_key(key);
    } else {
        tag.insert_text(key, trimmed.to_string());
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;

    #[test]
    fn parse_number_handles_slash_form() {
        assert_eq!(parse_number("3"), Some(3));
        assert_eq!(parse_number("3/12"), Some(3));
        assert_eq!(parse_number(" 7 "), Some(7));
        assert_eq!(parse_number("abc"), None);
        assert_eq!(parse_number(""), None);
    }

    #[test]
    fn parse_year_handles_full_dates() {
        assert_eq!(parse_year("2020"), Some(2020));
        assert_eq!(parse_year("2020-01-02"), Some(2020));
        assert_eq!(parse_year("1999-12-31T00:00:00"), Some(1999));
        assert_eq!(parse_year("20"), None);
        assert_eq!(parse_year("abcd"), None);
    }

    #[test]
    fn scan_and_cover_options_are_constructible() {
        // ParseOptions 的字段是私有的，无法直接断言 read_cover_art 的取值；
        // 这里至少保证两个构造器都能成功返回（红线 6 的真正约束由
        // `cover_store` 只在扫描结束后调用 `extract_embedded_cover` 来保证）。
        let _scan = scan_parse_options();
        let _cover = cover_parse_options();
    }

    #[test]
    fn codec_mapping_is_stable() {
        assert_eq!(codec_of(FileType::Mpeg), "mp3");
        assert_eq!(codec_of(FileType::Flac), "flac");
        assert_eq!(codec_of(FileType::Mp4), "mp4");
    }

    #[test]
    fn read_metadata_fails_on_missing_file() {
        let err = read_metadata(Path::new("Z:\\missing\\a.mp3"), None, 0, 0, 0).unwrap_err();
        assert_eq!(err.code(), "tag");
    }

    #[test]
    fn write_tags_fails_on_missing_file() {
        let patch = TagPatch {
            title: Some("x".to_string()),
            ..TagPatch::default()
        };
        let err = write_tags(Path::new("Z:\\missing\\a.mp3"), &patch).unwrap_err();
        assert_eq!(err.code(), "tag");
    }
}

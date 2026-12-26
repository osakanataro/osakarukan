//! 辞書。ファイルをメモリーに展開せず、必要な部分だけをその場で読む。
//!
//! ファイルはOSが必要なページだけを読み込み、メモリーが足りなければ捨てられる。
//!
//! 形式（数はリトルエンディアン）：
//!
//! ```text
//! "OSKD"、版 u32、読みの数 n u32
//! 位置 u32 × (n + 1)：それぞれの読みの記録が始まる位置と、最後の記録の終わり
//! 記録 × n（読みのバイト順）：
//!   読みの長さ u16、読み
//!   表記ごとに（費用の小さい順）：費用 u16、印 u16、表記の長さ u16、表記
//! ```
//!
//! 印は、「書か」のような活用の途中の形なら1、ほかは0。

use std::collections::{BTreeMap, HashSet};
use std::fs::File;
use std::ops::{Deref, Range};
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use memmap2::Mmap;

const MAGIC: &[u8; 4] = b"OSKD";
const VERSION: u32 = 2;
const HEADER: usize = 12;

enum Data {
    /// ファイルは、開いている間は書き換えられないように持ち続ける。
    Mapped(Mmap, #[allow(dead_code)] File),
    Owned(Vec<u8>),
}

impl Deref for Data {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            Self::Mapped(map, _) => map,
            Self::Owned(bytes) => bytes,
        }
    }
}

pub struct Dictionary {
    data: Data,
    count: usize,
}

/// 1つの読みと、その表記。
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub reading: &'a str,
    rest: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Word<'a> {
    pub surface: &'a str,
    /// -500・log 確率。小さいほどよく使う。
    pub cost: f32,
    /// 「書か」のような、続きがないと使えない形。変換には使い、予測には出さない。
    pub is_partial: bool,
}

/// 入力した読みの続きを含む語。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Completion<'a> {
    pub reading: &'a str,
    pub surface: &'a str,
}

impl<'a> Entry<'a> {
    /// 読みをそのままかなで書いたものを除いた表記。費用の小さい順。
    ///
    /// 変換では、かなの表記を別に必ず候補に出す。
    pub fn words(&self) -> impl Iterator<Item = Word<'a>> + use<'a> {
        let reading = self.reading;
        self.all_words()
            .filter(move |word| !is_kana_of(word.surface, reading))
    }

    /// 「チーズ」や「ありがとう」のような、かなの表記も含む。壊れた部分があれば、そこで終わる。
    pub fn all_words(&self) -> impl Iterator<Item = Word<'a>> + use<'a> {
        let mut rest = self.rest;
        std::iter::from_fn(move || {
            let (cost, after) = rest.split_first_chunk::<2>()?;
            let (mark, after) = after.split_first_chunk::<2>()?;
            let (surface, after) = split_text(after)?;
            rest = after;
            Some(Word {
                surface,
                cost: u16::from_le_bytes(*cost).into(),
                is_partial: u16::from_le_bytes(*mark) != 0,
            })
        })
    }
}

/// `surface`が、`reading`のひらがなか、カタカナに直しただけのものか。
fn is_kana_of(surface: &str, reading: &str) -> bool {
    surface == reading || surface.chars().eq(reading.chars().map(to_katakana))
}

fn to_katakana(c: char) -> char {
    match c {
        'ぁ'..='ゖ' => char::from_u32(c as u32 + 0x60).unwrap_or(c),
        _ => c,
    }
}

/// 長さの付いた文字列と、その後ろ。
fn split_text(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let (text, rest) = split_bytes(bytes)?;
    Some((std::str::from_utf8(text).ok()?, rest))
}

fn split_bytes(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = bytes.split_first_chunk::<2>()?;
    rest.split_at_checked(u16::from_le_bytes(*length).into())
}

impl Dictionary {
    pub fn open(path: &Path) -> Result<Self> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            const FILE_SHARE_DELETE: u32 = 4;
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE);
        }
        let file = options.open(path)?;
        // SAFETY: 配布した辞書は書き換えず、更新は別のファイルとの入れ替えで行う。
        // Windowsでは、開いている間の書き込みをOSが拒む。
        let map = unsafe { Mmap::map(&file)? };
        Self::new(Data::Mapped(map, file))
    }

    /// 読み、表記、費用の組から作る。費用が同じ表記は、渡した順に並べる。
    pub fn build<'a>(words: impl IntoIterator<Item = (&'a str, &'a str, i32)>) -> Result<Self> {
        Self::build_marked(words.into_iter().map(|(r, s, cost)| (r, s, cost, false)))
    }

    /// `build`と同じで、4つ目は`Word::is_partial`。
    pub fn build_marked<'a>(
        words: impl IntoIterator<Item = (&'a str, &'a str, i32, bool)>,
    ) -> Result<Self> {
        Self::new(Data::Owned(encode(words)?))
    }

    fn new(data: Data) -> Result<Self> {
        ensure!(
            data.starts_with(MAGIC) && number(&data, 4) == Some(VERSION as usize),
            "対応していない形式の辞書です"
        );
        let count = number(&data, 8).context("辞書が壊れています")?;
        let end = count
            .checked_mul(4)
            .and_then(|at| number(&data, HEADER + at));
        // コピーの途中で切れたファイルも、ここで分かる
        ensure!(end == Some(data.len()), "辞書が壊れています");
        Ok(Self { data, count })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        Ok(std::fs::write(path, &*self.data)?)
    }

    fn record(&self, index: usize) -> Option<&[u8]> {
        let at = |index| number(&self.data, HEADER + 4 * index);
        self.data.get(at(index)?..at(index + 1)?)
    }

    fn entry(&self, index: usize) -> Option<Entry<'_>> {
        let (reading, rest) = split_text(self.record(index)?)?;
        Some(Entry { reading, rest })
    }

    fn reading(&self, index: usize) -> &str {
        self.entry(index).map_or("", |entry| entry.reading)
    }

    /// `is_wanted`を満たす表記がある読みを、辞書の端から探す。
    ///
    /// すべての表記を調べるので、文字として正しいかを確かめる前のバイト列で絞り込む。
    pub fn with_surface(
        &self,
        is_wanted: impl Fn(&[u8]) -> bool,
    ) -> impl Iterator<Item = Entry<'_>> {
        let has_wanted = move |index: &usize| {
            let mut rest = self.record(*index).and_then(split_bytes).map(|r| r.1);
            while let Some((surface, after)) = rest.and_then(|r| split_bytes(r.get(4..)?)) {
                if is_wanted(surface) {
                    return true;
                }
                rest = Some(after);
            }
            false
        };
        let found = (0..self.count).filter(has_wanted);
        found.filter_map(|index| self.entry(index))
    }

    /// 読みの順に、すべての語。
    pub fn entries(&self) -> impl Iterator<Item = Entry<'_>> {
        (0..self.count).filter_map(|index| self.entry(index))
    }

    /// `range`の中で、`is_before`でなくなる最初の位置。
    fn find(&self, range: Range<usize>, is_before: impl Fn(&str) -> bool) -> usize {
        let (mut low, mut high) = (range.start, range.end);
        while low < high {
            let middle = low + (high - low) / 2;
            if is_before(self.reading(middle)) {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        low
    }

    /// `range`の中で、読みが`prefix`で始まるものの範囲。
    fn starting_with(&self, range: Range<usize>, prefix: &str) -> Range<usize> {
        let start = self.find(range.clone(), |reading| reading < prefix);
        let end = self.find(start..range.end, |reading| reading.starts_with(prefix));
        start..end
    }

    /// 読みが`prefix`で始まる語。`limit`種類より多ければ`None`。
    pub fn starting(&self, prefix: &str, limit: usize) -> Option<Vec<Entry<'_>>> {
        let range = self.starting_with(0..self.count, prefix);
        if range.len() > limit {
            return None;
        }
        Some(range.filter_map(|index| self.entry(index)).collect())
    }

    pub fn exact(&self, reading: &str) -> Option<Entry<'_>> {
        let index = self.find(0..self.count, |other| other < reading);
        self.entry(index).filter(|entry| entry.reading == reading)
    }

    /// 読みが`text`の先頭と一致する語。短い順。
    pub fn prefixes_of(&self, text: &str) -> Vec<Entry<'_>> {
        let mut found = Vec::new();
        let mut range = 0..self.count;
        for (start, c) in text.char_indices() {
            let prefix = &text[..start + c.len_utf8()];
            range = self.starting_with(range, prefix);
            if range.is_empty() {
                break;
            }
            let first = self.entry(range.start);
            found.extend(first.filter(|entry| entry.reading == prefix));
        }
        found
    }

    /// 読みが`text`で始まる、より長い語を、ありそうな順に`limit`件まで返す。
    ///
    /// `expansions`があれば、`text`の続きがそのどれかで始まるものに限る。
    pub fn complete(&self, text: &str, expansions: &[String], limit: usize) -> Vec<Completion<'_>> {
        let mut found = Vec::new();
        let typed = text.chars().count();
        let mut add = |range: Range<usize>| {
            for entry in range.filter_map(|index| self.entry(index)) {
                let rest = entry.reading.chars().count().saturating_sub(typed);
                if rest == 0 {
                    continue;
                }
                // 長く補うものほど後ろにする。費用と同じ尺度なので、よく使う長い語は先に出る
                let penalty = 500.0 * (50.0 * rest as f32).ln();
                let words = entry.all_words().filter(|word| !word.is_partial);
                found.extend(words.map(|word| {
                    let completion = Completion {
                        reading: entry.reading,
                        surface: word.surface,
                    };
                    (word.cost + penalty, completion)
                }));
            }
        };
        if expansions.is_empty() {
            if !text.is_empty() {
                add(self.starting_with(0..self.count, text));
            }
        } else {
            let mut seen = HashSet::new();
            for expansion in expansions {
                let range = self.starting_with(0..self.count, &format!("{text}{expansion}"));
                // 「き」と「きゃ」のように、範囲が重なることがある
                for index in range.filter(|index| seen.insert(*index)) {
                    add(index..index + 1);
                }
            }
        }
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.truncate(limit);
        found
            .into_iter()
            .map(|(_, completion)| completion)
            .collect()
    }
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?) as usize)
}

fn encode<'a>(words: impl IntoIterator<Item = (&'a str, &'a str, i32, bool)>) -> Result<Vec<u8>> {
    let mut entries: BTreeMap<&str, Vec<(u16, bool, &str)>> = BTreeMap::new();
    for (reading, surface, cost, is_partial) in words {
        let cost = u16::try_from(cost).context("費用が範囲の外です")?;
        if reading.is_empty() || surface.is_empty() {
            bail!("読みか表記が空です");
        }
        entries
            .entry(reading)
            .or_default()
            .push((cost, is_partial, surface));
    }
    let add_text = |records: &mut Vec<u8>, text: &str| -> Result<()> {
        let length = u16::try_from(text.len()).context("語が長すぎます")?;
        records.extend(length.to_le_bytes());
        records.extend(text.as_bytes());
        Ok(())
    };
    let start = HEADER + 4 * (entries.len() + 1);
    let mut positions = Vec::with_capacity(entries.len() + 1);
    let mut records = Vec::new();
    for (reading, mut words) in entries.iter().map(|(r, w)| (*r, w.clone())) {
        positions.push(start + records.len());
        add_text(&mut records, reading)?;
        words.sort_by_key(|(cost, ..)| *cost);
        for (cost, is_partial, surface) in words {
            records.extend(cost.to_le_bytes());
            records.extend(u16::from(is_partial).to_le_bytes());
            add_text(&mut records, surface)?;
        }
    }
    positions.push(start + records.len());

    let mut data = MAGIC.to_vec();
    data.extend(VERSION.to_le_bytes());
    data.extend(u32::try_from(entries.len())?.to_le_bytes());
    for position in positions {
        data.extend(
            u32::try_from(position)
                .context("辞書が大きすぎます")?
                .to_le_bytes(),
        );
    }
    data.extend(records);
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    const WORDS: [(&str, &str, i32); 6] = [
        ("かんじ", "幹事", 90),
        ("かんじ", "漢字", 20),
        ("か", "蚊", 50),
        ("かんじゃ", "患者", 40),
        ("かん", "缶", 30),
        ("き", "木", 10),
    ];

    fn surfaces(entry: Entry<'_>) -> Vec<&str> {
        entry.words().map(|word| word.surface).collect()
    }

    #[test]
    fn words_are_found_by_reading() {
        let words = Dictionary::build(WORDS).unwrap();
        assert_eq!(surfaces(words.exact("かんじ").unwrap()), ["漢字", "幹事"]);
        for missing in ["", "かんじゃん", "あ", "ん", "が"] {
            assert!(words.exact(missing).is_none(), "{missing}");
        }
        let readings =
            |text| -> Vec<&str> { words.prefixes_of(text).iter().map(|e| e.reading).collect() };
        assert_eq!(readings("かんじゃの"), ["か", "かん", "かんじ", "かんじゃ"]);
        assert_eq!(readings("かぜ"), ["か"]);
        assert!(readings("").is_empty() && readings("くき").is_empty());
        assert_eq!(words.entries().count(), 5);
        let found = words.with_surface(|surface| surface == "幹事".as_bytes());
        assert_eq!(found.map(|e| e.reading).collect::<Vec<_>>(), ["かんじ"]);
    }

    #[test]
    fn completions_are_longer_than_the_text() {
        let words = Dictionary::build(WORDS).unwrap();
        let complete = |text, expansions: &[&str], limit| -> Vec<&str> {
            let expansions: Vec<_> = expansions.iter().map(|s| s.to_string()).collect();
            let found = words.complete(text, &expansions, limit);
            found.iter().map(|c| c.surface).collect()
        };
        assert_eq!(complete("かん", &[], 9), ["漢字", "幹事", "患者"]);
        assert_eq!(
            complete("かん", &["じ", "じゃ"], 9),
            ["漢字", "幹事", "患者"]
        );
        assert_eq!(complete("かん", &["じゃ"], 9), ["患者"]);
        assert_eq!(complete("かん", &[], 1), ["漢字"]);
        assert!(complete("", &[], 9).is_empty());
    }

    #[test]
    fn completions_are_whole_words_and_include_kana() {
        let words = Dictionary::build_marked([
            ("ちーず", "チーズ", 40, false),
            ("ちーずずき", "チーズ好き", 10, false),
            ("ちーか", "チー化", 0, true),
        ])
        .unwrap();
        let surfaces = |found: Vec<Completion>| -> Vec<String> {
            found.iter().map(|c| c.surface.to_string()).collect()
        };
        assert_eq!(
            surfaces(words.complete("ちー", &[], 9)),
            ["チーズ", "チーズ好き"]
        );
        // 変換では、かなの表記は別に加え、途中の形は使う
        let words_of = |reading| words.exact(reading).unwrap().words().count();
        assert_eq!((words_of("ちーず"), words_of("ちーか")), (0, 1));
    }

    #[test]
    fn saved_file_is_read_and_damage_is_noticed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("d");
        Dictionary::build(WORDS).unwrap().save(&path).unwrap();
        let words = Dictionary::open(&path).unwrap();
        assert_eq!(surfaces(words.exact("か").unwrap()), ["蚊"]);
        if cfg!(windows) {
            assert!(
                std::fs::write(&path, "x").is_err(),
                "使用中に書き換えられた"
            );
        }
        drop(words);

        let good = std::fs::read(&path).unwrap();
        for bad in [&good[..good.len() - 1], &good[..5], b"KRKN\x01\0\0\0", b""] {
            std::fs::write(&path, bad).unwrap();
            assert!(Dictionary::open(&path).is_err());
        }
        // 中身だけが壊れていても、落ちない
        for index in HEADER..good.len() {
            let mut bad = good.clone();
            bad[index] ^= 0xff;
            if let Ok(words) = Dictionary::new(Data::Owned(bad)) {
                words.entries().for_each(|entry| drop(surfaces(entry)));
                words.prefixes_of("かんじゃ");
                words.with_surface(|_| false).for_each(drop);
                words.complete("か", &[], 9);
            }
        }
    }
}

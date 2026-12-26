//! 学習と打ち直しの記録を、ファイルに書き出す形にする。集めたファイルをまとめる。
//!
//! 1行に1件を、タブで区切って書く。暗号化しないので、利用者が書き出しを選んだときだけ使う。

use std::collections::HashMap;

use anyhow::{Context, Result, bail};

use crate::learning::{Learning, is_likely};
use crate::revision::Slip;

/// ファイルの1行目。末尾の数字は形式の版。
pub(crate) const HEADER: &str = "# osakarukan-records 1";
const HELP: [&str; 2] = [
    "# word\t読み\t表記\t回数\t最後に使った日時（1970年からの秒）\ton（有効）かoff（無効）",
    "# slip\t直前のキー\t打ったキー\t直したキー\t回数\t最後の日時（1970年からの秒）",
];

/// 書き出すファイルの行。
pub fn export(learning: &Learning) -> Result<Vec<String>> {
    let mut lines: Vec<String> = [HEADER].into_iter().chain(HELP).map(String::from).collect();
    lines.extend(learning.list("")?.into_iter().map(|word| {
        let state = if word.disabled { "off" } else { "on" };
        format!(
            "word\t{}\t{}\t{}\t{}\t{state}",
            word.reading, word.surface, word.count, word.last_used
        )
    }));
    lines.extend(learning.revisions()?.into_iter().map(|item| {
        let Slip {
            previous,
            typed,
            meant,
        } = item.slip;
        let (count, last) = (item.count, item.last_used);
        format!("slip\t{previous}\t{typed}\t{meant}\t{count}\t{last}")
    }));
    Ok(lines)
}

/// すべての端末を合わせた1語。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedWord {
    pub reading: String,
    pub surface: String,
    pub count: u32,
    /// 記録があった端末の数。
    pub devices: usize,
    /// どれかの端末で、利用者が無効にした。
    pub disabled: bool,
}

/// すべての端末を合わせた、打ち直しの1種類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedSlip {
    pub slip: Slip,
    pub count: u32,
    pub devices: usize,
    pub is_likely: bool,
}

/// 端末ごとのファイルをまとめたもの。
#[derive(Debug, Default)]
pub struct Records {
    words: HashMap<(String, String), MergedWord>,
    slips: HashMap<Slip, (u32, usize)>,
}

impl Records {
    /// 1台分のファイルの中身を加える。誤りがあれば、何も加えない。
    ///
    /// エラーには行の番号だけを入れ、語は入れない。
    pub fn add(&mut self, text: &str) -> Result<()> {
        let mut lines = text.trim_start_matches('\u{feff}').lines();
        if lines.next().map(str::trim_end) != Some(HEADER) {
            bail!("osakarukanが書き出したファイルではありません");
        }
        let (mut words, mut slips) = (Vec::new(), Vec::new());
        for (index, line) in lines.enumerate() {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let wrong = || format!("{}行目の形式が違います", index + 2);
            match *line.split('\t').collect::<Vec<_>>() {
                ["word", reading, surface, count, _, state @ ("on" | "off")] => {
                    let key = (reading.to_string(), surface.to_string());
                    words.push((key, count.parse::<u32>().with_context(wrong)?, state));
                }
                ["slip", previous, typed, meant, count, _] => {
                    let slip = Slip {
                        previous: previous.into(),
                        typed: typed.into(),
                        meant: meant.into(),
                    };
                    slips.push((slip, count.parse::<u32>().with_context(wrong)?));
                }
                _ => bail!(wrong()),
            }
        }
        for ((reading, surface), count, state) in words {
            let key = (reading.clone(), surface.clone());
            let word = self.words.entry(key).or_insert(MergedWord {
                reading,
                surface,
                count: 0,
                devices: 0,
                disabled: false,
            });
            word.count = word.count.saturating_add(count);
            word.devices += 1;
            word.disabled |= state == "off";
        }
        for (slip, count) in slips {
            let (all, devices) = self.slips.entry(slip).or_default();
            *all = all.saturating_add(count);
            *devices += 1;
        }
        Ok(())
    }

    /// 多くの端末にある順、多い順。
    pub fn words(&self) -> Vec<MergedWord> {
        let mut words: Vec<MergedWord> = self.words.values().cloned().collect();
        words.sort_by(|a, b| {
            (b.devices, b.count)
                .cmp(&(a.devices, a.count))
                .then_with(|| (&a.reading, &a.surface).cmp(&(&b.reading, &b.surface)))
        });
        words
    }

    /// 多い順。直す候補かどうかは、合わせた回数で決める。
    pub fn slips(&self) -> Vec<MergedSlip> {
        let mut same: HashMap<(&str, &str), u32> = HashMap::new();
        for (slip, (count, _)) in &self.slips {
            *same.entry((&slip.previous, &slip.typed)).or_default() += count;
        }
        let merged = self.slips.iter().map(|(slip, &(count, devices))| {
            let all = same[&(slip.previous.as_str(), slip.typed.as_str())];
            MergedSlip {
                slip: slip.clone(),
                count,
                devices,
                is_likely: is_likely(count, all),
            }
        });
        let mut slips: Vec<MergedSlip> = merged.collect();
        let key = |s: &Slip| (s.previous.clone(), s.typed.clone(), s.meant.clone());
        slips.sort_by_key(|item| (std::cmp::Reverse(item.count), key(&item.slip)));
        slips
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::learning::{Clause, DEFAULT_LIMIT};
    use crate::protect::default_protector;

    fn slip(previous: &str, typed: &str, meant: &str) -> Slip {
        Slip {
            previous: previous.into(),
            typed: typed.into(),
            meant: meant.into(),
        }
    }

    #[test]
    fn exported_records_are_merged() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("learning.dat");
        let mut learning = Learning::open(&path, default_protector(), DEFAULT_LIMIT).unwrap();
        let (star, kanji) = (Clause::new("ほし", "星"), Clause::new("かんじ", "感じ"));
        learning.record(&[star.clone(), kanji], false).unwrap();
        learning.record(std::slice::from_ref(&star), false).unwrap();
        let slips = [slip("k", "o", "i"), slip("", "", "a")];
        learning.record_slips(&slips, false).unwrap();
        let first = export(&learning).unwrap().join("\r\n");
        learning.set_disabled(&star, true).unwrap();
        let second = export(&learning).unwrap().join("\n");

        let mut records = Records::default();
        records.add(&first).unwrap();
        records.add(&format!("\u{feff}{second}\n")).unwrap();
        let words = records.words();
        assert_eq!(words.len(), 2);
        assert_eq!((words[0].surface.as_str(), words[0].count), ("星", 4));
        assert!(words[0].disabled && !words[1].disabled);
        assert_eq!((words[1].count, words[1].devices), (2, 2));
        // 1台では1回ずつでも、合わせて2回になれば候補になる
        let slips = records.slips();
        assert_eq!(slips.len(), 2);
        assert!(slips.iter().all(|s| s.count == 2 && s.is_likely));
    }

    #[test]
    fn broken_files_change_nothing() {
        let mut records = Records::default();
        for text in [
            "",
            "読み\t表記",
            "# osakarukan-records 1\nword\tほし\t星\t1\t0\ton\nword\tほし",
            "# osakarukan-records 1\nslip\tk\to\ti\tx\t0",
        ] {
            let error = records.add(text).unwrap_err().to_string();
            assert!(!error.contains("ほし"));
        }
        assert!(records.words().is_empty() && records.slips().is_empty());
    }
}

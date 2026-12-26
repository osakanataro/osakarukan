//! 調整ファイル。利用者の記録とは別に、標準で先に出す語と、しやすい打ち間違いを決める。
//!
//! 設定画面から読み込み、差し替えたり外したりできる。1行に1件を、タブで区切って書く。
//! `#`で始まる行は使わない。語は、書いた順に出す。

use std::collections::HashMap;

use anyhow::{Result, bail};

use crate::learning::{Clause, is_usable};
use crate::records;
use crate::touch::Near;

/// ファイルの1行目。末尾の数字は形式の版。
pub const HEADER: &str = "# osakarukan-tuning 1";

/// ファイルの大きさの上限。変換プロセスに一度に送れる大きさより小さくする。
pub const MAX_BYTES: usize = 400_000;

/// 調整ファイルにある打ち間違いの費用。隣のキーの取り違え（約2000）より起こりやすいとみなす。
const COST: u32 = 1000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tuning {
    pub words: Vec<Clause>,
    pub slips: Slips,
}

/// 直前のキーと打ったキーから、打つつもりだったキー。直前のキーは、先頭なら`None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Slips(HashMap<(Option<char>, char), Vec<char>>);

impl Slips {
    pub fn len(&self) -> usize {
        self.0.values().map(Vec::len).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 打ち間違いを補うキーの費用を、調整ファイルに合わせる。補わないキーには触れない。
    pub(crate) fn apply(&self, keys: &mut [(char, Near)]) {
        let mut previous = None;
        for (typed, near) in keys {
            let meant = self.0.get(&(previous, *typed)).filter(|_| !near.is_empty());
            for key in meant.into_iter().flatten() {
                match near.iter_mut().find(|(other, _)| other == key) {
                    Some((_, cost)) => *cost = COST.min(*cost),
                    None => near.push((*key, COST)),
                }
            }
            previous = Some(*typed);
        }
    }
}

impl Tuning {
    /// ファイルの中身を読む。エラーは画面に出せる文で、語は入れない。
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim_start_matches('\u{feff}');
        if text.len() > MAX_BYTES {
            bail!("調整ファイルが大きすぎます");
        }
        let mut lines = text.lines();
        match lines.next().map(str::trim_end) {
            Some(HEADER) => {}
            Some(records::HEADER) => {
                bail!("書き出した記録です。調整ファイルを選んでください")
            }
            _ => bail!("調整ファイルではありません"),
        }
        let mut tuning = Self::default();
        for (index, line) in lines.enumerate() {
            if line.trim().is_empty() || line.starts_with('#') {
                continue;
            }
            let is_read = match *line.split('\t').collect::<Vec<_>>() {
                ["word", reading, surface] => tuning.add_word(reading, surface),
                ["slip", previous, typed, meant] => tuning.add_slip(previous, typed, meant),
                _ => false,
            };
            if !is_read {
                bail!("調整ファイルの{}行目の形式が違います", index + 2);
            }
        }
        Ok(tuning)
    }

    fn add_word(&mut self, reading: &str, surface: &str) -> bool {
        let word = Clause::new(reading, surface);
        let is_right = is_usable(&word);
        if is_right && !self.words.contains(&word) {
            self.words.push(word);
        }
        is_right
    }

    fn add_slip(&mut self, previous: &str, typed: &str, meant: &str) -> bool {
        let key = |text: &str| {
            let mut keys = text.chars();
            let key = keys.next().filter(char::is_ascii_lowercase);
            key.filter(|_| keys.next().is_none())
        };
        let (Some(typed), Some(meant)) = (key(typed), key(meant)) else {
            return false;
        };
        let before = key(previous);
        if typed == meant || (before.is_none() && !matches!(previous, "" | "-")) {
            return false;
        }
        let before = before.or(previous.chars().next());
        let found = self.slips.0.entry((before, typed)).or_default();
        if !found.contains(&meant) {
            found.push(meant);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<Tuning> {
        Tuning::parse(&format!("{HEADER}\n{body}"))
    }

    #[test]
    fn words_and_slips_are_read() {
        let text = "word\tほし\t星\r\n# word\tほし\t★\r\n\r\nword\tほし\t星\r\nslip\tk\to\ti\r\nslip\t\ts\ta";
        let tuning = parse(text).unwrap();
        assert_eq!(tuning.words, [Clause::new("ほし", "星")]);
        assert_eq!(tuning.slips.len(), 2);
    }

    #[test]
    fn wrong_files_are_refused_without_showing_words() {
        for text in ["", "word\tほし\t星", "# osakarukan-records 1\n"] {
            assert!(Tuning::parse(text).is_err());
        }
        for line in [
            "word\tほし",
            "word\t\t星",
            "slip\tk\too\ti",
            "slip\tk\to\to",
            "slip\tka\to\ti",
            "ほし\t星",
        ] {
            let error = parse(&format!("\n{line}")).unwrap_err().to_string();
            assert_eq!(error, "調整ファイルの3行目の形式が違います");
        }
    }

    #[test]
    fn slips_make_the_meant_key_likely() {
        let slips = parse("slip\tk\to\ti\nslip\tk\to\ta").unwrap().slips;
        let near = || vec![('i', 2040), ('p', 2040)];
        let mut keys = [('k', near()), ('o', near()), ('o', near())];
        slips.apply(&mut keys);
        assert_eq!(keys[1].1, [('i', COST), ('p', 2040), ('a', COST)]);
        assert_eq!((&keys[0].1, &keys[2].1), (&near(), &near()));
        // 打ち間違いを補わない設定では、近くのキーがない
        let mut keys = [('k', Near::new()), ('o', Near::new())];
        slips.apply(&mut keys);
        assert!(keys[1].1.is_empty());
    }
}

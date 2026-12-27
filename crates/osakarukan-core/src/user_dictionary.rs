//! ユーザー辞書：利用者が自分で登録した語。学習とは別に保存する。
//!
//! 読み、表記、メモをタブで区切ったUTF-8のテキストで保存する。

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use karukan_engine::katakana_to_hiragana;

use crate::file;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub reading: String,
    pub surface: String,
    pub note: String,
}

impl Word {
    /// 読みはひらがなにそろえる。読みか表記が空なら、または改行やタブがあればエラー。
    pub fn new(reading: &str, surface: &str, note: &str) -> Result<Self> {
        let reading = katakana_to_hiragana(reading.trim());
        let (surface, note) = (surface.trim(), note.trim());
        if reading.is_empty() || surface.is_empty() {
            bail!("読みと表記を入力してください");
        }
        if reading.starts_with('#') {
            bail!("読みの先頭に # は使えません");
        }
        if [&reading, surface, note]
            .iter()
            .any(|text| text.chars().any(char::is_control))
        {
            bail!("改行やタブは使えません");
        }
        Ok(Self {
            reading,
            surface: surface.to_string(),
            note: note.to_string(),
        })
    }

    fn is_same(&self, other: &Self) -> bool {
        self.reading == other.reading && self.surface == other.surface
    }
}

pub struct UserDictionary {
    path: PathBuf,
    words: Vec<Word>,
    /// `#`で始まる行。利用者が書いたものなので、保存しても残す。
    comments: Vec<String>,
}

impl UserDictionary {
    /// 辞書を開く。ファイルがなければ空で始める。
    ///
    /// 読めない行があればエラーにし、その行を失わないように上書きもしない。
    pub fn open(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error).context("ユーザー辞書を読めません"),
        };
        let mut dictionary = Self {
            path: path.to_path_buf(),
            words: Vec::new(),
            comments: Vec::new(),
        };
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if line.starts_with('#') {
                dictionary.comments.push(line.to_string());
                continue;
            }
            let mut columns = line.splitn(3, '\t');
            let mut next = || columns.next().unwrap_or_default();
            let word = Word::new(next(), next(), next())
                .with_context(|| format!("ユーザー辞書の{}行目を読めません", index + 1))?;
            dictionary.insert(word);
        }
        Ok(dictionary)
    }

    /// ファイルを読み直す。動いている間に利用者が直した内容を、古い内容で上書きしない。
    fn reload(&mut self) -> Result<()> {
        *self = Self::open(&self.path)?;
        Ok(())
    }

    /// 登録して保存する。同じ読みと表記があれば何もせず`false`。
    pub fn add(&mut self, word: Word) -> Result<bool> {
        self.reload()?;
        if !self.insert(word) {
            return Ok(false);
        }
        if let Err(error) = self.save() {
            self.words.pop();
            return Err(error);
        }
        Ok(true)
    }

    /// 削除して保存する。なければ`false`。
    pub fn remove(&mut self, reading: &str, surface: &str) -> Result<bool> {
        self.reload()?;
        let found = self
            .words
            .iter()
            .position(|w| w.reading == reading && w.surface == surface);
        let Some(index) = found else {
            return Ok(false);
        };
        let word = self.words.remove(index);
        if let Err(error) = self.save() {
            self.words.insert(index, word);
            return Err(error);
        }
        Ok(true)
    }

    /// 登録した順の一覧。`query`が読み、表記、メモのどれかに含まれるもの。
    pub fn list(&self, query: &str) -> Vec<&Word> {
        self.words
            .iter()
            .filter(|w| {
                [&w.reading, &w.surface, &w.note]
                    .iter()
                    .any(|t| t.contains(query))
            })
            .collect()
    }

    /// 読みが一致する表記。登録した順。
    pub fn lookup(&self, reading: &str) -> Vec<String> {
        self.words
            .iter()
            .filter(|w| w.reading == reading)
            .map(|w| w.surface.clone())
            .collect()
    }

    /// 表記が一致する語の読み。
    pub fn reading_of(&self, surface: &str) -> Option<String> {
        let word = self.words.iter().find(|w| w.surface == surface);
        word.map(|w| w.reading.clone())
    }

    /// 読みが`text`の先頭と一致する語。
    pub fn prefixes_of(&self, text: &str) -> Vec<&Word> {
        self.words
            .iter()
            .filter(|w| text.starts_with(w.reading.as_str()))
            .collect()
    }

    /// 読みが`prefixes`のどれかで始まる語。読みの短い順。
    pub fn predict(&self, prefixes: &[String], limit: usize) -> Vec<&Word> {
        let mut found: Vec<&Word> = self
            .words
            .iter()
            .filter(|w| {
                prefixes
                    .iter()
                    .any(|prefix| !prefix.is_empty() && w.reading.starts_with(prefix))
            })
            .collect();
        found.sort_by_key(|w| w.reading.chars().count());
        found.truncate(limit);
        found
    }

    fn insert(&mut self, word: Word) -> bool {
        let is_new = !self.words.iter().any(|w| w.is_same(&word));
        if is_new {
            self.words.push(word);
        }
        is_new
    }

    fn save(&self) -> Result<()> {
        let mut text = String::new();
        for line in &self.comments {
            text.push_str(line);
            text.push('\n');
        }
        for word in &self.words {
            text.push_str(&format!(
                "{}\t{}\t{}\n",
                word.reading, word.surface, word.note
            ));
        }
        file::replace(&self.path, &[text.as_bytes()]).context("ユーザー辞書を保存できません")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn word(reading: &str, surface: &str) -> Word {
        Word::new(reading, surface, "").unwrap()
    }

    fn path(dir: &TempDir) -> PathBuf {
        dir.path().join("user.tsv")
    }

    #[test]
    fn words_survive_reopening_and_can_be_removed() {
        let dir = TempDir::new().unwrap();
        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        let added = Word::new("オオサカルカン", "osakarukan", "IMEの名前").unwrap();
        assert!(words.add(added.clone()).unwrap());

        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        assert_eq!(words.lookup("おおさかるかん"), ["osakarukan"]);
        assert_eq!(words.list("名前"), [&added]);
        assert!(words.remove("おおさかるかん", "osakarukan").unwrap());
        assert!(!words.remove("おおさかるかん", "osakarukan").unwrap());
        assert!(
            UserDictionary::open(&path(&dir))
                .unwrap()
                .list("")
                .is_empty()
        );
    }

    #[test]
    fn duplicates_are_not_added() {
        let dir = TempDir::new().unwrap();
        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        assert!(words.add(word("かんじ", "漢字")).unwrap());
        assert!(!words.add(word("カンジ", "漢字")).unwrap());
        assert!(words.add(word("かんじ", "莞爾")).unwrap());
        assert_eq!(words.lookup("かんじ"), ["漢字", "莞爾"]);
    }

    #[test]
    fn unusable_words_are_rejected() {
        for (reading, surface) in [("", "空"), ("よみ", " "), ("よ\tみ", "字"), ("#よみ", "字")]
        {
            assert!(Word::new(reading, surface, "").is_err());
        }
        assert!(Word::new("よみ", "一行目\n二行目", "").is_err());
    }

    #[test]
    fn hand_edited_file_is_read_and_comments_are_kept() {
        let dir = TempDir::new().unwrap();
        fs::write(path(&dir), "\u{feff}# 自分用\r\nかんじ\t漢字\r\n\r\n").unwrap();
        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        assert_eq!(words.lookup("かんじ"), ["漢字"]);
        words.add(word("あ", "亜")).unwrap();
        let text = fs::read_to_string(path(&dir)).unwrap();
        assert_eq!(text, "# 自分用\nかんじ\t漢字\t\nあ\t亜\t\n");
    }

    #[test]
    fn edits_made_while_running_are_kept() {
        let dir = TempDir::new().unwrap();
        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        words.add(word("あ", "亜")).unwrap();
        fs::write(path(&dir), "# 自分用\nあ\t亜\t\nかんじ\t漢字\n").unwrap();
        words.add(word("い", "井")).unwrap();
        assert!(words.remove("あ", "亜").unwrap());
        let text = fs::read_to_string(path(&dir)).unwrap();
        assert_eq!(text, "# 自分用\nかんじ\t漢字\t\nい\t井\t\n");
        // 直している途中で読めない行があれば、変えずに知らせる
        fs::write(path(&dir), "表記がない行\n").unwrap();
        assert!(words.add(word("う", "鵜")).is_err());
        assert_eq!(fs::read_to_string(path(&dir)).unwrap(), "表記がない行\n");
        assert_eq!(words.lookup("かんじ"), ["漢字"]);
    }

    #[test]
    fn unreadable_line_is_an_error_and_the_file_is_left_alone() {
        let dir = TempDir::new().unwrap();
        fs::write(path(&dir), "かんじ\t漢字\n表記がない行\n").unwrap();
        let error = UserDictionary::open(&path(&dir)).err().unwrap();
        assert!(error.to_string().contains("2行目"));
        assert!(!format!("{error:#}").contains("表記がない行"));
        assert!(
            fs::read_to_string(path(&dir))
                .unwrap()
                .contains("表記がない行")
        );
    }

    #[test]
    fn prediction_prefers_shorter_readings() {
        let dir = TempDir::new().unwrap();
        let mut words = UserDictionary::open(&path(&dir)).unwrap();
        words.add(word("おおさかるかん", "osakarukan")).unwrap();
        words.add(word("おおさか", "大阪")).unwrap();
        let found: Vec<_> = words
            .predict(&["おおさ".to_string()], 9)
            .iter()
            .map(|w| &w.surface)
            .collect();
        assert_eq!(found, ["大阪", "osakarukan"]);
        assert!(words.predict(&["".to_string()], 9).is_empty());
    }
}

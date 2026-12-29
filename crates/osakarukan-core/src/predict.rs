//! 予測変換：入力の途中で、学習、ユーザー辞書、辞書から続きの候補を出す。LLMは使わない。

use std::collections::HashSet;

use anyhow::Result;

use crate::Source;
use crate::dictionary::Dictionary;
use crate::learning::{Clause, Learning};
use crate::user_dictionary::UserDictionary;

/// 一度に出す予測の数。
pub const DEFAULT_LIMIT: usize = 6;

/// 辞書を使い始める文字数。1文字では候補が多すぎて役に立たず、時間もかかる。
const DICTIONARY_MIN_CHARS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prediction {
    /// 確定したときに学習する読み。入力した読みより長いことがある。
    pub reading: String,
    pub surface: String,
    pub source: Source,
}

/// 予測に使う語の集まり。
pub(crate) struct Words<'a> {
    pub learning: Option<&'a Learning>,
    pub user: Option<&'a UserDictionary>,
    pub dictionary: Option<&'a Dictionary>,
}

/// `text`は確定したかな、`expansions`は入力途中のローマ字がなりうるかな。
///
/// 学習、ユーザー辞書、辞書の順に、同じ表記を除いて`limit`件まで返す。
pub(crate) fn search(
    text: &str,
    expansions: &[String],
    words: &Words,
    limit: usize,
) -> Result<Vec<Prediction>> {
    let prefixes: Vec<String> = if expansions.is_empty() {
        vec![text.to_string()]
    } else {
        expansions
            .iter()
            .map(|end| format!("{text}{end}"))
            .collect()
    };
    let mut found = Vec::new();
    if let Some(learning) = words.learning {
        for clause in learning.predict(&prefixes, limit)? {
            found.push((clause.reading, clause.surface, Source::Learned));
        }
    }
    if let Some(user) = words.user {
        for word in user.predict(&prefixes, limit) {
            found.push((word.reading.clone(), word.surface.clone(), Source::User));
        }
    }
    if let Some(dictionary) = words.dictionary {
        // 入力途中のローマ字は、なりうるかなの長さに関係なく1文字と数える
        let typed = text.chars().count() + usize::from(!expansions.is_empty());
        // 重複を除いた後でも足りるように、多めに取る
        let matches = if typed < DICTIONARY_MIN_CHARS {
            Vec::new()
        } else {
            dictionary.complete(text, expansions, limit * 3)
        };
        for hit in matches {
            let surface = hit.surface.to_string();
            found.push((hit.reading.to_string(), surface, Source::Dictionary));
        }
    }

    let mut seen = HashSet::from([text.to_string()]);
    Ok(found
        .into_iter()
        .filter(|(_, surface, _)| seen.insert(surface.clone()))
        .take(limit)
        .map(|(reading, surface, source)| Prediction {
            reading,
            surface,
            source,
        })
        .collect())
}

/// 英字で打っている途中の語`typed`の続き。学習、`words`の順に、`limit`件まで返す。
///
/// `Prediction::reading`は、大文字と小文字を`typed`に合わせる前のつづり。
pub(crate) fn english(
    typed: &str,
    words: &Dictionary,
    learning: Option<&Learning>,
    limit: usize,
) -> Result<Vec<Prediction>> {
    let key = typed.to_ascii_lowercase();
    if key.len() < DICTIONARY_MIN_CHARS {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    if let Some(learning) = learning {
        // 英字の読みで覚えた、日本語の表記は除く
        let is_english = |c: &Clause| c.surface.to_ascii_lowercase() == c.reading;
        let learned = learning.predict(std::slice::from_ref(&key), limit)?;
        found.extend(
            learned
                .into_iter()
                .filter(is_english)
                .map(|c| (c.surface, Source::Learned)),
        );
    }
    // 「monday」や「dont」のように、打ったままのつづりの語がなければ、正しい形を先に出す
    if let Some(entry) = words.exact(&key) {
        let same: Vec<_> = entry.all_words().map(|word| word.surface).collect();
        if !same.contains(&key.as_str()) {
            found.extend(same.iter().map(|w| (w.to_string(), Source::Dictionary)));
        }
    }
    for word in words.complete(&key, &[], limit * 3) {
        found.push((word.surface.to_string(), Source::Dictionary));
    }

    let mut seen = HashSet::from([typed.to_string()]);
    Ok(found
        .into_iter()
        .map(|(word, source)| Prediction {
            surface: with_case_of(typed, &word),
            reading: word,
            source,
        })
        .filter(|p| seen.insert(p.surface.clone()))
        .take(limit)
        .collect())
}

/// `word`を、打った文字の大文字と小文字に合わせる。小文字で打ったら、「Monday」は大文字のままにする。
fn with_case_of(typed: &str, word: &str) -> String {
    let has = |is: fn(&char) -> bool| typed.chars().any(|c| is(&c));
    if !has(char::is_ascii_uppercase) {
        return word.to_string();
    }
    if typed.len() > 1 && !has(char::is_ascii_lowercase) {
        return word.to_ascii_uppercase();
    }
    match word.get(..typed.len()) {
        Some(start) if start.eq_ignore_ascii_case(typed) => {
            typed.to_string() + &word[typed.len()..]
        }
        // 「Dont」から「Don't」
        _ => word[..1].to_ascii_uppercase() + &word[1..],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protect::default_protector;
    use crate::user_dictionary::Word;
    use tempfile::TempDir;

    struct Fixture {
        _dir: TempDir,
        learning: Learning,
        user: UserDictionary,
        dictionary: Dictionary,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = TempDir::new().unwrap();
            let words = [
                ("かい", "回", 10),
                ("かいぎ", "会議", 10),
                ("かいぎ", "懐疑", 900),
                ("かいしゃ", "会社", 10),
            ];
            let mut learning =
                Learning::open(&dir.path().join("l"), default_protector(), 100).unwrap();
            learning
                .record(&[Clause::new("かいぎしつ", "会議室")], false)
                .unwrap();
            let mut user = UserDictionary::open(&dir.path().join("u")).unwrap();
            user.add(Word::new("かいはつぶ", "開発部", "").unwrap())
                .unwrap();
            Self {
                learning,
                user,
                dictionary: Dictionary::build(words).unwrap(),
                _dir: dir,
            }
        }

        fn search(&self, text: &str, expansions: &[&str], limit: usize) -> Vec<String> {
            let words = Words {
                learning: Some(&self.learning),
                user: Some(&self.user),
                dictionary: Some(&self.dictionary),
            };
            let expansions: Vec<_> = expansions.iter().map(|s| s.to_string()).collect();
            search(text, &expansions, &words, limit)
                .unwrap()
                .into_iter()
                .map(|p| p.surface)
                .collect()
        }
    }

    #[test]
    fn english_words_keep_the_typed_case() {
        let words = [
            ("tomorrow", "tomorrow", 10),
            ("tomato", "tomato", 500),
            ("monday", "Monday", 10),
            ("dont", "don't", 10),
            ("don't", "don't", 10),
            ("may", "may", 10),
            ("may", "May", 90),
        ];
        let words = Dictionary::build(words).unwrap();
        for (typed, expected) in [
            ("t", &[][..]),
            ("to", &["tomorrow", "tomato"]),
            ("To", &["Tomorrow", "Tomato"]),
            ("TOM", &["TOMORROW", "TOMATO"]),
            ("mo", &["Monday"]),
            ("monday", &["Monday"]),
            ("Monday", &[]),
            ("dont", &["don't"]),
            ("Dont", &["Don't"]),
            ("don'", &["don't"]),
            ("may", &[]),
            ("xyz", &[]),
        ] {
            let found = english(typed, &words, None, 9).unwrap();
            let found: Vec<_> = found.iter().map(|p| p.surface.as_str()).collect();
            assert_eq!(found, expected, "{typed}");
        }
    }

    #[test]
    fn learned_then_user_then_dictionary() {
        let found = Fixture::new().search("かい", &[], 9);
        assert_eq!(found, ["会議室", "開発部", "会議", "会社", "懐疑"]);
    }

    #[test]
    fn unfinished_romaji_narrows_every_source() {
        assert_eq!(
            Fixture::new().search("かい", &["ぎ", "が"], 9),
            ["会議室", "会議", "懐疑"]
        );
    }

    #[test]
    fn dictionary_waits_for_two_characters() {
        let words = Fixture::new();
        assert_eq!(words.search("か", &[], 9), ["会議室", "開発部"]);
        assert_eq!(words.search("か", &["い"], 9).len(), 6);
        assert!(words.search("", &[], 9).is_empty());
        // 「k」は「きゅ」のような2文字のかなにもなるが、打ったのは1文字
        assert_eq!(words.search("", &["か", "かい"], 9), ["会議室", "開発部"]);
    }

    #[test]
    fn limit_and_duplicates() {
        let mut words = Fixture::new();
        words
            .learning
            .record(&[Clause::new("かいぎ", "会議")], false)
            .unwrap();
        let found = words.search("かい", &[], 4);
        assert_eq!(found.len(), 4);
        assert_eq!(found.iter().filter(|s| *s == "会議").count(), 1);
    }

    #[test]
    fn disabled_word_may_still_come_from_the_dictionary() {
        let mut words = Fixture::new();
        let meeting = Clause::new("かいぎ", "会議");
        words
            .learning
            .record(std::slice::from_ref(&meeting), false)
            .unwrap();
        words.learning.set_disabled(&meeting, true).unwrap();
        assert_eq!(words.search("かいぎ", &[], 9), ["会議室"]);
        assert_eq!(words.search("かい", &[], 9)[2], "会議");
    }
}

//! 表記から読みを推定する。再変換で、読みの分からない文字が選ばれたときに使う。
//!
//! 逆引きの索引は持たず、使うたびに辞書を1回だけ端から調べる。めったに行わない操作の
//! ために、メモリーを使い続けないようにする。

use std::collections::HashMap;

use karukan_engine::katakana_to_hiragana;

use crate::dictionary::Dictionary;

/// 辞書で探す語の長さの上限。
const MAX_WORD: usize = 12;

/// 語を1つ使うごとの費用。辞書の費用（-500・log 確率）と同じ尺度で、長い語を優先させる。
const PER_WORD: f32 = 4000.0;

/// かなや記号を1文字、そのまま読みにするときの費用。
const PER_CHAR: f32 = 1500.0;

/// 読みの候補を、ありそうな順に`limit`件まで返す。読めない漢字があれば空。
pub(crate) fn guess(text: &str, dictionary: Option<&Dictionary>, limit: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let words = words_in(&chars, dictionary);
    // best[i]：先頭からi文字までの読みの候補
    let mut best: Vec<Vec<(f32, String)>> = vec![Vec::new(); chars.len() + 1];
    best[0].push((0.0, String::new()));
    for start in 0..chars.len() {
        let here = std::mem::take(&mut best[start]);
        let mut extend = |length: usize, cost: f32, reading: &str| {
            for (before, text) in &here {
                add(
                    &mut best[start + length],
                    before + cost,
                    format!("{text}{reading}"),
                    limit,
                );
            }
        };
        if !is_kanji(chars[start]) {
            let reading = katakana_to_hiragana(&chars[start].to_string());
            extend(1, PER_CHAR, &reading);
        }
        for length in 1..=MAX_WORD.min(chars.len() - start) {
            let word: String = chars[start..start + length].iter().collect();
            for (reading, cost) in words.get(&word).into_iter().flatten() {
                extend(length, PER_WORD + cost, reading);
            }
        }
    }
    let found = best.pop().unwrap_or_default();
    found.into_iter().map(|(_, reading)| reading).collect()
}

/// 費用の小さい順に`limit`件まで残す。同じ読みは1つにまとめる。
fn add(list: &mut Vec<(f32, String)>, cost: f32, reading: String, limit: usize) {
    match list.iter_mut().find(|(_, other)| *other == reading) {
        Some(same) => same.0 = same.0.min(cost),
        None => list.push((cost, reading)),
    }
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    list.truncate(limit);
}

/// `chars`の中にある、漢字を含む語の読みと費用。
fn words_in<'a>(
    chars: &[char],
    dictionary: Option<&'a Dictionary>,
) -> HashMap<String, Vec<(&'a str, f32)>> {
    let mut words: HashMap<String, Vec<(&str, f32)>> = HashMap::new();
    for start in 0..chars.len() {
        for end in start + 1..=(start + MAX_WORD).min(chars.len()) {
            if chars[start..end].iter().any(|c| is_kanji(*c)) {
                words.insert(chars[start..end].iter().collect(), Vec::new());
            }
        }
    }
    // 表記の3バイト目は、ほとんどの文字で散らばるので、関係のない語を速く除ける
    let mark = |surface: &[u8]| surface.get(2).copied().unwrap_or_default();
    let mut marks = [false; 256];
    for word in words.keys() {
        marks[usize::from(mark(word.as_bytes()))] = true;
    }
    let Some(dictionary) = dictionary else {
        return words;
    };
    for entry in dictionary.with_surface(|surface| marks[usize::from(mark(surface))]) {
        for word in entry.words() {
            if let Some(readings) = words.get_mut(word.surface) {
                readings.push((entry.reading, word.cost));
            }
        }
    }
    words
}

fn is_kanji(c: char) -> bool {
    matches!(c, '々' | '〆' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

/// 再変換できる文字か。漢字かかなを含む、改行のない短い文だけを扱う。
pub(crate) fn is_convertible(text: &str) -> bool {
    const MAX_CHARS: usize = 100;
    let is_japanese = |c: char| is_kanji(c) || matches!(c, 'ぁ'..='ゖ' | 'ァ'..='ヶ');
    text.chars().count() <= MAX_CHARS
        && text.chars().any(is_japanese)
        && !text.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::tests::dictionary;

    #[test]
    fn words_and_kana_are_read_together() {
        let words = [
            ("かい", "書い"),
            ("てがみ", "手紙"),
            ("て", "手"),
            ("かみ", "紙"),
        ];
        let dictionary = dictionary(&words);
        let read = |text| guess(text, Some(&dictionary), 3);
        assert_eq!(read("手紙を書いた")[0], "てがみをかいた");
        assert_eq!(read("手紙"), ["てがみ", "てかみ"]);
        assert_eq!(read("テスト3回").len(), 0);
        assert_eq!(read("テスト！"), ["てすと！"]);
        assert!(guess("手紙", None, 3).is_empty());
    }

    #[test]
    fn only_short_japanese_text_is_convertible() {
        assert!(is_convertible("漢字") && is_convertible("かな") && is_convertible("A社"));
        assert!(!is_convertible("") && !is_convertible("abc 123"));
        assert!(!is_convertible("一行目\n二行目"));
        assert!(!is_convertible(&"漢".repeat(101)));
    }
}

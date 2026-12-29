//! 英単語の一覧から、英字を打つ間の予測に使う辞書を作る。
//!
//! どれだけ使うかはFrequencyWords、つづりと大文字の使い分けはSCOWLから取る。

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use anyhow::{Context, Result, ensure};
use osakarukan_core::dictionary::Dictionary;

/// 収める語の数。
const LIMIT: usize = 50_000;

/// SCOWLの一覧の大きさ。小さいほど、だれでも知っている語。
const LEVELS: [u32; 8] = [10, 20, 35, 40, 50, 55, 60, 70];

/// 同じつづりの普通の語があるとき、「May」のような大文字の語を後ろにする分。
const CAPITAL_PENALTY: i32 = 1000;

/// SCOWLの下品な語の一覧にないもの。
const TABOO: [&str; 37] = [
    "ass", "asswipe", "arse", "arsed", "bastard", "bitch", "bitched", "bitchin", "bitching",
    "bitchy", "bollock", "chink", "cock", "crappy", "cum", "dickhead", "dyke", "fag", "faggot",
    "gook", "jizz", "kike", "negro", "porn", "porno", "prick", "rape", "retard", "slut", "slutty",
    "spic", "tit", "titty", "tranny", "twat", "wank", "whore",
];

/// SCOWLの語と、載っている一番小さい一覧。
struct Spellings {
    /// 普通の語。字幕に出てこなくても、語が足りなければ補う。
    common: BTreeMap<String, u32>,
    /// 人名や地名、略語、英国のつづり。よく使うものだけを加える。
    other: BTreeMap<String, u32>,
    contractions: BTreeMap<String, u32>,
}

/// `counts`は「語 回数」の行、`scowl`はSCOWLを展開したフォルダー。
pub fn read(counts: &Path, scowl: &Path) -> Result<Dictionary> {
    let text = std::fs::read_to_string(counts).context("回数の一覧を読めません")?;
    let counts = text.lines().filter_map(|line| {
        let (word, count) = line.split_once(' ')?;
        Some((word.to_string(), count.parse().ok()?))
    });
    let words = choose(&counts.collect(), &read_scowl(scowl)?, &read_taboo(scowl)?);
    ensure!(
        words.len() == LIMIT,
        "語が足りません。一覧の版を確かめてください"
    );
    println!("英単語 {}", words.len());
    build(&words)
}

fn read_scowl(folder: &Path) -> Result<Spellings> {
    let read = |kinds: &[&str]| -> Result<BTreeMap<String, u32>> {
        let mut words = BTreeMap::new();
        for (kind, level) in kinds.iter().flat_map(|k| LEVELS.map(|level| (k, level))) {
            // 種類によっては、ない大きさがある
            let path = folder.join("final").join(format!("{kind}.{level}"));
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            // 文字コードはISO 8859-1だが、使うのは英字だけの語
            for word in bytes
                .split(|b| *b == b'\n')
                .filter_map(|w| std::str::from_utf8(w).ok())
            {
                let word = word.trim();
                if is_word(word) && !word.ends_with("'s") {
                    words.entry(word.to_string()).or_insert(level);
                }
            }
        }
        ensure!(!words.is_empty(), "SCOWLの一覧がありません：{kinds:?}");
        Ok(words)
    };
    Ok(Spellings {
        common: read(&["english-words", "american-words"])?,
        other: read(&[
            "english-upper",
            "american-upper",
            "english-proper-names",
            "american-proper-names",
            "english-abbreviations",
            "british-words",
            "british_z-words",
        ])?,
        contractions: read_contractions(folder)?,
    })
}

/// 「don't」や「it's」。所有の「's」と違い、`'s`で終わるものも残す。
fn read_contractions(folder: &Path) -> Result<BTreeMap<String, u32>> {
    let mut words = BTreeMap::new();
    for level in LEVELS {
        let path = folder
            .join("final")
            .join(format!("english-contractions.{level}"));
        let text = std::fs::read_to_string(path).unwrap_or_default();
        for word in text.lines().filter(|w| is_word(w) && w.contains('\'')) {
            words.entry(word.to_string()).or_insert(level);
        }
    }
    ensure!(!words.is_empty(), "SCOWLの短縮形の一覧がありません");
    Ok(words)
}

/// 候補に出さない、下品な語と差別的な語。
fn read_taboo(folder: &Path) -> Result<HashSet<String>> {
    let mut words: HashSet<String> = TABOO.map(String::from).into();
    for name in ["profane.1", "profane.3", "offensive.1", "offensive.2"] {
        let text = std::fs::read(folder.join("misc").join(name))
            .with_context(|| format!("SCOWLの{name}がありません"))?;
        let text = String::from_utf8_lossy(&text).to_lowercase();
        words.extend(text.lines().map(|line| line.trim().to_string()));
    }
    Ok(words)
}

fn is_word(word: &str) -> bool {
    word.len() >= 2
        && word.starts_with(|c: char| c.is_ascii_alphabetic())
        && word.chars().all(|c| c.is_ascii_alphabetic() || c == '\'')
}

/// 語と費用。費用は、変換の辞書と同じ-500・log 確率。
fn choose(
    counts: &HashMap<String, u64>,
    spellings: &Spellings,
    taboo: &HashSet<String>,
) -> BTreeMap<String, i32> {
    let total = counts.values().sum::<u64>().max(1) as f64;
    let cost = |count: u64| (500.0 * (total / count as f64).ln()) as i32;
    let is_allowed = |word: &str| {
        let word = word.to_lowercase();
        let is_taboo = |end| {
            word.strip_suffix(end)
                .is_some_and(|word| taboo.contains(word))
        };
        let is_vulgar = ["fuck", "shit"].iter().any(|part| word.contains(part));
        !is_vulgar && !["", "s", "es"].into_iter().any(is_taboo)
    };

    let mut chosen = BTreeMap::new();
    // 回数の一覧では「don't」が「don」と「't」に分かれている
    let mut halves = HashSet::new();
    for word in spellings.contractions.keys() {
        let lower = word.to_lowercase();
        let (start, end) = lower.split_at(lower.find('\'').unwrap_or(lower.len()));
        let count = |part: &str| counts.get(part).copied();
        if let (Some(start_count), Some(end_count)) = (count(start), count(end)) {
            chosen.insert(word.clone(), cost(start_count.min(end_count)));
            if end == "'t" && start != "can" {
                halves.insert(start.to_string());
            }
        }
    }
    let common = spellings.common.keys();
    for word in common.chain(spellings.other.keys()) {
        let lower = word.to_lowercase();
        let Some(count) = counts.get(&lower).filter(|_| is_allowed(word)) else {
            continue;
        };
        // 「don」や「won」の回数は、ほとんどが「don't」と「won't」のもの
        let count = if halves.contains(&lower) {
            count / 100
        } else {
            *count
        };
        let has_plain = *word != lower && spellings.common.contains_key(&lower);
        let penalty = if has_plain { CAPITAL_PENALTY } else { 0 };
        chosen.insert(word.clone(), cost(count.max(1)) + penalty);
    }

    if chosen.len() > LIMIT {
        let mut order: Vec<_> = chosen.into_iter().collect();
        order.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
        order.truncate(LIMIT);
        return order.into_iter().collect();
    }
    let mut rest: Vec<_> = spellings
        .common
        .iter()
        .filter(|(word, _)| !chosen.contains_key(*word) && is_allowed(word))
        .collect();
    // 途中で切るので、アルファベットの前のほうに偏らないように、短い語から取る
    rest.sort_by_key(|(word, level)| (**level, word.len(), word.as_str()));
    let room = LIMIT - chosen.len();
    for (word, level) in rest.into_iter().take(room) {
        chosen.insert(word.clone(), cost(1) + 10 * *level as i32);
    }
    chosen
}

fn build(words: &BTreeMap<String, i32>) -> Result<Dictionary> {
    let mut entries = Vec::new();
    for (word, cost) in words {
        let key = word.to_lowercase();
        // 「dont」と打っても「don't」を出せるようにする
        if key.contains('\'') {
            entries.push((key.replace('\'', ""), word.as_str(), *cost));
        }
        entries.push((key, word.as_str(), *cost));
    }
    Dictionary::build(
        entries
            .iter()
            .map(|(key, word, cost)| (key.as_str(), *word, *cost)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[(&str, u32)]) -> BTreeMap<String, u32> {
        list.iter()
            .map(|(w, level)| (w.to_string(), *level))
            .collect()
    }

    #[test]
    fn spelling_comes_from_scowl_and_order_from_counts() {
        let counts = [
            ("the", 9000),
            ("don", 4000),
            ("'t", 5000),
            ("may", 800),
            ("monday", 300),
            ("damn", 700),
            ("damns", 5),
            ("asses", 9),
            ("xyzzy", 900),
        ];
        let counts = counts.map(|(w, n)| (w.to_string(), n)).into();
        let spellings = Spellings {
            common: words(&[
                ("the", 10),
                ("don", 50),
                ("may", 10),
                ("damn", 35),
                ("damns", 35),
                ("asses", 35),
                ("aardvark", 40),
            ]),
            other: words(&[("May", 10), ("Monday", 10), ("Aachen", 50)]),
            contractions: words(&[("don't", 10), ("y'all", 70)]),
        };
        let chosen = choose(
            &counts,
            &spellings,
            &HashSet::from(["damn", "ass"].map(String::from)),
        );
        let names: Vec<&str> = chosen.keys().map(String::as_str).collect();
        // 一覧にないつづり、下品な語、使われない人名や地名は入らない
        assert_eq!(
            names,
            ["May", "Monday", "aardvark", "don", "don't", "may", "the"]
        );
        assert!(chosen["may"] < chosen["May"]);
        assert!(chosen["don't"] < chosen["don"]);
        assert!(chosen["Monday"] < chosen["aardvark"]);

        let dictionary = build(&chosen).unwrap();
        let found = |key| -> Vec<String> {
            let entry = dictionary.exact(key).unwrap();
            entry.all_words().map(|w| w.surface.to_string()).collect()
        };
        assert_eq!(found("may"), ["may", "May"]);
        assert_eq!(found("dont"), ["don't"]);
        assert_eq!(found("don't"), ["don't"]);
    }
}

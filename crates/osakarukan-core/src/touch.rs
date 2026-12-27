//! キーの打ち間違い。隣のキーを押したと考えたときの語を探す。LLMは使わない。
//!
//! 1か所だけ間違えたと考える。費用は辞書と同じ尺度（-500・log 確率）で足し合わせる。

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use karukan_engine::RomajiConverter;

use crate::Source;
use crate::dictionary::{Entry, Word};
use crate::predict::{Prediction, Words};

/// 触れた場所の近くにある、ほかのキーと、それを押すつもりだったと考えるときの費用。
pub type Near = Vec<(char, u32)>;

/// 物理キーボードで隣にあるキー。段ごとのずれは、JIS配列とUS配列で同じ。
pub(crate) fn beside(key: char) -> Near {
    const ROWS: [(&str, f32); 3] = [("qwertyuiop", 0.0), ("asdfghjkl", 0.25), ("zxcvbnm", 0.75)];
    /// キー1つ分離れたときの費用と、隣とみなす距離の2乗の上限。
    const PER_DISTANCE: f32 = 2040.0;
    const REACH: f32 = 1.3;
    let places = || {
        ROWS.iter().enumerate().flat_map(|(y, (row, shift))| {
            let keys = row.chars().enumerate();
            keys.map(move |(x, c)| (c, x as f32 + shift, y as f32))
        })
    };
    let Some((_, x, y)) = places().find(|place| place.0 == key) else {
        return Near::new();
    };
    places()
        .filter(|place| place.0 != key)
        .map(|(c, other_x, other_y)| (c, (other_x - x).powi(2) + (other_y - y).powi(2)))
        .filter(|(_, distance)| *distance <= REACH)
        .map(|(c, distance)| (c, (PER_DISTANCE * distance) as u32))
        .collect()
}

/// 直した候補の数。
pub(crate) const LIMIT: usize = 3;

/// 調べ始める読みの長さ。短い読みは、1文字違うだけの語が多すぎる。
const MIN_CHARS: usize = 3;

/// 打ったとおりの語があるとき、それよりこれ以上ありそうにない語は出さない。
const MARGIN: f32 = 2200.0;

/// 続きまで補った語は、打ったとおりの語よりありそうなときだけ出す。
const COMPLETED_MARGIN: f32 = 0.0;

/// 続きを補うときに調べる読みの数の上限。
const MAX_RANGE: usize = 300;

/// 辞書に費用のない、よく使う言い方の終わり。打ったとおりで正しいとみなす。
const ENDINGS: &[&str] = &["です", "でした", "ます", "ました", "ません", "ください"];

/// その言い方の費用。
const COMMON: f32 = 1500.0;

/// 学習した語と登録した語の費用。よく使う語と同じくらいとみなす。
const KNOWN: f32 = 3000.0;

/// 1つのキーを置き換えた読み。
struct Variant {
    /// 読みの長さ。打ちかけのローマ字は1文字と数える。
    length: usize,
    /// 最後まで確定させた読み。
    whole: String,
    /// 打ちかけのローマ字を除いた読みと、その続きになりうるかな。
    text: String,
    expansions: Vec<String>,
    cost: f32,
}

fn is_kana(text: &str) -> bool {
    text.chars().all(|c| matches!(c, 'ぁ'..='ゖ' | 'ー'))
}

fn variant(romaji: &RomajiConverter, raw: &str, cost: f32) -> Option<Variant> {
    let converted = romaji.convert(raw);
    let text: String = converted
        .text
        .chars()
        .map(|c| romaji.settle_char(c))
        .collect();
    let length = text.chars().count() + usize::from(!converted.pending.is_empty());
    is_kana(&text).then(|| Variant {
        length,
        whole: romaji.convert_flush(raw),
        text,
        expansions: romaji.pending_expansions(&converted.pending),
        cost,
    })
}

fn variants(romaji: &RomajiConverter, keys: &[(char, Near)]) -> Vec<Variant> {
    let mut found: HashMap<String, Variant> = HashMap::new();
    for (index, (_, near)) in keys.iter().enumerate() {
        for (other, cost) in near {
            let raw: String = keys
                .iter()
                .enumerate()
                .map(|(at, (key, _))| if at == index { *other } else { *key })
                .collect();
            let Some(new) = variant(romaji, &raw, *cost as f32).filter(|v| v.length >= MIN_CHARS)
            else {
                continue;
            };
            let old = found.get(&new.whole);
            if old.is_none_or(|old| new.cost < old.cost) {
                found.insert(new.whole.clone(), new);
            }
        }
    }
    found.into_values().collect()
}

/// `rest`文字を補う費用。`Dictionary::complete`と同じ。
fn completion(rest: usize) -> f32 {
    if rest == 0 {
        0.0
    } else {
        500.0 * (50.0 * rest as f32).ln()
    }
}

/// 直した読みの候補に出す表記。
///
/// かなの表記は、「チーズ」のようにカタカナで書くのが最も普通の語だけにする。ひらがなまで加えると、
/// 正しく打った「します」に「しまう」が混ざる。
fn offered<'a>(entry: &Entry<'a>) -> impl Iterator<Item = Word<'a>> + use<'a> {
    let is_katakana = |word: &Word| {
        word.surface
            .chars()
            .all(|c| matches!(c, 'ァ'..='ヶ' | 'ー'))
    };
    let first = entry.all_words().next().filter(is_katakana);
    let rest = entry.words().filter(move |word| Some(*word) != first);
    first
        .into_iter()
        .chain(rest)
        .filter(|word| !word.is_partial)
}

/// 直した読みの語を、ありそうな順に返す。`complete`なら、読みの続きも補う。
pub(crate) fn corrections(
    romaji: &RomajiConverter,
    keys: &[(char, Near)],
    words: &Words,
    complete: bool,
) -> Result<Vec<Prediction>> {
    let typed: String = keys.iter().map(|(key, _)| *key).collect();
    let typed = variant(romaji, &typed, 0.0);
    let variants = variants(romaji, keys);
    if variants.is_empty() || typed.as_ref().is_some_and(|v| v.length < MIN_CHARS) {
        return Ok(Vec::new());
    }
    let mut found: Vec<(f32, bool, Prediction)> = Vec::new();
    let mut add = |cost: f32, is_completed: bool, reading: &str, surface: &str, source| {
        found.push((
            cost,
            is_completed,
            Prediction {
                reading: reading.to_string(),
                surface: surface.to_string(),
                source,
            },
        ));
    };

    let wholes: Vec<String> = variants.iter().map(|v| v.whole.clone()).collect();
    let mut known: Vec<(String, String, Source)> = Vec::new();
    if let Some(learning) = words.learning {
        let clauses = learning.predict(&wholes, LIMIT * 3)?;
        known.extend(
            clauses
                .into_iter()
                .map(|c| (c.reading, c.surface, Source::Learned)),
        );
    }
    if let Some(user) = words.user {
        let user = user.predict(&wholes, LIMIT * 3).into_iter();
        known.extend(user.map(|w| (w.reading.clone(), w.surface.clone(), Source::User)));
    }
    for (reading, surface, source) in known {
        let costs = variants.iter().filter_map(|v| {
            let rest = reading.strip_prefix(&v.whole)?.chars().count();
            (complete || rest == 0).then(|| (v.cost + completion(rest), rest > 0))
        });
        if let Some((cost, is_completed)) = costs.min_by(|a, b| a.0.total_cmp(&b.0)) {
            add(KNOWN + cost, is_completed, &reading, &surface, source);
        }
    }

    // 打ったとおりの読みの語のうち、最もありそうなものの費用
    let mut best = f32::INFINITY;
    if let Some(dictionary) = words.dictionary {
        let exact = |reading: &str| {
            dictionary
                .exact(reading)?
                .all_words()
                .next()
                .map(|w| w.cost)
        };
        let starting = |v: &Variant| {
            let entries = complete.then(|| dictionary.starting(&v.text, MAX_RANGE));
            let entries = entries.flatten().unwrap_or_default();
            let text = v.text.clone();
            let expansions = v.expansions.clone();
            entries.into_iter().filter_map(move |entry| {
                // 壊れた辞書では、読みの順が崩れていて、違う読みが混ざる
                let rest = entry.reading.strip_prefix(&text)?;
                let is_wanted =
                    expansions.is_empty() || expansions.iter().any(|e| rest.starts_with(e));
                let rest = rest.chars().count();
                (rest > 0 && is_wanted).then_some((entry, completion(rest)))
            })
        };
        if let Some(typed) = &typed {
            best = exact(&typed.whole).unwrap_or(best);
            let is_common = ENDINGS.iter().any(|end| typed.whole.ends_with(end));
            // 続きが多すぎて調べないときは、よく使う語があるとみなす
            if dictionary.starting(&typed.text, MAX_RANGE).is_none() && complete {
                best = best.min(KNOWN);
            }
            if is_common {
                best = best.min(COMMON);
            }
            for (entry, more) in starting(typed) {
                let cost = entry.all_words().next().map_or(f32::INFINITY, |w| w.cost);
                best = best.min(cost + more);
            }
        }
        for v in &variants {
            if let Some(entry) = dictionary.exact(&v.whole) {
                for word in offered(&entry).take(2) {
                    add(
                        word.cost + v.cost,
                        false,
                        entry.reading,
                        word.surface,
                        Source::Dictionary,
                    );
                }
            }
            for (entry, more) in starting(v) {
                if let Some(word) = offered(&entry).next() {
                    let cost = word.cost + v.cost + more;
                    add(cost, true, entry.reading, word.surface, Source::Dictionary);
                }
            }
        }
    }

    let typed = typed.map(|v| v.whole).unwrap_or_default();
    found.retain(|(cost, is_completed, word)| {
        let margin = if *is_completed {
            COMPLETED_MARGIN
        } else {
            MARGIN
        };
        *cost < best + margin && (typed.is_empty() || !word.reading.starts_with(&typed))
    });
    found.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.2.reading.cmp(&b.2.reading))
    });
    let mut seen = HashSet::new();
    Ok(found
        .into_iter()
        .map(|(_, _, word)| word)
        .filter(|word| seen.insert(word.surface.clone()))
        .take(LIMIT)
        .collect())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Instant;

    use super::*;
    use crate::dictionary::Dictionary;

    /// 縦横に隣り合うキーを、キーの中心に触れたときの費用で返す。
    fn near(key: char) -> Near {
        const ROWS: [&str; 2] = ["qwertyuiop", "asdfghjkl-"];
        let mut places: Vec<(char, f32, f32)> = Vec::new();
        for (y, row) in ROWS.iter().enumerate() {
            places.extend(
                row.chars()
                    .enumerate()
                    .map(|(x, c)| (c, x as f32, y as f32)),
            );
        }
        places.extend(
            "zxcvbnm"
                .chars()
                .enumerate()
                .map(|(x, c)| (c, x as f32 + 1.5, 2.0)),
        );
        let at = places.iter().find(|p| p.0 == key).copied().unwrap();
        let distance = |p: &(char, f32, f32)| (p.1 - at.1).powi(2) + (p.2 - at.2).powi(2);
        let others = places.iter().filter(|p| p.0 != key && distance(p) < 1.4);
        others
            .map(|p| (p.0, (500.0 * distance(p) / 0.245) as u32))
            .collect()
    }

    #[test]
    fn physical_neighbours_follow_the_staggered_rows() {
        let keys = |key| {
            let mut keys: Vec<char> = beside(key).into_iter().map(|n| n.0).collect();
            keys.sort();
            keys.into_iter().collect::<String>()
        };
        assert_eq!(keys('t'), "gry");
        assert_eq!(keys('a'), "qsz");
        assert_eq!(keys('o'), "ilp");
        assert_eq!(keys('1'), "");
    }

    #[test]
    fn a_damaged_dictionary_does_not_stop_the_input() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("d");
        let words = [
            ("りょうかい", "了解", 90),
            ("りょうかいど", "了解度", 200),
            ("ろうか", "廊下", 90),
        ];
        Dictionary::build(words).unwrap().save(&path).unwrap();
        let good = std::fs::read(&path).unwrap();
        let romaji = RomajiConverter::new();
        let keys: Vec<_> = "tyouka".chars().map(|c| (c, near(c))).collect();
        for index in 0..good.len() {
            let mut bad = good.clone();
            bad[index] ^= 0x01;
            std::fs::write(&path, bad).unwrap();
            let Ok(dictionary) = Dictionary::open(&path) else {
                continue;
            };
            let words = Words {
                learning: None,
                user: None,
                dictionary: Some(&dictionary),
            };
            corrections(&romaji, &keys, &words, true).unwrap();
        }
    }

    /// 実際の辞書での結果と速さ。環境変数`OSAKARUKAN_DICT`が必要。
    #[test]
    #[ignore = "辞書が必要"]
    fn real_words() {
        let path = std::env::var("OSAKARUKAN_DICT").unwrap();
        let dictionary = Dictionary::open(Path::new(&path)).unwrap();
        let words = Words {
            learning: None,
            user: None,
            dictionary: Some(&dictionary),
        };
        let romaji = RomajiConverter::new();
        let find = |typed: &str, complete| {
            let keys: Vec<_> = typed.chars().map(|c| (c, near(c))).collect();
            let start = Instant::now();
            let found = corrections(&romaji, &keys, &words, complete).unwrap();
            let found: Vec<_> = found.into_iter().map(|w| w.surface).collect();
            println!("{typed} {complete} {:?} {found:?}", start.elapsed());
            found
        };
        for (typed, wanted) in [
            ("tyoukai", "了解"),
            ("ryoukao", "了解"),
            ("ryouksi", "了解"),
            ("kaugi", "会議"),
            ("shogoto", "仕事"),
            ("tenko", "天気"),
            ("denws", "電話"),
        ] {
            assert!(find(typed, true).iter().any(|w| w == wanted), "{typed}");
            assert!(find(typed, false).iter().any(|w| w == wanted), "{typed}");
        }
        assert!(find("chi-xu", false).iter().any(|w| w == "チーズ"));
        assert!(find("desu", true).is_empty() && find("shimasu", true).is_empty());
        assert!(find("ryouk", true).is_empty());
        // 正しく打ったときに、余計な語がどれだけ出るか
        for typed in [
            "ryoukai",
            "arigatou",
            "kaigi",
            "shigoto",
            "tenki",
            "denwa",
            "kyou",
            "nihon",
            "ryouk",
            "kyouha",
            "kyouhaiitenki",
            "watashi",
            "onegai",
            "shimasu",
            "desu",
            "kudasai",
            "toukyou",
        ] {
            find(typed, true);
        }
    }
}

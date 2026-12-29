//! 公開されている辞書データから、osakarukanが読める辞書を作る。

mod english;

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use karukan_engine::dict::parse_sudachi_csvs;
use karukan_engine::{hiragana_to_katakana, katakana_to_hiragana};
use osakarukan_core::dictionary::Dictionary;

const USAGE: &str = "使い方:
  osakarukan-dict mozc <出力> <dictionary00.txt ...>
  osakarukan-dict sudachi <出力> <small_lex.csv ...>
  osakarukan-dict english <出力> <en_50k.txt> <SCOWLのフォルダー>
  osakarukan-dict check <辞書> <読みと表記のTSV>";

/// 読み（ひらがな） → 表記 → コスト（小さいほど優先）と、`Word::is_partial`
type Words = HashMap<String, HashMap<String, (i32, bool)>>;

fn main() -> Result<()> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [command, target, inputs @ ..] = args.as_slice() else {
        bail!("{USAGE}");
    };
    if inputs.is_empty() {
        bail!("{USAGE}");
    }
    match command.to_str() {
        Some("mozc") => build(read_mozc(inputs)?, target),
        Some("sudachi") => {
            let mut words = Words::new();
            for (reading, surfaces) in parse_sudachi_csvs(inputs)? {
                for (surface, cost) in surfaces {
                    add(&mut words, &reading, &surface, cost, false);
                }
            }
            build(words, target)
        }
        Some("english") if inputs.len() == 2 => {
            save(&english::read(&inputs[0], &inputs[1])?, target)
        }
        Some("check") => check(target, &inputs[0]),
        _ => bail!("{USAGE}"),
    }
}

/// 読みがかなだけの語を加える。「チーズ」のようなかなの表記も、予測に使うので残す。
fn add(words: &mut Words, reading: &str, surface: &str, cost: i32, is_partial: bool) {
    let reading = katakana_to_hiragana(reading);
    let is_kana = |c| matches!(c, 'ぁ'..='ゖ' | 'ー');
    if reading.is_empty() || !reading.chars().all(is_kana) {
        return;
    }
    // 途中の形を読みのままかなで書いたものは、変換にも予測にも使わない
    if is_partial && (surface == reading || surface == hiragana_to_katakana(&reading)) {
        return;
    }
    words
        .entry(reading)
        .or_default()
        .entry(surface.to_string())
        .and_modify(|old| *old = (cost.min(old.0), is_partial && old.1))
        .or_insert((cost, is_partial));
}

/// Mozcの形式：読み、左ID、右ID、コスト、表記。6列目がある行は誤記の訂正用なので除く。
fn read_mozc(paths: &[PathBuf]) -> Result<Words> {
    let mut words = Words::new();
    let mut known = KNOWN.map(|_| false);
    for path in paths {
        let file = File::open(path).with_context(|| format!("{}", path.display()))?;
        for line in BufReader::new(file).lines() {
            let line = line?;
            let columns: Vec<&str> = line.split('\t').collect();
            if let [reading, _, id, cost, surface] = columns[..] {
                let id = id.parse()?;
                for (found, (word, kind)) in known.iter_mut().zip(KNOWN) {
                    *found |= surface == word && kind_of(id) == kind;
                }
                let is_partial = is_partial(id, surface);
                add(&mut words, reading, surface, cost.parse()?, is_partial);
            }
        }
    }
    ensure!(
        known == KNOWN.map(|_| true),
        "品詞の番号が、想定したMozcの版と違います"
    );
    Ok(words)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Verb,
    Adjective,
    Other,
}

/// 番号の並びが想定どおりかを確かめる語。
const KNOWN: [(&str, Kind); 5] = [
    ("書く", Kind::Verb),
    ("食べる", Kind::Verb),
    ("美しい", Kind::Adjective),
    ("チーズ", Kind::Other),
    ("東京", Kind::Other),
];

/// Mozcの品詞の番号（右ID）から、活用する語かを調べる。番号は辞書の版で変わる。
fn kind_of(id: u32) -> Kind {
    match id {
        577..=1840 => Kind::Verb,
        2391..=2485 | 2550..=2570 => Kind::Adjective,
        _ => Kind::Other,
    }
}

/// 「書か」や「よろしけれ」のような、続きがないと使えない形か。
fn is_partial(id: u32, surface: &str) -> bool {
    let Some(last) = surface.chars().last() else {
        return true;
    };
    match kind_of(id) {
        Kind::Verb => !"うくぐすつぬぶむる".contains(last),
        Kind::Adjective => !"いく".contains(last),
        Kind::Other => surface.chars().count() > 2 && last == 'っ',
    }
}

fn build(words: Words, output: &Path) -> Result<()> {
    let pairs: usize = words.values().map(HashMap::len).sum();
    println!("読み {}、読みと表記の組 {pairs}", words.len());
    let mut words: Vec<_> = words
        .iter()
        .flat_map(|(reading, surfaces)| {
            let words = surfaces.iter();
            words.map(move |(surface, cost)| (reading.as_str(), surface.as_str(), cost.0, cost.1))
        })
        .collect();
    // 費用が同じ表記の順を、作るたびに変えない
    words.sort_unstable();
    save(&Dictionary::build_marked(words)?, output)
}

fn save(dictionary: &Dictionary, output: &Path) -> Result<()> {
    dictionary.save(output)?;
    println!(
        "{:.1}MB",
        std::fs::metadata(output)?.len() as f64 / 1_000_000.0
    );
    Ok(())
}

/// 読み込み時間、検索時間、期待する表記の順位を調べる。
fn check(dict: &Path, words: &Path) -> Result<()> {
    let started = Instant::now();
    let dict = Dictionary::open(dict)?;
    println!("読み込み {:.0}ms", started.elapsed().as_secs_f64() * 1000.0);

    let text = std::fs::read_to_string(words)?;
    let mut groups: Vec<(&str, Vec<Option<usize>>)> = Vec::new();
    let mut missing = Vec::new();
    let mut looked_up = 0.0;
    for line in text.lines().filter(|l| !l.is_empty()) {
        let columns: Vec<&str> = line.split('\t').collect();
        let [group, reading, surface] = columns[..] else {
            bail!("TSVは、分類、読み、表記の3列にしてください");
        };
        let started = Instant::now();
        let hit = dict.exact(reading);
        looked_up += started.elapsed().as_secs_f64() * 1_000_000.0;
        let rank = hit.and_then(|hit| hit.words().position(|c| c.surface == surface));
        if rank.is_none() {
            missing.push(surface);
        }
        match groups.iter_mut().find(|(name, _)| *name == group) {
            Some((_, ranks)) => ranks.push(rank),
            None => groups.push((group, vec![rank])),
        }
    }
    let total: usize = groups.iter().map(|(_, ranks)| ranks.len()).sum();
    println!("検索1回 平均{:.1}µs", looked_up / total.max(1) as f64);
    for (name, ranks) in &groups {
        let within = |n| ranks.iter().flatten().filter(|rank| **rank < n).count();
        println!(
            "{name}: {}語中 収録{} 先頭{} 5位以内{}",
            ranks.len(),
            within(usize::MAX),
            within(1),
            within(5)
        );
    }
    println!("未収録: {}", missing.join("、"));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_lowest_cost_and_skips_unusable_words() {
        let mut words = Words::new();
        add(&mut words, "カンジ", "漢字", 50, false);
        add(&mut words, "かんじ", "漢字", 30, false);
        add(&mut words, "かんじ", "カンジ", 10, false);
        add(&mut words, "abc", "ＡＢＣ", 10, false);
        assert_eq!(words.len(), 1);
        let expected = [("漢字", (30, false)), ("カンジ", (10, false))];
        let expected = expected.map(|(surface, cost)| (surface.to_string(), cost));
        assert_eq!(words["かんじ"], HashMap::from(expected));
    }

    #[test]
    fn unfinished_forms_are_marked() {
        let (verb, adjective, noun) = (700, 2400, 1851);
        for (id, surface, expected) in [
            (verb, "書く", false),
            (verb, "書か", true),
            (adjective, "宜しく", false),
            (adjective, "宜しけれ", true),
            (noun, "チーズ", false),
            (noun, "書き方", false),
        ] {
            assert_eq!(is_partial(id, surface), expected, "{surface}");
        }
        // 名詞にもなる形は残す。かなの途中の形は、どこにも使わない
        let mut words = Words::new();
        add(&mut words, "あつかい", "扱い", 10, true);
        add(&mut words, "あつかい", "扱い", 90, false);
        add(&mut words, "あつかい", "あつかい", 5, true);
        let expected = HashMap::from([("扱い".to_string(), (10, false))]);
        assert_eq!(words["あつかい"], expected);
    }

    #[test]
    fn mozc_dictionary_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("dictionary00.txt");
        let lines = "かく\t1\t650\t9\t書く\nたべる\t1\t650\t9\t食べる\nうつくしい\t1\t2400\t9\t美しい\nちーず\t1\t1851\t9\tチーズ\nとうきょう\t1\t1924\t9\t東京\nかんじ\t1\t1\t90\t幹事\nかんじ\t1\t1\t20\t漢字\nかんじ\t1\t1\t1\t誤\tSPELLING_CORRECTION\n";
        std::fs::write(&source, lines).unwrap();
        let output = dir.path().join("out.dict");
        build(read_mozc(&[source]).unwrap(), &output).unwrap();
        let dict = Dictionary::open(&output).unwrap();
        let hit = dict.exact("かんじ").unwrap();
        let surfaces: Vec<_> = hit.words().map(|word| word.surface).collect();
        assert_eq!(surfaces, ["漢字", "幹事"]);
    }
}

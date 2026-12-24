//! 公開されている辞書データから、osakarukanが読める辞書を作る。

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter};
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use karukan_engine::dict::parse_sudachi_csvs;
use karukan_engine::{Dictionary, hiragana_to_katakana, katakana_to_hiragana};

const USAGE: &str = "使い方:
  osakarukan-dict mozc <出力> <dictionary00.txt ...>
  osakarukan-dict sudachi <出力> <small_lex.csv ...>
  osakarukan-dict check <辞書> <読みと表記のTSV>";

/// 読み（ひらがな） → 表記 → コスト（小さいほど優先）
type Words = HashMap<String, HashMap<String, i32>>;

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
                    add(&mut words, &reading, &surface, cost);
                }
            }
            build(words, target)
        }
        Some("check") => check(target, &inputs[0]),
        _ => bail!("{USAGE}"),
    }
}

/// 読みがかなだけの語を加える。かなのままの表記は、変換側が必ず候補に出すので省く。
fn add(words: &mut Words, reading: &str, surface: &str, cost: i32) {
    let reading = katakana_to_hiragana(reading);
    let is_kana = |c| matches!(c, 'ぁ'..='ゖ' | 'ー');
    if reading.is_empty()
        || !reading.chars().all(is_kana)
        || surface == reading
        || surface == hiragana_to_katakana(&reading)
    {
        return;
    }
    words
        .entry(reading)
        .or_default()
        .entry(surface.to_string())
        .and_modify(|old| *old = cost.min(*old))
        .or_insert(cost);
}

/// Mozcの形式：読み、左ID、右ID、コスト、表記。6列目がある行は誤記の訂正用なので除く。
fn read_mozc(paths: &[PathBuf]) -> Result<Words> {
    let mut words = Words::new();
    for path in paths {
        let file = File::open(path).with_context(|| format!("{}", path.display()))?;
        for line in BufReader::new(file).lines() {
            let line = line?;
            let columns: Vec<&str> = line.split('\t').collect();
            if let [reading, _, _, cost, surface] = columns[..] {
                add(&mut words, reading, surface, cost.parse()?);
            }
        }
    }
    Ok(words)
}

fn build(words: Words, output: &Path) -> Result<()> {
    let pairs: usize = words.values().map(HashMap::len).sum();
    println!("読み {}、読みと表記の組 {pairs}", words.len());
    let entries: Vec<_> = words
        .into_iter()
        .map(|(reading, surfaces)| {
            let mut surfaces: Vec<_> = surfaces.into_iter().collect();
            surfaces.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            let candidates: Vec<_> = surfaces
                .into_iter()
                .map(|(surface, score)| serde_json::json!({"surface": surface, "score": score}))
                .collect();
            serde_json::json!({"reading": reading, "candidates": candidates})
        })
        .collect();
    let json = output.with_extension("tmp.json");
    serde_json::to_writer(BufWriter::new(File::create(&json)?), &entries)?;
    let built = Dictionary::build_from_json(&json).and_then(|dict| dict.save(output));
    std::fs::remove_file(&json)?;
    built?;
    println!(
        "{:.1}MB",
        std::fs::metadata(output)?.len() as f64 / 1_000_000.0
    );
    Ok(())
}

/// 読み込み時間、検索時間、期待する表記の順位を調べる。
fn check(dict: &Path, words: &Path) -> Result<()> {
    let started = Instant::now();
    let dict = Dictionary::load(dict)?;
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
        let hit = dict.exact_match_search(reading);
        looked_up += started.elapsed().as_secs_f64() * 1_000_000.0;
        let rank = hit.and_then(|hit| hit.candidates.iter().position(|c| c.surface == surface));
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
        add(&mut words, "カンジ", "漢字", 50);
        add(&mut words, "かんじ", "漢字", 30);
        add(&mut words, "かんじ", "カンジ", 10);
        add(&mut words, "abc", "ＡＢＣ", 10);
        assert_eq!(words.len(), 1);
        assert_eq!(words["かんじ"], HashMap::from([("漢字".to_string(), 30)]));
    }

    #[test]
    fn mozc_dictionary_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("dictionary00.txt");
        let lines = "かんじ\t1\t1\t90\t幹事\nかんじ\t1\t1\t20\t漢字\nかんじ\t1\t1\t1\t誤\tSPELLING_CORRECTION\n";
        std::fs::write(&source, lines).unwrap();
        let output = dir.path().join("out.dict");
        build(read_mozc(&[source]).unwrap(), &output).unwrap();
        let dict = Dictionary::load(&output).unwrap();
        let hit = dict.exact_match_search("かんじ").unwrap();
        let surfaces: Vec<_> = hit.candidates.iter().map(|c| c.surface.as_str()).collect();
        assert_eq!(surfaces, ["漢字", "幹事"]);
    }
}

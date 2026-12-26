//! 端末ごとに書き出した記録をまとめ、調整ファイルの案を作る。
//!
//! 案は、確かめて直してから使う。取り入れない行も、`#`を付けて理由と一緒に残す。

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::PathBuf;

use anyhow::{Context, Result};
use osakarukan_core::engine::Engine;
use osakarukan_core::records::{MergedSlip, MergedWord, Records};
use osakarukan_core::revision::Kind;
use osakarukan_core::tuning::{HEADER, Tuning};

/// 1台だけの語は、この回数に達したら取り入れる。
const MIN_COUNT: u32 = 3;

/// 同じキーの取り違えは、直前のキーごとには少なくても、合わせてこの回数に達したら取り入れる。
const MIN_PAIR: u32 = 5;

pub fn run(engine: &Engine, files: &[PathBuf], out: &PathBuf) -> Result<()> {
    let mut records = Records::default();
    for file in files {
        let text = std::fs::read_to_string(file)
            .with_context(|| format!("{}を読めません", file.display()))?;
        records
            .add(&text)
            .with_context(|| file.display().to_string())?;
    }
    let (mut text, mut used) = (format!("{HEADER}\n"), [0, 0]);
    writeln!(
        text,
        "# {}個のファイルから作った案。行の初めに「# 」を付けると使わず、外すと使う\n",
        files.len()
    )?;
    let words = records.words();
    for word in &words {
        let rank = rank(engine, word)?;
        let refused = refuse_word(word, rank);
        used[0] += usize::from(refused.is_none());
        let now = rank.map_or("候補にない".into(), |rank| {
            format!("今は{}番目", rank + 1)
        });
        let note = format!("{}台、{}回、{now}", word.devices, word.count);
        let line = format!("word\t{}\t{}", word.reading, word.surface);
        write_line(&mut text, &line, &note, refused)?;
    }
    let slips = records.slips();
    let mut pairs: HashMap<(&str, &str), u32> = HashMap::new();
    for MergedSlip { slip, count, .. } in &slips {
        *pairs.entry((&slip.typed, &slip.meant)).or_default() += count;
    }
    for slip in &slips {
        let pair = pairs[&(slip.slip.typed.as_str(), slip.slip.meant.as_str())];
        let refused = refuse_slip(slip, pair);
        used[1] += usize::from(refused.is_none());
        let note = format!(
            "{}台、{}回（直前のキーを問わず{pair}回）",
            slip.devices, slip.count
        );
        let keys = &slip.slip;
        let line = format!("slip\t{}\t{}\t{}", keys.previous, keys.typed, keys.meant);
        write_line(&mut text, &line, &note, refused)?;
    }
    Tuning::parse(&text).context("作った案を読めません")?;
    std::fs::write(out, text).with_context(|| format!("{}に書けません", out.display()))?;
    println!("語：{}件のうち{}件を取り入れる案", words.len(), used[0]);
    println!(
        "打ち間違い：{}件のうち{}件を取り入れる案",
        slips.len(),
        used[1]
    );
    println!("{}を確かめて、直してから使ってください", out.display());
    Ok(())
}

fn write_line(text: &mut String, line: &str, note: &str, refused: Option<&str>) -> Result<()> {
    match refused {
        None => writeln!(text, "# {note}\n{line}")?,
        Some(reason) => writeln!(text, "# {note}。{reason}\n# {line}")?,
    }
    Ok(())
}

/// 学習なしで変換したときの、候補の中の順番。
fn rank(engine: &Engine, word: &MergedWord) -> Result<Option<usize>> {
    let mut segments = engine.convert(&word.reading, "")?;
    let whole: String = segments.iter().map(|s| s.surface.as_str()).collect();
    if whole == word.surface {
        return Ok(Some(0));
    }
    let length = word.reading.chars().count();
    if segments.len() > 1 && !engine.resize(&mut segments, 0, length, "")? {
        return Ok(None);
    }
    let candidates = engine.candidates(&segments, 0, "")?;
    let found = candidates.iter().position(|c| c.surface == word.surface);
    // 1つの文節にまとめると先頭でも、そのまま変換したときは違うので、2番目とみなす
    Ok(found.map(|rank| rank.max(1)))
}

fn refuse_word(word: &MergedWord, rank: Option<usize>) -> Option<&'static str> {
    if word.disabled {
        Some("無効にした端末がある")
    } else if rank == Some(0) {
        Some("今も最初に出る")
    } else if word.devices < 2 && word.count < MIN_COUNT {
        Some("回数が少ない")
    } else {
        None
    }
}

fn refuse_slip(slip: &MergedSlip, pair: u32) -> Option<&'static str> {
    let is_letter = |key: &str| key.len() == 1 && key != "-";
    let is_replaced = matches!(slip.slip.kind(), Kind::Beside | Kind::Far);
    if !is_replaced || !is_letter(&slip.slip.typed) || !is_letter(&slip.slip.meant) {
        Some("1つのキーの取り違えではないので、まだ使えない")
    } else if !slip.is_likely && pair < MIN_PAIR {
        Some("回数が少ないか、直し方が決まっていない")
    } else {
        None
    }
}

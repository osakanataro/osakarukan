//! ファイルのまま読む辞書が、メモリーに展開するkarukanの辞書と同じ結果を返すか。
//!
//! 同じ辞書データから作った2つのファイルを、環境変数`OSAKARUKAN_DICT`（今の形式）と
//! `OSAKARUKAN_OLD_DICT`（karukanの形式）で指定し、`--ignored`で動かす。

use std::path::PathBuf;
use std::time::{Duration, Instant};

use osakarukan_core::dictionary::Dictionary;

fn variable(name: &str) -> PathBuf {
    let value = std::env::var_os(name);
    value.unwrap_or_else(|| panic!("{name}がありません")).into()
}

fn timed<T>(total: &mut Vec<Duration>, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    total.push(started.elapsed());
    result
}

fn report(name: &str, mut old: Vec<Duration>, mut new: Vec<Duration>) {
    let summary = |times: &mut Vec<Duration>| {
        times.sort();
        let at = |rate: usize| times[(times.len() - 1) * rate / 100];
        format!("中央値{:?} 99%{:?} 最長{:?}", at(50), at(99), at(100))
    };
    println!(
        "{name}\n  前 {}\n  今 {}",
        summary(&mut old),
        summary(&mut new)
    );
}

#[test]
#[ignore = "本物の辞書が必要"]
fn every_search_gives_the_same_result() {
    let old = karukan_engine::Dictionary::load(variable("OSAKARUKAN_OLD_DICT")).unwrap();
    let started = Instant::now();
    let new = Dictionary::open(&variable("OSAKARUKAN_DICT")).unwrap();
    println!("開く時間 {:?}", started.elapsed());

    // すべての読み。費用と並び順も比べる
    let mut readings = Vec::new();
    let mut times = (Vec::new(), Vec::new());
    for entry in new.entries() {
        let a = timed(&mut times.0, || old.exact_match_search(entry.reading)).unwrap();
        let b = timed(&mut times.1, || new.exact(entry.reading)).unwrap();
        let a = a.candidates.iter().map(|c| (c.surface.as_str(), c.score));
        assert!(
            a.eq(b.words().map(|w| (w.surface, w.cost))),
            "{}",
            entry.reading
        );
        readings.push(entry.reading);
    }
    let mut dump = Vec::new();
    assert_eq!(old.dump_all(&mut dump).unwrap(), readings.len());
    println!("読み {}", readings.len());
    report("完全一致", times.0, times.1);

    // 文の区切り：読みを2つつないだものの先頭
    let mut times = (Vec::new(), Vec::new());
    for index in (0..readings.len()).step_by(7) {
        let text = format!(
            "{}{}",
            readings[index],
            readings[index * 31 % readings.len()]
        );
        let a = timed(&mut times.0, || old.common_prefix_search(&text));
        let b = timed(&mut times.1, || new.prefixes_of(&text));
        assert!(
            a.iter()
                .map(|hit| hit.reading)
                .eq(b.iter().map(|entry| entry.reading)),
            "{text}"
        );
    }
    report("先頭の一致", times.0, times.1);

    // 予測：読みの先頭2～4文字と、入力途中のローマ字
    let expansions = ["か", "き", "きゃ", "きゅ", "く", "け", "こ"].map(String::from);
    let mut times = (Vec::new(), Vec::new());
    for index in (0..readings.len()).step_by(401) {
        for length in 2..=4 {
            let text: String = readings[index].chars().take(length).collect();
            let a = timed(&mut times.0, || old.predictive_search(&text, 18));
            let b = timed(&mut times.1, || new.complete(&text, &[], 18));
            let same = |a: &[karukan_engine::dict::PredictiveMatch], b: &[_]| {
                let a = a.iter().map(|m| (m.reading, m.candidate.surface.as_str()));
                a.eq(b
                    .iter()
                    .map(|c: &osakarukan_core::dictionary::Completion| (c.reading, c.surface)))
            };
            assert!(same(&a, &b), "{text}");
            let a = old.predictive_search_expanded(&text, &expansions, 18);
            assert!(same(&a, &new.complete(&text, &expansions, 18)), "{text}");
        }
    }
    report("予測", times.0, times.1);
}

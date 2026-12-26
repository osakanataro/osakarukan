//! 記号の候補。「ほし」から「★」、「やじるし」から「→」を出す。
//!
//! 表はkarukan-engineにある、Mozcの記号の表を使う。

use karukan_engine::rewriter::{Rewriter, SymbolRewriter};

use crate::{Candidate, Source};

/// よく使う記号。漢字を探す妨げにならない数だけ、この順に前のほうに出す。
const USUAL: &[&str] = &[
    "★", "☆", "○", "●", "◎", "■", "□", "◆", "◇", "▲", "△", "▼", "▽", "→", "←", "↑", "↓", "⇒", "⇔",
    "※", "〒", "♪", "♥", "♡", "♂", "♀", "℃", "°", "×", "÷", "±", "≠", "≦", "≧", "∞", "√", "「」",
    "『』", "【】", "（）", "＆", "＠", "＃", "％", "＋", "−", "＝", "＊", "〜",
];

/// 前のほうに出す数。
const FRONT: usize = 5;

/// `word`から出せる記号に`tail`を付けて、`found`に加える。
///
/// よく使う記号はLLMの候補の後に、ほかは最後に置く。
pub(crate) fn add(word: &str, tail: &str, found: Vec<Candidate>) -> Vec<Candidate> {
    let symbols = SymbolRewriter::new().rewrite(word);
    let candidates = |surfaces: Vec<String>| {
        surfaces.into_iter().map(|surface| Candidate {
            surface: surface + tail,
            source: Source::Dictionary,
        })
    };
    let (mut usual, mut others) = (Vec::new(), Vec::new());
    for (surface, _) in symbols {
        match USUAL.iter().position(|known| *known == surface) {
            Some(at) => usual.push((at, surface)),
            None => others.push(surface),
        }
    }
    usual.sort();
    let mut usual: Vec<String> = usual.into_iter().map(|(_, surface)| surface).collect();
    let rest = usual.split_off(usual.len().min(FRONT));

    let is_from_table = |c: &Candidate| matches!(c.source, Source::Dictionary | Source::Kana);
    // 先頭は今の表記なので、必ず残す
    let after = found.iter().skip(1).position(is_from_table);
    let at = after.map_or(found.len(), |at| at + 1);
    let mut words = found.into_iter();
    let before: Vec<Candidate> = words.by_ref().take(at).collect();
    let ordered = before
        .into_iter()
        .chain(candidates(usual))
        .chain(words)
        .chain(candidates(rest))
        .chain(candidates(others));
    let mut out: Vec<Candidate> = Vec::new();
    for candidate in ordered {
        if !out.iter().any(|c| c.surface == candidate.surface) {
            out.push(candidate);
        }
    }
    out
}

/// かなの語から選んだ記号か。
///
/// 覚えると、文の中の「星を見る」まで「★を見る」になるので、学習しない。
pub(crate) fn is_symbol_for_word(reading: &str, surface: &str) -> bool {
    let has_letter = |text: &str| text.chars().any(char::is_alphanumeric);
    has_letter(reading) && !has_letter(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(word: &str, tail: &str, llm: &[&str], dictionary: &[&str]) -> Vec<String> {
        let make = |source| {
            move |s: &&str| Candidate {
                surface: s.to_string(),
                source,
            }
        };
        let found = llm.iter().map(make(Source::Llm));
        let found = found.chain(dictionary.iter().map(make(Source::Dictionary)));
        let found = add(word, tail, found.collect());
        found.into_iter().map(|c| c.surface).collect()
    }

    #[test]
    fn usual_symbols_follow_the_words_from_the_model() {
        let found = surfaces("ほし", "", &["星", "干し"], &["欲し"]);
        assert_eq!(found[..5], ["星", "干し", "★", "☆", "※"]);
        assert!(found.iter().position(|s| s == "欲し") < found.iter().position(|s| s == "✡"));
        let found = surfaces("やじるし", "を", &["矢印を"], &[]);
        assert_eq!(found[..5], ["矢印を", "→を", "←を", "↑を", "↓を"]);
        assert_eq!(surfaces("おんぷ", "", &["音符"], &[])[1], "♪");
    }

    #[test]
    fn words_without_symbols_are_unchanged() {
        assert_eq!(
            surfaces("かんじ", "", &["漢字"], &["感じ"]),
            ["漢字", "感じ"]
        );
    }

    #[test]
    fn marks_offer_their_relatives() {
        let found = surfaces("「", "", &["「"], &[]);
        assert!(found.contains(&"『".to_string()) && found[0] == "「");
    }

    #[test]
    fn only_symbols_chosen_for_words_are_not_learned() {
        assert!(is_symbol_for_word("ほし", "★"));
        assert!(!is_symbol_for_word("ほし", "星"));
        assert!(!is_symbol_for_word("。。。", "…"));
        assert!(!is_symbol_for_word("よろしく", "よろしく！"));
    }
}

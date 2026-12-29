//! OSに依存しない変換エンジン。
//!
//! 入力した文字はログに書かない。エラーにも読みや変換結果を含めない。

use std::path::Path;
use std::time::Instant;

use anyhow::{Context, Result};
use karukan_engine::{KanaKanjiConverter, ModelSource, hiragana_to_katakana};

use crate::dictionary::Dictionary;
use crate::llm::Llm;

pub use karukan_engine::RomajiConverter;

mod align;
pub mod dictionary;
pub mod engine;
pub mod file;
pub mod input;
pub mod keymap;
pub mod learning;
mod llm;
pub mod predict;
pub mod protect;
mod reading;
pub mod records;
pub mod revision;
pub mod sentence;
pub mod settings;
mod symbol;
pub mod touch;
pub mod tuning;
pub mod user_dictionary;

/// LLMの探索数の初期値。応答時間を優先し、足りない候補は辞書で補う。
pub const DEFAULT_BEAM: usize = 3;

/// 候補の出どころ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// 学習した語。画面では印を付け、無効化できるようにする。
    Learned,
    /// 利用者が登録した語。
    User,
    Llm,
    Dictionary,
    Kana,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub surface: String,
    pub source: Source,
}

/// LLMと辞書のほかに候補に加える表記。どちらも優先する順に並べる。
#[derive(Debug, Default, Clone)]
pub struct Extra {
    pub learned: Vec<String>,
    pub user: Vec<String>,
}

/// 読み込んだ変換モデル。読み込みには時間がかかるので、変換とは別のスレッドで行える。
pub struct Model(Box<dyn Llm>);

impl Model {
    /// `threads`は推論に使うスレッド数。`tokenizer.json`が同じフォルダーに必要。
    pub fn load(path: &Path, threads: u32) -> Result<Self> {
        let mut model = open_model(path)?;
        model.set_threads(threads);
        Ok(Self(model))
    }
}

/// かな漢字変換。LLMは必須、辞書は任意。
pub struct Converter {
    model: Box<dyn Llm>,
    dict: Option<Dictionary>,
    beam: usize,
}

impl Converter {
    /// PC内のモデルを読み込む。`tokenizer.json`が同じフォルダーに必要。
    pub fn load(model: &Path, dict: Option<&Path>) -> Result<Self> {
        let model = open_model(model)?;
        let dict = dict
            .map(|path| Dictionary::open(path).context("辞書を読み込めません"))
            .transpose()?;
        Ok(Self {
            model,
            dict,
            beam: DEFAULT_BEAM,
        })
    }

    /// 辞書はそのままで、モデルだけを替える。
    pub(crate) fn set_model(&mut self, model: Model) {
        self.model = model.0;
    }

    pub fn set_beam(&mut self, beam: usize) {
        self.beam = beam.max(1);
    }

    /// 推論に使うスレッド数。0はllama.cppの初期値。
    pub fn set_threads(&mut self, threads: u32) {
        self.model.set_threads(threads);
    }

    /// LLMの最善の1件。打鍵のたびに呼ぶと前回の計算を使い回すので速い。
    /// `deadline`に間に合わなければ`None`。
    pub fn best(
        &self,
        reading: &str,
        context: &str,
        deadline: Option<Instant>,
    ) -> Result<Option<String>> {
        if reading.is_empty() {
            return Ok(None);
        }
        let found = self.model.convert(reading, end_of(context), 1, deadline)?;
        Ok(found.and_then(|found| found.into_iter().next()))
    }

    /// 候補の一覧。`shown`は表示済みの先頭候補で、そのまま先頭に保つ。
    /// `deadline`に間に合わなければ、LLMの候補は入らない。
    pub fn candidates(
        &self,
        reading: &str,
        context: &str,
        shown: Option<&str>,
        extra: &Extra,
        dictionary: &[String],
        deadline: Option<Instant>,
    ) -> Result<Vec<Candidate>> {
        if reading.is_empty() {
            return Ok(Vec::new());
        }
        let mut llm = Vec::new();
        if reading.chars().count() <= MAX_READING {
            let found = self
                .model
                .convert(reading, end_of(context), self.beam, deadline)?;
            llm = found.unwrap_or_default();
        }
        llm.retain(|surface| !adds_brackets(reading, surface));
        Ok(merge(reading, shown, extra, &llm, dictionary))
    }

    pub(crate) fn system_dictionary(&self) -> Option<&Dictionary> {
        self.dict.as_ref()
    }
}

fn open_model(path: &Path) -> Result<Box<dyn Llm>> {
    let source = ModelSource::Path(path.to_path_buf());
    let model =
        KanaKanjiConverter::from_source(&source, "local").context("モデルを読み込めません")?;
    Ok(Box::new(model))
}

/// LLMに一度に渡す読みの長さ。これより長いと、途中や終わりが抜けやすい。
pub(crate) const MAX_READING: usize = 60;

/// LLMに渡す、左の文脈の長さ。
const MAX_CONTEXT: usize = 60;

/// 文脈のうち、LLMに渡す終わりの部分。
fn end_of(context: &str) -> &str {
    let start = context.char_indices().rev().nth(MAX_CONTEXT - 1);
    start.map_or(context, |(at, _)| &context[at..])
}

/// 「連絡(れんらく)」のように、入力にない括弧をLLMが付け足したか。
fn adds_brackets(reading: &str, surface: &str) -> bool {
    let has = |text: &str| text.contains(['(', '（']);
    has(surface) && !has(reading)
}

/// 表示済みの候補、学習、ユーザー辞書、LLM、辞書、ひらがな、カタカナの順に、重複を除いて並べる。
fn merge(
    reading: &str,
    shown: Option<&str>,
    extra: &Extra,
    llm: &[String],
    dict: &[String],
) -> Vec<Candidate> {
    let katakana = hiragana_to_katakana(reading);
    let shown = shown.map(|s| {
        let source = if extra.learned.iter().any(|l| l == s) {
            Source::Learned
        } else if extra.user.iter().any(|u| u == s) {
            Source::User
        } else {
            Source::Llm
        };
        (s, source)
    });
    let ordered = shown
        .into_iter()
        .chain(extra.learned.iter().map(|s| (s.as_str(), Source::Learned)))
        .chain(extra.user.iter().map(|s| (s.as_str(), Source::User)))
        .chain(llm.iter().map(|s| (s.as_str(), Source::Llm)))
        .chain(dict.iter().map(|s| (s.as_str(), Source::Dictionary)))
        .chain([(reading, Source::Kana), (katakana.as_str(), Source::Kana)]);

    let mut out: Vec<Candidate> = Vec::new();
    for (surface, source) in ordered {
        if !surface.is_empty() && !out.iter().any(|c| c.surface == surface) {
            out.push(Candidate {
                surface: surface.to_string(),
                source,
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surfaces(found: &[Candidate]) -> Vec<&str> {
        found.iter().map(|c| c.surface.as_str()).collect()
    }

    fn owned(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn shown_best_stays_first() {
        let found = merge(
            "かんじ",
            Some("漢字"),
            &Extra::default(),
            &owned(&["感じ", "漢字"]),
            &[],
        );
        assert_eq!(surfaces(&found), ["漢字", "感じ", "かんじ", "カンジ"]);
    }

    #[test]
    fn dictionary_fills_after_llm_without_duplicates() {
        let found = merge(
            "かんじ",
            None,
            &Extra::default(),
            &owned(&["漢字"]),
            &owned(&["漢字", "幹事"]),
        );
        assert_eq!(surfaces(&found), ["漢字", "幹事", "かんじ", "カンジ"]);
        assert_eq!(found[1].source, Source::Dictionary);
    }

    #[test]
    fn kana_is_always_offered_once() {
        let found = merge("あ", Some("あ"), &Extra::default(), &[], &[]);
        assert_eq!(surfaces(&found), ["あ", "ア"]);
    }

    #[test]
    fn learned_words_lead_and_are_marked() {
        let learned = Extra {
            learned: owned(&["幹事"]),
            user: owned(&["莞爾", "幹事"]),
        };
        let llm = owned(&["漢字", "幹事"]);
        let found = merge("かんじ", None, &learned, &llm, &[]);
        assert_eq!(
            surfaces(&found),
            ["幹事", "莞爾", "漢字", "かんじ", "カンジ"]
        );
        assert_eq!(found[0].source, Source::Learned);
        // 表示済みの候補が学習した語なら、その印も付ける
        let found = merge("かんじ", Some("幹事"), &learned, &llm, &[]);
        assert_eq!(found[0].source, Source::Learned);
        assert_eq!(found[1].source, Source::User);
        assert_eq!(found[2].source, Source::Llm);
    }

    #[test]
    fn brackets_are_kept_only_when_typed() {
        assert!(adds_brackets("れんらく", "連絡(れんらく)"));
        assert!(!adds_brackets("（れんらく）", "（連絡）"));
        assert!(!adds_brackets("れんらく", "連絡"));
    }

    #[test]
    fn only_the_end_of_a_long_context_is_used() {
        assert_eq!(end_of(""), "");
        assert_eq!(end_of("短い"), "短い");
        let just = "あ".repeat(MAX_CONTEXT);
        assert_eq!(end_of(&just), just);
        assert_eq!(end_of(&format!("漢{just}")), just);
    }

    #[test]
    fn missing_model_is_an_error() {
        assert!(Converter::load(Path::new("no-such-model.gguf"), None).is_err());
    }
}

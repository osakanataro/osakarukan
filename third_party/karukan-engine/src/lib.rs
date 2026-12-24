pub mod dict;
pub mod kana;
pub mod kanji;
pub mod rewriter;
pub mod romaji;
pub mod width;

/// The upstream karukan version and commit this copy was taken from.
pub const VERSION: &str = "0.1.0+g9e98d96";

pub use dict::{Candidate as DictCandidate, DictEntry, Dictionary, LookupResult, PredictiveMatch};
pub use kana::{
    contains_kana, hiragana_to_katakana, is_pure_full_katakana, is_pure_hiragana,
    katakana_to_hiragana, normalize_nfkc,
};
pub use kanji::{KanaKanjiConverter, ModelSource};
pub use rewriter::{
    AlphabetRewriter, DateConfig, DatePhrase, DateRewriter, EmojiRewriter,
    HalfWidthKatakanaRewriter, RewriteOutput, Rewriter, RewriterChain, SingleKanjiRewriter,
    SymbolRewriter, description as symbol_description, single_kanji_description,
};
pub use romaji::{
    BracketStyle, ChainTable, Converted, PunctuationStyle, RomajiConverter, SlashStyle, SymbolStyle,
};
pub use width::{Width, WidthRules};

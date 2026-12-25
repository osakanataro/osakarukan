//! かな漢字変換をするLLM。テストで差し替えられるように、必要な機能だけを切り出す。

use std::time::Instant;

use anyhow::Result;
use karukan_engine::KanaKanjiConverter;
use karukan_engine::kanji::KanjiError;

pub(crate) trait Llm: Send {
    /// よい順に`count`件まで返す。`deadline`に間に合わなければ`None`。
    fn convert(
        &self,
        reading: &str,
        context: &str,
        count: usize,
        deadline: Option<Instant>,
    ) -> Result<Option<Vec<String>>>;

    fn set_threads(&mut self, threads: u32);
}

impl Llm for KanaKanjiConverter {
    fn convert(
        &self,
        reading: &str,
        context: &str,
        count: usize,
        deadline: Option<Instant>,
    ) -> Result<Option<Vec<String>>> {
        match self.convert_within(reading, context, count, deadline) {
            Ok(found) => Ok(Some(found)),
            Err(KanjiError::Timeout) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set_threads(&mut self, threads: u32) {
        self.set_n_threads(threads);
    }
}

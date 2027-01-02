//! 変換、学習、ユーザー辞書、予測をまとめた、OSごとの層から使う窓口。

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use anyhow::Result;
use karukan_engine::RomajiConverter;

use crate::dictionary::Dictionary;
use crate::learning::{Clause, Learning, Lesson};
use crate::predict::{self, Prediction, Words};
use crate::revision::Slip;
use crate::sentence::{self, Segment, Sentences};
use crate::touch::{self, Near};
use crate::tuning::{Slips, Tuning};
use crate::user_dictionary::UserDictionary;
use crate::{Candidate, Converter, MAX_READING, Model, Source, reading};

/// キーの合間の変換を、一度に続ける時間。この間に来たキーは待たされる。
const SLICE: Duration = Duration::from_millis(100);
/// 終わらない変換を、続きから進める回数。CPUが重いときに、進まないまま使い続けない。
const SLICES: usize = 20;
/// キーの合間の変換が、決めた時間からこれだけ遅れたら、CPUが重いと考える。推論の1回は途中で止められない。
const TOO_LATE: Duration = Duration::from_millis(400);
/// CPUが重いときに、キーの合間の変換を休む時間。
const REST: Duration = Duration::from_secs(2);

/// 少しずつ進めている、キーの合間の変換。
#[derive(Default)]
struct Sliced {
    key: (String, String),
    tries: usize,
    /// 変換を何度か呼ぶ文の、済んだ分。
    done: Vec<Part>,
}

/// キーの合間の変換を、少し進めた結果。
pub(crate) enum Progress<T> {
    Done(T),
    /// 続きがある。同じことをもう一度頼むと、続きから進む。
    More,
    GaveUp,
}

/// 長い読みを分けて変換した1つ分。
struct Part {
    reading: String,
    context: String,
    surface: String,
}

pub struct Engine {
    pub converter: Converter,
    pub learning: Option<Learning>,
    pub user: Option<UserDictionary>,
    /// 英字を打つ間の予測に使う英単語。なければ、その予測を出さない。
    pub english: Option<Dictionary>,
    prediction: bool,
    english_by_touch: bool,
    correction: bool,
    following: bool,
    /// 学習した語とユーザー辞書の語を、候補に使わない。
    hides_own: bool,
    slips: Slips,
    /// 長い読みの、すでに変換した部分。打つたびに、初めから変換し直さないようにする。
    parts: RefCell<Vec<Part>>,
    /// 変換を待つ期限。過ぎたら、LLMを使わずに辞書とかなで済ませる。
    deadline: Cell<Option<Instant>>,
    /// 期限に間に合わなかった変換があった。
    late: Cell<bool>,
    sliced: RefCell<Sliced>,
    is_slicing: Cell<bool>,
    /// この時刻まで、キーの合間の変換を休む。
    rest: Cell<Option<Instant>>,
}

impl Engine {
    /// 予測変換は、初期状態でオン。
    pub fn new(converter: Converter) -> Self {
        Self {
            converter,
            learning: None,
            user: None,
            english: None,
            prediction: true,
            english_by_touch: true,
            correction: false,
            following: false,
            hides_own: false,
            slips: Slips::default(),
            parts: RefCell::default(),
            deadline: Cell::default(),
            late: Cell::default(),
            sliced: RefCell::default(),
            is_slicing: Cell::default(),
            rest: Cell::default(),
        }
    }

    /// これから処理する依頼で、変換を待つ時間の上限を決める。初期状態では、終わるまで待つ。
    ///
    /// CPUが重いときも、アプリが待つのをやめる前に返事をするため。
    pub fn limit(&self, time: Option<Duration>) {
        self.deadline.set(time.map(|time| Instant::now() + time));
        self.late.set(false);
        self.sliced.borrow_mut().tries = 0;
    }

    fn is_past(&self) -> bool {
        let deadline = self.deadline.get();
        deadline.is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// キーの合間に、`time`の間だけ`run`を行う。変換が間に合わないか、休んでいれば`None`。
    pub(crate) fn within<T>(
        &self,
        time: Duration,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<Option<T>> {
        let begun = Instant::now();
        if self.rest.get().is_some_and(|until| begun < until) {
            return Ok(None);
        }
        let deadline = self.deadline.replace(Some(begun + time));
        let late = self.late.replace(false);
        let result = run();
        if begun.elapsed() > time + TOO_LATE {
            self.rest.set(Some(Instant::now() + REST));
        }
        self.deadline.set(deadline);
        let is_late = self.late.replace(late);
        let done = result?;
        Ok((!is_late).then_some(done))
    }

    /// `reading`の変換を少し進める。終わるまで繰り返し呼ぶ。
    pub(crate) fn advance<T>(
        &self,
        reading: &str,
        context: &str,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<Progress<T>> {
        {
            let mut sliced = self.sliced.borrow_mut();
            if sliced.key.0 != reading || sliced.key.1 != context {
                *sliced = Sliced::default();
                sliced.key = (reading.into(), context.into());
            }
            if sliced.tries >= SLICES {
                sliced.done.clear();
                return Ok(Progress::GaveUp);
            }
            sliced.tries += 1;
        }
        self.is_slicing.set(true);
        let result = self.within(SLICE, run);
        self.is_slicing.set(false);
        Ok(match result? {
            Some(done) => {
                // 入力した文字を、要る間だけ持つ
                *self.sliced.borrow_mut() = Sliced::default();
                Progress::Done(done)
            }
            None => Progress::More,
        })
    }

    /// 変換に使うモデルを替える。読めなければ、今のモデルを使い続ける。
    pub fn set_model(&mut self, model: Model) {
        self.converter.set_model(model);
        self.parts.borrow_mut().clear();
        *self.sliced.borrow_mut() = Sliced::default();
    }

    pub fn is_prediction_enabled(&self) -> bool {
        self.prediction
    }

    pub fn set_prediction_enabled(&mut self, enabled: bool) {
        self.prediction = enabled;
    }

    /// 画面キーボードの「A」で打つ間も、英単語の続きを出すか。初期状態でオン。
    pub fn set_english_by_touch_enabled(&mut self, enabled: bool) {
        self.english_by_touch = enabled;
    }

    pub(crate) fn is_correction_enabled(&self) -> bool {
        self.correction
    }

    /// 物理キーボードでも、隣のキーの打ち間違いを補う。初期状態ではオフ。
    pub fn set_correction_enabled(&mut self, enabled: bool) {
        self.correction = enabled;
    }

    /// 確定した文節のつながりを覚え、次の語の候補を出す。初期状態ではオフ。
    pub fn set_following_enabled(&mut self, enabled: bool) {
        self.following = enabled;
    }

    /// 学習した語とユーザー辞書の語を、候補に使わないようにする。画面がロックされている間など、
    /// 本人ではない人にも見えうるときに使う。記録を止めるのは`Input::set_private`。
    pub fn hide_own_words(&mut self, hides: bool) {
        self.hides_own = hides;
    }

    /// 候補に使ってよい学習。
    fn usable_learning(&self) -> Option<&Learning> {
        self.learning.as_ref().filter(|_| !self.hides_own)
    }

    /// 候補に使ってよいユーザー辞書。
    fn usable_user(&self) -> Option<&UserDictionary> {
        self.user.as_ref().filter(|_| !self.hides_own)
    }

    /// 続けて確定した文節を記録する。`previous`は、その直前に確定した表記。
    pub(crate) fn link(&mut self, previous: Option<&str>, segments: &[Segment]) -> Result<()> {
        let Some(learning) = self.learning.as_mut().filter(|_| self.following) else {
            return Ok(());
        };
        let clauses: Vec<Clause> = segments
            .iter()
            .map(|s| Clause::new(s.reading.as_str(), s.surface.as_str()))
            .collect();
        learning.record_links(previous, &clauses)
    }

    /// `previous`を確定した後に、続けて確定しそうな文節。
    pub(crate) fn following(&self, previous: &str) -> Result<Vec<Clause>> {
        match self.usable_learning() {
            Some(learning) if self.following => {
                learning.following(previous, predict::DEFAULT_LIMIT)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// 調整ファイルの内容を使う。空なら、使わない状態に戻す。
    pub fn set_tuning(&mut self, tuning: &Tuning) {
        self.slips = tuning.slips.clone();
        if let Some(learning) = &mut self.learning {
            learning.set_tuned(tuning.words.clone());
        }
    }

    /// 文を変換し、文節に分けて返す。`context`は入力位置より前の文。
    pub fn convert(&self, reading: &str, context: &str) -> Result<Vec<Segment>> {
        if reading.chars().count() <= MAX_READING {
            // 長い入力は終わっているので、もう持たない
            self.parts.borrow_mut().clear();
        }
        self.sentences(|s| s.convert(reading, context))
    }

    /// LLMの最善の変換。分けて変換する長さちょうどの読みは、結果を覚えて使い回す。
    ///
    /// 期限に間に合わなければ、辞書の語か、読みのまま返す。
    pub(crate) fn best(&self, reading: &str, context: &str) -> Result<String> {
        const KEPT: usize = 32;
        let find = |parts: &[Part]| {
            let mut parts = parts.iter();
            let found = parts.find(|part| part.reading == reading && part.context == context);
            found.map(|part| part.surface.clone())
        };
        let is_part = reading.chars().count() == MAX_READING;
        let mut known = is_part.then(|| find(&self.parts.borrow())).flatten();
        if known.is_none() {
            known = find(&self.sliced.borrow().done);
        }
        if let Some(surface) = known {
            return Ok(surface);
        }
        let mut best = None;
        if !self.is_past() {
            best = self.converter.best(reading, context, self.deadline.get())?;
        }
        if best.is_none() && self.is_past() {
            self.late.set(true);
            let dictionary = self.converter.system_dictionary();
            let hit = dictionary.and_then(|dictionary| dictionary.exact(reading));
            let word = hit.and_then(|hit| hit.words().next().map(|word| word.surface.to_string()));
            return Ok(word.unwrap_or_else(|| reading.to_string()));
        }
        let surface = best.unwrap_or_else(|| reading.to_string());
        let part = || Part {
            reading: reading.into(),
            context: context.into(),
            surface: surface.clone(),
        };
        if is_part {
            let mut parts = self.parts.borrow_mut();
            if parts.len() == KEPT {
                parts.remove(0);
            }
            parts.push(part());
        } else if self.is_slicing.get() {
            self.sliced.borrow_mut().done.push(part());
        }
        Ok(surface)
    }

    /// `index`番目の文節の候補。今の表記が先頭になる。
    pub fn candidates(
        &self,
        segments: &[Segment],
        index: usize,
        context: &str,
    ) -> Result<Vec<Candidate>> {
        let Some(segment) = segments.get(index) else {
            return Ok(Vec::new());
        };
        let (extra, dictionary) = self.sentences(|s| s.extra_for(segment))?;
        let found = self.converter.candidates(
            &segment.reading,
            &left_of(segments, index, context),
            Some(&segment.surface),
            &extra,
            &dictionary,
            self.deadline.get(),
        )?;
        if self.is_past() {
            self.late.set(true);
        }
        Ok(sentence::add_symbols(segment, found))
    }

    /// `index`番目の文節を、選んだ候補にする。
    pub fn choose(&self, segments: &mut [Segment], index: usize, candidate: &Candidate) {
        if let Some(segment) = segments.get_mut(index) {
            let dictionary = self.converter.system_dictionary();
            sentence::choose(segment, &candidate.surface, candidate.source, dictionary);
        }
    }

    /// `index`番目の文節の読みを`length`文字にする。後ろの文節は変換し直す。
    ///
    /// 長さが0か、残りの読みより長ければ何もせず`false`。
    pub fn resize(
        &self,
        segments: &mut Vec<Segment>,
        index: usize,
        length: usize,
        context: &str,
    ) -> Result<bool> {
        let rest: String = segments[index.min(segments.len())..]
            .iter()
            .map(|s| s.reading.as_str())
            .collect();
        if length == 0 || length > rest.chars().count() {
            return Ok(false);
        }
        let split = rest.chars().take(length).map(char::len_utf8).sum();
        let (reading, after) = rest.split_at(split);
        let mut left = left_of(segments, index, context);
        let resized = self.sentences(|s| s.convert_one(reading, &left))?;
        left.push_str(&resized.surface);
        let following = self.convert(after, &left)?;
        segments.truncate(index);
        segments.push(resized);
        segments.extend(following);
        Ok(true)
    }

    pub(crate) fn split(&self, reading: &str, surface: &str) -> Vec<Segment> {
        sentence::split(reading, surface, self.converter.system_dictionary())
    }

    /// 確定済みの文を、表記を変えずに文節に分ける。読みが分からなければ`None`。
    ///
    /// 登録語、学習した語、辞書の順に読みを探す。辞書から求めた読みは、変換すると
    /// 元の表記に戻るものを優先する。
    pub fn recall(&self, text: &str, context: &str) -> Result<Option<Vec<Segment>>> {
        const READINGS: usize = 4;
        if !reading::is_convertible(text) {
            return Ok(None);
        }
        let dictionary = self.converter.system_dictionary();
        let mut known = self.usable_user().and_then(|user| user.reading_of(text));
        if known.is_none()
            && let Some(learning) = self.usable_learning()
        {
            known = learning.reading_of(text)?;
        }
        if known.is_none() {
            let readings = reading::guess(text, dictionary, READINGS);
            if readings.len() > 1 {
                // 長すぎる読みは、LLMでは比べられない
                let is_short = |reading: &&String| reading.chars().count() <= MAX_READING;
                for reading in readings.iter().filter(is_short) {
                    if self
                        .converter
                        .best(reading, context, self.deadline.get())?
                        .as_deref()
                        == Some(text)
                    {
                        known = Some(reading.clone());
                        break;
                    }
                }
            }
            known = known.or_else(|| readings.into_iter().next());
        }
        Ok(known.map(|reading| sentence::split(&reading, text, dictionary)))
    }

    /// 確定した文節のうち、利用者が選んだものを学習する。学習したら、その確定の番号を返す。
    pub fn commit(&mut self, segments: &[Segment], private: bool) -> Result<Option<u64>> {
        self.learn(&sentence::lessons(segments), private)
    }

    /// 確定した文節を学習する。`before`は区切り直す前の文節で、区切り直していなければ空。
    ///
    /// `after`の初めの`done`個は、先に確定して学習を済ませたもの。
    pub(crate) fn commit_resized(
        &mut self,
        before: &[Segment],
        after: &[Segment],
        done: usize,
        private: bool,
    ) -> Result<Option<u64>> {
        let mut lessons = sentence::lessons(&after[done..]);
        for word in sentence::resized_lessons(before, after, done) {
            lessons.retain(|lesson| lesson.word != word);
            lessons.push(Lesson { word, chosen: true });
        }
        self.learn(&lessons, private)
    }

    /// 確定した予測を学習する。学習したら、その確定の番号を返す。
    pub fn commit_prediction(
        &mut self,
        prediction: &Prediction,
        private: bool,
    ) -> Result<Option<u64>> {
        let clause = Clause::new(prediction.reading.as_str(), prediction.surface.as_str());
        self.learn(
            &[Lesson {
                word: clause,
                chosen: true,
            }],
            private,
        )
    }

    /// 英字を打つ間に、続きの候補を出すか。
    pub(crate) fn predicts_english(&self) -> bool {
        self.prediction && self.english.is_some()
    }

    /// 日本語入力をオフにしたまま、画面キーボードで英字を打つ間に、続きの候補を出すか。
    pub(crate) fn predicts_english_by_touch(&self) -> bool {
        self.english_by_touch && self.predicts_english()
    }

    /// 英字で打っている途中の語の続き。
    pub(crate) fn predict_english(&self, typed: &str) -> Result<Vec<Prediction>> {
        match &self.english {
            Some(words) if self.prediction => {
                predict::english(typed, words, self.usable_learning(), predict::DEFAULT_LIMIT)
            }
            _ => Ok(Vec::new()),
        }
    }

    /// 選んだ英単語を学習する。文の初めの大文字などは覚えない。
    pub(crate) fn commit_english(&mut self, word: &str, private: bool) -> Result<Option<u64>> {
        let word = Clause::new(word.to_ascii_lowercase(), word);
        self.learn(&[Lesson { word, chosen: true }], private)
    }

    fn learn(&mut self, lessons: &[Lesson], private: bool) -> Result<Option<u64>> {
        let Some(learning) = &mut self.learning else {
            return Ok(None);
        };
        learning.record_lessons(lessons, private)?;
        Ok(learning.last_commit())
    }

    /// `commit`番目の確定で学習した語を無効にする。その後に別の確定があれば、何もしない。
    pub(crate) fn disable_commit(&mut self, commit: u64) -> Result<()> {
        if let Some(learning) = &mut self.learning
            && learning.last_commit() == Some(commit)
        {
            learning.disable_last()?;
        }
        Ok(())
    }

    /// 打ち直しから分かった打ち間違いを記録する。変換と予測には使わない。
    pub(crate) fn record_slips(&mut self, slips: &[Slip], private: bool) -> Result<()> {
        match &mut self.learning {
            Some(learning) => learning.record_slips(slips, private),
            None => Ok(()),
        }
    }

    /// 学習による候補を無効にする。助詞などを除いて覚えた語も対象。
    pub fn disable(&mut self, segment: &Segment, surface: &str) -> Result<bool> {
        let Some(learning) = &mut self.learning else {
            return Ok(false);
        };
        let mut found = false;
        for form in sentence::learned_forms(segment, surface) {
            found |= learning.set_disabled(&form, true)?;
        }
        Ok(found)
    }

    /// 入力途中の予測。`text`は確定したかな、`expansions`は続くローマ字がなりうるかな。
    ///
    /// オフの間は、検索も含めて何もしない。
    pub fn predict(
        &self,
        text: &str,
        expansions: &[String],
        limit: usize,
    ) -> Result<Vec<Prediction>> {
        if !self.prediction {
            return Ok(Vec::new());
        }
        predict::search(text, expansions, &self.words(), limit)
    }

    /// `reading`が語の途中で、先頭の予測がその続きらしいか。
    ///
    /// 「ありが」の「有賀」のように、めったに使わない語は、語の終わりとみなさない。続きも、
    /// 「わたしの」の「私の夏」のような珍しい語なら使わない。費用は小さいほどよく使う。
    pub(crate) fn is_midway(&self, reading: &str, predictions: &[Prediction]) -> bool {
        const USUAL_WORD: f32 = 5000.0;
        const USUAL_REST: f32 = 4000.0;
        let dictionary = self.converter.system_dictionary();
        let is_usual = |reading: &str, surface: Option<&str>, limit: f32| {
            let entry = dictionary.and_then(|dictionary| dictionary.exact(reading));
            entry.is_some_and(|entry| {
                entry.all_words().any(|word| {
                    let is_same = surface.is_none_or(|surface| surface == word.surface);
                    is_same && !word.is_partial && word.cost < limit
                })
            })
        };
        let is_chosen = |p: &Prediction| matches!(p.source, Source::Learned | Source::User);
        let Some(first) = predictions.first() else {
            return false;
        };
        let is_rest = first.reading != reading && first.reading.starts_with(reading);
        let is_word = predictions
            .iter()
            .any(|p| p.reading == reading && is_chosen(p));
        is_rest
            && !is_word
            && !is_usual(reading, None, USUAL_WORD)
            && (is_chosen(first) || is_usual(&first.reading, Some(&first.surface), USUAL_REST))
    }

    fn words(&self) -> Words<'_> {
        Words {
            learning: self.usable_learning(),
            user: self.usable_user(),
            dictionary: self.converter.system_dictionary(),
        }
    }

    /// 画面キーボードで隣のキーを押したと考えたときの語。`complete`なら続きも補う。
    pub(crate) fn corrections(
        &self,
        romaji: &RomajiConverter,
        keys: &[(char, Near)],
        complete: bool,
    ) -> Result<Vec<Prediction>> {
        let mut keys = keys.to_vec();
        self.slips.apply(&mut keys);
        touch::corrections(romaji, &keys, &self.words(), complete)
    }

    fn sentences<T>(&self, run: impl FnOnce(&Sentences) -> Result<T>) -> Result<T> {
        let llm = |reading: &str, context: &str| self.best(reading, context);
        run(&Sentences {
            learning: self.usable_learning(),
            user: self.usable_user(),
            dictionary: self.converter.system_dictionary(),
            llm: &llm,
        })
    }
}

/// `index`番目の文節より前の文。
fn left_of(segments: &[Segment], index: usize, context: &str) -> String {
    let before = segments.iter().take(index).map(|s| s.surface.as_str());
    std::iter::once(context).chain(before).collect()
}

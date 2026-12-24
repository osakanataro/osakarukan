//! キー入力の処理。押されたキーから、未確定の文字、候補、確定する文字を決める。
//! `Engine`は1つを共有し、`Input`は入力先のアプリごとに持つ。
//!
//! OSごとの層は、`press`にキーを渡し、確定した文字をアプリに送り、`view`を画面に出す。

use anyhow::Result;
use karukan_engine::kana::katakana_to_half_width;
use karukan_engine::width::to_full_width;
use karukan_engine::{RomajiConverter, hiragana_to_katakana};

use crate::engine::Engine;
use crate::keymap::{Command, Key, Keymap, Press, State, Style};
use crate::predict::{self, Prediction};
use crate::sentence::Segment;
use crate::{Candidate, Source};

/// 一度に見せる候補の数。数字キーで選べる数でもある。
pub const PAGE: usize = 9;

/// 入力する文字の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Hiragana,
    Katakana,
    HalfKatakana,
    FullAlphanumeric,
    HalfAlphanumeric,
}

impl Mode {
    fn is_kana(self) -> bool {
        matches!(self, Self::Hiragana | Self::Katakana | Self::HalfKatakana)
    }

    /// 読みを、この種類で表示する形にする。
    fn show(self, text: &str) -> String {
        match self {
            Self::Katakana => hiragana_to_katakana(text),
            Self::HalfKatakana => katakana_to_half_width(&hiragana_to_katakana(text)),
            _ => text.to_string(),
        }
    }
}

/// キーを処理した結果。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Response {
    /// `false`なら、キーをそのままアプリに渡す。
    pub consumed: bool,
    /// アプリに送る、確定した文字。
    pub commit: String,
}

impl Response {
    fn commit(text: impl Into<String>) -> Self {
        Self {
            consumed: true,
            commit: text.into(),
        }
    }
}

/// 未確定の文字の一部。変換中は1つが1文節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub text: String,
    /// 選んでいる文節。
    pub focused: bool,
}

/// 画面に出すもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    pub parts: Vec<Part>,
    /// 未確定の文字の中での、カーソルの位置（文字数）。
    pub cursor: usize,
    /// 候補の一覧。予測を表示しているときは予測。
    pub candidates: Vec<Candidate>,
    /// 選んでいる候補の位置。予測を表示しているだけなら`None`。
    pub selected: Option<usize>,
}

/// 読みの1文字。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Letter {
    reading: char,
    shown: String,
    /// この文字を打ったキー。「きょ」のように2文字になるときは、先頭の文字だけが持つ。
    typed: String,
}

pub struct Input {
    romaji: RomajiConverter,
    keymap: Keymap,
    state: State,
    mode: Mode,
    /// 大文字で始めた英単語を入力している。確定するまで続く。
    word: bool,
    private: bool,
    /// 入力位置より前の文。OSごとの層が、分かるときに設定する。
    context: String,
    letters: Vec<Letter>,
    cursor: usize,
    /// カーソルの位置にある、かなになっていないローマ字。
    pending: String,
    predictions: Vec<Prediction>,
    segments: Vec<Segment>,
    current: usize,
    candidates: Vec<Candidate>,
    /// `predictions`か`candidates`の中で選んでいる位置。
    selected: usize,
    /// 直前のキーで確定し、学習した。
    just_learned: bool,
}

impl Input {
    /// 日本語入力がオフの状態で始める。
    pub fn new(style: Style) -> Result<Self> {
        Ok(Self {
            romaji: RomajiConverter::new(),
            keymap: Keymap::new(style)?,
            state: State::Off,
            mode: Mode::Hiragana,
            word: false,
            private: false,
            context: String::new(),
            letters: Vec::new(),
            cursor: 0,
            pending: String::new(),
            predictions: Vec::new(),
            segments: Vec::new(),
            current: 0,
            candidates: Vec::new(),
            selected: 0,
            just_learned: false,
        })
    }

    /// 割り当てを替える。入力中の文字はそのまま残る。
    pub fn set_style(&mut self, style: Style) -> Result<()> {
        self.keymap = Keymap::new(style)?;
        Ok(())
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn is_private(&self) -> bool {
        self.private
    }

    /// パスワード欄などで、学習に記録しないようにする。
    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    /// 入力位置より前の文を伝える。入力位置が変わるたびに呼ぶ。
    pub fn set_context(&mut self, context: &str) {
        self.context = context.to_string();
    }

    /// 打鍵の合間に変換を進めておき、変換キーを押したときの待ち時間を減らす。
    pub fn prepare(&self, engine: &Engine) -> Result<()> {
        if self.state == State::Typing && !self.letters.is_empty() {
            engine
                .converter
                .best(&self.reading(), &self.context, None)?;
        }
        Ok(())
    }

    /// アプリが入力をやめさせたときに、未確定の文字を確定せずに捨てる。
    pub fn discard(&mut self) {
        if self.state != State::Off {
            self.reset();
        }
    }

    /// `press`がこのキーを処理するか。`false`ならアプリに渡すキー。
    pub fn consumes(&self, press: Press) -> bool {
        let press = normalize(press);
        let is_idle = matches!(self.state, State::Off | State::Empty);
        let is_half = self.state == State::Empty && self.mode == Mode::HalfAlphanumeric;
        if matches!(press.key, Key::Char(_)) && !press.ctrl {
            return self.state != State::Off && !is_half;
        }
        match self.keymap.command(self.state, press) {
            Some(Command::DisableLastCommit) => self.just_learned,
            Some(Command::InsertSpace) => !is_half,
            Some(_) => true,
            // 未確定の文字がある間は、アプリに余計なキーを渡さない
            None => !is_idle,
        }
    }

    /// キーを1つ処理する。
    pub fn press(&mut self, engine: &mut Engine, press: Press) -> Result<Response> {
        let is_consumed = self.consumes(press);
        self.just_learned = false;
        if !is_consumed {
            return Ok(Response::default());
        }
        let press = normalize(press);
        if let (Key::Char(c), false) = (press.key, press.ctrl) {
            return self.type_char(engine, c);
        }
        let mut command = self.keymap.command(self.state, press);
        if command.is_none() && self.state == State::Predicting {
            // 予測にない操作は、選択をやめて読みに対して行う
            command = self.keymap.command(State::Typing, press);
            if command.is_some() {
                self.state = State::Typing;
            }
        }
        match command {
            Some(command) => self.run(engine, command),
            None => Ok(Response::commit("")),
        }
    }

    fn type_char(&mut self, engine: &mut Engine, c: char) -> Result<Response> {
        let mut commit = String::new();
        if matches!(self.state, State::Predicting | State::Converting) {
            if let Some(index) = self.numbered(c) {
                return self.pick_number(engine, index);
            }
            commit = self.commit_all(engine)?;
        }
        if self.mode.is_kana() && !self.word && !c.is_ascii_uppercase() {
            self.pending.push(c);
            let converted = self.romaji.convert(&self.pending);
            self.pending = converted.pending;
            for span in converted.spans {
                self.insert(&span.text, &span.keys);
            }
        } else {
            self.settle();
            self.word |= self.mode.is_kana();
            let text = if self.mode == Mode::FullAlphanumeric {
                to_full_width(&c.to_string())
            } else {
                c.to_string()
            };
            self.insert(&text, &c.to_string());
        }
        self.state = State::Typing;
        self.refresh_predictions(engine)?;
        Ok(Response::commit(commit))
    }

    /// 数字キーで選んだ候補の位置。候補の一覧が出ていなければ`None`。
    fn numbered(&self, c: char) -> Option<usize> {
        let number = c.to_digit(10)?.checked_sub(1)? as usize;
        let count = match self.state {
            State::Predicting => self.predictions.len(),
            _ => self.candidates.len(),
        };
        let index = self.selected / PAGE * PAGE + number;
        (index < count).then_some(index)
    }

    fn pick_number(&mut self, engine: &mut Engine, index: usize) -> Result<Response> {
        if self.state == State::Predicting {
            self.selected = index;
            return Ok(Response::commit(self.commit_all(engine)?));
        }
        self.select(engine, index);
        self.focus((self.current + 1).min(self.segments.len() - 1));
        Ok(Response::commit(""))
    }

    fn run(&mut self, engine: &mut Engine, command: Command) -> Result<Response> {
        use Command::*;
        let mut commit = String::new();
        match command {
            TurnOn => {
                self.state = State::Empty;
                self.mode = Mode::Hiragana;
            }
            TurnOff => {
                commit = self.commit_all(engine)?;
                self.state = State::Off;
            }
            HiraganaMode => self.set_mode(Mode::Hiragana),
            KatakanaMode => self.set_mode(Mode::Katakana),
            ToggleAlphanumeric => self.set_mode(if self.mode.is_kana() && !self.word {
                Mode::HalfAlphanumeric
            } else {
                Mode::Hiragana
            }),
            ToggleAlphanumericWidth => self.set_mode(match self.mode {
                Mode::HalfAlphanumeric => Mode::FullAlphanumeric,
                _ => Mode::HalfAlphanumeric,
            }),
            CycleAlphanumeric => self.set_mode(match self.mode {
                Mode::FullAlphanumeric => Mode::HalfAlphanumeric,
                Mode::HalfAlphanumeric => Mode::Hiragana,
                _ => Mode::FullAlphanumeric,
            }),
            CycleKana => self.set_mode(match self.mode {
                Mode::Hiragana => Mode::Katakana,
                Mode::Katakana => Mode::HalfKatakana,
                _ => Mode::Hiragana,
            }),
            TogglePrivate => self.private = !self.private,
            InsertSpace | InsertFullSpace => commit = "　".to_string(),
            InsertOtherSpace => {
                let is_half = self.mode == Mode::HalfAlphanumeric;
                commit = if is_half { "　" } else { " " }.to_string();
            }

            Backspace => {
                if self.pending.pop().is_none() && self.cursor > 0 {
                    self.cursor -= 1;
                    self.remove(self.cursor);
                }
                self.after_edit(engine)?;
            }
            Delete => {
                self.settle();
                self.remove(self.cursor);
                self.after_edit(engine)?;
            }
            CursorLeft | CursorRight | CursorStart | CursorEnd => {
                self.settle();
                self.cursor = match command {
                    CursorLeft => self.cursor.saturating_sub(1),
                    CursorRight => (self.cursor + 1).min(self.letters.len()),
                    CursorStart => 0,
                    _ => self.letters.len(),
                };
                self.refresh_predictions(engine)?;
            }
            Clear => self.reset(),

            Convert => {
                self.settle();
                self.segments = engine.convert(&self.reading(), &self.context)?;
                self.state = State::Converting;
                self.focus(0);
            }
            Cancel => {
                self.segments.clear();
                self.focus(0);
                self.cursor = self.letters.len();
                self.state = State::Typing;
                self.refresh_predictions(engine)?;
            }
            Commit => commit = self.commit_all(engine)?,
            CommitFirstClause => commit = self.commit_clauses(engine, 1)?,
            CommitToClause => commit = self.commit_clauses(engine, self.current + 1)?,
            CommitPrediction => {
                if !self.predictions.is_empty() {
                    self.state = State::Predicting;
                    self.selected = 0;
                    commit = self.commit_all(engine)?;
                }
            }

            NextCandidate | PreviousCandidate | NextPage | PreviousPage => {
                self.move_candidate(engine, command)?;
            }
            NextClause => self.focus((self.current + 1) % self.segments.len()),
            PreviousClause => {
                self.focus((self.current + self.segments.len() - 1) % self.segments.len());
            }
            FirstClause => self.focus(0),
            LastClause => self.focus(self.segments.len() - 1),
            Shorten | Lengthen => {
                let length = self.segments[self.current].reading.chars().count();
                let length = if command == Shorten {
                    length - 1
                } else {
                    length + 1
                };
                engine.resize(&mut self.segments, self.current, length, &self.context)?;
                self.focus(self.current);
            }

            ToHiragana | ToKatakana | ToHalfKatakana | ToFullAlphanumeric | ToHalfAlphanumeric
            | CycleKanaForm => self.change_form(command),

            DisableLearned => self.disable_learned(engine)?,
            DisableLastCommit => {
                if let Some(learning) = &mut engine.learning {
                    learning.disable_last()?;
                }
            }
        }
        Ok(Response::commit(commit))
    }

    fn set_mode(&mut self, mode: Mode) {
        self.settle();
        self.mode = mode;
        self.word = false;
    }

    /// 読みの文字列。かなになっていないローマ字は含まない。
    fn reading(&self) -> String {
        self.letters.iter().map(|l| l.reading).collect()
    }

    /// カーソルの位置に、`keys`で打った文字を入れる。
    fn insert(&mut self, text: &str, keys: &str) {
        let mut typed = keys.to_string();
        for c in text.chars() {
            let reading = self.romaji.settle_char(c);
            // 英数字は打ったとおりの幅にする
            let reading = if self.word || !self.mode.is_kana() {
                c
            } else {
                reading
            };
            let letter = Letter {
                reading,
                shown: self.mode.show(&reading.to_string()),
                typed: std::mem::take(&mut typed),
            };
            self.letters.insert(self.cursor, letter);
            self.cursor += 1;
        }
    }

    /// 残っているローマ字を、今の形で読みに入れる。
    fn settle(&mut self) {
        let pending = std::mem::take(&mut self.pending);
        for span in self.romaji.flush_spans(&pending) {
            self.insert(&span.text, &span.keys);
        }
    }

    /// `index`の文字を消す。「きょ」の片方を消したら、打ったキーは残った文字に合わせる。
    fn remove(&mut self, index: usize) {
        if index >= self.letters.len() {
            return;
        }
        let mut start = index;
        while start > 0 && self.letters[start].typed.is_empty() {
            start -= 1;
        }
        let mut end = index + 1;
        while self.letters.get(end).is_some_and(|l| l.typed.is_empty()) {
            end += 1;
        }
        if end - start > 1 {
            for letter in &mut self.letters[start..end] {
                letter.typed = letter.reading.to_string();
            }
        }
        self.letters.remove(index);
    }

    fn after_edit(&mut self, engine: &mut Engine) -> Result<()> {
        if self.letters.is_empty() && self.pending.is_empty() {
            self.reset();
            return Ok(());
        }
        self.refresh_predictions(engine)
    }

    fn refresh_predictions(&mut self, engine: &mut Engine) -> Result<()> {
        self.predictions.clear();
        self.selected = 0;
        if self.word || !self.mode.is_kana() || self.cursor < self.letters.len() {
            return Ok(());
        }
        let expansions = self.romaji.pending_expansions(&self.pending);
        if self.pending.is_empty() || !expansions.is_empty() {
            self.predictions =
                engine.predict(&self.reading(), &expansions, predict::DEFAULT_LIMIT)?;
        }
        Ok(())
    }

    /// 未確定の文字をなくす。
    fn reset(&mut self) {
        self.letters.clear();
        self.pending.clear();
        self.predictions.clear();
        self.segments.clear();
        self.candidates.clear();
        self.cursor = 0;
        self.current = 0;
        self.selected = 0;
        self.word = false;
        self.state = State::Empty;
    }

    /// 今見えている形で、すべて確定する。
    fn commit_all(&mut self, engine: &mut Engine) -> Result<String> {
        let text = match self.state {
            State::Off | State::Empty => return Ok(String::new()),
            State::Typing => {
                self.settle();
                self.letters.iter().map(|l| l.shown.as_str()).collect()
            }
            State::Predicting => {
                let prediction = &self.predictions[self.selected];
                self.just_learned = engine.commit_prediction(prediction, self.private)?;
                prediction.surface.clone()
            }
            State::Converting => {
                self.just_learned = engine.commit(&self.segments, self.private)?;
                self.segments.iter().map(|s| s.surface.as_str()).collect()
            }
        };
        self.reset();
        Ok(text)
    }

    /// 先頭から`count`個の文節を確定し、残りは変換したままにする。
    fn commit_clauses(&mut self, engine: &mut Engine, count: usize) -> Result<String> {
        if count >= self.segments.len() {
            return self.commit_all(engine);
        }
        let done: Vec<Segment> = self.segments.drain(..count).collect();
        self.just_learned = engine.commit(&done, self.private)?;
        let text: String = done.iter().map(|s| s.surface.as_str()).collect();
        self.letters.drain(..length_of(&done));
        self.context.push_str(&text);
        self.focus(0);
        Ok(text)
    }

    /// 選ぶ文節を変え、候補の一覧を閉じる。
    fn focus(&mut self, index: usize) {
        self.current = index;
        self.candidates.clear();
        self.selected = 0;
    }

    fn move_candidate(&mut self, engine: &mut Engine, command: Command) -> Result<()> {
        if self.state != State::Converting {
            let count = self.predictions.len();
            if count == 0 {
                return Ok(());
            }
            let backward = command == Command::PreviousCandidate;
            self.selected = match (self.state, backward) {
                (State::Predicting, false) => (self.selected + 1) % count,
                (State::Predicting, true) => (self.selected + count - 1) % count,
                (_, false) => 0,
                (_, true) => count - 1,
            };
            self.state = State::Predicting;
            return Ok(());
        }
        let is_first = self.candidates.is_empty();
        if is_first {
            self.candidates = engine.candidates(&self.segments, self.current, &self.context)?;
        }
        let count = self.candidates.len();
        if count == 0 {
            return Ok(());
        }
        let (page, pages) = (self.selected / PAGE, count.div_ceil(PAGE));
        let index = match command {
            Command::PreviousCandidate => (self.selected + count - 1) % count,
            Command::NextPage if !is_first => (page + 1) % pages * PAGE,
            Command::PreviousPage if !is_first => (page + pages - 1) % pages * PAGE,
            _ => (self.selected + 1) % count,
        };
        self.select(engine, index);
        Ok(())
    }

    fn select(&mut self, engine: &mut Engine, index: usize) {
        self.selected = index;
        engine.choose(&mut self.segments, self.current, &self.candidates[index]);
    }

    /// 選んでいる文節か、変換前の読み全体を、かなや英数字にする。
    fn change_form(&mut self, command: Command) {
        if self.state == State::Typing {
            self.settle();
            self.segments = vec![Segment::plain(&self.reading(), self.reading(), false)];
            self.state = State::Converting;
            self.focus(0);
        }
        let start = length_of(&self.segments[..self.current]);
        let segment = &mut self.segments[self.current];
        let end = start + segment.reading.chars().count();
        let typed: String = self.letters[start..end]
            .iter()
            .map(|l| l.typed.as_str())
            .collect();
        let hiragana = segment.reading.clone();
        let katakana = Mode::Katakana.show(&hiragana);
        let half = Mode::HalfKatakana.show(&hiragana);
        let now = &segment.surface;
        let (surface, is_kana) = match command {
            Command::ToFullAlphanumeric => {
                let forms = letter_cases(&typed).map(|text| to_full_width(&text));
                (next_form(forms, now), false)
            }
            Command::ToHalfAlphanumeric => (next_form(letter_cases(&typed), now), false),
            Command::ToHiragana => (hiragana, true),
            Command::ToHalfKatakana => (half, true),
            Command::CycleKanaForm => (next_form([hiragana, katakana, half], now), true),
            _ => (katakana, true),
        };
        // 英数字は読みと結び付かないので学習しない
        *segment = Segment::plain(&segment.reading, surface, is_kana);
        self.focus(self.current);
    }

    fn disable_learned(&mut self, engine: &mut Engine) -> Result<()> {
        if self.state == State::Predicting {
            let prediction = &self.predictions[self.selected];
            if prediction.source == Source::Learned {
                let segment =
                    Segment::plain(&prediction.reading, prediction.surface.clone(), false);
                engine.disable(&segment, &prediction.surface)?;
                self.state = State::Typing;
                self.refresh_predictions(engine)?;
            }
            return Ok(());
        }
        let segment = &self.segments[self.current];
        // LLMも同じ語を選ぶと出どころはLLMになるので、出どころではなく記録の有無で決める
        if engine.disable(segment, &segment.surface)? {
            // 無効にした語を除いて選び直す
            let before: String = self.segments[..self.current]
                .iter()
                .map(|s| s.surface.as_str())
                .collect();
            let length = segment.reading.chars().count();
            let context = format!("{}{before}", self.context);
            let mut one = vec![segment.clone()];
            engine.resize(&mut one, 0, length, &context)?;
            self.segments.splice(self.current..=self.current, one);
            self.focus(self.current);
        }
        Ok(())
    }

    /// 画面に出すもの。
    pub fn view(&self) -> View {
        let mut view = View {
            parts: Vec::new(),
            cursor: 0,
            candidates: Vec::new(),
            selected: None,
        };
        let mut whole = |text: String| {
            view.parts = vec![Part {
                text,
                focused: false,
            }];
        };
        match self.state {
            State::Off | State::Empty => {}
            State::Typing => {
                let shown = |letters: &[Letter]| -> String {
                    letters.iter().map(|l| l.shown.as_str()).collect()
                };
                let mut text = shown(&self.letters[..self.cursor]) + &self.pending;
                view.cursor = text.chars().count();
                text += &shown(&self.letters[self.cursor..]);
                whole(text);
            }
            State::Predicting => {
                let text = self.predictions[self.selected].surface.clone();
                view.cursor = text.chars().count();
                whole(text);
                view.selected = Some(self.selected);
            }
            State::Converting => {
                for (index, segment) in self.segments.iter().enumerate() {
                    if index < self.current {
                        view.cursor += segment.surface.chars().count();
                    }
                    view.parts.push(Part {
                        text: segment.surface.clone(),
                        focused: index == self.current,
                    });
                }
                view.candidates = self.candidates.clone();
                view.selected = (!self.candidates.is_empty()).then_some(self.selected);
            }
        }
        if matches!(self.state, State::Typing | State::Predicting) {
            view.candidates = self
                .predictions
                .iter()
                .map(|p| Candidate {
                    surface: p.surface.clone(),
                    source: p.source,
                })
                .collect();
        }
        view
    }
}

/// 同じ意味のキーを1つの形にそろえる。
fn normalize(mut press: Press) -> Press {
    press.key = match press.key {
        Key::Char(' ') => Key::Space,
        Key::Char(c) if press.ctrl => Key::Char(c.to_ascii_lowercase()),
        key => key,
    };
    press
}

/// 文節の読みの長さの合計。
fn length_of(segments: &[Segment]) -> usize {
    segments.iter().map(|s| s.reading.chars().count()).sum()
}

/// 打ったとおり、すべて大文字、先頭だけ大文字。
fn letter_cases(typed: &str) -> [String; 3] {
    let mut chars = typed.chars();
    let first = chars.next().map(|c| c.to_ascii_uppercase());
    let capital = first
        .into_iter()
        .chain(chars.map(|c| c.to_ascii_lowercase()))
        .collect();
    [typed.to_string(), typed.to_ascii_uppercase(), capital]
}

/// `forms`の中で今の形の次。今の形がなければ先頭。
fn next_form<const N: usize>(mut forms: [String; N], now: &str) -> String {
    let next = forms
        .iter()
        .position(|form| form == now)
        .map_or(0, |index| (index + 1) % N);
    std::mem::take(&mut forms[next])
}

#[cfg(test)]
mod tests;

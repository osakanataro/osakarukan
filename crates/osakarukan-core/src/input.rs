//! キー入力の処理。押されたキーから、未確定の文字、候補、確定する文字を決める。
//! `Engine`は1つを共有し、`Input`は入力先のアプリごとに持つ。
//!
//! OSごとの層は、`press`にキーを渡し、確定した文字をアプリに送り、`view`を画面に出す。

use std::collections::VecDeque;
use std::ops::Range;
use std::time::Duration;

use anyhow::Result;
use karukan_engine::kana::katakana_to_half_width;
use karukan_engine::width::to_full_width;
use karukan_engine::{RomajiConverter, hiragana_to_katakana};

use crate::engine::{Engine, Progress};
use crate::keymap::{Command, Key, Keymap, Press, State, Style};
use crate::learning::Clause;
use crate::predict::{self, Prediction};
use crate::revision::Drafts;
use crate::sentence::{Segment, surface_of};
use crate::touch::{self, Near};
use crate::{Candidate, MAX_READING, Source};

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
    /// `true`なら、選んでいる文字とカーソルの前の文字を調べ、`Input::reconvert`に渡す。
    pub reconvert: bool,
}

impl Response {
    fn commit(text: impl Into<String>) -> Self {
        Self {
            consumed: true,
            commit: text.into(),
            reconvert: false,
        }
    }
}

/// 再変換で置き換える、アプリの文字。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub text: String,
    /// `true`ならカーソルの直前、`false`なら選んでいる範囲にある。
    pub before: bool,
}

/// 再変換の間だけ持つもの。
struct Reconversion {
    /// やめたときに戻す、元の文字。一部を確定した後は`None`。
    original: Option<String>,
}

/// 再変換のために覚えておく、確定の回数。
const RECENT: usize = 20;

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
    /// 何も入力していないときの、次に来そうな語。`Input::follow`で選ぶ。
    pub following: Vec<String>,
}

/// 前もって求めた候補と、そのときの状態。
struct Ahead {
    segments: Vec<Segment>,
    current: usize,
    context: String,
    candidates: Vec<Candidate>,
    corrected: Range<usize>,
}

/// 読みの1文字。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Letter {
    reading: char,
    shown: String,
    /// この文字を打ったキー。「きょ」のように2文字になるときは、先頭の文字だけが持つ。
    typed: String,
    /// `typed`の1文字ごとの、近くにあったキー。物理キーボードでは空。
    near: Vec<Near>,
    /// 「。」を打った文字の、「。」としての`shown`。数字に挟まれている間は「.」になる。
    period: Option<String>,
    /// 大文字で始めた英単語の文字。
    in_word: bool,
}

pub struct Input {
    romaji: RomajiConverter,
    keymap: Keymap,
    state: State,
    mode: Mode,
    /// 大文字で始めた英単語を入力している。確定するか、その文字をすべて消すまで続く。
    word: bool,
    /// 利用者が、記録しない入力に切り替えている。
    private: bool,
    /// 入力欄が、記録しないことを望んでいる。
    private_field: bool,
    /// 未確定の文字より前の文。文節だけを確定したときと、再変換の間だけ持つ。
    context: String,
    letters: Vec<Letter>,
    cursor: usize,
    /// カーソルの位置にある、かなになっていないローマ字。
    /// 変換した後は、文節に入れずに残した子音で、確定すると次の入力の初めになる。
    pending: String,
    /// `pending`の1文字ごとの、近くにあったキー。
    pending_near: Vec<Near>,
    /// 今押したキーの近くにあったキー。
    near: Near,
    /// 日本語入力がオフのまま、画面キーボードで英単語を打っている。
    latin: bool,
    predictions: Vec<Prediction>,
    /// 打鍵の合間に済ませた、読みとその変換。
    prepared: Option<(String, Vec<Segment>)>,
    /// `predictions`の先頭が、読み全体の変換のときの文節。
    whole: Option<(usize, Vec<Segment>)>,
    segments: Vec<Segment>,
    /// 区切り直す前の文節。区切り直していなければ空。
    unresized: Vec<Segment>,
    /// 区切り直した後に、先に確定した文節。
    resized: Vec<Segment>,
    current: usize,
    candidates: Vec<Candidate>,
    /// `candidates`のうち、押し間違いを直したものの範囲。
    corrected: Range<usize>,
    ahead: Option<Ahead>,
    /// `predictions`か`candidates`の中で選んでいる位置。
    selected: usize,
    /// `candidates`から選ぶ前の文節。
    opened: Option<Segment>,
    /// 直前のキーで確定し、学習したときの、その確定の番号。
    just_learned: Option<u64>,
    /// 最近確定した文節。新しいものが後ろ。再変換だけに使い、保存しない。
    recent: VecDeque<Vec<Segment>>,
    /// カーソルの直前にある、確定した文節の表記。分からなければ`None`。
    last: Option<String>,
    /// `last`の次に来そうな語。
    following: Vec<Clause>,
    /// この入力で、消し始めたときのキー。打ち直しの記録に使う。
    drafts: Drafts,
    reconversion: Option<Reconversion>,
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
            private_field: false,
            context: String::new(),
            letters: Vec::new(),
            cursor: 0,
            pending: String::new(),
            pending_near: Vec::new(),
            near: Near::new(),
            latin: false,
            predictions: Vec::new(),
            prepared: None,
            whole: None,
            segments: Vec::new(),
            unresized: Vec::new(),
            resized: Vec::new(),
            current: 0,
            candidates: Vec::new(),
            corrected: 0..0,
            ahead: None,
            selected: 0,
            opened: None,
            just_learned: None,
            recent: VecDeque::new(),
            last: None,
            following: Vec::new(),
            drafts: Drafts::default(),
            reconversion: None,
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

    /// 日本語入力がオンか。オフのまま打つ英単語の間は`false`。
    pub fn is_on(&self) -> bool {
        self.state != State::Off && !self.latin
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn is_private(&self) -> bool {
        self.private || self.private_field
    }

    /// 入力欄が記録しないことを望んでいるかを伝える。利用者による切り替えは、変えない。
    pub fn set_private(&mut self, private: bool) {
        self.private_field = private;
        if private {
            self.unlink();
        }
    }

    /// 打鍵の合間に変換を少し進めておき、変換キーを押したときの待ち時間を減らす。
    ///
    /// 続きがあれば`false`。次のキーがまだ来ていなければ、もう一度呼ぶ。
    pub fn prepare(&self, engine: &Engine) -> Result<bool> {
        if self.mode == Mode::HalfAlphanumeric {
            // 英単語は、変換せずに確定することがほとんど
            return Ok(true);
        }
        let reading = self.reading();
        let is_done = self.prepared.as_ref().is_some_and(|(of, _)| *of == reading);
        // 長い読みは分けて変換するので、全体を進めておいても使えない
        if self.state == State::Typing && !is_done && reading.chars().count() <= MAX_READING {
            let run = || engine.best(&reading, &self.context);
            let progress = engine.advance(&reading, &self.context, run)?;
            return Ok(!matches!(progress, Progress::More));
        }
        Ok(true)
    }

    /// 打鍵の合間に、`suggest`で出す変換を少し進めておく。
    ///
    /// 続きがあれば`false`。次のキーがまだ来ていなければ、もう一度呼ぶ。
    pub fn prepare_suggestion(&mut self, engine: &Engine) -> Result<bool> {
        let Some(reading) = self.suggestible(engine) else {
            return Ok(true);
        };
        if self.prepared.as_ref().is_none_or(|(of, _)| *of != reading) {
            let run = || engine.convert(&reading, &self.context);
            match engine.advance(&reading, &self.context, run)? {
                Progress::Done(segments) => self.prepared = Some((reading, segments)),
                Progress::More => return Ok(false),
                Progress::GaveUp => {}
            }
        }
        Ok(true)
    }

    /// 変換した後の合間に、選んでいる文節の候補を求めておき、一覧を開くときの待ち時間をなくす。
    ///
    /// 途中からは続けられないので、間に合わなければやめて、一覧を開くときに求める。
    pub fn prepare_candidates(&mut self, engine: &Engine) -> Result<()> {
        const LIMIT: Duration = Duration::from_millis(700);
        if !self.can_prepare_candidates() {
            return Ok(());
        }
        let found = engine.within(LIMIT, || self.find_candidates(engine))?;
        let Some((candidates, corrected)) = found else {
            return Ok(());
        };
        self.ahead = Some(Ahead {
            segments: self.segments.clone(),
            current: self.current,
            context: self.context.clone(),
            candidates,
            corrected,
        });
        Ok(())
    }

    /// `prepare_candidates`で求めるものがあるか。
    pub fn can_prepare_candidates(&self) -> bool {
        self.state == State::Converting && self.candidates.is_empty() && !self.is_ahead()
    }

    /// 前もって求めた変換と候補を捨てる。学習や設定が変わったときに呼ぶ。
    pub fn drop_candidates_ahead(&mut self) {
        self.prepared = None;
        self.ahead = None;
    }

    fn is_ahead(&self) -> bool {
        self.ahead.as_ref().is_some_and(|ahead| {
            ahead.current == self.current
                && ahead.segments == self.segments
                && ahead.context == self.context
        })
    }

    /// 変換キーを押したときの最初の変換を、予測の先頭に加える。`prepare_suggestion`が済んでいなければ何もしない。
    ///
    /// 「ありが」のような語の途中では、先頭の予測の次にする。
    pub fn suggest(&mut self, engine: &Engine) {
        if self.whole.is_some() {
            return;
        }
        let Some(reading) = self.suggestible(engine) else {
            return;
        };
        let Some((_, segments)) = self.prepared.as_ref().filter(|(of, _)| *of == reading) else {
            return;
        };
        let at = usize::from(engine.is_midway(&reading, &self.predictions));
        let surface = surface_of(segments);
        let mut whole = Some(segments.clone());
        let mut first = Prediction {
            reading,
            surface,
            source: Source::Llm,
        };
        let same = self
            .predictions
            .iter()
            .position(|p| p.surface == first.surface);
        if let Some(index) = same {
            let found = self.predictions.remove(index);
            if found.reading == first.reading {
                // 学習した語の印と、選んだときの学習を残す
                first = found;
                whole = None;
            }
        }
        // 同じ語を除いた後の数で決める
        let at = at.min(self.predictions.len());
        self.whole = whole.map(|segments| (at, segments));
        self.predictions.insert(at, first);
    }

    /// 入力の途中で変換を出せるときの読み。子音だけを打ったところでは出さない。
    fn suggestible(&self, engine: &Engine) -> Option<String> {
        let is_at_end = self.cursor == self.letters.len();
        if !engine.is_prediction_enabled()
            || self.state != State::Typing
            || self.word
            || !self.mode.is_kana()
            || !is_at_end
        {
            return None;
        }
        let mut reading = self.reading();
        if !self.pending.is_empty() {
            let rest = self.rest();
            if rest != "ん" {
                return None;
            }
            reading += &rest;
        }
        (!reading.is_empty()).then_some(reading)
    }

    /// 読みの途中に触れてカーソルを移したとき。`position`は、見えている文字の中での位置。
    pub fn place(&mut self, engine: &mut Engine, position: usize) -> Result<()> {
        if self.state != State::Typing {
            return Ok(());
        }
        self.settle();
        let mut passed = 0;
        // 半角の「ガ」のように2文字で見えるものは、分けない
        let before = self.letters.iter().take_while(|letter| {
            let is_before = passed < position;
            passed += letter.shown.chars().count();
            is_before
        });
        self.cursor = before.count();
        self.refresh_predictions(engine)
    }

    /// アプリが入力をやめさせたときに、未確定の文字を確定せずに捨てる。
    pub fn discard(&mut self) {
        self.drafts.clear();
        self.unlink();
        if self.state != State::Off {
            self.reset();
        }
    }

    /// `press`がこのキーを処理するか。`false`ならアプリに渡すキー。
    pub fn consumes(&self, engine: &Engine, press: Press) -> bool {
        let press = normalize(press);
        let is_idle = matches!(self.state, State::Off | State::Empty);
        let is_half = self.state == State::Empty && self.mode == Mode::HalfAlphanumeric;
        if let (Key::Char(c), false) = (press.key, press.ctrl) {
            // 英単語の間だけ受け取り、続きの候補を出す
            let is_word = c.is_ascii_alphabetic() && engine.predicts_english();
            return self.state != State::Off && (!is_half || is_word);
        }
        match self.keymap.command(self.state, press) {
            Some(Command::DisableLastCommit) => self.just_learned.is_some(),
            Some(Command::InsertSpace) => !is_half,
            Some(_) => true,
            // 未確定の文字がある間は、アプリに余計なキーを渡さない
            None => !is_idle,
        }
    }

    /// 画面キーボードのキーを処理するか。オフの間も、英単語の続きを出すために英字を受け取る。
    pub fn consumes_touch(&self, engine: &Engine, press: Press) -> bool {
        let is_letter = matches!(press.key, Key::Char(c) if c.is_ascii_alphabetic());
        let is_word = is_letter && !press.ctrl && engine.predicts_english_by_touch();
        self.state == State::Off && is_word || self.consumes(engine, press)
    }

    /// 物理キーボードのキーを1つ処理する。
    pub fn press(&mut self, engine: &mut Engine, press: Press) -> Result<Response> {
        let near = match press.key {
            Key::Char(c) if engine.is_correction_enabled() => touch::beside(c),
            _ => Near::new(),
        };
        let is_consumed = self.consumes(engine, press);
        self.near = near;
        let response = self.handle(engine, press, is_consumed);
        self.near.clear();
        response
    }

    fn handle(&mut self, engine: &mut Engine, press: Press, is_consumed: bool) -> Result<Response> {
        let learned = self.just_learned.take();
        if !is_consumed {
            // ほかの場所での入力と比べないようにする
            self.drafts.clear();
            self.unlink();
            return Ok(Response::default());
        }
        let press = normalize(press);
        if let (Key::Char(c), false) = (press.key, press.ctrl) {
            return self.type_char(engine, c);
        }
        // 選んだ単語の後でも、英文を続けて打てるようにする
        if press == Press::new(Key::Space) && (self.is_half_word() || self.is_half_chosen()) {
            return Ok(Response::commit(self.commit_all(engine)? + " "));
        }
        let turns_on = self.keymap.command(State::Off, press) == Some(Command::TurnOn);
        if self.latin && turns_on {
            // オフと表示しているので、オフのときと同じ働きにする
            let commit = self.commit_all(engine)?;
            self.run(engine, Command::TurnOn)?;
            return Ok(Response::commit(commit));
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
            Some(Command::DisableLastCommit) => {
                if let Some(commit) = learned {
                    engine.disable_commit(commit)?;
                }
                Ok(Response::commit(""))
            }
            Some(command) => self.run(engine, command),
            None => Ok(Response::commit("")),
        }
    }

    /// 画面キーボードのキーを処理する。`near`は、触れた場所の近くにあったほかのキー。
    pub fn touch(&mut self, engine: &mut Engine, press: Press, near: Near) -> Result<Response> {
        if self.state == State::Converting && press.shift && !press.ctrl {
            // キーに「短」「長」と書いてあるので、割り当ての種類によらず、文節の長さを変える
            let command = match press.key {
                Key::Left => Some(Command::Shorten),
                Key::Right => Some(Command::Lengthen),
                _ => None,
            };
            if let Some(command) = command {
                return self.run(engine, command);
            }
        }
        let is_consumed = self.consumes_touch(engine, press);
        self.near = near;
        let response = self.handle(engine, press, is_consumed);
        self.near.clear();
        response
    }

    fn type_char(&mut self, engine: &mut Engine, c: char) -> Result<Response> {
        let near = std::mem::take(&mut self.near);
        let mut commit = String::new();
        if matches!(self.state, State::Predicting | State::Converting) {
            if let Some(index) = self.numbered(c) {
                return self.pick_number(engine, index);
            }
            commit = self.commit_and_go_on(engine)?;
        }
        let is_off = self.state == State::Off;
        if is_off {
            self.mode = Mode::HalfAlphanumeric;
        }
        if self.mode == Mode::HalfAlphanumeric {
            // 単語の外の記号や数字は、未確定にしない
            let is_inside = self.is_half_word() && (c.is_ascii_digit() || c == '\'');
            let is_outside = !c.is_ascii_alphabetic() && !is_inside;
            if is_outside && (self.letters.is_empty() || self.is_half_word()) {
                commit += &self.commit_all(engine)?;
                commit.push(c);
                return Ok(Response::commit(commit));
            }
        }
        if self.mode.is_kana() && !self.word && !c.is_ascii_uppercase() {
            self.pending.push(c);
            self.pending_near.push(near);
            let converted = self.romaji.convert(&self.pending);
            self.pending = converted.pending;
            for span in converted.spans {
                self.insert(&span.text, &span.keys);
            }
        } else {
            self.settle();
            self.pending_near.push(near);
            self.word |= self.mode.is_kana();
            let text = if self.mode == Mode::FullAlphanumeric {
                to_full_width(&c.to_string())
            } else {
                c.to_string()
            };
            self.insert(&text, &c.to_string());
        }
        self.latin |= is_off;
        self.state = State::Typing;
        self.refresh_predictions(engine)?;
        Ok(Response::commit(commit))
    }

    /// 半角の英数字の入力で、英単語の候補を選んでいるか。
    fn is_half_chosen(&self) -> bool {
        self.state == State::Predicting
            && self.mode == Mode::HalfAlphanumeric
            && self.english().is_some()
    }

    /// 半角の英数字の入力で、英単語を打っている途中か。
    fn is_half_word(&self) -> bool {
        self.state == State::Typing
            && self.mode == Mode::HalfAlphanumeric
            && self.english().is_some()
    }

    /// 英字で打っている語。かなや全角の文字が混ざっていれば`None`。
    fn english(&self) -> Option<String> {
        if !self.word && self.mode != Mode::HalfAlphanumeric || !self.pending.is_empty() {
            return None;
        }
        let typed = self.reading();
        let is_english = !typed.is_empty() && typed.chars().all(|c| c.is_ascii_graphic());
        is_english.then_some(typed)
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
            // 入力の状態は、アプリの文字が分かってから変える
            Reconvert => {
                return Ok(Response {
                    consumed: true,
                    reconvert: true,
                    ..Response::default()
                });
            }
            TurnOn => {
                self.state = State::Empty;
                self.mode = Mode::Hiragana;
            }
            TurnOff => {
                commit = self.commit_all(engine)?;
                self.unlink();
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
            TogglePrivate => {
                self.private = !self.private;
                self.unlink();
            }
            InsertSpace | InsertFullSpace => {
                self.unlink();
                commit = "　".to_string();
            }
            InsertOtherSpace => {
                self.unlink();
                let is_half = self.mode == Mode::HalfAlphanumeric;
                commit = if is_half { "　" } else { " " }.to_string();
            }

            Backspace => {
                self.keep_draft();
                if self.pending.pop().is_some() {
                    self.pending_near.pop();
                } else if self.cursor > 0 {
                    self.cursor -= 1;
                    self.remove(self.cursor);
                }
                self.leave_word();
                self.resume();
                self.after_edit(engine)?;
            }
            Delete => {
                self.keep_draft();
                self.settle();
                self.remove(self.cursor);
                self.leave_word();
                self.resume();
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
                if !self.can_go_on() {
                    self.settle();
                }
                let reading = self.reading();
                self.segments = match self.prepared.take() {
                    Some((of, segments)) if of == reading => segments,
                    _ => engine.convert(&reading, &self.context)?,
                };
                self.state = State::Converting;
                self.focus(0);
            }
            Cancel if self.original().is_some() => {
                // 読みではなく、元の文字に戻す
                commit = self.original().unwrap_or_default().to_string();
                self.reset();
            }
            Cancel => {
                self.segments.clear();
                self.unresized.clear();
                self.resized.clear();
                self.focus(0);
                self.cursor = self.letters.len();
                self.state = State::Typing;
                self.refresh_predictions(engine)?;
            }
            Commit => commit = self.commit_and_go_on(engine)?,
            CommitFirstClause => commit = self.commit_clauses(engine, 1)?,
            CommitToClause => commit = self.commit_clauses(engine, self.current + 1)?,
            CommitPrediction => {
                self.suggest(engine);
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
                let before = self.unresized.is_empty().then(|| self.segments.clone());
                engine.resize(&mut self.segments, self.current, length, &self.context)?;
                if let Some(before) = before {
                    self.unresized = before;
                }
                self.focus(self.current);
            }

            ToHiragana | ToKatakana | ToHalfKatakana | ToFullAlphanumeric | ToHalfAlphanumeric
            | CycleKanaForm => self.change_form(command),

            DisableLearned => self.disable_learned(engine)?,
            // `handle`で済ませている
            DisableLastCommit => {}
        }
        Ok(Response::commit(commit))
    }

    /// 打ち間違えた大文字などを消して、英単語の文字がなくなったら、かなの入力に戻す。
    fn leave_word(&mut self) {
        self.word &= self.letters.iter().any(|letter| letter.in_word);
    }

    fn set_mode(&mut self, mode: Mode) {
        self.settle();
        self.mode = mode;
        self.word = false;
        self.latin = false;
    }

    /// 読みの文字列。かなになっていないローマ字は含まない。
    fn reading(&self) -> String {
        self.letters.iter().map(|l| l.reading).collect()
    }

    /// カーソルの位置に、`keys`で打った文字を入れる。
    fn insert(&mut self, text: &str, keys: &str) {
        let mut typed = keys.to_string();
        let count = keys.chars().count().min(self.pending_near.len());
        let mut near: Vec<Near> = self.pending_near.drain(..count).collect();
        for c in text.chars() {
            let reading = self.romaji.settle_char(c);
            // 英数字は打ったとおりの幅にする
            let reading = if self.word || !self.mode.is_kana() {
                c
            } else {
                reading
            };
            let shown = self.mode.show(&reading.to_string());
            let letter = Letter {
                reading,
                period: (reading == '。').then(|| shown.clone()),
                shown,
                typed: std::mem::take(&mut typed),
                near: std::mem::take(&mut near),
                in_word: self.word,
            };
            self.letters.insert(self.cursor, letter);
            self.cursor += 1;
        }
        self.fit_periods();
    }

    /// 数字に挟まれた「。」を小数点にし、挟まれなくなったら「。」に戻す。
    fn fit_periods(&mut self) {
        for index in 0..self.letters.len() {
            let Some(period) = self.letters[index].period.clone() else {
                continue;
            };
            let is_digit = |at: Option<usize>| {
                at.and_then(|at| self.letters.get(at))
                    .is_some_and(|letter| letter.reading.is_ascii_digit())
            };
            let is_point = is_digit(index.checked_sub(1)) && is_digit(Some(index + 1));
            let letter = &mut self.letters[index];
            (letter.reading, letter.shown) = match is_point {
                true => ('.', ".".to_string()),
                false => ('。', period),
            };
        }
    }

    /// 残っているローマ字を読みに入れるときの文字。
    fn rest(&self) -> String {
        let spans = self.romaji.flush_spans(&self.pending);
        spans.iter().map(|span| span.text.as_str()).collect()
    }

    /// 終わりに子音だけが残っていて、変換せずに次の入力に回せるか。
    ///
    /// 「ろぐいんでき」の後の「t」のように、次の語を打ち始めてから変換キーを押したとき。
    fn can_go_on(&self) -> bool {
        !self.pending.is_empty()
            && !self.letters.is_empty()
            && self.cursor == self.letters.len()
            && self.rest() != "ん"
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
                letter.near.clear();
            }
        }
        self.letters.remove(index);
        self.fit_periods();
    }

    /// 打ったキー。打ちかけのローマ字も、その位置に含む。
    fn typed(&self) -> String {
        // 一部の文節を確定した後は、カーソルが残りの文字数を超えることがある
        let at = self.cursor.min(self.letters.len());
        let (before, after) = self.letters.split_at(at);
        let typed = |letters: &[Letter]| -> String {
            letters.iter().map(|letter| letter.typed.as_str()).collect()
        };
        typed(before) + &self.pending + &typed(after)
    }

    fn is_romaji(&self) -> bool {
        self.mode.is_kana() && !self.word && self.reconversion.is_none()
    }

    /// 消す前のキーを覚える。確定したときのキーと比べて、打ち間違いを調べる。
    fn keep_draft(&mut self) {
        if self.is_romaji() {
            self.drafts.add(self.typed());
        }
    }

    fn record_slips(&mut self, engine: &mut Engine) -> Result<()> {
        if self.is_romaji() {
            let slips = self.drafts.slips(&self.typed());
            engine.record_slips(&slips, self.is_private())?;
        }
        self.drafts.clear();
        Ok(())
    }

    /// カーソルの前にローマ字のまま残った文字を、続きを打てばかなになる状態に戻す。
    ///
    /// 「kj」と打つと「k」は確定するが、「j」を消した後の「a」は「か」にする。
    fn resume(&mut self) {
        if self.word || !self.mode.is_kana() || !self.pending.is_empty() {
            return;
        }
        let is_raw = |letter: &&Letter| {
            let mut typed = letter.typed.chars();
            matches!((typed.next(), typed.next()), (Some(c), None)
                if c.is_ascii_lowercase() && self.romaji.settle_char(c) == letter.reading)
        };
        let before = &self.letters[..self.cursor];
        let start = self.cursor - before.iter().rev().take_while(is_raw).count();
        let keys =
            |from: usize| -> String { before[from..].iter().map(|l| l.typed.as_str()).collect() };
        let found = (start..self.cursor)
            .find(|from| !self.romaji.pending_expansions(&keys(*from)).is_empty());
        if let Some(from) = found {
            self.pending = keys(from);
            for letter in self.letters.drain(from..self.cursor) {
                self.pending_near
                    .push(letter.near.into_iter().next().unwrap_or_default());
            }
            self.cursor = from;
        }
    }

    /// `letters`と打ちかけのローマ字を打ったキー。
    fn keys(letters: &[Letter]) -> Vec<(char, Near)> {
        let each = letters.iter().flat_map(|letter| {
            let near = letter
                .near
                .iter()
                .cloned()
                .chain(std::iter::repeat(Near::new()));
            letter.typed.chars().zip(near)
        });
        each.collect()
    }

    fn after_edit(&mut self, engine: &mut Engine) -> Result<()> {
        if self.letters.is_empty() && self.pending.is_empty() {
            // すべて消して打ち直すこともある
            let drafts = std::mem::take(&mut self.drafts);
            self.reset();
            self.drafts = drafts;
            return Ok(());
        }
        self.refresh_predictions(engine)
    }

    fn refresh_predictions(&mut self, engine: &mut Engine) -> Result<()> {
        self.predictions.clear();
        self.whole = None;
        self.selected = 0;
        if self.cursor < self.letters.len() {
            return Ok(());
        }
        if let Some(typed) = self.english() {
            self.predictions = engine.predict_english(&typed)?;
        }
        if self.word || !self.mode.is_kana() {
            return Ok(());
        }
        let expansions = self.romaji.pending_expansions(&self.pending);
        if self.pending.is_empty() || !expansions.is_empty() {
            self.predictions =
                engine.predict(&self.reading(), &expansions, predict::DEFAULT_LIMIT)?;
        }
        if engine.is_prediction_enabled() {
            self.add_corrections(engine)?;
        }
        Ok(())
    }

    /// 押し間違いを直した語を、予測の2件目の後に加える。打ったとおりの予測が多ければ2件までにする。
    fn add_corrections(&mut self, engine: &Engine) -> Result<()> {
        const AFTER: usize = 2;
        let mut keys = Self::keys(&self.letters);
        keys.extend(self.pending.chars().zip(self.pending_near.iter().cloned()));
        let mut found = engine.corrections(&self.romaji, &keys, true)?;
        let shown = &self.predictions;
        found.retain(|word| shown.iter().all(|p| p.surface != word.surface));
        if shown.len() > AFTER {
            found.truncate(2);
        }
        let at = AFTER.min(shown.len());
        self.predictions.splice(at..at, found);
        Ok(())
    }

    /// 選んでいる文節の押し間違いを直した語を、候補の最初のページに加える。
    fn correct_candidates(
        &self,
        engine: &Engine,
        candidates: &mut Vec<Candidate>,
    ) -> Result<Range<usize>> {
        const AFTER: usize = 4;
        let start = length_of(&self.segments[..self.current]);
        let segment = &self.segments[self.current];
        // 助詞などは、打ったとおりに残す
        let word = segment
            .word()
            .map_or(segment.reading.as_str(), |w| w.reading.as_str());
        let Some(tail) = segment.reading.strip_prefix(word) else {
            return Ok(0..0);
        };
        let keys = Self::keys(&self.letters[start..start + word.chars().count()]);
        let found = engine.corrections(&self.romaji, &keys, false)?;
        let mut found: Vec<Candidate> = found
            .into_iter()
            .map(|word| Candidate {
                surface: word.surface + tail,
                source: word.source,
            })
            .collect();
        found.retain(|word| candidates.iter().all(|c| c.surface != word.surface));
        let at = AFTER.min(candidates.len());
        let corrected = at..at + found.len();
        candidates.splice(at..at, found);
        Ok(corrected)
    }

    /// 選んでいる文節の候補と、そのうち押し間違いを直したものの範囲。
    fn find_candidates(&self, engine: &Engine) -> Result<(Vec<Candidate>, Range<usize>)> {
        let mut found = engine.candidates(&self.segments, self.current, &self.context)?;
        let corrected = self.correct_candidates(engine, &mut found)?;
        Ok((found, corrected))
    }

    /// 未確定の文字をなくす。
    fn reset(&mut self) {
        self.drafts.clear();
        self.letters.clear();
        self.pending.clear();
        self.pending_near.clear();
        self.predictions.clear();
        self.prepared = None;
        self.whole = None;
        self.segments.clear();
        self.unresized.clear();
        self.resized.clear();
        self.candidates.clear();
        self.corrected = 0..0;
        self.opened = None;
        self.ahead = None;
        self.cursor = 0;
        self.current = 0;
        self.selected = 0;
        self.word = false;
        // 次の入力が、同じ場所の続きとは限らない
        self.context.clear();
        self.reconversion = None;
        self.state = match std::mem::take(&mut self.latin) {
            true => State::Off,
            false => State::Empty,
        };
    }

    /// 変換した文字を確定する。残した子音は確定せず、続けて打てるようにする。
    fn commit_and_go_on(&mut self, engine: &mut Engine) -> Result<String> {
        if self.state != State::Converting || self.pending.is_empty() {
            return self.commit_all(engine);
        }
        let pending = std::mem::take(&mut self.pending);
        let near = std::mem::take(&mut self.pending_near);
        let text = self.commit_all(engine)?;
        self.pending = pending;
        self.pending_near = near;
        self.state = State::Typing;
        self.refresh_predictions(engine)?;
        Ok(text)
    }

    /// 今見えている形で、すべて確定する。
    fn commit_all(&mut self, engine: &mut Engine) -> Result<String> {
        self.record_slips(engine)?;
        let segments = match self.state {
            State::Off | State::Empty => return Ok(String::new()),
            State::Typing => {
                self.settle();
                let text: String = self.letters.iter().map(|l| l.shown.as_str()).collect();
                if !self.mode.is_kana() || self.word {
                    self.unlink();
                    self.reset();
                    return Ok(text);
                }
                vec![Segment::plain(&self.reading(), text, false)]
            }
            State::Predicting
                if self
                    .whole
                    .as_ref()
                    .is_some_and(|(at, _)| *at == self.selected) =>
            {
                // 変換キーで変換して、そのまま確定したときと同じ扱いにする
                let (_, segments) = self.whole.take().unwrap_or_default();
                self.just_learned = engine.commit(&segments, self.is_private())?;
                segments
            }
            State::Predicting => {
                let prediction = self.predictions[self.selected].clone();
                if self.english().is_some() {
                    self.just_learned =
                        engine.commit_english(&prediction.reading, self.is_private())?;
                    self.unlink();
                    self.reset();
                    return Ok(prediction.surface);
                }
                self.just_learned = engine.commit_prediction(&prediction, self.is_private())?;
                vec![Segment::plain(
                    &prediction.reading,
                    prediction.surface,
                    false,
                )]
            }
            State::Converting => {
                self.just_learned = self.commit_segments(engine, &self.segments)?;
                self.segments.clone()
            }
        };
        let mut text = surface_of(&segments);
        self.link(engine, &segments)?;
        self.remember(segments);
        if !self.pending.is_empty() && self.state == State::Converting {
            text += &self.pending;
            self.unlink();
        }
        self.reset();
        Ok(text)
    }

    /// 変換した文節を学習する。区切り直した所は、先に確定した文節と合わせて考える。
    fn commit_segments(&self, engine: &mut Engine, segments: &[Segment]) -> Result<Option<u64>> {
        let resized = [&self.resized, segments].concat();
        let done = self.resized.len();
        engine.commit_resized(&self.unresized, &resized, done, self.is_private())
    }

    /// 先頭から`count`個の文節を確定し、残りは変換したままにする。
    fn commit_clauses(&mut self, engine: &mut Engine, count: usize) -> Result<String> {
        if count >= self.segments.len() {
            return self.commit_and_go_on(engine);
        }
        self.record_slips(engine)?;
        let done: Vec<Segment> = self.segments.drain(..count).collect();
        self.just_learned = self.commit_segments(engine, &done)?;
        if !self.unresized.is_empty() {
            self.resized.extend_from_slice(&done);
        }
        let text: String = done.iter().map(|s| s.surface.as_str()).collect();
        self.letters.drain(..length_of(&done));
        self.context.push_str(&text);
        self.prepared = None;
        self.link(engine, &done)?;
        self.remember(done);
        if let Some(reconversion) = &mut self.reconversion {
            reconversion.original = None;
        }
        self.focus(0);
        Ok(text)
    }

    fn original(&self) -> Option<&str> {
        self.reconversion.as_ref()?.original.as_deref()
    }

    /// 確定した文節のつながりを記録し、次に来そうな語を調べる。
    fn link(&mut self, engine: &mut Engine, segments: &[Segment]) -> Result<()> {
        // 再変換では、前に確定したときに記録している
        let last = segments.last().filter(|_| self.reconversion.is_none());
        let (Some(last), false) = (last, self.is_private()) else {
            self.unlink();
            return Ok(());
        };
        engine.link(self.last.as_deref(), segments)?;
        self.following = engine.following(&last.surface)?;
        self.last = Some(last.surface.clone());
        Ok(())
    }

    /// カーソルの直前が、最後に確定した文節ではなくなった。
    fn unlink(&mut self) {
        self.last = None;
        self.following.clear();
    }

    /// 次に来そうな語の`index`番目を選び、確定する。
    pub fn follow(&mut self, engine: &mut Engine, index: usize) -> Result<Response> {
        self.just_learned = None;
        let chosen = self.following.get(index).cloned();
        let Some(chosen) = chosen.filter(|_| self.state == State::Empty) else {
            return Ok(Response::commit(""));
        };
        let segments = vec![Segment::plain(
            &chosen.reading,
            chosen.surface.clone(),
            false,
        )];
        self.link(engine, &segments)?;
        self.remember(segments);
        Ok(Response::commit(chosen.surface))
    }

    /// 再変換のために、確定した文節を覚える。記録しない入力では覚えない。
    fn remember(&mut self, segments: Vec<Segment>) {
        if self.is_private() || segments.is_empty() {
            return;
        }
        if self.recent.len() == RECENT {
            self.recent.pop_front();
        }
        self.recent.push_back(segments);
    }

    /// 再変換のために覚えた文字を忘れる。
    pub fn forget(&mut self) {
        self.recent.clear();
        self.unlink();
    }

    /// アプリの文字をもう一度変換する。`selected`は選んでいる文字、`before`はその前の文。
    ///
    /// 何も選んでいなければ、カーソルの直前にある、最近確定した文字を対象にする。
    /// 変換を始めたら、置き換える文字を返す。できなければ、何も変えずに`None`を返す。
    pub fn reconvert(
        &mut self,
        engine: &Engine,
        selected: &str,
        before: &str,
    ) -> Result<Option<Target>> {
        if !matches!(self.state, State::Off | State::Empty) {
            return Ok(None);
        }
        let (text, context, found) = if selected.is_empty() {
            let Some(segments) = self.recent_before(before) else {
                return Ok(None);
            };
            let text = surface_of(&segments);
            let context = before[..before.len() - text.len()].to_string();
            (text, context, Some(segments))
        } else {
            let found = match self.recent_selected(engine, selected) {
                Some(segments) => Some(segments),
                None => engine.recall(selected, before)?,
            };
            (selected.to_string(), before.to_string(), found)
        };
        let Some(mut segments) = found else {
            return Ok(None);
        };
        for segment in &mut segments {
            // 選び直さずに確定したら、学習しない
            segment.chosen = false;
        }
        let candidates = engine.candidates(&segments, 0, &context)?;

        if self.state == State::Off {
            self.mode = Mode::Hiragana;
        }
        self.unlink();
        self.reset();
        self.letters = segments
            .iter()
            .flat_map(|segment| segment.reading.chars())
            .map(|c| Letter {
                reading: c,
                shown: c.to_string(),
                typed: c.to_string(),
                near: Vec::new(),
                period: None,
                in_word: false,
            })
            .collect();
        self.cursor = self.letters.len();
        self.segments = segments;
        self.candidates = candidates;
        self.state = State::Converting;
        self.context = context;
        self.reconversion = Some(Reconversion {
            original: Some(text.clone()),
        });
        Ok(Some(Target {
            text,
            before: selected.is_empty(),
        }))
    }

    /// 最近確定した文字のうち、`before`の終わりにあるもの。
    fn recent_before(&self, before: &str) -> Option<Vec<Segment>> {
        let mut recent = self.recent.iter().rev();
        recent
            .find(|segments| before.ends_with(&surface_of(segments)))
            .cloned()
    }

    /// 最近確定した文字の中に、選んだ文字と一致する文節の並びか語があれば返す。
    fn recent_selected(&self, engine: &Engine, selected: &str) -> Option<Vec<Segment>> {
        for segments in self.recent.iter().rev() {
            for start in 0..segments.len() {
                let mut length = 0;
                for (index, segment) in segments[start..].iter().enumerate() {
                    length += segment.surface.len();
                    if length == selected.len() {
                        let part = &segments[start..=start + index];
                        if surface_of(part) == selected {
                            return Some(part.to_vec());
                        }
                    }
                }
            }
            let mut words = segments.iter().filter_map(Segment::word);
            if let Some(word) = words.find(|word| word.surface == selected) {
                return Some(engine.split(&word.reading, selected));
            }
        }
        None
    }

    /// 選ぶ文節を変え、候補の一覧を閉じる。
    fn focus(&mut self, index: usize) {
        self.current = index;
        self.candidates.clear();
        self.corrected = 0..0;
        self.opened = None;
        self.selected = 0;
    }

    fn move_candidate(&mut self, engine: &mut Engine, command: Command) -> Result<()> {
        if self.state != State::Converting {
            self.suggest(engine);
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
            let is_ahead = self.is_ahead();
            let ahead = self.ahead.take().filter(|_| is_ahead);
            (self.candidates, self.corrected) = match ahead {
                Some(ahead) => (ahead.candidates, ahead.corrected),
                None => self.find_candidates(engine)?,
            };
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
        // 「カンジヲ」や別の語を通り過ぎても、助詞などの区切りを失わない
        let segment = &mut self.segments[self.current];
        *segment = self.opened.get_or_insert_with(|| segment.clone()).clone();
        if self.corrected.contains(&index) {
            // 打った読みとは違う語なので、学習しない
            let surface = self.candidates[index].surface.clone();
            *segment = Segment::plain(&segment.reading, surface, false);
            return;
        }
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
        let end = start + self.segments[self.current].reading.chars().count();
        let typed = self.typed_between(start, end);
        let segment = &mut self.segments[self.current];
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

    /// `start`から`end`までの文字を打ったキー。
    ///
    /// 「きょ」の途中で区切ると、キーがどちらの文字のものか決まらないので、かなのままにする。
    fn typed_between(&self, start: usize, end: usize) -> String {
        let is_rest = |at: usize| self.letters.get(at).is_some_and(|l| l.typed.is_empty());
        let mut typed = String::new();
        let mut at = start;
        while at < end {
            let mut next = at + 1;
            while is_rest(next) {
                next += 1;
            }
            if is_rest(at) || next > end {
                typed.extend(self.letters[at..next.min(end)].iter().map(|l| l.reading));
            } else {
                typed += &self.letters[at].typed;
            }
            at = next;
        }
        typed
    }

    fn disable_learned(&mut self, engine: &mut Engine) -> Result<()> {
        if self.state == State::Predicting {
            let prediction = &self.predictions[self.selected];
            if prediction.source == Source::Learned {
                let (reading, surface) = match self.english() {
                    Some(_) => (prediction.reading.to_ascii_lowercase(), &prediction.reading),
                    None => (prediction.reading.clone(), &prediction.surface),
                };
                let segment = Segment::plain(&reading, surface.clone(), false);
                engine.disable(&segment, surface)?;
                self.drop_candidates_ahead();
                self.state = State::Typing;
                self.refresh_predictions(engine)?;
            }
            return Ok(());
        }
        let segment = &self.segments[self.current];
        // LLMも同じ語を選ぶと出どころはLLMになるので、出どころではなく記録の有無で決める
        if engine.disable(segment, &segment.surface)? {
            self.prepared = None;
            self.ahead = None;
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
            following: Vec::new(),
        };
        let mut whole = |text: String| {
            view.parts = vec![Part {
                text,
                focused: false,
            }];
        };
        match self.state {
            State::Off => {}
            State::Empty => {
                view.following = self.following.iter().map(|c| c.surface.clone()).collect();
            }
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
                if !self.pending.is_empty() {
                    view.parts.push(Part {
                        text: self.pending.clone(),
                        focused: false,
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

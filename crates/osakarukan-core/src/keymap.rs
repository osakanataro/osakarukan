//! キー割り当て。`keymaps`フォルダーの表を読み、入力の状態とキーから操作を決める。

use std::collections::HashMap;

use anyhow::{Context, Result, bail};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Space,
    Enter,
    Escape,
    Backspace,
    Delete,
    Insert,
    Tab,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    /// 変換
    Henkan,
    /// 無変換
    Muhenkan,
    /// 半角/全角
    Zenkaku,
    /// 英数（Caps Lock）
    Eisu,
    /// カタカナ/ひらがな
    Hiragana,
    ImeOn,
    ImeOff,
}

/// 押されたキー。文字キーの`Shift`は、大文字や記号として`Key::Char`に含める。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Press {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
}

impl Press {
    pub fn new(key: Key) -> Self {
        Self {
            key,
            ctrl: false,
            shift: false,
        }
    }

    /// `Ctrl+Shift+Left`のような表記を読む。
    pub fn parse(text: &str) -> Result<Self> {
        let mut press = Self::new(Key::Space);
        let mut rest = text;
        loop {
            if let Some(after) = rest.strip_prefix("Ctrl+") {
                press.ctrl = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix("Shift+") {
                press.shift = true;
                rest = after;
            } else {
                break;
            }
        }
        press.key = parse_key(rest).with_context(|| format!("キーの名前が不明です: {text}"))?;
        Ok(press)
    }
}

fn parse_key(name: &str) -> Option<Key> {
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return Some(Key::Char(c));
    }
    Some(match name {
        "Space" => Key::Space,
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Insert" => Key::Insert,
        "Tab" => Key::Tab,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        "Henkan" => Key::Henkan,
        "Muhenkan" => Key::Muhenkan,
        "Zenkaku" => Key::Zenkaku,
        "Eisu" => Key::Eisu,
        "Hiragana" => Key::Hiragana,
        "ImeOn" => Key::ImeOn,
        "ImeOff" => Key::ImeOff,
        _ => {
            let number = name.strip_prefix('F')?.parse().ok()?;
            (1..=24)
                .contains(&number)
                .then_some(Key::Function(number))?
        }
    })
}

/// 入力の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    /// 日本語入力がオフ。
    Off,
    /// オンで、未確定の文字がない。
    Empty,
    /// 読みを入力している。
    Typing,
    /// 予測の候補を選んでいる。
    Predicting,
    /// 変換して、文節や候補を選んでいる。
    Converting,
}

macro_rules! names {
    ($(#[$meta:meta])* $type:ident { $($(#[$note:meta])* $name:ident),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $type { $($(#[$note])* $name),* }

        impl $type {
            fn parse(name: &str) -> Option<Self> {
                match name {
                    $(stringify!($name) => Some(Self::$name),)*
                    _ => None,
                }
            }
        }
    };
}

names! {
    /// 操作。割り当ての表には、この名前で書く。
    Command {
        TurnOn,
        /// 未確定の文字を確定してからオフにする。
        TurnOff,
        HiraganaMode,
        KatakanaMode,
        /// ひらがなと半角英数を切り替える。
        ToggleAlphanumeric,
        /// 半角英数と全角英数を切り替える。
        ToggleAlphanumericWidth,
        /// ひらがな、全角英数、半角英数の順に切り替える。
        CycleAlphanumeric,
        /// ひらがな、全角カタカナ、半角カタカナの順に切り替える。
        CycleKana,
        /// 記録しない入力のオン/オフ。
        TogglePrivate,
        InsertSpace,
        /// `InsertSpace`と逆の幅の空白。
        InsertOtherSpace,
        InsertFullSpace,
        Backspace,
        Delete,
        CursorLeft,
        CursorRight,
        CursorStart,
        CursorEnd,
        /// 読みをすべて消す。
        Clear,
        Convert,
        /// 変換や予測の選択をやめ、読みに戻す。
        Cancel,
        Commit,
        /// 先頭の文節だけを確定する。
        CommitFirstClause,
        /// 先頭から、選んでいる文節までを確定する。
        CommitToClause,
        NextCandidate,
        PreviousCandidate,
        NextPage,
        PreviousPage,
        NextClause,
        PreviousClause,
        FirstClause,
        LastClause,
        Shorten,
        Lengthen,
        ToHiragana,
        ToKatakana,
        ToHalfKatakana,
        ToFullAlphanumeric,
        ToHalfAlphanumeric,
        /// 押すたびに、ひらがな、全角カタカナ、半角カタカナに変える。
        CycleKanaForm,
        /// 予測の先頭を確定する。
        CommitPrediction,
        /// 選んでいる候補の学習を無効にする。
        DisableLearned,
        /// 直前の確定による学習を無効にする。
        DisableLastCommit,
        /// 選んでいる文字か、直前に確定した文字を、もう一度変換する。
        Reconvert,
    }
}

/// 割り当ての種類。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    #[default]
    MsIme,
    Atok,
    Google,
}

impl Style {
    pub const ALL: [Self; 3] = [Self::MsIme, Self::Atok, Self::Google];

    /// 設定ファイルや引数で使う名前。
    pub fn name(self) -> &'static str {
        match self {
            Self::MsIme => "ms-ime",
            Self::Atok => "atok",
            Self::Google => "google",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.name() == name)
    }

    fn table(self) -> &'static str {
        match self {
            Self::MsIme => include_str!("../keymaps/ms-ime.tsv"),
            Self::Atok => include_str!("../keymaps/atok.tsv"),
            Self::Google => include_str!("../keymaps/google.tsv"),
        }
    }
}

pub struct Keymap {
    commands: HashMap<(State, Press), Command>,
}

impl Keymap {
    pub fn new(style: Style) -> Result<Self> {
        // 3種類に共通する割り当てに、種類ごとの表を加える
        let common = include_str!("../keymaps/common.tsv");
        Self::parse(&format!("{common}\n{}", style.table()))
    }

    /// 状態、操作、キー（空白区切りで複数）をタブで区切った表を読む。
    fn parse(table: &str) -> Result<Self> {
        let mut commands = HashMap::new();
        for line in table.lines().map(str::trim_end) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let columns: Vec<_> = line.split('\t').collect();
            let [states, command, keys] = columns[..] else {
                bail!("列の数が違います: {line}");
            };
            let command =
                Command::parse(command).with_context(|| format!("操作が不明です: {line}"))?;
            for state in states.split(' ') {
                let state =
                    parse_state(state).with_context(|| format!("状態が不明です: {line}"))?;
                for key in keys.split(' ') {
                    if commands
                        .insert((state, Press::parse(key)?), command)
                        .is_some()
                    {
                        bail!("割り当てが重なっています: {state:?} {key}");
                    }
                }
            }
        }
        Ok(Self { commands })
    }

    pub fn command(&self, state: State, press: Press) -> Option<Command> {
        self.commands.get(&(state, press)).copied()
    }
}

fn parse_state(name: &str) -> Option<State> {
    Some(match name {
        "Off" => State::Off,
        "Empty" => State::Empty,
        "Typing" => State::Typing,
        "Predicting" => State::Predicting,
        "Converting" => State::Converting,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(style: Style, state: State, key: &str) -> Option<Command> {
        Keymap::new(style)
            .unwrap()
            .command(state, Press::parse(key).unwrap())
    }

    /// 同じキーの、MS-IME風、ATOK風、Google日本語入力風での操作。
    fn each(state: State, key: &str) -> [Option<Command>; 3] {
        Style::ALL.map(|style| find(style, state, key))
    }

    #[test]
    fn ms_ime_is_the_default() {
        assert_eq!(Style::default(), Style::MsIme);
        assert_eq!(Style::from_name("atok"), Some(Style::Atok));
        assert_eq!(Style::from_name("other"), None);
    }

    #[test]
    fn arrows_differ_between_ms_ime_and_atok() {
        use Command::*;
        let expected = [
            ("Right", NextClause, Lengthen),
            ("Left", PreviousClause, Shorten),
            ("Shift+Right", Lengthen, NextClause),
            ("Shift+Left", Shorten, PreviousClause),
            ("Down", NextCandidate, CommitToClause),
            ("Shift+Space", PreviousCandidate, NextCandidate),
        ];
        for (key, ms_ime, atok) in expected {
            assert_eq!(
                each(State::Converting, key),
                [Some(ms_ime), Some(atok), Some(ms_ime)],
                "{key}"
            );
        }
    }

    #[test]
    fn styles_differ_where_the_references_do() {
        use Command::*;
        // ↑で予測に入るのはMS-IMEだけ
        assert_eq!(
            each(State::Typing, "Up"),
            [Some(PreviousCandidate), None, Some(CursorStart)]
        );
        // 予測の先頭をすぐ確定するキーは、MS-IMEの資料にない
        assert_eq!(
            each(State::Typing, "Shift+Enter"),
            [None, Some(CommitPrediction), Some(CommitPrediction)]
        );
        assert_eq!(
            each(State::Converting, "Ctrl+n"),
            [
                Some(CommitToClause),
                Some(CommitToClause),
                Some(CommitFirstClause)
            ]
        );
        assert_eq!(
            each(State::Empty, "Henkan"),
            [Some(Reconvert), Some(TurnOff), Some(Reconvert)]
        );
    }

    #[test]
    fn essential_keys_work_in_every_style() {
        use Command::*;
        let expected = [
            (State::Off, "Zenkaku", TurnOn),
            (State::Empty, "Zenkaku", TurnOff),
            (State::Typing, "Space", Convert),
            (State::Typing, "Enter", Commit),
            (State::Typing, "Backspace", Backspace),
            (State::Typing, "Tab", NextCandidate),
            (State::Typing, "F7", ToKatakana),
            (State::Converting, "Space", NextCandidate),
            (State::Converting, "Escape", Cancel),
            (State::Converting, "Ctrl+Delete", DisableLearned),
            (State::Predicting, "Ctrl+Delete", DisableLearned),
            (State::Empty, "Ctrl+Shift+Backspace", DisableLastCommit),
        ];
        for (state, key, command) in expected {
            assert_eq!(each(state, key), [Some(command); 3], "{state:?} {key}");
        }
    }

    #[test]
    fn application_shortcuts_are_left_alone_when_nothing_is_typed() {
        for key in [
            "Ctrl+c",
            "Ctrl+v",
            "Ctrl+z",
            "Ctrl+Delete",
            "Ctrl+Backspace",
            "Enter",
        ] {
            assert_eq!(each(State::Empty, key), [None; 3], "{key}");
            assert_eq!(each(State::Off, key), [None; 3], "{key}");
        }
    }

    #[test]
    fn mistakes_in_a_table_are_errors() {
        for table in [
            "Typing\tCommit",
            "Typing\tNothing\tEnter",
            "Nowhere\tCommit\tEnter",
            "Typing\tCommit\tEntre",
            "Typing\tCommit\tEnter\nTyping\tClear\tEnter",
        ] {
            assert!(Keymap::parse(table).is_err(), "{table}");
        }
    }
}

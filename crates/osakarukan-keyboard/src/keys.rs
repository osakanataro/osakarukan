//! 英字配列（QWERTY）のキーの並び。Android版の`SoftKeys.kt`と同じにする。

pub const SHIFT: &str = "@shift";
pub const LETTERS: &str = "@letters";
pub const SYMBOLS: &str = "@symbols";
pub const MORE: &str = "@more";
/// 日本語入力のオンとオフ。
pub const MODE: &str = "@mode";
/// 次に来そうな語を選ぶ。後ろに、何番目かを付ける。
pub const FOLLOW: &str = "@follow";
/// 選んでいる文節を、短くするか長くする。
const SHORTEN: &str = "Shift+Left";
const LENGTHEN: &str = "Shift+Right";

#[derive(Debug, Clone, PartialEq)]
pub struct SoftKey {
    /// 変換プロセスに送る名前か、上にある画面キーボードだけの操作。
    pub name: String,
    pub label: String,
    pub width: f32,
    /// 長押しで選べるほかの文字。真ん中のものが、はじめに選ばれている。
    pub choices: Vec<SoftKey>,
}

impl SoftKey {
    fn new(name: &str, label: &str, width: f32) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            width,
            choices: Vec::new(),
        }
    }

    fn with(mut self, choices: Vec<Self>) -> Self {
        self.choices = choices;
        self
    }

    /// 押し続けると繰り返す。
    pub fn repeats(&self) -> bool {
        matches!(self.name.as_str(), "Backspace" | "Left" | "Right")
    }

    /// 文字を打つキーなら、その文字。
    pub fn character(&self) -> Option<char> {
        character(&self.name)
    }

    /// 隣のキーと押し間違えたときに、直した語を探すキー。大文字は英単語なので除く。
    pub fn correctable(&self) -> Option<char> {
        self.character()
            .filter(|c| c.is_ascii_lowercase() || *c == '-')
    }
}

/// 文字を打つキーの名前なら、その文字。
pub fn character(name: &str) -> Option<char> {
    let mut chars = name.chars();
    chars.next().filter(|_| chars.next().is_none())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shift {
    Off,
    Once,
    Locked,
}

/// 並びを決めるもの。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub page: &'static str,
    pub shift: Shift,
    pub is_on: bool,
    /// 日本語を入力できる欄か。
    pub is_allowed: bool,
    /// 未確定の文字がある。
    pub is_composing: bool,
    /// 変換して、文節を選んでいる。この間は、Shiftの場所を、文節の区切りを変えるキーにする。
    pub is_converting: bool,
    /// 矢印のキーで、選んでいる文節の長さを変える。
    pub is_resizing: bool,
    /// 未確定の文字がないときの、Enterキーの表示。
    pub enter: &'static str,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            page: LETTERS,
            shift: Shift::Off,
            is_on: false,
            is_allowed: true,
            is_composing: false,
            is_converting: false,
            is_resizing: false,
            enter: "改行",
        }
    }
}

pub fn rows(look: &Look) -> Vec<Vec<SoftKey>> {
    let mut rows = match look.page {
        SYMBOLS => vec![
            characters("1234567890"),
            characters("@#&_():;\"'"),
            sides(SoftKey::new(MORE, "他", 1.5), characters("!?/*+=%")),
        ],
        MORE => vec![
            characters("~`|\\^{}[]$"),
            characters("<>¥「」・…〜※々"),
            sides(SoftKey::new(SYMBOLS, "123", 1.5), characters("→←↑↓○×△")),
        ],
        _ => {
            let top = letters("qwertyuiop", look).into_iter();
            let mut middle = letters("asdfghjkl", look);
            middle.push(SoftKey::new("-", if look.is_on { "ー" } else { "-" }, 1.0));
            let shift = if look.is_converting {
                "区切"
            } else if look.shift == Shift::Locked {
                "⇪"
            } else {
                "⇧"
            };
            vec![
                top.zip(characters("1234567890"))
                    .map(|(key, digit)| key.with(vec![digit]))
                    .collect(),
                middle,
                sides(SoftKey::new(SHIFT, shift, 1.5), letters("zxcvbnm", look)),
            ]
        }
    };
    rows.push(bottom(look));
    rows
}

fn characters(text: &str) -> Vec<SoftKey> {
    let key = |c: char| SoftKey::new(&c.to_string(), &c.to_string(), 1.0);
    text.chars().map(key).collect()
}

fn letters(text: &str, look: &Look) -> Vec<SoftKey> {
    if look.shift == Shift::Off {
        characters(text)
    } else {
        characters(&text.to_uppercase())
    }
}

fn sides(first: SoftKey, middle: Vec<SoftKey>) -> Vec<SoftKey> {
    let mut row = vec![first];
    row.extend(middle);
    row.push(SoftKey::new("Backspace", "⌫", 1.5));
    row
}

fn bottom(look: &Look) -> Vec<SoftKey> {
    let either = |is: bool, yes, no| if is { yes } else { no };
    let period = SoftKey::new(".", either(look.is_on, "。", "."), 1.0);
    // 日本語の「。」の長押しで選ぶもの
    let marks = [("!", "！"), (",", "、"), ("?", "？")];
    let marks = marks.map(|(name, label)| SoftKey::new(name, label, 1.0));
    let (left, right) = if look.is_resizing {
        ((SHORTEN, "短"), (LENGTHEN, "長"))
    } else {
        (("Left", "◀"), ("Right", "▶"))
    };
    vec![
        if look.page == LETTERS {
            SoftKey::new(SYMBOLS, "123", 1.3)
        } else {
            SoftKey::new(LETTERS, "ABC", 1.3)
        },
        SoftKey::new(MODE, either(look.is_on, "あ", "A"), 1.2),
        SoftKey::new(",", either(look.is_on, "、", ","), 1.0),
        SoftKey::new(
            "Space",
            either(look.is_on && look.is_composing, "変換", "空白"),
            2.5,
        ),
        if look.is_on {
            period.with(marks.into())
        } else {
            period
        },
        SoftKey::new(left.0, left.1, 0.9),
        SoftKey::new(right.0, right.1, 0.9),
        SoftKey::new("Enter", either(look.is_composing, "確定", look.enter), 1.5),
    ]
}

//! アプリに読み込まれるDLLと、変換プロセスの間の通信。
//!
//! PCの中だけで使う名前付きパイプで、長さ（4バイト）とJSONを送り合う。

use std::io::{Error, ErrorKind, Read, Result, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

#[cfg(windows)]
pub mod pipe;

/// 1件の大きさの上限。壊れた長さを読んで、大量のメモリーを確保しないようにする。
const MAX_BYTES: usize = 1 << 20;

/// 画面キーボードが、配列にない文字の代わりに送るキー。文字は先に`Request::Near`で伝える。
///
/// 文字のまま送ると、アプリによっては、IMEを通らずに未確定の文字より先に入る。
pub const STAND_IN: &str = "StandIn";
/// 上のキーの仮想キーコード。どのキーにも割り当てられていない。
pub const STAND_IN_CODE: u16 = 0xE8;

/// 画面キーボードのウィンドウの題名。出ている間は、オフのときのキーも変換プロセスに尋ねる。
pub const KEYBOARD_TITLE: &str = "osakarukan の画面キーボード";

/// DLLから変換プロセスへの依頼。キーは`Ctrl+Left`や`a`のような名前で表す。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Request {
    /// このキーを処理するかだけを尋ねる。入力の状態は変わらない。
    Test(String),
    /// 画面キーボードのキーについて、`Test`と同じことを尋ねる。
    TestTouch(String),
    Press(String),
    /// 画面キーボードのキー。`near`は、触れた場所の近くにあったほかのキーと、
    /// それを押すつもりだったと考えるときの費用。
    Touch {
        key: String,
        near: Vec<(char, u32)>,
    },
    /// 入力の途中の候補に、打鍵の合間に済ませた変換を加える。
    Suggest,
    /// `Screen::following`の、この位置の語を確定する。
    ///
    /// Windowsの画面キーボードからは、次の`STAND_IN`をこの依頼とみなす知らせになる。
    Follow(usize),
    /// 未確定の文字の中の、この位置（文字数）にカーソルを移す。利用者が文字に触れたとき。
    Place(usize),
    /// 未確定の文字を捨てる。
    Discard,
    /// 今の入力欄が、学習に記録しないことを望んでいるか。変わったときに送る。
    Private(bool),
    /// アプリの文字をもう一度変換する。`Again::Ask`への答え。
    Reconvert {
        /// 選んでいる文字。なければ空。
        selected: String,
        /// カーソルか選んだ範囲の、前にある文。
        before: String,
    },
    /// 文字を入れる欄に移ったか、離れたか。返事はない。
    Focus(bool),
    /// 移った欄の種類。返事はない。
    Field(Field),
    /// 次に打つキーが、画面キーボードのものであること。`near`は`Touch`と同じ。
    Near {
        key: String,
        near: Vec<(char, u32)>,
    },
    /// 画面キーボードに出すものを、変わるたびに受け取る。返事は`Glance`で、つないでいる間続く。
    Watch,
    /// 設定画面からの依頼。返事は`Reply`ではなく`Answer`。
    Manage(Manage),
}

/// 設定画面から変換プロセスへの依頼。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Manage {
    State,
    Set(Preferences),
    /// 学習した語の一覧。新しい順。
    Learned {
        query: String,
    },
    SetDisabled {
        reading: String,
        surface: String,
        disabled: bool,
    },
    ClearLearning,
    /// 学習と打ち直しの記録を、ファイルに書き出す行。初めの`skip`行を飛ばす。
    Export {
        skip: usize,
    },
    /// 調整ファイルの中身を使う。空なら外す。返事は`Report::State`。
    Tune {
        text: String,
    },
    /// 変換モデルのファイルを写して、使い始める。返事は`Report::State`。
    AddModel {
        name: String,
        /// 絶対パス。
        model: String,
        /// モデルと組の`tokenizer.json`。なければ、モデルの隣のものか、同梱のものを使う。
        #[serde(default)]
        tokenizer: Option<String>,
        /// 写さずに移す。
        #[serde(default)]
        moves: bool,
    },
    /// 変換に使うモデルを替える。`None`は同梱のモデル。返事は`Report::State`。
    UseModel {
        name: Option<String>,
    },
    /// 追加したモデルを消す。返事は`Report::State`。
    RemoveModel {
        name: String,
    },
    /// 打ち直しの記録。`query`は打ったキーか直したキーの一部。
    Revisions {
        query: String,
    },
    /// ユーザー辞書の一覧。登録した順。
    Words {
        query: String,
    },
    AddWord(Word),
    RemoveWord {
        reading: String,
        surface: String,
    },
}

/// 設定画面への返事。エラーは、そのまま画面に出せる文。
pub type Answer = std::result::Result<Report, String>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Report {
    State(Status),
    Learned(Page<Learned>),
    Words(Page<Word>),
    Revisions(Revisions),
    /// `total`は、飛ばした分も含む行の数。
    Export(Page<String>),
    /// 対象があって変更したなら`true`。
    Changed(bool),
}

/// 一覧の先頭。`total`は、送らなかった分も含む件数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub total: usize,
    pub items: Vec<T>,
}

fn on() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preferences {
    /// `ms-ime`、`atok`、`google`のどれか。
    pub style: String,
    pub learning: bool,
    pub prediction: bool,
    /// 画面キーボードの「A」で打つ間も、英単語の候補を出す。前の版の設定画面は送らない。
    #[serde(default = "on")]
    pub english: bool,
    /// 物理キーボードでも、隣のキーの打ち間違いを補う。前の版の設定画面は送らない。
    #[serde(default)]
    pub correction: bool,
    /// タッチしたときに画面キーボードを出す。Windows版だけの設定。
    #[serde(default)]
    pub keyboard: bool,
    /// 候補のうち、学習した語に印を付ける。
    #[serde(default)]
    pub marks: bool,
    /// 確定した後に、次に来そうな語を画面キーボードに出す。
    #[serde(default)]
    pub following: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub preferences: Preferences,
    /// 学習データを読めたか。読めなければ、全削除するまで学習は動かない。
    pub learning_works: bool,
    /// ユーザー辞書を読めたか。
    pub words_work: bool,
    /// 使っている調整ファイルの、語と打ち間違いの件数。
    #[serde(default)]
    pub tuning: Option<(usize, usize)>,
    /// 同梱の変換モデルの名前。
    #[serde(default)]
    pub bundled: String,
    /// 追加した変換モデルの名前。
    #[serde(default)]
    pub models: Vec<String>,
    /// 使っているモデル。同梱のものなら`None`。
    #[serde(default)]
    pub model: Option<String>,
    /// 選んだモデルを読めず、同梱のモデルで代わりをしている。
    #[serde(default)]
    pub model_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Learned {
    pub reading: String,
    pub surface: String,
    pub count: u32,
    /// 最後に使った時刻。1970年からの秒数。
    pub last_used: i64,
    pub disabled: bool,
}

/// 打ち直しの記録。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revisions {
    /// 種類ごとの回数。多い順で、0回のものは含まない。検索では変わらない。
    pub kinds: Vec<(String, u32)>,
    pub page: Page<Revision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    /// 直す前と後のキー。どちらも、直前の1つのキーを含む。
    pub typed: String,
    pub meant: String,
    /// 画面に出す、種類の名前。
    pub kind: String,
    pub count: u32,
    /// 最後に打ち直した時刻。1970年からの秒数。
    pub last_used: i64,
    /// 直す候補になるか。
    pub is_likely: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Word {
    pub reading: String,
    pub surface: String,
    pub note: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    /// `false`なら、キーをそのままアプリに渡す。
    pub consumed: bool,
    /// アプリに送る、確定した文字。
    pub commit: String,
    pub screen: Screen,
    /// 再変換のやり取り。
    #[serde(default)]
    pub again: Option<Again>,
}

/// 入力欄の種類。画面キーボードの並びを合わせる。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    #[default]
    Plain,
    Number,
    Search,
    Url,
    /// 日本語を入力できない欄。
    Password,
}

/// 画面キーボードに伝えるもの。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Glance {
    /// 設定で画面キーボードを使うことにしているか。
    pub enabled: bool,
    /// 文字を入れる欄にいるか。
    pub focused: bool,
    /// 今の欄の種類と、欄を移るたびに変わる番号。
    #[serde(default)]
    pub field: (u64, Field),
    /// 今の入力先に出ているもの。
    pub screen: Screen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Again {
    /// アプリの文字を調べて`Request::Reconvert`で送る。
    Ask,
    /// アプリのこの文字を、未確定の文字に置き換える。
    Replace {
        text: String,
        /// `true`ならカーソルの直前、`false`なら選んでいる範囲。
        before: bool,
    },
}

/// 画面に出すもの。
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Screen {
    /// 日本語入力がオンか。
    pub on: bool,
    /// 未確定の文字。変換中は1つが1文節。
    pub parts: Vec<Part>,
    /// 未確定の文字の中での、カーソルの位置（文字数）。
    pub cursor: usize,
    /// 今のページの候補。
    pub candidates: Vec<Item>,
    /// `candidates`の中で選んでいる位置。
    pub selected: Option<usize>,
    /// 今のページ（0から）と、ページの数。
    pub page: (usize, usize),
    /// 何も入力していないときの、次に来そうな語。
    #[serde(default)]
    pub following: Vec<String>,
}

impl Screen {
    /// 打っている途中か。このときは、`Request::Suggest`で変換を加えた候補を受け取れる。
    pub fn is_typing(&self) -> bool {
        let is_converting = self.parts.iter().any(|part| part.focused);
        self.selected.is_none() && !self.parts.is_empty() && !is_converting
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    pub text: String,
    pub focused: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub text: String,
    /// 学習による候補で、印を付けて表示する。印を付けない設定では、いつも`false`。
    pub learned: bool,
}

/// 送る形にする。
pub fn encode(message: &impl Serialize) -> Result<Vec<u8>> {
    let body = serde_json::to_vec(message)?;
    if body.len() > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = (body.len() as u32).to_le_bytes().to_vec();
    bytes.extend(body);
    Ok(bytes)
}

pub fn write(to: &mut impl Write, message: &impl Serialize) -> Result<()> {
    to.write_all(&encode(message)?)
}

pub fn read<T: DeserializeOwned>(from: &mut impl Read) -> Result<T> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MAX_BYTES {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length];
    from.read_exact(&mut body)?;
    // 受け取った内容には入力した文字があるので、エラーに含めない
    serde_json::from_slice(&body).map_err(|_| Error::from(ErrorKind::InvalidData))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_come_back_the_same() {
        let requests = [
            Request::Test("Ctrl+a".into()),
            Request::Press("あ".into()),
            Request::Discard,
            Request::Private(true),
        ];
        let mut bytes = Vec::new();
        for request in &requests {
            write(&mut bytes, request).unwrap();
        }
        let mut from = bytes.as_slice();
        for request in &requests {
            assert_eq!(&read::<Request>(&mut from).unwrap(), request);
        }
        assert!(read::<Request>(&mut from).is_err());
    }

    #[test]
    fn broken_messages_are_errors() {
        assert!(read::<Request>(&mut [255; 8].as_slice()).is_err());
        let error = read::<Request>(&mut b"\x05\0\0\0himit".as_slice()).unwrap_err();
        assert!(!error.to_string().contains("himit"));
    }
}

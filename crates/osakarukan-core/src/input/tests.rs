use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tempfile::TempDir;

use super::*;
use crate::Converter;
use crate::align::tests::dictionary;
use crate::dictionary::Dictionary;
use crate::learning::Learning;
use crate::llm::Llm;
use crate::protect::default_protector;
use crate::user_dictionary::{UserDictionary, Word};

/// 決まった変換を返すLLMの代わり。知らない読みはそのまま返す。
struct Table;

impl Llm for Table {
    fn convert(
        &self,
        reading: &str,
        _: &str,
        count: usize,
        _: Option<Instant>,
    ) -> Result<Option<Vec<String>>> {
        let word = reading.trim_end_matches('。');
        let marks = &reading[word.len()..];
        let found: &[&str] = match word {
            "かんじをかく" => &["漢字を書く"],
            "かんじを" => &["漢字を", "感じを"],
            "かんじ" => &["漢字", "感じ"],
            "をかく" => &["を書く"],
            "かく" => &["書く", "描く"],
            "かいぎし" => &["会議室"],
            "ざんかだい" => &["残花台"],
            "かんじをざんかだい" => &["漢字を残花台"],
            "ざんかだいを" => &["残花台を"],
            "ざん" => &["残", "斬"],
            "かだい" => &["課題", "過大"],
            other => &[other],
        };
        let found = found.iter().take(count).map(|s| s.to_string() + marks);
        Ok(Some(found.collect()))
    }

    fn set_threads(&mut self, _: u32) {}
}

struct Keyboard {
    input: Input,
    engine: Engine,
    _dir: TempDir,
}

impl Keyboard {
    /// 日本語入力をオンにした状態で始める。
    fn new(style: Style) -> Self {
        let dir = TempDir::new().unwrap();
        let words = [
            ("かんじ", "感じ"),
            ("かんじ", "漢字"),
            ("かく", "書く"),
            ("かいぎ", "会議"),
            ("かいぎしつ", "会議室"),
        ];
        let mut engine = Engine::new(Converter {
            model: Box::new(Table),
            dict: Some(dictionary(&words)),
            beam: 3,
        });
        let learning = Learning::open(&dir.path().join("l"), default_protector(), 100);
        engine.learning = Some(learning.unwrap());
        let mut input = Input::new(style).unwrap();
        input.press(&mut engine, Press::new(Key::Zenkaku)).unwrap();
        Self {
            input,
            engine,
            _dir: dir,
        }
    }

    /// 空白で区切ったキーを順に押す。`'`で始まるものは1文字ずつ打つ。確定した文字を返す。
    fn press(&mut self, keys: &str) -> String {
        let mut commit = String::new();
        for key in keys.split(' ') {
            let presses: Vec<Press> = match key.strip_prefix('\'') {
                Some(text) => text.chars().map(|c| Press::new(Key::Char(c))).collect(),
                None => vec![Press::parse(key).unwrap()],
            };
            for press in presses {
                commit += &self.input.press(&mut self.engine, press).unwrap().commit;
            }
        }
        commit
    }

    fn passes(&mut self, key: &str) -> bool {
        !self
            .input
            .press(&mut self.engine, Press::parse(key).unwrap())
            .unwrap()
            .consumed
    }

    /// 未確定の文字。文節は`|`で区切り、選んでいる文節を`[]`で囲む。
    fn shown(&self) -> String {
        let show = |part: &Part| match part.focused {
            true => format!("[{}]", part.text),
            false => part.text.clone(),
        };
        let parts: Vec<_> = self.input.view().parts.iter().map(show).collect();
        parts.join("|")
    }

    fn learned(&self) -> Vec<(String, String, bool)> {
        let learning = self.engine.learning.as_ref().unwrap();
        let entries = learning.list("").unwrap();
        entries
            .into_iter()
            .map(|e| (e.reading, e.surface, e.disabled))
            .collect()
    }
}

#[test]
fn off_passes_everything_and_zenkaku_switches() {
    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("'a"), "");
    assert_eq!(k.shown(), "あ");
    assert_eq!(k.press("Zenkaku"), "あ");
    assert_eq!(k.input.state(), State::Off);
    assert!(k.passes("a"));
    assert!(k.passes("Space"));
}

#[test]
fn typing_shows_kana_and_unfinished_romaji() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kyok");
    assert_eq!(k.shown(), "きょk");
    k.press("Backspace Backspace");
    assert_eq!(k.shown(), "き");
    k.press("'nn");
    assert_eq!(k.press("Enter"), "きん");
    assert_eq!(k.input.state(), State::Empty);
    // 最後のnは「ん」として確定する
    assert_eq!(k.press("'hon Enter"), "ほん");
}

#[test]
fn typing_one_by_one_gives_the_same_reading_as_the_whole() {
    for romaji in [
        "kyouhayoitenkidesu.",
        "sakkiittenshi",
        "konnnichiha,annnai",
        "no10%.",
        "xtsu-zz",
    ] {
        let mut k = Keyboard::new(Style::MsIme);
        let typed = k.press(&format!("'{romaji} Enter"));
        assert_eq!(typed, RomajiConverter::new().convert_flush(romaji));
    }
}

#[test]
fn text_can_be_edited_in_the_middle() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'aiu Left Left 'ka");
    assert_eq!(k.shown(), "あかいう");
    assert_eq!(k.input.view().cursor, 2);
    k.press("Delete Home Delete");
    assert_eq!(k.shown(), "かう");
    k.press("End Backspace Backspace");
    assert_eq!(k.input.state(), State::Empty);
}

#[test]
fn ms_ime_moves_clauses_with_arrows_and_resizes_with_shift() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanjiwokaku Space");
    assert_eq!(k.shown(), "[漢字を]|書く");
    k.press("Right");
    assert_eq!(k.shown(), "漢字を|[書く]");
    k.press("Left Shift+Left");
    assert_eq!(k.shown(), "[漢字]|を|書く");
    k.press("Shift+Right");
    assert_eq!(k.shown(), "[漢字を]|書く");
    assert_eq!(k.press("Enter"), "漢字を書く");
}

#[test]
fn atok_resizes_with_arrows_and_commits_a_clause_with_down() {
    let mut k = Keyboard::new(Style::Atok);
    k.press("'kanjiwokaku Space Left");
    assert_eq!(k.shown(), "[漢字]|を|書く");
    k.press("Right Shift+Right");
    assert_eq!(k.shown(), "漢字を|[書く]");
    k.press("Shift+Left");
    assert_eq!(k.press("Down"), "漢字を");
    assert_eq!(k.shown(), "[書く]");
    // 残りの読みに戻せる
    k.press("Escape");
    assert_eq!(k.shown(), "かく");
}

/// 画面キーボードでは、どの割り当てでも「短」「長」の表示どおりに働く。
#[test]
fn touched_keys_resize_clauses_in_every_style() {
    for style in Style::ALL {
        let mut k = Keyboard::new(style);
        let touch = |k: &mut Keyboard, key: &str| {
            let press = Press::parse(key).unwrap();
            let response = k.input.touch(&mut k.engine, press, Near::new()).unwrap();
            assert!(response.consumed && response.commit.is_empty());
        };
        k.press("'kanjiwokaku Space");
        touch(&mut k, "Shift+Left");
        assert_eq!(k.shown(), "[漢字]|を|書く", "{style:?}");
        touch(&mut k, "Shift+Right");
        assert_eq!(k.shown(), "[漢字を]|書く", "{style:?}");
        // 1文字より短くはならない
        for _ in 0..6 {
            touch(&mut k, "Shift+Left");
        }
        assert_eq!(k.input.segments[0].reading, "か", "{style:?}");
    }
}

#[test]
fn resized_clauses_are_learned_when_committed() {
    let resize = "Shift+Left Shift+Left Shift+Left";
    let word = |disabled| [("ざんかだい".to_string(), "残課題".to_string(), disabled)];
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'zankadai Space");
    assert_eq!(k.shown(), "[残花台]");
    // 取り消してから確定したら、覚えない
    k.press(resize);
    k.press("Escape Space Enter");
    assert!(k.learned().is_empty());

    k.press("'zankadai Space");
    k.press(resize);
    assert_eq!(k.shown(), "[残]|課題");
    assert_eq!(k.press("Enter"), "残課題");
    assert_eq!(k.learned(), word(false));
    // 次からは、文の中でも先に出る
    k.press("'zankadai Space");
    assert_eq!(k.shown(), "[残課題]");
    k.press("Enter 'zankadaiwo Space");
    assert_eq!(k.shown(), "[残課題を]");
    // 覚えた語は、ほかの語と同じように無効にできる
    k.press("Ctrl+Delete");
    assert_eq!(k.shown(), "[残花台を]");
    assert_eq!(k.learned(), word(true));
}

#[test]
fn a_resized_clause_with_another_candidate_is_learned_as_a_whole() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'zankadai Space Shift+Left Shift+Left Shift+Left Space Enter");
    let mut learned = k.learned();
    learned.sort();
    let word = |reading: &str, surface: &str| (reading.into(), surface.into(), false);
    assert_eq!(learned, [word("ざん", "斬"), word("ざんかだい", "斬課題")]);
    // 直前の確定を取り消すと、両方とも無効になる
    k.press("Ctrl+Shift+Backspace");
    assert!(k.learned().iter().all(|word| word.2));
}

#[test]
fn a_resized_clause_is_learned_even_if_committed_in_parts() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanjiwozankadai Space Right Shift+Left Shift+Left Shift+Left");
    assert_eq!(k.shown(), "漢字を|[残]|課題");
    // 選んでいる文節まで確定する
    assert_eq!(k.press("Ctrl+Down"), "漢字を残");
    assert!(k.learned().is_empty());
    assert_eq!(k.press("Enter"), "課題");
    assert_eq!(k.learned(), [("ざんかだい".into(), "残課題".into(), false)]);
}

#[test]
fn moving_a_boundary_without_changing_the_text_is_not_learned() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanjiwokaku Space Shift+Left Enter");
    assert!(k.learned().is_empty());
}

#[test]
fn private_resizing_is_not_learned() {
    let mut k = Keyboard::new(Style::MsIme);
    k.input.set_private(true);
    k.press("'zankadai Space Shift+Left Shift+Left Shift+Left Enter");
    assert!(k.learned().is_empty());
}

#[test]
fn google_commits_only_the_first_clause() {
    let mut k = Keyboard::new(Style::Google);
    assert_eq!(k.press("'kanjiwokaku Space Right Ctrl+Down"), "漢字を");
    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("'kanjiwokaku Space Right Ctrl+Down"), "漢字を書く");
}

#[test]
fn space_and_numbers_choose_candidates() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanjiwokaku Space");
    assert_eq!(k.input.view().selected, None);
    k.press("Space");
    assert_eq!(k.shown(), "[感じを]|書く");
    assert_eq!(k.input.view().selected, Some(1));
    k.press("Shift+Space");
    assert_eq!(k.shown(), "[漢字を]|書く");
    // 数字で選ぶと次の文節に移る
    k.press("'2");
    assert_eq!(k.shown(), "感じを|[書く]");
    // 候補が出ていなければ、数字は次の入力になる
    assert_eq!(k.press("'2"), "感じを書く");
    assert_eq!(k.input.state(), State::Typing);
}

#[test]
fn typing_after_conversion_commits_it() {
    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("'kanji Space 'a"), "漢字");
    assert_eq!(k.shown(), "あ");
}

#[test]
fn function_keys_change_the_form() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kyou F7");
    assert_eq!(k.shown(), "[キョウ]");
    k.press("F8");
    assert_eq!(k.shown(), "[ｷｮｳ]");
    k.press("F10");
    assert_eq!(k.shown(), "[kyou]");
    k.press("F10");
    assert_eq!(k.shown(), "[KYOU]");
    k.press("F9");
    assert_eq!(k.shown(), "[ｋｙｏｕ]");
    k.press("F6");
    assert_eq!(k.shown(), "[きょう]");
    k.press("Escape Escape 'kanjiwokaku Space Right F10");
    assert_eq!(k.shown(), "漢字を|[kaku]");
}

#[test]
fn half_of_a_syllable_does_not_vanish_as_letters() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kyo Space Shift+Left");
    assert_eq!(k.shown(), "[き]|ょ");
    k.press("Right F10");
    assert_eq!(k.shown(), "き|[ょ]");
    k.press("F9");
    assert_eq!(k.press("Enter"), "きょ");

    // ほかの文字と同じ文節にあるとき
    k.press("'kyoua Space Shift+Left Shift+Left Shift+Left");
    assert_eq!(k.shown(), "[き]|ょうあ");
    k.press("F10");
    assert_eq!(k.shown(), "[き]|ょうあ");
    k.press("Right F10");
    assert_eq!(k.shown(), "き|[ょua]");
    // 前の文節だけを確定した後
    k.press("Escape Space Shift+Left Shift+Left Shift+Left");
    assert_eq!(k.press("Ctrl+Down"), "き");
    k.press("F10");
    assert_eq!(k.press("Enter"), "ょua");
}

#[test]
fn ime_off_commits_and_turns_off_while_typing() {
    for keys in ["'kanji", "'kaigis Tab", "'kanji Space"] {
        let mut k = Keyboard::new(Style::MsIme);
        k.press(keys);
        let shown = k.shown().replace(['[', ']'], "");
        assert_eq!(k.press("ImeOff"), shown);
        assert_eq!(k.input.state(), State::Off);
    }
}

#[test]
fn muhenkan_cycles_kana_forms_in_ms_ime() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'aga Muhenkan");
    assert_eq!(k.shown(), "[アガ]");
    k.press("Muhenkan");
    assert_eq!(k.shown(), "[ｱｶﾞ]");
    k.press("Muhenkan");
    assert_eq!(k.shown(), "[あが]");
}

#[test]
fn modes_change_what_is_typed() {
    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("Shift+Hiragana 'ka Enter"), "カ");
    assert_eq!(k.press("Muhenkan 'ka Enter"), "ｶ");
    assert_eq!(k.press("Hiragana Space"), "　");
    assert_eq!(k.press("Shift+Space"), " ");
    k.press("Shift+Muhenkan");
    assert_eq!(k.input.mode(), Mode::HalfAlphanumeric);
    assert!(k.passes("a"));
    assert!(k.passes("Space"));
    assert_eq!(k.press("Shift+Muhenkan 'ab Enter"), "ａｂ");
}

#[test]
fn uppercase_starts_an_english_word() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'aRust");
    assert_eq!(k.shown(), "あRust");
    assert_eq!(k.press("Enter 'ka Enter"), "あRustか");
}

/// 打ち間違えた大文字を消したら、かなの入力に戻る。
#[test]
fn erasing_a_mistaken_uppercase_letter_returns_to_kana() {
    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("'kaK Backspace 'ki Enter"), "かき");
    assert_eq!(k.press("'kaKi Backspace Backspace 'ki Enter"), "かき");
    // 子音の後で打ち間違えても、続きとつながる
    assert_eq!(k.press("'kakK Backspace 'i Enter"), "かき");
    k.press("'kaK Left");
    assert_eq!(k.press("Delete 'ki Enter"), "かき");
    // 英単語の文字が残っている間は、英字のまま
    assert_eq!(k.press("'kaRus Backspace 'st Enter"), "かRust");
    assert_eq!(k.press("'Rust Home Delete 'B Enter"), "Bust");
}

/// 読みの途中に触れると、そこで文字を入れたり消したりできる。
#[test]
fn the_cursor_can_be_placed_in_the_reading() {
    let mut k = Keyboard::new(Style::MsIme);
    let place = |k: &mut Keyboard, at| k.input.place(&mut k.engine, at).unwrap();
    k.press("'aiueo");
    place(&mut k, 2);
    k.press("'ka");
    assert_eq!(k.shown(), "あいかうえお");
    place(&mut k, 1);
    k.press("Backspace");
    assert_eq!(k.shown(), "いかうえお");
    place(&mut k, 99);
    k.press("'n");
    // 打ちかけの「n」は、離れるときに「ん」になる
    place(&mut k, 0);
    assert_eq!(k.press("'a Enter"), "あいかうえおん");
    // 変換の途中では、何も変えない
    k.press("'kanji Space");
    let shown = k.shown();
    place(&mut k, 0);
    assert_eq!(k.shown(), shown);
}

/// 英単語の辞書がある状態。
fn english_keyboard() -> Keyboard {
    let mut k = Keyboard::new(Style::MsIme);
    let words = [
        ("tomorrow", "tomorrow", 10),
        ("tomato", "tomato", 900),
        ("monday", "Monday", 10),
    ];
    k.engine.english = Some(Dictionary::build(words).unwrap());
    k
}

fn offered(k: &Keyboard) -> Vec<String> {
    let found = k.input.view().candidates;
    found.into_iter().map(|c| c.surface).collect()
}

#[test]
fn english_words_are_predicted_in_kana_mode() {
    let mut k = english_keyboard();
    k.press("'Tom");
    assert_eq!(offered(&k), ["Tomorrow", "Tomato"]);
    assert_eq!(k.press("Tab Enter 'ka Enter"), "Tomorrowか");
    // 文の初めの大文字は覚えない
    assert_eq!(k.learned(), [("tomorrow".into(), "tomorrow".into(), false)]);
    // かなの途中の大文字では出さない
    k.press("'aTom");
    assert!(offered(&k).is_empty());
}

#[test]
fn half_width_words_are_held_only_while_typed() {
    let mut k = english_keyboard();
    k.press("Shift+Muhenkan");
    assert!(k.passes("1"));
    assert!(k.passes("Space"));
    k.press("'tom");
    assert_eq!(k.shown(), "tom");
    assert_eq!(offered(&k), ["tomorrow", "tomato"]);
    // 選ばなければ、打ったとおりに入る
    assert_eq!(k.press("Space"), "tom ");
    assert!(k.passes("Space"));
    assert_eq!(k.press("'it's,"), "it's,");
    assert_eq!(k.press("'mp3."), "mp3.");
    assert!(k.passes("."));
    // 選んだ後のSpaceも、次の候補ではなく空白にする
    assert_eq!(k.press("'mon Tab Space"), "Monday ");
    assert_eq!(k.press("'to Tab '!"), "tomorrow!");
    assert_eq!(k.press("'tom Tab Tab Space"), "tomato ");
    // 消し切れば、また打った文字をアプリに渡す
    k.press("'t Backspace");
    assert!(k.passes("Backspace"));

    k.engine.set_prediction_enabled(false);
    assert!(k.passes("t"));
}

/// 日本語入力がオフのまま、画面キーボードで打つ。
#[test]
fn words_touched_while_off_are_predicted() {
    fn touch(k: &mut Keyboard, keys: &str) -> String {
        let mut commit = String::new();
        for c in keys.chars() {
            let press = Press::new(Key::Char(c));
            assert!(k.input.consumes_touch(&k.engine, press), "{c}");
            let response = k.input.touch(&mut k.engine, press, Near::new()).unwrap();
            assert!(response.consumed && !k.input.is_on(), "{c}");
            commit += &response.commit;
        }
        commit
    }
    let mut k = english_keyboard();
    k.press("Zenkaku");
    // 物理キーボードの文字と、単語の外の記号は、今までどおりアプリに渡す
    assert!(k.passes("t"));
    for c in ['1', '.', ' '] {
        let press = Press::new(Key::Char(c));
        assert!(!k.input.consumes_touch(&k.engine, press), "{c}");
        let near = Near::new();
        assert!(!k.input.touch(&mut k.engine, press, near).unwrap().consumed);
    }
    assert_eq!(touch(&mut k, "tom"), "");
    assert_eq!(k.shown(), "tom");
    assert_eq!(offered(&k), ["tomorrow", "tomato"]);
    k.press("Escape");
    for (keys, commit) in [
        ("Tab 1", "tomorrow"),
        ("Tab Space", "tomorrow "),
        ("Space", "tom "),
        ("Enter", "tom"),
        ("Zenkaku", "tom"),
        ("ImeOff", "tom"),
        ("Escape", ""),
        ("Backspace Backspace Backspace", ""),
    ] {
        touch(&mut k, "tom");
        assert_eq!(k.press(keys), commit, "{keys}");
        assert_eq!(k.shown(), "", "{keys}");
        // 「あ」に替えるキーのほかは、オフに戻る
        assert_eq!(k.input.is_on(), keys == "Zenkaku", "{keys}");
        k.press("ImeOff");
        assert_eq!(k.input.state(), State::Off, "{keys}");
    }
    assert_eq!(touch(&mut k, "it's,"), "it's,");
    touch(&mut k, "tom");
    k.input.discard();
    assert_eq!(k.input.state(), State::Off);
    // かなに替えた後は、いつもどおり
    touch(&mut k, "tom");
    assert_eq!(k.press("ImeOn 'ka Enter"), "tomか");
    k.press("ImeOff");
    k.engine.set_prediction_enabled(false);
    assert!(
        !k.input
            .consumes_touch(&k.engine, Press::new(Key::Char('t')))
    );
}

#[test]
fn learned_english_words_come_first_and_can_be_disabled() {
    let mut k = english_keyboard();
    k.press("Shift+Muhenkan 'tom Tab Tab Enter");
    k.press("'TOM");
    assert_eq!(offered(&k), ["TOMATO", "TOMORROW"]);
    k.press("Tab Ctrl+Delete");
    assert_eq!(offered(&k), ["TOMORROW", "TOMATO"]);
    assert_eq!(k.learned(), [("tomato".into(), "tomato".into(), true)]);
    k.press("Escape Escape");
    k.input.set_private(true);
    k.press("'tom Tab Enter");
    assert_eq!(k.learned().len(), 1);
}

#[test]
fn predictions_are_shown_and_chosen() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kaig");
    let view = k.input.view();
    assert_eq!(view.candidates[0].surface, "会議");
    assert_eq!(view.selected, None);
    k.press("Tab");
    assert_eq!(k.shown(), "会議");
    // やめると、打ちかけのローマ字まで戻る
    k.press("Escape");
    assert_eq!(k.shown(), "かいg");
    assert_eq!(k.press("Down Down Enter"), "会議室");
    assert_eq!(k.learned(), [("かいぎしつ".into(), "会議室".into(), false)]);
}

#[test]
fn prediction_can_be_committed_at_once_and_turned_off() {
    let mut k = Keyboard::new(Style::Google);
    assert_eq!(k.press("'kaig Shift+Enter"), "会議");
    k.engine.set_prediction_enabled(false);
    k.press("'kaig");
    assert!(k.input.view().candidates.is_empty());
    assert_eq!(k.press("Tab Shift+Enter"), "");
    assert_eq!(k.shown(), "かいg");
}

#[test]
fn other_keys_during_prediction_act_on_the_reading() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kaigi Tab F7");
    assert_eq!(k.shown(), "[カイギ]");
}

#[test]
fn ctrl_delete_disables_a_learned_candidate() {
    for style in Style::ALL {
        let mut k = Keyboard::new(style);
        k.press("'kanjiwokaku Space Space Enter 'kanjiwokaku Space");
        assert_eq!(k.shown(), "[感じを]|書く");
        k.press("Ctrl+Delete");
        assert_eq!(k.shown(), "[漢字を]|書く");
        assert_eq!(k.learned(), [("かんじ".into(), "感じ".into(), true)]);
        // 学習による候補でなければ何もしない
        k.press("Ctrl+Delete");
        assert_eq!(k.learned().len(), 1);
    }
}

#[test]
fn ctrl_delete_works_when_the_llm_agrees_with_the_learned_word() {
    let mut k = Keyboard::new(Style::MsIme);
    // 一度替えてから元の「漢字」を選び、覚えさせる
    k.press("'kanji Space Space Shift+Space Enter 'kanjiwokaku Space Ctrl+Delete");
    assert_eq!(k.shown(), "[漢字を]|書く");
    assert_eq!(k.learned(), [("かんじ".into(), "漢字".into(), true)]);
}

#[test]
fn ctrl_delete_disables_a_learned_prediction() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kaigis Tab Enter 'kai Tab");
    assert_eq!(k.shown(), "会議室");
    k.press("Ctrl+Delete");
    assert_eq!(k.input.state(), State::Typing);
    assert!(k.learned()[0].2);
}

#[test]
fn a_disabled_prediction_does_not_come_back() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanji Space Space Enter 'kanji");
    assert_eq!(suggested(&mut k)[0], ("感じ".into(), Source::Learned));
    k.press("Tab Ctrl+Delete");
    assert!(k.learned()[0].2);
    assert_eq!(suggested(&mut k)[0].0, "漢字");
    k.press("Space");
    assert_eq!(k.shown(), "[漢字]");
}

#[test]
fn a_partly_committed_sentence_is_the_context_only_until_it_ends() {
    let mut k = Keyboard::new(Style::MsIme);
    for end in ["Enter", "Escape Escape", "Zenkaku Zenkaku"] {
        k.press("'kanjiwokaku Space Ctrl+Down");
        assert_eq!(k.input.context, "漢字を");
        k.press(end);
        assert_eq!(k.input.context, "", "{end}");
    }
    k.press("'kanjiwokaku Space Ctrl+Down");
    k.input.discard();
    assert_eq!(k.input.context, "");
}

#[test]
fn last_commit_can_be_disabled_only_right_after_it() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanji Space Space Enter");
    assert!(!k.learned()[0].2);
    k.press("Ctrl+Shift+Backspace");
    assert!(k.learned()[0].2);
    assert!(k.passes("Ctrl+Shift+Backspace"));

    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanji Space Space Enter Left");
    assert!(k.passes("Ctrl+Shift+Backspace"));
    // 学習しなかった確定の後では、前の記録に効かない
    k.press("'a Enter");
    assert!(k.passes("Ctrl+Shift+Backspace"));
    assert!(!k.learned()[0].2);
}

#[test]
fn private_input_is_not_learned() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("Ctrl+Shift+F10");
    assert!(k.input.is_private());
    assert_eq!(k.press("'kanji Space Space Enter"), "感じ");
    assert!(k.learned().is_empty());
}

#[test]
fn unknown_keys_are_kept_from_the_application_only_while_typing() {
    let mut k = Keyboard::new(Style::MsIme);
    assert!(k.passes("Ctrl+s"));
    k.press("'a");
    assert!(!k.passes("Ctrl+w"));
    assert!(!k.passes("F12"));
    k.press("Space");
    assert!(!k.passes("Ctrl+w"));
}

#[test]
fn style_can_be_changed_while_typing() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanjiwokaku Space");
    k.input.set_style(Style::Atok).unwrap();
    k.press("Left");
    assert_eq!(k.shown(), "[漢字]|を|書く");
}

#[test]
fn converted_form_keys_are_learned_as_kana_but_not_as_letters() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'aiu F10 Enter");
    assert!(k.learned().is_empty());
    k.press("'aiu F7 Enter");
    assert_eq!(k.learned(), [("あいう".into(), "アイウ".into(), false)]);
}

/// どの順でキーを押しても落ちず、状態と表示が食い違わない。
#[test]
fn random_keys_never_break_the_state() {
    let keys = "a i k n y K 1 2 - . Space Enter Escape Backspace Delete Insert Tab Left Right Up Down \
        Home End PageUp PageDown F6 F7 F8 F9 F10 Henkan Muhenkan Zenkaku Eisu Hiragana ImeOn ImeOff \
        Shift+Left Shift+Right Shift+Space Shift+Tab Shift+Enter Shift+Henkan Shift+Muhenkan \
        Shift+Hiragana Ctrl+Left Ctrl+Right Ctrl+Up Ctrl+Down Ctrl+Delete Ctrl+n Ctrl+Muhenkan \
        Ctrl+Shift+Backspace";
    let keys: Vec<_> = keys
        .split_whitespace()
        .map(|k| Press::parse(k).unwrap())
        .collect();
    for style in Style::ALL {
        let mut k = english_keyboard();
        k.input.set_style(style).unwrap();
        let mut seed = 20_261_225_u64;
        for _ in 0..20_000 {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            // 文字を多めにし、オフのままにならないようにする
            let at = (seed >> 33) as usize % (keys.len() + 40);
            let press = keys.get(at).copied().unwrap_or(keys[at % 5]);
            if k.input.state() == State::Off && seed & 7 << 21 == 0 {
                k.press("Zenkaku");
            }
            let is_touched = seed & 1 << 20 != 0;
            let (expected, response) = if is_touched {
                let expected = k.input.consumes_touch(&k.engine, press);
                let near = Near::new();
                (expected, k.input.touch(&mut k.engine, press, near).unwrap())
            } else {
                let expected = k.input.consumes(&k.engine, press);
                (expected, k.input.press(&mut k.engine, press).unwrap())
            };
            assert_eq!(response.consumed, expected, "{style:?} {press:?}");
            let view = k.input.view();
            let text: String = view.parts.iter().map(|p| p.text.as_str()).collect();
            let is_idle = matches!(k.input.state(), State::Off | State::Empty);
            assert_eq!(text.is_empty(), is_idle, "{style:?} {press:?}");
            assert!(view.cursor <= text.chars().count());
            assert!(view.selected.is_none_or(|s| s < view.candidates.len()));
            // 長い入力がたまり続けないようにする
            if text.chars().count() > 12 {
                k.press("Enter");
            }
        }
    }
}

#[test]
fn discard_throws_away_the_text_but_stays_on() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanji Space");
    k.input.discard();
    assert_eq!(k.shown(), "");
    assert_eq!(k.press("'a Enter"), "あ");
    k.press("Zenkaku");
    k.input.discard();
    assert_eq!(k.input.state(), State::Off);
}

#[test]
fn reconvert_key_differs_by_style() {
    for (style, key, other) in [
        (Style::MsIme, "Henkan", "Shift+Henkan"),
        (Style::Google, "Henkan", "Shift+Henkan"),
        (Style::Atok, "Shift+Henkan", "Shift+Muhenkan"),
    ] {
        let mut keyboard = Keyboard::new(style);
        let asks = |keyboard: &mut Keyboard, key: &str| {
            let press = Press::parse(key).unwrap();
            let response = keyboard.input.press(&mut keyboard.engine, press);
            response.unwrap().reconvert
        };
        assert!(asks(&mut keyboard, key));
        assert!(!asks(&mut keyboard, other));
        // オフの間も使える。頼んだだけでは状態は変わらない
        keyboard.press("Zenkaku");
        assert!(asks(&mut keyboard, key));
        assert_eq!(keyboard.input.state(), State::Off);
        // 入力中は再変換にならない
        keyboard.press("Zenkaku 'ka");
        assert!(!asks(&mut keyboard, key));
    }
}

#[test]
fn last_commit_is_reconverted_with_its_reading() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    assert_eq!(keyboard.press("'kanjiwokaku Space Enter"), "漢字を書く");
    let again = |k: &mut Keyboard, selected: &str, before: &str| {
        k.input.reconvert(&k.engine, selected, before).unwrap()
    };
    // カーソルの前にその文字がなければ、何もしない
    assert_eq!(again(&mut keyboard, "", "別の文"), None);
    assert_eq!(keyboard.input.state(), State::Empty);
    let target = again(&mut keyboard, "", "前の文。漢字を書く").unwrap();
    assert_eq!((target.text.as_str(), target.before), ("漢字を書く", true));
    // 元の表記のまま候補が出る
    assert_eq!(keyboard.shown(), "[漢字を]|書く");
    let view = keyboard.input.view();
    assert_eq!(view.selected, Some(0));
    assert_eq!(view.candidates[0].surface, "漢字を");
    // 選び直すと置き換わり、選んだ語だけを学習する
    assert_eq!(keyboard.press("Space Enter"), "感じを書く");
    assert_eq!(
        keyboard.learned(),
        [("かんじ".into(), "感じ".into(), false)]
    );
}

#[test]
fn escape_during_reconversion_brings_the_text_back() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.press("'kanjiwokaku Space Enter Zenkaku");
    let engine = &keyboard.engine;
    // 確定した文の一部の文節と、助詞を除いた語も選べる
    for selected in ["漢字を", "書く", "漢字"] {
        let target = keyboard.input.reconvert(engine, selected, "").unwrap();
        assert_eq!(target.unwrap().text, selected);
        let press = Press::parse("Escape").unwrap();
        let mut engine = Engine::new(Converter {
            model: Box::new(Table),
            dict: None,
            beam: 1,
        });
        let response = keyboard.input.press(&mut engine, press).unwrap();
        assert_eq!(response.commit, selected);
        assert_eq!(keyboard.input.state(), State::Empty);
    }
    // 選び直さずに確定しても、学習しない
    let engine = &keyboard.engine;
    keyboard.input.reconvert(engine, "漢字", "").unwrap();
    assert_eq!(keyboard.press("Enter"), "漢字");
    assert!(keyboard.learned().is_empty());
}

#[test]
fn unknown_text_is_read_with_the_dictionary() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    let mut start = |text: &str| {
        let target = keyboard.input.reconvert(&keyboard.engine, text, "");
        let shown = target.unwrap().map(|_| keyboard.shown());
        keyboard.input.discard();
        shown
    };
    assert_eq!(start("会議室").as_deref(), Some("[会議室]"));
    assert_eq!(start("感じを書く").as_deref(), Some("[感じを]|書く"));
    // 辞書にない漢字、英数字、複数の行は扱わない
    assert_eq!(start("鬱"), None);
    assert_eq!(start("abc"), None);
    assert_eq!(start("会議\n会議"), None);
}

#[test]
fn private_and_forgotten_text_is_not_remembered() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.input.set_private(true);
    keyboard.press("'kanjiwokaku Space Enter");
    let engine = &keyboard.engine;
    assert!(
        keyboard
            .input
            .reconvert(engine, "", "漢字を書く")
            .unwrap()
            .is_none()
    );
    keyboard.input.set_private(false);
    keyboard.press("'kanjiwokaku Space Enter");
    keyboard.input.forget();
    let engine = &keyboard.engine;
    assert!(
        keyboard
            .input
            .reconvert(engine, "", "漢字を書く")
            .unwrap()
            .is_none()
    );
}

#[test]
fn part_of_a_reconversion_can_be_committed() {
    let mut keyboard = Keyboard::new(Style::Atok);
    keyboard.press("'kanjiwokaku Space Enter");
    let engine = &keyboard.engine;
    keyboard.input.reconvert(engine, "", "漢字を書く").unwrap();
    assert_eq!(keyboard.press("Down"), "漢字を");
    assert_eq!(keyboard.shown(), "[書く]");
    // 残りは読みに戻せる
    keyboard.press("Escape");
    assert_eq!(keyboard.shown(), "かく");
    assert_eq!(keyboard.press("Space Enter"), "書く");
}

#[test]
fn romaji_continues_after_a_wrong_key_is_deleted() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.press("r y o u k j");
    assert_eq!(keyboard.shown(), "りょうkj");
    keyboard.press("Backspace a");
    assert_eq!(keyboard.shown(), "りょうか");
    // かなを消して、ローマ字が残ったときも同じ
    keyboard.press("Escape Escape k y j Backspace o");
    assert_eq!(keyboard.shown(), "きょ");
    keyboard.press("Escape Escape k j a Backspace Backspace a");
    assert_eq!(keyboard.shown(), "か");
    // ほかの文字を消しても、ローマ字ではない文字はそのまま
    keyboard.press("Escape Escape n k Backspace a");
    assert_eq!(keyboard.shown(), "んあ");
}

/// 画面キーボードで打つ。どのキーも、`near`にある隣のキーに近い場所に触れたとする。
fn touch(keyboard: &mut Keyboard, keys: &str, near: &[(char, &str)]) {
    for key in keys.chars() {
        let others = near.iter().find(|(c, _)| *c == key).map_or("", |n| n.1);
        let near = others.chars().map(|c| (c, 1000)).collect();
        let press = Press::new(Key::Char(key));
        keyboard
            .input
            .touch(&mut keyboard.engine, press, near)
            .unwrap();
    }
}

fn surfaces(keyboard: &Keyboard) -> Vec<String> {
    let view = keyboard.input.view();
    view.candidates.into_iter().map(|c| c.surface).collect()
}

const NEAR: &[(char, &str)] = &[
    ('j', "k"),
    ('k', "j"),
    ('s', "a"),
    ('a', "s"),
    ('u', "i"),
    ('i', "u"),
];

#[test]
fn a_neighbouring_key_is_corrected_in_predictions() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    // 「kaigi」の「k」と「i」を1か所ずつ間違える
    for wrong in ["jaigi", "kaugi", "kaigu", "ksigi"] {
        touch(&mut keyboard, wrong, NEAR);
        assert!(surfaces(&keyboard).contains(&"会議".to_string()), "{wrong}");
        keyboard.press("Escape Escape");
    }
    // 打っている途中でも、続きを補う
    touch(&mut keyboard, "jaigis", NEAR);
    assert!(surfaces(&keyboard).contains(&"会議室".to_string()));
    keyboard.press("Escape Escape");
    // 物理キーボードでは直さない
    keyboard.press("j a i g i");
    assert!(surfaces(&keyboard).is_empty());
}

#[test]
fn a_corrected_prediction_is_learned_with_the_right_reading() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    touch(&mut keyboard, "jaigi", NEAR);
    let index = surfaces(&keyboard)
        .iter()
        .position(|s| s == "会議")
        .unwrap();
    let committed = keyboard.press(&format!("Tab {}", index + 1));
    assert_eq!(committed, "会議");
    assert_eq!(
        keyboard.learned(),
        [("かいぎ".into(), "会議".into(), false)]
    );
}

#[test]
fn a_neighbouring_key_is_corrected_in_candidates_without_learning() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    touch(&mut keyboard, "kaugi", NEAR);
    keyboard.press("Space Space");
    let index = surfaces(&keyboard)
        .iter()
        .position(|s| s == "会議")
        .unwrap();
    keyboard.press(&format!("{}", index + 1));
    assert_eq!(keyboard.press("Enter"), "会議");
    assert!(keyboard.learned().is_empty());
}

#[test]
fn physical_keys_are_corrected_only_when_turned_on() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    let meeting = "会議".to_string();
    keyboard.press("k a u g i");
    assert!(!surfaces(&keyboard).contains(&meeting));
    keyboard.press("Escape Escape");
    keyboard.engine.set_correction_enabled(true);
    keyboard.press("k a u g i");
    assert!(surfaces(&keyboard).contains(&meeting));
    // 予測変換がオフでも、変換の候補には出る
    keyboard.engine.set_prediction_enabled(false);
    keyboard.press("Escape Escape k a u g i");
    assert!(surfaces(&keyboard).is_empty());
    keyboard.press("Space Space");
    assert!(surfaces(&keyboard).contains(&meeting));
}

#[test]
fn private_fields_and_the_switch_do_not_cancel_each_other() {
    let mut k = Keyboard::new(Style::MsIme);
    // 記録しない欄では、切り替えのキーを押しても記録しない
    k.input.set_private(true);
    k.press("Ctrl+Shift+F10 Ctrl+Shift+F10");
    k.press("'kanji Space Space Enter");
    assert!(k.learned().is_empty());
    // 利用者が切り替えていれば、普通の欄に移っても記録しない
    k.press("Ctrl+Shift+F10");
    k.input.set_private(false);
    k.press("'kanji Space Space Enter");
    assert!(k.learned().is_empty());
    k.press("Ctrl+Shift+F10");
    k.press("'kanji Space Space Enter");
    assert_eq!(k.learned().len(), 1);
}

impl Keyboard {
    /// 記録した打ち直し。`直前>打ったキー>打ち直したキー`の形。
    fn slips(&self) -> Vec<String> {
        let list = self.engine.learning.as_ref().unwrap().revisions().unwrap();
        let mut slips: Vec<String> = list
            .into_iter()
            .map(|r| {
                format!(
                    "{}>{}>{} {}",
                    r.slip.previous, r.slip.typed, r.slip.meant, r.count
                )
            })
            .collect();
        slips.sort();
        slips
    }
}

#[test]
fn retyped_keys_are_recorded_on_commit() {
    let mut k = Keyboard::new(Style::MsIme);
    // 「kaigu」の「ぐ」を消して「gi」。確定するまでは記録しない
    k.press("'kaigu Backspace 'gi");
    assert!(k.slips().is_empty());
    k.press("Space Enter");
    assert_eq!(k.slips(), ["g>u>i 1"]);
    // 変換せずに確定しても同じ。打ちかけのローマ字を消したときも
    k.press("'kaih Backspace 'gi Enter");
    assert_eq!(k.slips(), ["g>u>i 1", "i>h>g 1"]);
    // すべて消して打ち直した
    k.press("'jaigi Backspace Backspace Backspace Backspace 'kaigi Enter");
    assert_eq!(k.slips(), [">j>k 1", "g>u>i 1", "i>h>g 1"]);
    // カーソルを戻して直した
    k.press("'kaugi Left Backspace 'i Enter");
    assert_eq!(k.slips().len(), 4);
    // 次の入力に持ち越さない
    k.press("'kaigi Enter");
    assert_eq!(k.slips().len(), 4);
}

#[test]
fn rewording_and_private_input_are_not_recorded_as_slips() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kaigi Backspace 'gi Enter");
    k.press("'kanji Backspace Backspace 'igi Enter");
    // 消してやめた後に、別の場所で打った
    k.press("'kaigu Backspace Backspace Backspace");
    k.input.discard();
    k.press("'kaigi Enter");
    k.press("'kaigu Backspace Escape 'kaigi Enter");
    // 英単語
    k.press("'Kaigu Backspace 'i Enter");
    assert_eq!(k.slips(), [""; 0]);
    k.input.set_private(true);
    k.press("'kaigu Backspace 'gi Enter");
    assert_eq!(k.slips(), [""; 0]);
    k.input.set_private(false);
    k.press("'kaigu Backspace 'gi Enter");
    assert_eq!(k.slips(), ["g>u>i 1"]);
}

#[test]
fn recorded_slips_do_not_change_the_candidates() {
    let mut k = Keyboard::new(Style::MsIme);
    let shown = |k: &mut Keyboard| {
        k.press("'kaigu");
        let typing = format!("{:?}", k.input.view());
        k.press("Space");
        let converting = format!("{:?}", k.input.view());
        k.input.discard();
        (typing, converting)
    };
    let before = shown(&mut k);
    for _ in 0..3 {
        k.press("'kaigu Backspace 'gi Enter");
    }
    assert_eq!(k.slips(), ["g>u>i 3"]);
    assert_eq!(shown(&mut k), before);
}

#[test]
fn symbols_from_the_screen_keyboard_keep_their_place() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.press("'a");
    for c in ['「', '〜'] {
        let press = Press::new(Key::Char(c));
        let response = keyboard
            .input
            .touch(&mut keyboard.engine, press, Vec::new());
        assert!(response.unwrap().consumed);
    }
    keyboard.press("'i");
    assert_eq!(keyboard.press("Enter"), "あ「〜い");
}

/// 打鍵の合間の仕事をしてから、候補を求める。
fn suggested(keyboard: &mut Keyboard) -> Vec<(String, Source)> {
    let Keyboard { input, engine, .. } = keyboard;
    input.prepare_suggestion(engine).unwrap();
    input.suggest(engine);
    let found = input.view().candidates;
    found.into_iter().map(|c| (c.surface, c.source)).collect()
}

#[test]
fn the_first_conversion_leads_the_predictions() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.press("'kanjiwokaku");
    assert!(keyboard.input.view().candidates.is_empty());
    assert_eq!(suggested(&mut keyboard)[0].0, "漢字を書く");
    // 何度頼んでも増えない
    assert_eq!(suggested(&mut keyboard).len(), 1);
    // 変換してそのまま確定したときと同じで、学習しない
    assert_eq!(keyboard.press("Tab 1"), "漢字を書く");
    assert!(keyboard.learned().is_empty());
}

#[test]
fn candidates_prepared_ahead_are_the_same() {
    let shown = |keyboard: &Keyboard| (keyboard.shown(), keyboard.input.view().candidates);
    for keys in [
        "'kanjiwokaku Space",
        "'kanjiwokaku Space Right",
        "'kanji Space F7",
    ] {
        let mut usual = Keyboard::new(Style::MsIme);
        usual.press(keys);
        usual.press("Space");
        let mut ahead = Keyboard::new(Style::MsIme);
        ahead.press(keys);
        ahead.input.prepare_candidates(&ahead.engine).unwrap();
        // 求めただけでは、画面は変わらない
        assert!(ahead.input.view().candidates.is_empty());
        assert!(!ahead.input.can_prepare_candidates());
        ahead.press("Space");
        assert_eq!(shown(&ahead), shown(&usual), "{keys}");
    }
}

#[test]
fn candidates_prepared_ahead_are_not_used_for_another_clause() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    assert!(!keyboard.input.can_prepare_candidates());
    keyboard.press("'kanji");
    assert!(!keyboard.input.can_prepare_candidates());
    keyboard.press("Space");
    keyboard.input.prepare_candidates(&keyboard.engine).unwrap();
    // 確定して、別の語を変換する
    keyboard.press("Enter 'kaku Space");
    assert!(keyboard.input.can_prepare_candidates());
    keyboard.press("Space");
    let found = keyboard.input.view().candidates;
    assert!(found.iter().any(|c| c.surface == "描く"));
    assert!(found.iter().all(|c| c.surface != "感じ"));
}

#[test]
fn a_learned_word_keeps_its_mark_as_the_first_conversion() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    keyboard.press("'kanji Space Space Enter");
    let learned = keyboard.learned()[0].1.clone();
    keyboard.press("'kanji");
    let found = suggested(&mut keyboard);
    let count = found.iter().filter(|(text, _)| *text == learned).count();
    assert_eq!((&found[0], count), (&(learned, Source::Learned), 1));
}

#[test]
fn the_first_conversion_follows_the_typed_text() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    // 子音だけのところでは出さず、最後の「n」は「ん」と考える
    keyboard.press("'kanjik");
    assert!(suggested(&mut keyboard).is_empty());
    keyboard.press("Backspace 'n");
    assert_eq!(suggested(&mut keyboard)[0].0, "かんじん");
    // 前の読みの変換を、次の読みに出さない
    keyboard.press("'a");
    let Keyboard { input, engine, .. } = &mut keyboard;
    input.suggest(engine);
    assert!(input.view().candidates.is_empty());
    // 途中にカーソルがあるときと、予測がオフのときも出さない
    keyboard.press("Left");
    assert!(suggested(&mut keyboard).is_empty());
    keyboard.press("Right");
    keyboard.engine.set_prediction_enabled(false);
    assert!(suggested(&mut keyboard).is_empty());
}

#[test]
fn a_usual_continuation_leads_only_in_the_middle_of_a_word() {
    let mut keyboard = Keyboard::new(Style::MsIme);
    let words = [
        ("ありが", "有賀", 5078),
        ("ありがとう", "ありがとう", 592),
        ("わたしのなつ", "私の夏", 4857),
        ("かんじ", "感じ", 1678),
        ("かんじる", "感じる", 100),
    ];
    keyboard.engine.converter.dict = Some(Dictionary::build(words).unwrap());
    let mut first = |keys: &str| {
        keyboard.press(keys);
        let found = suggested(&mut keyboard);
        keyboard.press("Escape Escape");
        found.into_iter().take(2).map(|c| c.0).collect::<Vec<_>>()
    };
    assert_eq!(first("'ariga"), ["ありがとう", "ありが"]);
    assert_eq!(first("'watashino"), ["わたしの", "私の夏"]);
    assert_eq!(first("'kanji"), ["漢字", "感じる"]);
    // 2番目に出した変換も、変換してそのまま確定したときと同じ扱い
    keyboard.press("'ariga");
    suggested(&mut keyboard);
    assert_eq!(keyboard.press("Tab 2"), "ありが");
    assert!(keyboard.learned().is_empty());
}

#[test]
fn a_period_between_digits_becomes_a_decimal_point() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'0.");
    assert_eq!(k.shown(), "0。");
    k.press("'0");
    assert_eq!(k.shown(), "0.0");
    assert_eq!(k.press("Enter"), "0.0");
    assert_eq!(
        k.press("'ver1.2.3desu. Enter"),
        "ヴぇr1.2.3です。".replace("ヴ", "ゔ")
    );
    // 数字に挟まれていなければ「。」のまま
    assert_eq!(k.press("'1.a.2. Enter"), "1。あ。2。");
    // 数字を消したら「。」に戻し、間に数字を入れたら小数点にする
    k.press("'3.1 Backspace");
    assert_eq!(k.shown(), "3。");
    k.press("'a Left '5");
    assert_eq!(k.shown(), "3.5あ");
    k.press("Escape");
    k.press("'3.14 Space");
    assert_eq!(k.press("Enter"), "3.14");
    // 画面キーボードから「。」が届いたとき
    k.press("'2");
    let press = Press::new(Key::Char('。'));
    k.input.touch(&mut k.engine, press, Vec::new()).unwrap();
    assert_eq!(k.press("'5 Enter"), "2.5");
    // カタカナ入力でも同じ
    assert_eq!(k.press("Shift+Hiragana '0.5a. Enter"), "0.5ア。");
}

#[test]
fn three_periods_are_converted_to_an_ellipsis() {
    let mut k = Keyboard::new(Style::MsIme);
    // 変換しなければ、打ったとおりに入る
    assert_eq!(k.press("'... Enter"), "。。。");
    k.press("'... Space");
    assert_eq!(k.shown(), "[…]");
    k.press("Space");
    let found: Vec<_> = k.input.view().candidates;
    let found: Vec<_> = found.iter().map(|c| c.surface.as_str()).collect();
    assert_eq!(found, ["…", "……", "。。。"]);
    assert_eq!(k.press("Enter"), "……");
    // 選んだ形を覚える
    assert_eq!(k.press("'... Space Enter"), "……");

    let mut k = Keyboard::new(Style::MsIme);
    assert_eq!(k.press("'kanji... Space Enter"), "漢字…");
    assert_eq!(k.press("'...... Space Enter"), "……");
    assert_eq!(k.press("'/// Space Enter"), "…");
    assert_eq!(k.press("'kanji.. Space Enter"), "漢字。。");
    // 語を選ぶと、記号を除いて覚える
    k.press("'kanji... Space Space");
    assert_eq!(k.shown(), "[感じ…]");
    k.press("Enter");
    assert_eq!(k.press("'kanji Space Enter"), "感じ");
    let learned = k.learned();
    assert_eq!(learned.len(), 1);
    assert_eq!(
        (learned[0].0.as_str(), learned[0].1.as_str()),
        ("かんじ", "感じ")
    );
}

#[test]
fn symbols_are_chosen_by_name_without_being_learned() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'hosi Space Space");
    let found = k.input.view().candidates;
    let number = 1 + found.iter().position(|c| c.surface == "★").unwrap();
    k.press(&format!("'{number}"));
    assert_eq!(k.press("Enter"), "★");
    assert!(k.learned().is_empty());
    assert_eq!(k.press("'hosi Space Enter"), "ほし");
}

type Break = fn(&mut Keyboard);
type Switch = fn(&mut Keyboard, bool);

/// 次の語の予測をオンにして始める。
#[test]
fn own_words_are_hidden_while_the_screen_is_locked() {
    let mut k = following_keyboard();
    let mut user = UserDictionary::open(&k._dir.path().join("u")).unwrap();
    user.add(Word {
        reading: "かんじ".into(),
        surface: "莞爾".into(),
        note: String::new(),
    })
    .unwrap();
    k.engine.user = Some(user);
    // 「感じ」を選んで学習し、「書く」とのつながりも覚えさせる
    for _ in 0..2 {
        k.press("'kanji Space Space Enter");
        k.press("'kaku Space Enter");
    }
    let convert = |k: &mut Keyboard| {
        k.press("'kanji Space Space");
        let found: Vec<_> = k
            .input
            .view()
            .candidates
            .iter()
            .map(|c| c.surface.clone())
            .collect();
        k.press("Escape Escape Escape");
        found
    };
    let open = convert(&mut k);
    assert!(open.contains(&"莞爾".to_string()), "{open:?}");

    k.engine.hide_own_words(true);
    k.input.set_private(true);
    k.input.drop_candidates_ahead();
    let hidden = convert(&mut k);
    assert!(!hidden.contains(&"莞爾".to_string()), "{hidden:?}");
    assert_eq!(hidden[0], "漢字");
    k.press("'kanji Space Enter");
    assert!(k.input.view().following.is_empty());

    k.engine.hide_own_words(false);
    k.input.set_private(false);
    k.input.drop_candidates_ahead();
    assert_eq!(convert(&mut k), open);
}

fn following_keyboard() -> Keyboard {
    let mut k = Keyboard::new(Style::MsIme);
    k.engine.set_following_enabled(true);
    k
}

#[test]
fn a_repeated_pair_is_offered_after_the_first_word() {
    let mut k = following_keyboard();
    for _ in 0..2 {
        k.press("'arigatou Enter");
        assert!(k.input.view().following.is_empty());
        k.press("'gozaimasu Enter Enter");
    }
    k.press("'arigatou Enter");
    assert_eq!(k.input.view().following, ["ございます"]);
    // 打ち始めると消え、すべて消すとまた出る
    k.press("'a");
    assert!(k.input.view().following.is_empty());
    k.press("Backspace");
    assert_eq!(k.input.view().following, ["ございます"]);
    let response = k.input.follow(&mut k.engine, 0).unwrap();
    assert_eq!(response.commit, "ございます");
    assert!(k.input.view().following.is_empty());
    // もう一度頼まれても、何も入れない
    assert_eq!(k.input.follow(&mut k.engine, 0).unwrap().commit, "");
    // 選んだだけでは、語の学習はしない
    assert!(k.learned().is_empty());
}

#[test]
fn clauses_of_one_sentence_are_connected() {
    let mut k = following_keyboard();
    for _ in 0..2 {
        k.press("'kanjiwokaku Space Enter Enter");
    }
    k.press("'kanjiwo Space Enter");
    assert_eq!(k.input.view().following, ["書く"]);
}

/// 続けて入れていない2つの語は、つなげない。
#[test]
fn words_are_not_connected_across_a_break() {
    let breaks: [(&str, Break); 5] = [
        ("改行", |k| drop(k.press("Enter"))),
        ("空白", |k| drop(k.press("Space"))),
        ("英単語", |k| drop(k.press("'Abc Enter"))),
        ("句点", |k| drop(k.press("'. Enter"))),
        ("入力欄の移動", |k| k.input.discard()),
    ];
    for (name, stop) in breaks {
        let mut k = following_keyboard();
        for _ in 0..3 {
            k.press("'arigatou Enter");
            stop(&mut k);
            k.press("'gozaimasu Enter Enter");
        }
        k.press("'arigatou Enter");
        let shown = k.input.view().following;
        assert!(!shown.contains(&"ございます".to_string()), "{name}");
    }
}

#[test]
fn private_and_disabled_input_leaves_no_connection() {
    let settings: [(&str, Switch); 3] = [
        ("記録しない欄", |k, on| k.input.set_private(!on)),
        ("次の語の予測がオフ", |k, on| {
            k.engine.set_following_enabled(on)
        }),
        ("学習がオフ", |k, on| {
            k.engine.learning.as_mut().unwrap().set_enabled(on)
        }),
    ];
    for (name, set) in settings {
        let mut k = following_keyboard();
        set(&mut k, false);
        for _ in 0..3 {
            k.press("'arigatou Enter 'gozaimasu Enter Enter");
        }
        set(&mut k, true);
        k.press("'arigatou Enter");
        assert!(k.input.view().following.is_empty(), "{name}");
    }
}

/// 読みをそのまま返し、呼ばれた回数を数えるLLMの代わり。長すぎる読みは、本物と同じように失敗する。
struct Counting(Arc<AtomicUsize>);

impl Llm for Counting {
    fn convert(
        &self,
        reading: &str,
        _: &str,
        _: usize,
        _: Option<Instant>,
    ) -> Result<Option<Vec<String>>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        anyhow::ensure!(reading.chars().count() <= MAX_READING, "長すぎる読み");
        Ok(Some(vec![reading.to_string()]))
    }

    fn set_threads(&mut self, _: u32) {}
}

#[test]
fn finished_parts_of_a_long_reading_are_not_converted_again() {
    let mut k = Keyboard::new(Style::MsIme);
    let count = Arc::new(AtomicUsize::new(0));
    k.engine.converter.model = Box::new(Counting(count.clone()));
    k.press(&format!("'{}", "a".repeat(130)));
    assert_eq!(suggested(&mut k)[0].0, "あ".repeat(130));
    assert_eq!(count.swap(0, Ordering::Relaxed), 3);
    k.press("'a");
    assert_eq!(suggested(&mut k)[0].0, "あ".repeat(131));
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn long_text_with_several_readings_can_be_reconverted() {
    let mut k = Keyboard::new(Style::MsIme);
    k.engine.converter.model = Box::new(Counting(Arc::default()));
    k.engine.converter.dict = Some(dictionary(&[("かんじ", "漢字"), ("からじ", "漢字")]));
    let text = "漢字".repeat(30);
    let target = k.input.reconvert(&k.engine, &text, "").unwrap();
    assert_eq!(target.unwrap().text, text);
}

#[test]
fn passing_a_corrected_candidate_does_not_change_what_is_learned() {
    let mut k = Keyboard::new(Style::MsIme);
    let words = [
        ("かんじ", "感じ"),
        ("かんじ", "漢字"),
        ("かんぎ", "歓喜"),
        ("かく", "書く"),
    ];
    k.engine.converter.dict = Some(dictionary(&words));
    touch(&mut k, "kanjiwokaku", &[('j', "g")]);
    k.press("Space");
    for wanted in ["[歓喜を]|書く", "[感じを]|書く"] {
        let found = (0..9).any(|_| {
            k.press("Space");
            k.shown() == wanted
        });
        assert!(found, "{wanted}");
    }
    k.press("Enter");
    assert_eq!(k.learned(), [("かんじ".into(), "感じ".into(), false)]);
}

#[test]
fn a_word_chosen_in_another_application_is_not_disabled() {
    let mut k = Keyboard::new(Style::MsIme);
    k.press("'kanji Space Space Enter");
    let first = std::mem::replace(&mut k.input, Input::new(Style::MsIme).unwrap());
    k.press("Zenkaku 'kaku Space Space Enter");
    assert_eq!(k.learned().len(), 2);
    k.input = first;
    k.press("Ctrl+Shift+Backspace");
    assert!(k.learned().iter().all(|(_, _, disabled)| !disabled));
}

#[test]
fn a_conversion_moved_to_the_front_is_not_learned_as_a_part() {
    let mut k = Keyboard::new(Style::MsIme);
    // 「会議室」を覚えさせてから、その途中の読みで、変換も「会議室」になるとき
    k.press("'kaigis Tab Enter");
    let before = k.learned();
    k.press("'kaigisi");
    assert_eq!(suggested(&mut k), [("会議室".into(), Source::Llm)]);
    assert_eq!(k.press("Tab Enter"), "会議室");
    assert_eq!(k.learned(), before);
}

/// 1文字に10ミリ秒かかり、期限を過ぎたら途中でやめるLLMの代わり。もう一度頼むと、続きから進む。
#[derive(Default)]
struct Slow {
    done: Mutex<(String, usize)>,
    /// 途中まで進めずに、いつも間に合わない。
    stuck: bool,
}

impl Llm for Slow {
    fn convert(
        &self,
        reading: &str,
        context: &str,
        count: usize,
        deadline: Option<Instant>,
    ) -> Result<Option<Vec<String>>> {
        let mut done = self.done.lock().unwrap();
        if done.0 != reading {
            *done = (reading.to_string(), 0);
        }
        while self.stuck || done.1 < reading.chars().count() {
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10));
            done.1 += usize::from(!self.stuck);
        }
        Table.convert(reading, context, count, deadline)
    }

    fn set_threads(&mut self, _: u32) {}
}

#[test]
fn a_slow_conversion_is_advanced_little_by_little() {
    let mut k = Keyboard::new(Style::MsIme);
    k.engine.converter.model = Box::new(Slow::default());
    k.press(&format!("'{}", "a".repeat(35)));
    let mut calls = 0;
    loop {
        let begun = Instant::now();
        calls += 1;
        let is_done = k.input.prepare_suggestion(&k.engine).unwrap();
        // 間に来たキーを、長く待たせない
        assert!(begun.elapsed() < Duration::from_millis(300));
        if is_done {
            break;
        }
        // 途中の結果は候補に出さない
        k.input.suggest(&k.engine);
        assert!(k.input.view().candidates.is_empty());
    }
    assert!(calls > 1);
    assert_eq!(suggested(&mut k)[0].0, "あ".repeat(35));
}

#[test]
fn a_conversion_that_never_ends_is_given_up() {
    let mut k = Keyboard::new(Style::MsIme);
    k.engine.converter.model = Box::new(Slow {
        stuck: true,
        ..Slow::default()
    });
    k.press("'kanji");
    let begun = Instant::now();
    while !k.input.prepare_suggestion(&k.engine).unwrap() {}
    while !k.input.prepare(&k.engine).unwrap() {}
    assert!(begun.elapsed() < Duration::from_secs(4));

    // 辞書にある語は辞書から、ない語は読みのまま変換する
    let limit = Some(Duration::from_millis(50));
    k.engine.limit(limit);
    k.press("Space");
    assert_eq!(k.shown(), "[感じ]");
    k.engine.limit(limit);
    k.press("Space");
    let found = k.input.view().candidates;
    assert!(found.iter().any(|c| c.surface == "漢字"));
    k.press("Enter");
    k.engine.limit(limit);
    k.press("'kanjiwokaku Space");
    assert_eq!(k.shown().replace(['[', ']', '|'], ""), "かんじをかく");
    // 次は、間に合えば普通に変換する
    k.engine.converter.model = Box::new(Table);
    k.engine.limit(limit);
    k.press("Escape Space");
    assert_eq!(k.shown().replace(['[', ']', '|'], ""), "漢字を書く");
}

#[test]
fn a_consonant_after_the_converted_text_starts_the_next_word() {
    for style in [Style::MsIme, Style::Atok, Style::Google] {
        let mut k = Keyboard::new(style);
        k.press("'kanjik Space");
        assert_eq!(k.shown(), "[漢字]|k");
        assert_eq!(k.press("Enter"), "漢字");
        assert_eq!(k.shown(), "k");
        k.press("'aku");
        assert_eq!(k.shown(), "かく");
        assert_eq!(k.press("Enter"), "かく");

        // 続けて打ったときも、先に確定した語にはつながらない
        k.press("'kanjik Space");
        assert_eq!(k.press("'a"), "漢字");
        assert_eq!(k.shown(), "か");
        k.press("Enter");

        // 終わりの「n」は「ん」にする
        k.press("'kan Space");
        assert_eq!(k.press("Enter"), "かん");
        assert_eq!(k.shown(), "");
    }
}

#[test]
fn a_consonant_is_not_lost_after_converting() {
    let mut k = Keyboard::new(Style::MsIme);
    // 変換をやめると、打ったところに戻る
    k.press("'kanjik Space Escape");
    assert_eq!(k.shown(), "かんじk");
    k.press("'a");
    assert_eq!(k.shown(), "かんじか");
    k.press("Enter");
    // 日本語入力をオフにするときは、見えている形で確定する
    k.press("'kanjik Space");
    assert_eq!(k.press("Zenkaku"), "漢字k");
    // 次の入力に残らない
    k.press("Zenkaku 'a");
    assert_eq!(k.shown(), "あ");
    k.press("Enter");
    // 残した子音だけを消せる
    k.press("'kanjik Space Enter Backspace");
    assert_eq!(k.shown(), "");
    assert!(k.passes("Enter"));
}

/// 1回の推論に時間がかかり、期限を過ぎても止まらないLLMの代わり。
struct Heavy(Arc<AtomicUsize>);

impl Llm for Heavy {
    fn convert(
        &self,
        _: &str,
        _: &str,
        _: usize,
        _: Option<Instant>,
    ) -> Result<Option<Vec<String>>> {
        self.0.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(600));
        Ok(None)
    }

    fn set_threads(&mut self, _: u32) {}
}

#[test]
fn preparing_rests_while_the_cpu_is_too_busy() {
    let mut k = Keyboard::new(Style::MsIme);
    let count = Arc::new(AtomicUsize::new(0));
    k.engine.converter.model = Box::new(Heavy(count.clone()));
    // 遅いと分かった後は、次のキーを待たせない
    for key in ["'ka", "'n", "'ji", "'wo"] {
        k.press(key);
        while !k.input.prepare_suggestion(&k.engine).unwrap() {}
        while !k.input.prepare(&k.engine).unwrap() {}
    }
    assert_eq!(count.load(Ordering::Relaxed), 1);
}

#[test]
fn words_touched_while_off_can_be_left_to_the_app() {
    let mut k = english_keyboard();
    k.engine.set_english_by_touch_enabled(false);
    k.press("Zenkaku");
    for c in "tomo".chars() {
        let press = Press::new(Key::Char(c));
        assert!(!k.input.consumes_touch(&k.engine, press), "{c}");
        let near = Near::new();
        assert!(!k.input.touch(&mut k.engine, press, near).unwrap().consumed);
    }
    assert_eq!(k.shown(), "");
    // 日本語入力がオンの間の英単語は、今までどおり出る
    k.press("Zenkaku");
    for c in "Tom".chars() {
        let press = Press::new(Key::Char(c));
        k.input.touch(&mut k.engine, press, Near::new()).unwrap();
    }
    assert_eq!(offered(&k), ["Tomorrow", "Tomato"]);
}

//! 読みと変換結果を突き合わせ、単語に分けて文節にまとめる。

use karukan_engine::katakana_to_hiragana;

use crate::dictionary::Dictionary;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// 漢字やカタカナを含む語。
    Word,
    /// ひらがな1文字。助詞、送りがな、かな書きの語など。
    Kana,
    /// 句読点などの記号。
    Mark,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub reading: String,
    pub surface: String,
    pub kind: Kind,
}

impl Token {
    pub fn word(reading: &str, surface: &str) -> Self {
        Self {
            reading: reading.to_string(),
            surface: surface.to_string(),
            kind: Kind::Word,
        }
    }
}

/// 漢字1文字に割り当てる読みの長さの上限。「承る」の「うけたまわ」が5文字。
const MAX_CHAR_READING: usize = 5;

/// 読みと表記を先頭から対応させる。対応が付かなければ`None`。
///
/// かなは同じかなに、漢字は辞書の語に対応させる。辞書にない漢字は、1文字ずつ
/// 1～5文字の読みに対応させる。全体の費用が最も小さい分け方を選ぶ。
pub(crate) fn align(
    reading: &str,
    surface: &str,
    dictionary: Option<&Dictionary>,
) -> Option<Vec<Token>> {
    let from: Vec<char> = reading.chars().collect();
    let to: Vec<char> = surface.chars().collect();
    let width = to.len() + 1;
    // cells[i * width + j]：読みをi文字、表記をj文字使ったときの最小の費用と、直前の一歩
    let mut cells: Vec<Option<(u32, usize, usize, Kind)>> = vec![None; (from.len() + 1) * width];
    cells[0] = Some((0, 0, 0, Kind::Mark));

    for i in 0..from.len() {
        if cells[i * width..(i + 1) * width]
            .iter()
            .all(Option::is_none)
        {
            continue;
        }
        let rest: String = from[i..].iter().collect();
        let words: Vec<(usize, Vec<char>)> = dictionary
            .map(|dictionary| {
                dictionary
                    .prefixes_of(&rest)
                    .into_iter()
                    .flat_map(|hit| {
                        let length = hit.reading.chars().count();
                        hit.words()
                            .map(move |word| (length, word.surface.chars().collect()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        for j in 0..to.len() {
            let Some((cost, ..)) = cells[i * width + j] else {
                continue;
            };
            let mut step = |r: usize, s: usize, extra: u32, kind: Kind| {
                let next = &mut cells[(i + r) * width + j + s];
                if next.is_none_or(|(best, ..)| cost + extra < best) {
                    *next = Some((cost + extra, r, s, kind));
                }
            };
            let c = to[j];
            if to_hiragana(c) == from[i] {
                match kind_of(c) {
                    Kind::Word => step(1, 1, 10, Kind::Word),
                    kind => step(1, 1, 0, kind),
                }
            }
            for (length, word) in &words {
                if to[j..].starts_with(word) {
                    // 長い語を優先する
                    step(
                        *length,
                        word.len(),
                        20 - (*length).min(9) as u32 + phrase_cost(*length, word),
                        Kind::Word,
                    );
                }
            }
            if kind_of(c) == Kind::Word {
                for length in 1..=MAX_CHAR_READING.min(from.len() - i) {
                    step(length, 1, 40 + 10 * length.abs_diff(2) as u32, Kind::Word);
                }
            }
        }
    }

    let (mut i, mut j) = (from.len(), to.len());
    let mut tokens = Vec::new();
    while (i, j) != (0, 0) {
        let (_, r, s, kind) = cells[i * width + j]?;
        tokens.push(Token {
            reading: from[i - r..i].iter().collect(),
            surface: to[j - s..j].iter().collect(),
            kind,
        });
        (i, j) = (i - r, j - s);
    }
    tokens.reverse();
    Some(join_katakana(tokens))
}

/// 「電車の時間」「熱いお茶」のように、複数の語が1語として辞書に入っているものの追加の費用。
///
/// 語ごとに分けられるなら、そちらを選ばせる。「女の子」のような短いものは1語とみなす。
fn phrase_cost(length: usize, word: &[char]) -> u32 {
    const MIN_PHRASE_READING: usize = 6;
    let joins_words = word.windows(3).any(|w| {
        let particle = matches!(w[1], 'の' | 'で' | 'を' | 'が' | 'に' | 'は' | 'と' | 'な');
        let honorific = w[0] == 'い' && matches!(w[1], 'お' | 'ご');
        (honorific || particle && kind_of(w[0]) == Kind::Word) && kind_of(w[2]) == Kind::Word
    });
    if length >= MIN_PHRASE_READING && joins_words {
        40
    } else {
        0
    }
}

/// 1文字ずつ対応したカタカナや英数字を、1つの語にまとめる。
fn join_katakana(tokens: Vec<Token>) -> Vec<Token> {
    let is_plain = |token: &Token| {
        token.kind == Kind::Word && katakana_to_hiragana(&token.surface) == token.reading
    };
    let mut out: Vec<Token> = Vec::new();
    for token in tokens {
        match out.last_mut() {
            Some(last) if is_plain(last) && is_plain(&token) => {
                last.reading.push_str(&token.reading);
                last.surface.push_str(&token.surface);
            }
            _ => out.push(token),
        }
    }
    out
}

/// 単語の列を文節に分ける。文節は、語と、それに続く助詞や送りがな。
pub(crate) fn clauses(tokens: &[Token]) -> Vec<Vec<Token>> {
    let mut out: Vec<Vec<Token>> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        if index == 0 || starts_clause(tokens, index, out.last().map_or(0, Vec::len)) {
            out.push(Vec::new());
        }
        if let Some(last) = out.last_mut() {
            last.push(token.clone());
        }
    }
    out
}

/// `index`の語から新しい文節が始まるか。`length`は今の文節の語数。
fn starts_clause(tokens: &[Token], index: usize, length: usize) -> bool {
    let (previous, token) = (&tokens[index - 1], &tokens[index]);
    match (previous.kind, token.kind) {
        (_, Kind::Mark) => false,
        // 「3.14」のような小数の途中では区切らない
        (Kind::Mark, Kind::Word) if is_decimal_point(tokens, index - 1) => false,
        (Kind::Mark, _) => true,
        // 「お」「ご」は次の語に付ける
        (Kind::Kana, Kind::Word) => !(is_honorific(previous) && (length == 1)),
        (Kind::Word, Kind::Word) => previous
            .surface
            .chars()
            .next_back()
            .is_some_and(is_hiragana),
        (Kind::Word, Kind::Kana) => {
            is_honorific(token) && tokens.get(index + 1).is_some_and(|t| t.kind == Kind::Word)
        }
        (Kind::Kana, Kind::Kana) => {
            let next = tokens.get(index + 1);
            if is_honorific(token) && next.is_some_and(|t| t.kind == Kind::Word) {
                return true;
            }
            // 語の直後の「は、が、も、を」の後に、かなが2文字以上続けば区切る
            length == 2
                && tokens[index - 2].kind == Kind::Word
                && matches!(previous.surface.as_str(), "は" | "が" | "も" | "を")
                && next.is_some_and(|t| t.kind == Kind::Kana)
                && !matches!(token.surface.as_str(), "ん" | "っ" | "ゃ" | "ゅ" | "ょ")
        }
    }
}

/// `index`の語が、数字に挟まれた小数点か。
fn is_decimal_point(tokens: &[Token], index: usize) -> bool {
    let is_digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let before = index.checked_sub(1).and_then(|at| tokens.get(at));
    let after = tokens.get(index + 1);
    tokens[index].surface == "."
        && before.is_some_and(|t| is_digit(t.surface.chars().next_back()))
        && after.is_some_and(|t| is_digit(t.surface.chars().next()))
}

fn is_honorific(token: &Token) -> bool {
    matches!(token.surface.as_str(), "お" | "ご")
}

fn is_hiragana(c: char) -> bool {
    matches!(c, 'ぁ'..='ゖ')
}

fn to_hiragana(c: char) -> char {
    match c {
        'ァ'..='ヶ' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
        _ => c,
    }
}

fn kind_of(c: char) -> Kind {
    match c {
        _ if is_hiragana(c) => Kind::Kana,
        'ー' | '々' | '〆' | '〇' => Kind::Word,
        _ if c.is_alphanumeric() => Kind::Word,
        _ => Kind::Mark,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 「読み 表記」を並べた小さな辞書。
    pub(crate) fn dictionary(words: &[(&str, &str)]) -> Dictionary {
        Dictionary::build(
            words
                .iter()
                .map(|(reading, surface)| (*reading, *surface, 0)),
        )
        .unwrap()
    }

    fn split(reading: &str, surface: &str, words: &[(&str, &str)]) -> Vec<String> {
        let dictionary = dictionary(words);
        let tokens = align(reading, surface, Some(&dictionary)).unwrap();
        let join = |clause: &Vec<Token>, part: fn(&Token) -> &str| -> String {
            clause.iter().map(part).collect()
        };
        clauses(&tokens)
            .iter()
            .map(|c| format!("{}/{}", join(c, |t| &t.reading), join(c, |t| &t.surface)))
            .collect()
    }

    #[test]
    fn particles_stay_with_the_word_before() {
        let words = [("かいぎしつ", "会議室"), ("よやく", "予約")];
        assert_eq!(
            split("かいぎしつをよやくした", "会議室を予約した", &words),
            ["かいぎしつを/会議室を", "よやくした/予約した"]
        );
    }

    #[test]
    fn dictionary_decides_where_a_kanji_reading_ends() {
        // 「しは」の「は」は助詞。辞書がないと「市」に付く可能性がある
        let words = [("おおさかし", "大阪市"), ("はは", "母"), ("ひろい", "広い")];
        assert_eq!(
            split("おおさかしはひろい", "大阪市は広い", &words),
            ["おおさかしは/大阪市は", "ひろい/広い"]
        );
    }

    #[test]
    fn inflected_words_and_honorifics_split() {
        let words = [("あつい", "熱い"), ("ちゃ", "茶"), ("のむ", "飲む")];
        assert_eq!(
            split("あついおちゃをのむ", "熱いお茶を飲む", &words),
            ["あつい/熱い", "おちゃを/お茶を", "のむ/飲む"]
        );
    }

    #[test]
    fn phrases_in_the_dictionary_are_split_but_short_words_are_not() {
        let words = [
            ("でんしゃのじかん", "電車の時間"),
            ("でんしゃ", "電車"),
            ("じかん", "時間"),
            ("あついおちゃ", "熱いお茶"),
            ("あつい", "熱い"),
            ("おちゃ", "お茶"),
            ("おんなのこ", "女の子"),
            ("おんな", "女"),
        ];
        assert_eq!(
            split("でんしゃのじかんを", "電車の時間を", &words),
            ["でんしゃの/電車の", "じかんを/時間を"]
        );
        assert_eq!(
            split("あついおちゃを", "熱いお茶を", &words),
            ["あつい/熱い", "おちゃを/お茶を"]
        );
        assert_eq!(
            split("おんなのこが", "女の子が", &words),
            ["おんなのこが/女の子が"]
        );
    }

    #[test]
    fn compounds_stay_together_and_katakana_is_one_word() {
        let words = [("にほんご", "日本語"), ("にゅうりょく", "入力")];
        assert_eq!(
            split("にほんごにゅうりょくのてすと", "日本語入力のテスト", &words),
            ["にほんごにゅうりょくの/日本語入力の", "てすと/テスト"]
        );
    }

    #[test]
    fn kana_words_split_after_a_topic_particle() {
        let words = [("きょう", "今日"), ("てんき", "天気")];
        assert_eq!(
            split("きょうはいいてんきです", "今日はいい天気です", &words),
            ["きょうは/今日は", "いい/いい", "てんきです/天気です"]
        );
    }

    #[test]
    fn punctuation_ends_a_clause() {
        let words = [("はい", "肺"), ("そう", "総")];
        assert_eq!(
            split("はい、そうです。", "はい、そうです。", &words),
            ["はい、/はい、", "そうです。/そうです。"]
        );
    }

    #[test]
    fn a_decimal_number_stays_in_one_clause() {
        let words = [("たいおん", "体温"), ("ど", "度")];
        assert_eq!(
            split("たいおんは36.5ど", "体温は36.5度", &words),
            ["たいおんは/体温は", "36.5ど/36.5度"]
        );
    }

    #[test]
    fn unknown_kanji_still_aligns_without_a_dictionary() {
        let tokens = align("やまをみる", "山を見る", None).unwrap();
        let words: Vec<_> = tokens
            .iter()
            .map(|t| (t.reading.as_str(), t.surface.as_str()))
            .collect();
        assert_eq!(
            words,
            [("やま", "山"), ("を", "を"), ("み", "見"), ("る", "る")]
        );
    }

    #[test]
    fn mismatched_kana_does_not_align() {
        assert_eq!(align("やまを", "山が", None), None);
        assert_eq!(align("あ", "", None), None);
        assert_eq!(align("", "", None), Some(Vec::new()));
    }
}

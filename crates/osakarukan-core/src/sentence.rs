//! 文の変換：文節に分け、登録語と学習した語を文の中でも使う。

use anyhow::Result;

use crate::align::{Kind, Token, align, clauses};
use crate::dictionary::Dictionary;
use crate::learning::{Clause, Learning, Lesson};
use crate::user_dictionary::UserDictionary;
use crate::{Candidate, Extra, MAX_READING, Source, symbol};

/// 文の中で置き換える語の、読みの最小の長さ。1文字では誤って当たりやすい。
const MIN_CHARS: usize = 2;

/// 単語の境目と終わりが合わなくても、登録語を優先する読みの長さ。
const FORCED_CHARS: usize = 4;

/// 1つの文節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub reading: String,
    pub surface: String,
    pub source: Source,
    /// 利用者が候補から選んだもの。
    pub chosen: bool,
    /// 助詞などを除いた語の読みと表記。
    stem: Option<Clause>,
}

impl Segment {
    /// かなや英数字のまま使う、1つの文節。`chosen`なら確定したときに学習する。
    pub(crate) fn plain(reading: &str, surface: String, chosen: bool) -> Self {
        Self {
            stem: Some(Clause::new(reading, surface.as_str())),
            reading: reading.to_string(),
            surface,
            source: Source::Kana,
            chosen,
        }
    }

    /// 助詞などを除いた語。
    pub(crate) fn word(&self) -> Option<&Clause> {
        self.stem.as_ref()
    }

    /// 助詞などの、語の後に続くかな。
    fn tail(&self) -> &str {
        self.stem
            .as_ref()
            .and_then(|stem| self.reading.strip_prefix(stem.reading.as_str()))
            .unwrap_or_default()
    }

    /// 学習する形。「会議に」は「会議」として、「書いた」はそのまま覚える。
    fn lesson(&self) -> Clause {
        let whole = || Clause::new(self.reading.as_str(), self.surface.as_str());
        let Some(stem) = &self.stem else {
            return whole();
        };
        let long_enough = stem.reading.chars().count() >= MIN_CHARS;
        if long_enough && follows_noun(self.tail(), &stem.surface) {
            stem.clone()
        } else {
            whole()
        }
    }

    /// `word`に助詞などを付けた表記。
    fn with_tail(&self, words: Vec<String>) -> impl Iterator<Item = String> {
        words.into_iter().map(|word| word + self.tail())
    }
}

/// 名詞の後に続く形か。「来た」の「た」のような送りがなと区別する。
fn follows_noun(tail: &str, noun: &str) -> bool {
    const AFTER_NOUN: &[&str] = &[
        "は",
        "が",
        "を",
        "に",
        "で",
        "と",
        "も",
        "へ",
        "の",
        "や",
        "から",
        "まで",
        "より",
        "だ",
        "な",
        "さん",
        "くん",
        "ちゃん",
        "さま",
        "って",
    ];
    let mut tail = tail.trim_end_matches(|c: char| !c.is_alphanumeric());
    if tail.is_empty() || AFTER_NOUN.iter().any(|word| tail.starts_with(word)) {
        return true;
    }
    // 「確認した」「予約する」。「話した」「動かした」のような動詞は除く
    tail = tail.get(.."す".len()).unwrap_or_default();
    let ends_in_kana = noun.ends_with(|c| matches!(c, 'ぁ'..='ゖ'));
    noun.chars().count() >= 2 && !ends_in_kana && matches!(tail, "す" | "し" | "さ")
}

/// ひらがなのままの文節を、語と助詞に分ける。
///
/// 「きょうは」をかなで学習すると全体が1語になり、「今日は」「強は」などの候補を探せなくなるため。
fn kana_with_particle(segment: &Segment) -> Option<(&str, &str)> {
    const PARTICLES: &[&str] = &["は", "が", "を", "に", "で", "と", "も", "へ", "の"];
    if segment.surface != segment.reading {
        return None;
    }
    let reading = segment.reading.as_str();
    let particle = PARTICLES.iter().find(|p| reading.ends_with(*p))?;
    let word = reading.strip_suffix(particle)?;
    (chars(word) >= MIN_CHARS).then_some((word, *particle))
}

/// 文の変換に使うもの。`llm`は、読みと左の文脈から最善の変換を返す。
pub(crate) struct Sentences<'a> {
    pub learning: Option<&'a Learning>,
    pub user: Option<&'a UserDictionary>,
    pub dictionary: Option<&'a Dictionary>,
    pub llm: &'a dyn Fn(&str, &str) -> Result<String>,
}

impl Sentences<'_> {
    /// 文を変換して文節に分ける。
    pub fn convert(&self, reading: &str, context: &str) -> Result<Vec<Segment>> {
        if reading.is_empty() {
            return Ok(Vec::new());
        }
        // 読み全体が登録語か学習した語なら、それを1つの文節とする
        if let Some((surface, source)) = first(&self.extra(reading)?) {
            return Ok(vec![Segment {
                stem: Some(Clause::new(reading, surface.as_str())),
                reading: reading.to_string(),
                surface,
                source,
                chosen: false,
            }]);
        }
        let tokens = self.tokens(reading, context)?;
        Ok(clauses_of(&tokens)
            .into_iter()
            .map(|c| with_ellipsis(segment(&c)))
            .collect())
    }

    /// 区切らずに1つの文節として変換する。長さを変えたときに使う。
    pub fn convert_one(&self, reading: &str, context: &str) -> Result<Segment> {
        let tokens = match first(&self.extra(reading)?) {
            Some((surface, source)) => vec![(Token::word(reading, &surface), source)],
            None => self.tokens(reading, context)?,
        };
        Ok(match tokens[..] {
            // 登録語か学習した語は、そのまま使う
            [(_, Source::User | Source::Learned)] => segment(&tokens),
            _ => with_ellipsis(segment(&tokens)),
        })
    }

    /// 文節の候補に加える語。語と、助詞を除いた語の両方で探す。
    pub fn extra_for(&self, segment: &Segment) -> Result<(Extra, Vec<String>)> {
        let mut extra = self.extra(&segment.reading)?;
        let mut dictionary = self.dictionary_words(&segment.reading);
        if let Some(stem) = segment.stem.as_ref().filter(|_| !segment.tail().is_empty()) {
            let more = self.extra(&stem.reading)?;
            extra.learned.extend(segment.with_tail(more.learned));
            extra.user.extend(segment.with_tail(more.user));
            dictionary.extend(segment.with_tail(self.dictionary_words(&stem.reading)));
        } else if let Some((word, particle)) = kana_with_particle(segment) {
            let words = self.dictionary_words(word).into_iter();
            dictionary.extend(words.map(|word| word + particle));
        }
        Ok((extra, dictionary))
    }

    fn dictionary_words(&self, reading: &str) -> Vec<String> {
        self.dictionary
            .and_then(|dictionary| dictionary.exact(reading))
            .map(|hit| hit.words().map(|word| word.surface.to_string()).collect())
            .unwrap_or_default()
    }

    pub fn extra(&self, reading: &str) -> Result<Extra> {
        Ok(Extra {
            learned: match self.learning {
                Some(learning) => learning.lookup(reading)?,
                None => Vec::new(),
            },
            user: self
                .user
                .map(|user| user.lookup(reading))
                .unwrap_or_default(),
        })
    }

    /// LLMで変換して単語に分け、登録語と学習した語に置き換える。
    ///
    /// 長い読みは、文節の区切りで分けて順に変換する。
    fn tokens(&self, reading: &str, context: &str) -> Result<Vec<(Token, Source)>> {
        let mut out: Vec<(Token, Source)> = Vec::new();
        let mut rest = reading;
        let mut left = context.to_string();
        while let Some((at, _)) = rest.char_indices().nth(MAX_READING) {
            let mut clauses = clauses_of(&self.short_tokens(&rest[..at], &left)?);
            // 終わりの文節は、語の途中で切れているかもしれないので、次に回す
            clauses.truncate(clauses.len().saturating_sub(2).max(1));
            let done = clauses.concat();
            let length: usize = done.iter().map(|(t, _)| t.reading.len()).sum();
            left.extend(done.iter().map(|(t, _)| t.surface.as_str()));
            out.extend(done);
            rest = &rest[length..];
        }
        if !rest.is_empty() {
            out.extend(self.short_tokens(rest, &left)?);
        }
        Ok(out)
    }

    fn short_tokens(&self, reading: &str, context: &str) -> Result<Vec<(Token, Source)>> {
        let surface = (self.llm)(reading, context)?;
        // 突き合わせられない変換は、全体を1語として扱う
        let tokens = align(reading, &surface, self.dictionary)
            .unwrap_or_else(|| vec![Token::word(reading, &surface)]);
        let (starts, ends) = boundaries(&tokens);

        let mut out: Vec<(Token, Source)> = Vec::new();
        let mut at = 0;
        while at < tokens.len() {
            if starts[at] {
                let aligned = self.aligned_word(&tokens[at..], &ends[at + 1..])?;
                let rest: String = tokens[at..].iter().map(|t| t.reading.as_str()).collect();
                let covered = aligned
                    .as_ref()
                    .map_or(0, |(_, word, _)| chars(&word.reading));
                if let Some(word) = self.forced_word(&rest, covered) {
                    // 登録語の終わりがLLMの区切りと合わないので、残りを変換し直す
                    let left = rest[word.reading.len()..].to_string();
                    out.push((word, Source::User));
                    if !left.is_empty() {
                        let before: String = out.iter().map(|(t, _)| t.surface.as_str()).collect();
                        out.extend(self.short_tokens(&left, &format!("{context}{before}"))?);
                    }
                    return Ok(out);
                }
                if let Some((used, word, source)) = aligned {
                    out.push((word, source));
                    at += used;
                    continue;
                }
            }
            out.push((tokens[at].clone(), Source::Llm));
            at += 1;
        }
        Ok(out)
    }

    /// 先頭から始まり、単語の境目で終わる、最も長い登録語か学習した語。
    ///
    /// LLMの選んだ語も登録か学習がされていれば、文脈の判断に任せて置き換えない。
    fn aligned_word(
        &self,
        tokens: &[Token],
        ends: &[bool],
    ) -> Result<Option<(usize, Token, Source)>> {
        for used in (1..=tokens.len()).rev().filter(|used| ends[used - 1]) {
            let reading: String = tokens[..used].iter().map(|t| t.reading.as_str()).collect();
            if chars(&reading) < MIN_CHARS {
                continue;
            }
            let extra = self.extra(&reading)?;
            let Some((surface, source)) = first(&extra) else {
                continue;
            };
            let current: String = tokens[..used].iter().map(|t| t.surface.as_str()).collect();
            if extra.learned.contains(&current) || extra.user.contains(&current) {
                return Ok(Some((used, Token::word(&reading, &current), Source::Llm)));
            }
            return Ok(Some((used, Token::word(&reading, &surface), source)));
        }
        Ok(None)
    }

    /// `rest`の先頭にあり、`covered`文字より長い登録語。
    fn forced_word(&self, rest: &str, covered: usize) -> Option<Token> {
        self.user?
            .prefixes_of(rest)
            .into_iter()
            .filter(|word| chars(&word.reading) >= FORCED_CHARS.max(covered + 1))
            .max_by_key(|word| chars(&word.reading))
            .map(|word| Token::word(&word.reading, &word.surface))
    }
}

fn chars(text: &str) -> usize {
    text.chars().count()
}

fn first(extra: &Extra) -> Option<(String, Source)> {
    let learned = extra.learned.first().map(|s| (s.clone(), Source::Learned));
    learned.or_else(|| extra.user.first().map(|s| (s.clone(), Source::User)))
}

/// 置き換える語が始まってよい位置と、終わってよい位置。語の端と文節の端。
fn boundaries(tokens: &[Token]) -> (Vec<bool>, Vec<bool>) {
    let mut starts = vec![false; tokens.len() + 1];
    let mut ends = vec![false; tokens.len() + 1];
    let mut at = 0;
    for clause in clauses(tokens) {
        starts[at] = true;
        // 文末の句読点は語に含めない
        let marks = clause
            .iter()
            .rev()
            .take_while(|t| t.kind == Kind::Mark)
            .count();
        ends[at + clause.len() - marks] = true;
        for (offset, token) in clause.iter().enumerate() {
            if token.kind == Kind::Word {
                starts[at + offset] = true;
                ends[at + offset + 1] = true;
            }
        }
        at += clause.len();
    }
    (starts, ends)
}

fn clauses_of(tokens: &[(Token, Source)]) -> Vec<Vec<(Token, Source)>> {
    let plain: Vec<Token> = tokens.iter().map(|(token, _)| token.clone()).collect();
    let mut rest = tokens.iter().cloned();
    clauses(&plain)
        .iter()
        .map(|clause| rest.by_ref().take(clause.len()).collect())
        .collect()
}

fn segment(tokens: &[(Token, Source)]) -> Segment {
    let join = |tokens: &[(Token, Source)]| {
        Clause::new(
            tokens
                .iter()
                .map(|(t, _)| t.reading.as_str())
                .collect::<String>(),
            tokens
                .iter()
                .map(|(t, _)| t.surface.as_str())
                .collect::<String>(),
        )
    };
    let whole = join(tokens);
    let stem = tokens
        .iter()
        .rposition(|(token, _)| token.kind == Kind::Word)
        .map(|last| join(&tokens[..=last]));
    let source = tokens
        .iter()
        .map(|(_, source)| *source)
        .find(|source| *source != Source::Llm)
        .unwrap_or(Source::Llm);
    Segment {
        reading: whole.reading,
        surface: whole.surface,
        source,
        chosen: false,
        stem,
    }
}

/// 「。。。」か「・・・」を「…」にする。6個なら「……」になる。
fn ellipsis(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let after = rest.trim_start_matches(c);
        let run = &rest[..rest.len() - after.len()];
        let count = chars(run);
        if matches!(c, '。' | '・') && count >= 3 {
            out.push_str(&"…".repeat(count / 3));
        } else {
            out.push_str(run);
        }
        rest = after;
    }
    out
}

/// 変換した文節の終わりの「。。。」を「…」にする。登録語と学習した語の中は変えない。
fn with_ellipsis(mut segment: Segment) -> Segment {
    if ellipsis(&segment.reading) == segment.reading {
        return segment;
    }
    let kept = match (&segment.stem, segment.source) {
        (Some(stem), Source::User | Source::Learned)
            if segment.surface.starts_with(&stem.surface) =>
        {
            stem.surface.len()
        }
        _ => 0,
    };
    let (word, marks) = segment.surface.split_at(kept);
    segment.surface = word.to_string() + &ellipsis(marks);
    segment
}

/// 文節の候補に、記号を加える。「ほしを」なら「★を」にする。
pub(crate) fn add_symbols(segment: &Segment, found: Vec<Candidate>) -> Vec<Candidate> {
    let short = ellipsis(&segment.reading);
    if short != segment.reading {
        return ellipsis_candidates(&segment.reading, &short, found);
    }
    let word = segment
        .stem
        .as_ref()
        .map_or(&segment.reading, |stem| &stem.reading);
    symbol::add(word, segment.tail(), found)
}

/// 「。。。」を含む文節の候補を、「…」の形にそろえる。「……」と元の形も選べるようにする。
///
/// 先頭は今の表記なので、変えない。
fn ellipsis_candidates(reading: &str, short: &str, found: Vec<Candidate>) -> Vec<Candidate> {
    let mut found = found.into_iter();
    let Some(shown) = found.next() else {
        return Vec::new();
    };
    let is_only_marks = short.chars().all(|c| c == '…');
    let base = ellipsis(&shown.surface);
    let variant = |surface: String| Candidate {
        surface,
        source: Source::Kana,
    };
    let original = match is_only_marks {
        true => reading.to_string(),
        false => {
            let dots: String = reading
                .chars()
                .rev()
                .take_while(|c| "。・".contains(*c))
                .collect();
            base.replace('…', &dots)
        }
    };
    let long = base.replace("……", "…").replace('…', "……");
    let variants = [variant(base), variant(long), variant(original)];
    let others: Vec<Candidate> = found
        // 記号だけなら、LLMの候補は「。。」のような数の違うものになる
        .filter(|_| !is_only_marks)
        .map(|candidate| Candidate {
            surface: ellipsis(&candidate.surface),
            ..candidate
        })
        .collect();
    let mut out: Vec<Candidate> = Vec::new();
    for candidate in std::iter::once(shown).chain(others).chain(variants) {
        if !out.iter().any(|c| c.surface == candidate.surface) {
            out.push(candidate);
        }
    }
    out
}

/// 表記から、語の後に続くかなと記号を除く。記号は「…」になっていてもよい。
fn strip_tail<'a>(surface: &'a str, tail: &str) -> Option<&'a str> {
    let word = surface.strip_suffix(tail);
    word.or_else(|| surface.strip_suffix(ellipsis(tail).as_str()))
}

/// 利用者が選んだ文節から、学習する語を取り出す。
///
/// LLMの変換をそのまま確定した文節は覚えない。覚えると、文脈に合わせて選ばれた語が、
/// 別の文脈でも優先されてしまう。
///
/// 学習した語は、選ばなくても、使ったことを覚える。
pub(crate) fn lessons(segments: &[Segment]) -> Vec<Lesson> {
    segments
        .iter()
        .filter(|s| s.chosen || s.source == Source::Learned)
        .map(|s| Lesson {
            word: s.lesson(),
            chosen: s.chosen,
        })
        .filter(|l| !symbol::is_symbol_for_word(&l.word.reading, &l.word.surface))
        .collect()
}

/// 利用者が区切り直した所から、学習する語を取り出す。`before`は区切り直す前の文節。
///
/// 区切りが変わった範囲を、1つの語として覚える。「残花台」を「残|課題」に直したら「残課題」。
/// 「課題」だけを覚えると、「過大」が正しい文でも優先されてしまう。
/// `after`の初めの`done`個だけに収まる範囲は、学習を済ませている。
pub(crate) fn resized_lessons(before: &[Segment], after: &[Segment], done: usize) -> Vec<Clause> {
    let ends = |segments: &[Segment]| -> Vec<usize> {
        let mut at = 0;
        let lengths = segments.iter().map(|s| s.reading.len());
        lengths
            .map(|length| {
                at += length;
                at
            })
            .collect()
    };
    let (old_ends, new_ends) = (ends(before), ends(after));
    let mut lessons = Vec::new();
    let (mut old_from, mut new_from) = (0, 0);
    for (new, end) in new_ends.iter().enumerate() {
        // 前と後の区切りがそろう所までを、1つの範囲とする
        let Ok(old) = old_ends.binary_search(end) else {
            continue;
        };
        let (was, now) = (&before[old_from..=old], &after[new_from..=new]);
        (old_from, new_from) = (old + 1, new + 1);
        let is_same = was.len() == 1 && now.len() == 1 || surface_of(was) == surface_of(now);
        if is_same || new < done {
            continue;
        }
        // 英数字や記号、打ち間違いを補った語は、読みと結び付かない
        let is_word = |s: &Segment| {
            let is_letters = s.source == Source::Kana && !s.chosen;
            let lesson = s.lesson();
            !is_letters && !symbol::is_symbol_for_word(&lesson.reading, &lesson.surface)
        };
        if now.iter().all(is_word) {
            lessons.push(joined(now).lesson());
        }
    }
    lessons
}

pub(crate) fn surface_of(segments: &[Segment]) -> String {
    segments.iter().map(|s| s.surface.as_str()).collect()
}

/// 続いている文節を、1つの文節にする。助詞などは、終わりの文節から分かる。
fn joined(segments: &[Segment]) -> Segment {
    let reading: String = segments.iter().map(|s| s.reading.as_str()).collect();
    let surface = surface_of(segments);
    let stem = segments.last().and_then(|last| {
        let stem = last.stem.as_ref()?;
        let before = &reading[..reading.len() - last.reading.len()];
        let shown = &surface[..surface.len() - last.surface.len()];
        Some(Clause::new(
            before.to_string() + &stem.reading,
            shown.to_string() + &stem.surface,
        ))
    });
    Segment {
        reading,
        surface,
        source: Source::Llm,
        chosen: true,
        stem,
    }
}

/// 学習した候補`surface`の、学習データでの形。助詞などを除いた形も含めて返す。
pub(crate) fn learned_forms(segment: &Segment, surface: &str) -> Vec<Clause> {
    let mut forms = vec![Clause::new(segment.reading.as_str(), surface)];
    if let Some(stem) = &segment.stem
        && let Some(word) = strip_tail(surface, segment.tail())
        && !segment.tail().is_empty()
    {
        forms.push(Clause::new(stem.reading.as_str(), word));
    }
    forms
}

/// 読みと表記が分かっている文を、表記を変えずに文節に分ける。
pub(crate) fn split(reading: &str, surface: &str, dictionary: Option<&Dictionary>) -> Vec<Segment> {
    let tokens =
        align(reading, surface, dictionary).unwrap_or_else(|| vec![Token::word(reading, surface)]);
    let tokens: Vec<_> = tokens.into_iter().map(|t| (t, Source::Llm)).collect();
    clauses_of(&tokens).iter().map(|c| segment(c)).collect()
}

/// 選んだ表記に置き換える。
pub(crate) fn choose(
    segment: &mut Segment,
    surface: &str,
    source: Source,
    dictionary: Option<&Dictionary>,
) {
    let chosen = align(&segment.reading, surface, dictionary)
        .unwrap_or_else(|| vec![Token::word(&segment.reading, surface)]);
    let tokens: Vec<_> = chosen.into_iter().map(|token| (token, source)).collect();
    // 登録語などで助詞が分かれば、LLMの変換から求めた語の範囲を引き継ぐ
    let kept = segment.stem.as_ref().and_then(|stem| {
        let word = strip_tail(surface, segment.tail())?;
        (!word.is_empty()).then(|| Clause::new(stem.reading.as_str(), word))
    });
    *segment = Segment {
        chosen: true,
        source,
        ..self::segment(&tokens)
    };
    if kept.is_some() && segment.stem.is_some() {
        segment.stem = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::align::tests::dictionary;
    use crate::learning::DEFAULT_LIMIT;
    use crate::protect::default_protector;
    use crate::user_dictionary::Word;
    use tempfile::TempDir;

    /// 決まった変換を返すLLMの代わりと、空の学習とユーザー辞書。
    struct Fixture {
        _dir: TempDir,
        learning: Learning,
        user: UserDictionary,
        dictionary: Dictionary,
        answers: Vec<(&'static str, &'static str)>,
    }

    impl Fixture {
        fn new(answers: &[(&'static str, &'static str)]) -> Self {
            let dir = TempDir::new().unwrap();
            let words = [
                ("さかもと", "坂本"),
                ("れんらく", "連絡"),
                ("かんじ", "感じ"),
                ("かんじ", "漢字"),
                ("かんじ", "幹事"),
                ("かく", "書く"),
                ("かんじゃ", "患者"),
                ("みる", "診る"),
                ("おおさか", "大阪"),
                ("つくる", "作る"),
                ("かい", "書い"),
            ];
            Self {
                learning: Learning::open(&dir.path().join("l"), default_protector(), DEFAULT_LIMIT)
                    .unwrap(),
                user: UserDictionary::open(&dir.path().join("u")).unwrap(),
                dictionary: dictionary(&words),
                answers: answers.to_vec(),
                _dir: dir,
            }
        }

        fn learn(&mut self, reading: &str, surface: &str) {
            self.learning
                .record(&[Clause::new(reading, surface)], false)
                .unwrap();
        }

        fn register(&mut self, reading: &str, surface: &str) {
            self.user
                .add(Word::new(reading, surface, "").unwrap())
                .unwrap();
        }

        fn run<T>(&self, run: impl FnOnce(&Sentences) -> Result<T>) -> T {
            let llm = |reading: &str, _: &str| {
                let found = self.answers.iter().find(|(r, _)| *r == reading);
                Ok(found.map_or(reading, |(_, s)| s).to_string())
            };
            run(&Sentences {
                learning: Some(&self.learning),
                user: Some(&self.user),
                dictionary: Some(&self.dictionary),
                llm: &llm,
            })
            .unwrap()
        }

        fn convert(&self, reading: &str) -> Vec<String> {
            let segments = self.run(|s| s.convert(reading, ""));
            segments.into_iter().map(|s| s.surface).collect()
        }
    }

    const SAKAMOTO: (&str, &str) = ("さかもとさんにれんらくする", "坂本さんに連絡する");
    const KANJI: (&str, &str) = ("かんじをかく", "漢字を書く");

    #[test]
    fn a_long_reading_is_converted_in_parts_without_losing_anything() {
        let f = Fixture::new(&[]);
        let asked = std::cell::RefCell::new(Vec::new());
        // 長すぎる読みでは、終わりが抜けるLLM
        let llm = |reading: &str, context: &str| {
            asked.borrow_mut().push((chars(reading), chars(context)));
            let whole = reading
                .replace("かんじを", "漢字を")
                .replace("かく", "書く");
            Ok(whole.chars().take(MAX_READING).collect())
        };
        let sentences = Sentences {
            learning: None,
            user: None,
            dictionary: Some(&f.dictionary),
            llm: &llm,
        };
        for count in [9, 10, 11, 25, 40] {
            asked.borrow_mut().clear();
            let reading = "かんじをかく".repeat(count);
            let found = sentences.convert(&reading, "").unwrap();
            let join = |part: fn(&Segment) -> &str| found.iter().map(part).collect::<String>();
            assert_eq!(join(|s| &s.reading), reading);
            assert_eq!(join(|s| &s.surface), "漢字を書く".repeat(count));
            let asked = asked.borrow();
            assert!(asked.iter().all(|(length, _)| *length <= MAX_READING));
            assert_eq!(asked.len() > 1, chars(&reading) > MAX_READING);
            // 前の部分の変換を、次の部分の文脈にする
            assert!(asked.iter().skip(1).all(|(_, context)| *context > 0));
        }
        // 区切りが見つからない読みでも、止まらず、失わない
        let kana = "ぬ".repeat(150);
        let found = sentences.convert(&kana, "").unwrap();
        assert_eq!(
            found.iter().map(|s| s.surface.as_str()).collect::<String>(),
            kana
        );
    }

    #[test]
    fn learning_a_clause_in_kana_keeps_the_other_candidates() {
        let mut fixture = Fixture::new(&[("かんじは", "漢字は")]);
        fixture.learn("かんじは", "かんじは");
        let segments = fixture.run(|s| s.convert("かんじは", ""));
        assert_eq!(segments[0].surface, "かんじは");
        let (extra, dictionary) = fixture.run(|s| s.extra_for(&segments[0]));
        assert_eq!(extra.learned, ["かんじは"]);
        assert_eq!(dictionary, ["感じは", "漢字は", "幹事は"]);
    }

    #[test]
    fn only_kana_clauses_ending_in_a_particle_are_divided() {
        let divide = |reading: &str, surface: &str| {
            let segment = Segment::plain(reading, surface.to_string(), true);
            kana_with_particle(&segment).map(|(w, p)| (w.to_string(), p.to_string()))
        };
        assert_eq!(
            divide("きょうは", "きょうは"),
            Some(("きょう".into(), "は".into()))
        );
        assert_eq!(divide("さかもと", "坂本"), None);
        assert_eq!(divide("かく", "かく"), None);
        // 1文字の語は候補が多すぎるので分けない
        assert_eq!(divide("きは", "きは"), None);
    }

    #[test]
    fn registered_word_is_used_inside_a_sentence() {
        let mut f = Fixture::new(&[SAKAMOTO]);
        assert_eq!(f.convert(SAKAMOTO.0), ["坂本さんに", "連絡する"]);
        f.register("さかもと", "阪元");
        assert_eq!(f.convert(SAKAMOTO.0), ["阪元さんに", "連絡する"]);
    }

    #[test]
    fn learned_word_is_used_until_it_is_disabled() {
        let mut f = Fixture::new(&[SAKAMOTO]);
        f.learn("さかもと", "阪元");
        assert_eq!(f.convert(SAKAMOTO.0)[0], "阪元さんに");
        f.learning
            .set_disabled(&Clause::new("さかもと", "阪元"), true)
            .unwrap();
        assert_eq!(f.convert(SAKAMOTO.0)[0], "坂本さんに");
    }

    #[test]
    fn llm_decides_between_words_that_are_both_learned() {
        let mut f = Fixture::new(&[KANJI]);
        f.learn("かんじ", "感じ");
        assert_eq!(f.convert(KANJI.0), ["感じを", "書く"]);
        f.learn("かんじ", "漢字");
        f.learn("かんじ", "感じ");
        assert_eq!(f.convert(KANJI.0), ["漢字を", "書く"]);
    }

    #[test]
    fn words_do_not_match_in_the_middle_of_another_word() {
        let mut f = Fixture::new(&[("かんじゃをみる", "患者を診る")]);
        f.register("かんじ", "漢字");
        f.learn("かんじ", "幹事");
        assert_eq!(f.convert("かんじゃをみる"), ["患者を", "診る"]);
    }

    #[test]
    fn long_registered_word_wins_over_a_wrong_split() {
        let mut f = Fixture::new(&[
            ("おおさかるかんをつくる", "大阪るかんを作る"),
            ("をつくる", "を作る"),
        ]);
        f.register("おおさかるかん", "osakarukan");
        assert_eq!(
            f.convert("おおさかるかんをつくる"),
            ["osakarukanを", "作る"]
        );
    }

    #[test]
    fn unalignable_result_is_kept_as_one_clause() {
        let f = Fixture::new(&[("あいう", "別物が")]);
        assert_eq!(f.convert("あいう"), ["別物が"]);
        assert!(f.convert("").is_empty());
    }

    #[test]
    fn clause_candidates_keep_the_particle() {
        let mut f = Fixture::new(&[KANJI]);
        f.register("かんじ", "莞爾");
        f.learn("かんじ", "漢字");
        let segment = f.run(|s| s.convert(KANJI.0, "")).remove(0);
        let (extra, words) = f.run(|s| s.extra_for(&segment));
        assert_eq!(extra.learned, ["漢字を"]);
        assert_eq!(extra.user, ["莞爾を"]);
        assert_eq!(words, ["感じを", "漢字を", "幹事を"]);
    }

    #[test]
    fn only_chosen_or_already_learned_clauses_are_learned() {
        let f = Fixture::new(&[KANJI]);
        let mut segments = f.run(|s| s.convert(KANJI.0, ""));
        assert!(lessons(&segments).is_empty());
        choose(
            &mut segments[0],
            "幹事を",
            Source::Dictionary,
            Some(&f.dictionary),
        );
        let word = Clause::new("かんじ", "幹事");
        assert_eq!(lessons(&segments), [Lesson { word, chosen: true }]);
    }

    #[test]
    fn resized_ranges_are_learned_as_one_word() {
        let plain = |reading: &str, surface: &str| Segment {
            source: Source::Llm,
            ..Segment::plain(reading, surface.to_string(), false)
        };
        // 助詞は除く。区切りの変わらない前後の文節は、表記が変わっても覚えない
        let mut last = plain("かだいを", "課題を");
        last.stem = Some(Clause::new("かだい", "課題"));
        let before = [
            plain("この", "この"),
            plain("ざんかだいを", "残花台を"),
            plain("とく", "解く"),
        ];
        let mut after = vec![
            plain("この", "この"),
            plain("ざん", "残"),
            last,
            plain("とく", "説く"),
        ];
        let lesson = [Clause::new("ざんかだい", "残課題")];
        assert_eq!(resized_lessons(&before, &after, 0), lesson);
        // 途中までの確定では、区切りのそろった所だけを、1回だけ覚える
        assert_eq!(resized_lessons(&before, &after[..3], 2), lesson);
        assert!(resized_lessons(&before, &after[..2], 0).is_empty());
        assert!(resized_lessons(&before, &after, 3).is_empty());
        // 表記が同じなら覚えない
        assert!(resized_lessons(&after, &after, 0).is_empty());
        let same = [plain("ざん", "残"), plain("かだい", "花台")];
        assert!(resized_lessons(&[plain("ざんかだい", "残花台")], &same, 0).is_empty());
        // 英数字にした所は、読みと結び付かない
        after[1] = Segment::plain("ざん", "zan".into(), false);
        assert!(resized_lessons(&before, &after, 0).is_empty());
    }

    #[test]
    fn verbs_are_learned_with_their_endings() {
        let f = Fixture::new(&[
            ("かいた", "書いた"),
            ("れんらくした", "連絡した"),
            ("かんじを", "漢字を"),
        ]);
        let learned = |reading: &str, surface: &str| {
            let mut segments = f.run(|s| s.convert(reading, ""));
            choose(&mut segments[0], surface, Source::Llm, Some(&f.dictionary));
            let lessons = lessons(&segments).into_iter();
            lessons.map(|lesson| lesson.word).collect::<Vec<_>>()
        };
        assert_eq!(
            learned("かいた", "書いた"),
            [Clause::new("かいた", "書いた")]
        );
        // 「感じ」はかなで終わるが、助詞が続けば名詞として覚える
        assert_eq!(
            learned("かんじを", "感じを"),
            [Clause::new("かんじ", "感じ")]
        );
        assert_eq!(
            learned("れんらくした", "連絡した"),
            [Clause::new("れんらく", "連絡")]
        );
    }

    #[test]
    fn learned_forms_cover_the_word_with_and_without_the_particle() {
        let f = Fixture::new(&[KANJI]);
        let segment = f.run(|s| s.convert(KANJI.0, "")).remove(0);
        assert_eq!(
            learned_forms(&segment, "感じを"),
            [
                Clause::new("かんじを", "感じを"),
                Clause::new("かんじ", "感じ")
            ]
        );
    }
}

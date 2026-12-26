//! ローマ字を入力して変換候補と処理時間を見るためのコマンド。

mod keys;
mod merge;

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use osakarukan_core::engine::Engine;
use osakarukan_core::keymap::Style;
use osakarukan_core::learning::{self, Clause, Entry, Learning};
use osakarukan_core::predict::{self, Prediction};
use osakarukan_core::protect::default_protector;
use osakarukan_core::sentence::Segment;
use osakarukan_core::user_dictionary::{UserDictionary, Word};
use osakarukan_core::{Candidate, Converter, DEFAULT_BEAM, RomajiConverter, Source};

const USAGE: &str =
    "使い方: osakarukan-cli --model <GGUF> [--dict <辞書>] [--learn <学習ファイル>] [--user <ユーザー辞書>] [--beam N] [--threads N] [--bench] [--keys ms-ime|atok|google]
       osakarukan-cli --model <GGUF> --dict <辞書> --out <調整ファイル> --merge <書き出した記録>...

  --bench を付けない場合は、ローマ字を1行ずつ入力して変換します。空行で終了します。
  --keys を付けると、キー操作を試せます。
  --merge を付けると、端末ごとに書き出した記録をまとめて、調整ファイルの案を作ります。
  --model の代わりに環境変数 OSAKARUKAN_MODEL も使えます。";

/// 測定用の文。ローマ字と、期待する変換結果。
const BENCH: &[(&str, &str)] = &[
    ("kanji", "漢字"),
    ("kyouhayoitenkidesu", "今日は良い天気です"),
    ("kaigishitsuwoyoyakushita", "会議室を予約した"),
    ("ashitanogozenchuuniokurimasu", "明日の午前中に送ります"),
    ("shiryouwokakuninshitekudasai", "資料を確認してください"),
    ("atsuiochawonomu", "熱いお茶を飲む"),
    ("denshanojikanwoshiraberu", "電車の時間を調べる"),
    ("kishagakishadekishashita", "記者が汽車で帰社した"),
    (
        "atarashiikinounotsuikawokentousuru",
        "新しい機能の追加を検討する",
    ),
    ("nihongonyuuryokuwokaihatsusuru", "日本語入力を開発する"),
];

struct Args {
    model: PathBuf,
    dict: Option<PathBuf>,
    learn: Option<PathBuf>,
    user: Option<PathBuf>,
    beam: usize,
    threads: u32,
    bench: bool,
    keys: Option<Style>,
    out: Option<PathBuf>,
    merge: Vec<PathBuf>,
}

fn parse_args() -> Result<Args> {
    let mut model = std::env::var_os("OSAKARUKAN_MODEL").map(PathBuf::from);
    let mut dict = None;
    let mut learn = None;
    let mut user = None;
    let mut keys = None;
    let mut out = None;
    let mut merge = Vec::new();
    let mut beam = DEFAULT_BEAM;
    let mut threads = 0;
    let mut bench = false;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let name = arg.to_string_lossy().into_owned();
        let mut value = || {
            args.next()
                .with_context(|| format!("{name} の値がありません"))
        };
        match name.as_str() {
            "--model" => model = Some(value()?.into()),
            "--dict" => dict = Some(value()?.into()),
            "--learn" => learn = Some(PathBuf::from(value()?)),
            "--user" => user = Some(PathBuf::from(value()?)),
            "--beam" => beam = value()?.to_string_lossy().parse()?,
            "--threads" => threads = value()?.to_string_lossy().parse()?,
            "--bench" => bench = true,
            "--out" => out = Some(PathBuf::from(value()?)),
            "--merge" => merge.extend(args.by_ref().map(PathBuf::from)),
            "--keys" => {
                let name = value()?;
                keys = Some(
                    Style::from_name(&name.to_string_lossy()).context("--keys の指定が違います")?,
                );
            }
            _ => bail!("{USAGE}"),
        }
    }
    Ok(Args {
        model: model.context(USAGE)?,
        dict,
        learn,
        user,
        beam,
        threads,
        bench,
        keys,
        out,
        merge,
    })
}

fn main() -> Result<()> {
    let args = parse_args()?;
    let started = Instant::now();
    let mut converter = Converter::load(&args.model, args.dict.as_deref())?;
    converter.set_beam(args.beam);
    converter.set_threads(args.threads);
    println!("読み込み: {:.0}ms", ms(started));
    if args.bench {
        return bench(converter);
    }
    let mut engine = Engine::new(converter);
    if !args.merge.is_empty() {
        let out = args.out.context("--out がありません")?;
        return merge::run(&engine, &args.merge, &out);
    }
    engine.learning = args
        .learn
        .map(|path| Learning::open(&path, default_protector(), learning::DEFAULT_LIMIT))
        .transpose()?;
    engine.user = args
        .user
        .map(|path| UserDictionary::open(&path))
        .transpose()?;
    match args.keys {
        Some(style) => keys::run(engine, style),
        None => interactive(engine),
    }
}

fn ms(from: Instant) -> f64 {
    from.elapsed().as_secs_f64() * 1000.0
}

const COMMANDS: &str = "ローマ字：変換　?ローマ字：予測　空行：終了
番号：文節の候補を選ぶ（予測ならその語で確定）　:at 番号：文節を移る　:len 文字数：文節の読みの長さを変える　:ok：文を確定
:off 番号：学習した候補を無効化　:undo：直前の確定を無効化　:on 番号：一覧の番号の無効を解除
:list [文字]：学習の一覧　:learn on|off：学習の切り替え　:clear：学習をすべて削除
:add ローマ字 表記：ユーザー辞書に登録　:words [文字]：登録の一覧　:del 番号：登録を削除
:predict on|off：予測の切り替え";

/// 対話中の状態。
struct Session {
    engine: Engine,
    romaji: RomajiConverter,
    /// 変換中の文。空なら、番号は`predictions`を指す。
    segments: Vec<Segment>,
    /// 選んでいる文節の位置。
    current: usize,
    /// 選んでいる文節の候補。
    candidates: Vec<Candidate>,
    predictions: Vec<Prediction>,
    listed: Vec<Entry>,
    words: Vec<Word>,
}

fn interactive(engine: Engine) -> Result<()> {
    let mut session = Session {
        engine,
        romaji: RomajiConverter::new(),
        segments: Vec::new(),
        current: 0,
        candidates: Vec::new(),
        predictions: Vec::new(),
        listed: Vec::new(),
        words: Vec::new(),
    };
    println!("{COMMANDS}");
    let mut lines = std::io::stdin().lock().lines();
    loop {
        print!("> ");
        std::io::stdout().flush()?;
        let Some(line) = lines.next().transpose()? else {
            return Ok(());
        };
        let line = line.trim();
        if line.is_empty() {
            return Ok(());
        }
        if let Some(command) = line.strip_prefix(':') {
            session.command(command)?;
        } else if let Some(input) = line.strip_prefix('?') {
            session.predict(input)?;
        } else if let Ok(number) = line.parse::<usize>() {
            session.choose(number)?;
        } else {
            session.convert(line)?;
        }
        if let Some(learning) = &mut session.engine.learning {
            learning.save()?;
        }
    }
}

fn label(source: Source) -> &'static str {
    match source {
        Source::Learned => "学習",
        Source::User => "登録",
        Source::Llm => "LLM",
        Source::Dictionary => "辞書",
        Source::Kana => "かな",
    }
}

fn show(index: usize, surface: &str, source: Source) {
    println!("  {}. {surface} [{}]", index + 1, label(source));
}

/// 文節を`|`で区切って並べる。
fn joined(segments: &[Segment]) -> String {
    let surfaces: Vec<_> = segments.iter().map(|s| s.surface.as_str()).collect();
    surfaces.join("|")
}

impl Session {
    fn convert(&mut self, input: &str) -> Result<()> {
        let reading = self.romaji.convert_flush(input);
        let started = Instant::now();
        self.segments = self.engine.convert(&reading, "")?;
        println!("変換: {:.0}ms", ms(started));
        self.current = 0;
        self.show_clause()
    }

    /// 文と、選んでいる文節の候補を表示する。
    fn show_clause(&mut self) -> Result<()> {
        let Some(segment) = self.segments.get(self.current) else {
            return Ok(());
        };
        println!("{}", joined(&self.segments));
        println!("文節{}（{}）の候補", self.current + 1, segment.reading);
        let started = Instant::now();
        self.candidates = self.engine.candidates(&self.segments, self.current, "")?;
        let took = ms(started);
        for (i, item) in self.candidates.iter().enumerate() {
            show(i, &item.surface, item.source);
        }
        println!("  候補: {took:.0}ms");
        Ok(())
    }

    fn predict(&mut self, input: &str) -> Result<()> {
        let typed = self.romaji.convert(input);
        let started = Instant::now();
        let expansions = self.romaji.pending_expansions(&typed.pending);
        self.predictions = self
            .engine
            .predict(&typed.text, &expansions, predict::DEFAULT_LIMIT)?;
        println!(
            "{}{} の予測（{:.1}ms）",
            typed.text,
            typed.pending,
            ms(started)
        );
        self.segments.clear();
        for (i, item) in self.predictions.iter().enumerate() {
            show(i, &item.surface, item.source);
        }
        Ok(())
    }

    fn choose(&mut self, number: usize) -> Result<()> {
        if self.segments.is_empty() {
            return self.commit_prediction(number);
        }
        let Some(candidate) = pick(&self.candidates, number) else {
            println!("その番号の候補はありません");
            return Ok(());
        };
        self.engine
            .choose(&mut self.segments, self.current, candidate);
        println!("{}", joined(&self.segments));
        Ok(())
    }

    fn commit_prediction(&mut self, number: usize) -> Result<()> {
        let Some(item) = pick(&self.predictions, number) else {
            println!("その番号の候補はありません");
            return Ok(());
        };
        println!("確定: {}", item.surface);
        if let Some(learning) = &mut self.engine.learning {
            learning.record(&[clause(&item.reading, &item.surface)], false)?;
        }
        Ok(())
    }

    fn clause_command(&mut self, name: &str, value: &str) -> Result<()> {
        if self.segments.is_empty() {
            println!("先に文を変換してください");
            return Ok(());
        }
        let number: usize = value.parse().unwrap_or(0);
        match name {
            "ok" => {
                self.engine.commit(&self.segments, false)?;
                println!("確定: {}", joined(&self.segments).replace('|', ""));
                self.segments.clear();
                self.predictions.clear();
                Ok(())
            }
            "at" if (1..=self.segments.len()).contains(&number) => {
                self.current = number - 1;
                self.show_clause()
            }
            "len"
                if self
                    .engine
                    .resize(&mut self.segments, self.current, number, "")? =>
            {
                self.show_clause()
            }
            _ => {
                println!("その番号や長さは使えません");
                Ok(())
            }
        }
    }

    fn command(&mut self, command: &str) -> Result<()> {
        let (name, value) = command.split_once(' ').unwrap_or((command, ""));
        let value = value.trim();
        match name {
            "at" | "len" | "ok" => self.clause_command(name, value),
            "add" | "words" | "del" => self.user_command(name, value),
            "predict" if matches!(value, "on" | "off") => {
                self.engine.set_prediction_enabled(value == "on");
                println!("予測: {value}");
                Ok(())
            }
            "off" | "on" | "undo" | "list" | "learn" | "clear" => {
                self.learning_command(name, value)
            }
            _ => {
                println!("{COMMANDS}");
                Ok(())
            }
        }
    }

    fn user_command(&mut self, name: &str, value: &str) -> Result<()> {
        let Some(user) = &mut self.engine.user else {
            println!("ユーザー辞書を試すには --user <ファイル> を付けて起動してください");
            return Ok(());
        };
        match name {
            "add" => {
                let (reading, surface) = value.split_once(' ').unwrap_or((value, ""));
                match Word::new(&self.romaji.convert_flush(reading), surface, "") {
                    Ok(word) => {
                        let text = format!("{} → {}", word.reading, word.surface);
                        let added = user.add(word)?;
                        println!("{}: {text}", if added { "登録" } else { "登録済み" });
                    }
                    Err(error) => println!("{error}"),
                }
            }
            "del" => match pick(&self.words, value.parse().unwrap_or(0)) {
                Some(word) => {
                    user.remove(&word.reading, &word.surface)?;
                    println!("削除: {}", word.surface);
                }
                None => println!(":words で出た番号を指定してください"),
            },
            _ => {
                self.words = user.list(value).into_iter().cloned().collect();
                for (i, word) in self.words.iter().enumerate() {
                    println!("  {}. {} → {}", i + 1, word.reading, word.surface);
                }
                println!("  {}件", self.words.len());
            }
        }
        Ok(())
    }

    /// 学習した候補を無効にする。
    fn disable(&mut self, number: usize) -> Result<()> {
        let picked = if self.segments.is_empty() {
            pick(&self.predictions, number).map(|p| (p.surface.clone(), p.source))
        } else {
            pick(&self.candidates, number).map(|c| (c.surface.clone(), c.source))
        };
        let Some((surface, Source::Learned)) = picked else {
            println!("学習した候補の番号を指定してください");
            return Ok(());
        };
        if let Some(segment) = self.segments.get(self.current) {
            self.engine.disable(segment, &surface)?;
        } else if let (Some(learning), Some(item)) =
            (&mut self.engine.learning, pick(&self.predictions, number))
        {
            learning.set_disabled(&clause(&item.reading, &item.surface), true)?;
        }
        println!("無効化: {surface}");
        Ok(())
    }

    fn learning_command(&mut self, name: &str, value: &str) -> Result<()> {
        if name == "off" {
            return self.disable(value.parse().unwrap_or(0));
        }
        let Some(learning) = &mut self.engine.learning else {
            println!("学習を試すには --learn <ファイル> を付けて起動してください");
            return Ok(());
        };
        let number = value.parse().unwrap_or(0);
        match name {
            "on" => match pick(&self.listed, number) {
                Some(entry) => {
                    learning.set_disabled(&clause(&entry.reading, &entry.surface), false)?;
                    println!("無効を解除: {}", entry.surface);
                }
                None => println!(":list で出た番号を指定してください"),
            },
            "undo" => match learning.disable_last()?.as_slice() {
                [] => println!("無効化できる確定がありません"),
                clauses => {
                    for clause in clauses {
                        println!("無効化: {}", clause.surface);
                    }
                }
            },
            "list" => {
                self.listed = learning.list(value)?;
                for (i, entry) in self.listed.iter().enumerate() {
                    let state = if entry.disabled { "（無効）" } else { "" };
                    println!(
                        "  {}. {} → {} {}回{state}",
                        i + 1,
                        entry.reading,
                        entry.surface,
                        entry.count
                    );
                }
                println!("  {}件", self.listed.len());
            }
            "learn" if matches!(value, "on" | "off") => {
                learning.set_enabled(value == "on");
                println!("学習: {value}");
            }
            "clear" => {
                learning.clear()?;
                self.listed.clear();
                println!("学習をすべて削除しました");
            }
            _ => println!("{COMMANDS}"),
        }
        Ok(())
    }
}

fn clause(reading: &str, surface: &str) -> Clause {
    Clause::new(reading, surface)
}

fn pick<T>(items: &[T], number: usize) -> Option<&T> {
    items.get(number.checked_sub(1)?)
}

/// 1文字ずつ打鍵する場合と、まとめて変換する場合の時間を測る。
fn bench(converter: Converter) -> Result<()> {
    let engine = Engine::new(converter);
    let converter = &engine.converter;
    let mut predictions = vec![];
    let romaji = RomajiConverter::new();
    let (mut keys, mut ahead, mut cold, mut beam) = (vec![], vec![], vec![], vec![]);
    for (input, expected) in BENCH {
        // 打鍵しながら先に変換しておき、スペースで確定した読みを変換する
        reset(converter)?;
        let mut previous = String::new();
        for (end, _) in input.char_indices().skip(1) {
            let typed = romaji.convert(&input[..end]);
            let started = Instant::now();
            let expansions = romaji.pending_expansions(&typed.pending);
            engine.predict(&typed.text, &expansions, predict::DEFAULT_LIMIT)?;
            predictions.push(ms(started));
            let text = typed.text;
            if text != previous {
                let started = Instant::now();
                converter.best(&text, "", None)?;
                keys.push(ms(started));
                previous = text;
            }
        }
        let reading = romaji.convert_flush(input);
        let started = Instant::now();
        let segments = engine.convert(&reading, "")?;
        ahead.push(ms(started));

        // 先に変換せず、スペースを押してから初めて変換する
        reset(converter)?;
        let started = Instant::now();
        engine.convert(&reading, "")?;
        cold.push(ms(started));

        let started = Instant::now();
        engine.candidates(&segments, 0, "")?;
        beam.push(ms(started));

        let split = joined(&segments);
        let mark = if split.replace('|', "") == *expected {
            "一致"
        } else {
            "相違"
        };
        println!("[{mark}] {reading} → {split}");
    }
    println!();
    report("打鍵ごとの予測", predictions);
    report("打鍵ごとの先行変換", keys);
    report("スペース後（先行変換あり）", ahead);
    report("スペース後（先行変換なし）", cold);
    report("先頭の文節の候補", beam);
    Ok(())
}

/// 前の文の計算結果が次の測定に残らないようにする。
fn reset(converter: &Converter) -> Result<()> {
    converter.best("ん", "", None).map(|_| ())
}

fn report(name: &str, mut times: Vec<f64>) {
    times.sort_by(f64::total_cmp);
    let at = |p: f64| times[((times.len() as f64 * p) as usize).min(times.len() - 1)];
    println!(
        "{name}: 回数{} 中央値{:.1}ms 90%{:.1}ms 最大{:.1}ms",
        times.len(),
        at(0.5),
        at(0.9),
        times[times.len() - 1]
    );
}

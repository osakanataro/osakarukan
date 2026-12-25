//! キー操作を試すモード。1行に、押すキーを空白で区切って書く。

use std::io::{BufRead, Write};
use std::time::Instant;

use anyhow::Result;
use osakarukan_core::engine::Engine;
use osakarukan_core::input::{Input, PAGE};
use osakarukan_core::keymap::{Key, Press, State, Style};

const HELP: &str = "押すキーを空白で区切って入力します。空行で終了します。
例: nihongo Space Shift+Left Enter
文字の並びは1文字ずつ打ちます。:style ms-ime|atok|google で割り当てを替えます。";

pub fn run(mut engine: Engine, style: Style) -> Result<()> {
    let mut input = Input::new(style)?;
    input.press(&mut engine, Press::new(Key::Zenkaku))?;
    println!("{HELP}\n割り当て: {}", style.name());
    let mut text = String::new();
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
        if let Some(name) = line.strip_prefix(":style ") {
            match Style::from_name(name) {
                Some(style) => {
                    input.set_style(style)?;
                    println!("割り当て: {name}");
                }
                None => println!("ms-ime、atok、googleのどれかを指定してください"),
            }
            continue;
        }
        for word in line.split_whitespace() {
            press_word(&mut engine, &mut input, &mut text, word)?;
        }
        if let Some(learning) = &mut engine.learning {
            learning.save()?;
        }
    }
}

fn press_word(engine: &mut Engine, input: &mut Input, text: &mut String, word: &str) -> Result<()> {
    let presses: Vec<Press> = match Press::parse(word) {
        Ok(press) => vec![press],
        Err(error) if word.contains('+') => {
            println!("{error}");
            return Ok(());
        }
        Err(_) => word.chars().map(|c| Press::new(Key::Char(c))).collect(),
    };
    let mut commit = String::new();
    let mut passed = false;
    let mut slowest = 0.0_f64;
    for press in presses {
        let started = Instant::now();
        let response = input.press(engine, press)?;
        if response.reconvert {
            // アプリの代わりに、これまでに確定した文字を対象にする
            match input.reconvert(engine, "", text)? {
                Some(target) => text.truncate(text.len() - target.text.len()),
                None => passed = true,
            }
        }
        slowest = slowest.max(crate::ms(started));
        input.prepare(engine)?;
        commit += &response.commit;
        *text += &response.commit;
        passed |= !response.consumed;
    }

    let view = input.view();
    let parts: Vec<_> = view
        .parts
        .iter()
        .map(|part| match part.focused {
            true => format!("[{}]", part.text),
            false => part.text.clone(),
        })
        .collect();
    print!("  {word}（{slowest:.1}ms）: {}", parts.join("|"));
    if !commit.is_empty() {
        print!("　確定「{commit}」");
    }
    if passed {
        print!("　アプリに渡す");
    }
    if input.state() == State::Off {
        print!("　日本語入力オフ");
    }
    println!();
    let page = view.selected.unwrap_or(0) / PAGE * PAGE;
    let items: Vec<_> = view
        .candidates
        .iter()
        .enumerate()
        .skip(page)
        .take(PAGE)
        .map(|(index, item)| {
            let mark = if view.selected == Some(index) {
                "*"
            } else {
                ""
            };
            let source = crate::label(item.source);
            format!("{mark}{}.{}[{source}]", index - page + 1, item.surface)
        })
        .collect();
    if !items.is_empty() {
        println!("      {}", items.join(" "));
    }
    Ok(())
}

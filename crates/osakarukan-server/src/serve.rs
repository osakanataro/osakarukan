use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use osakarukan_core::engine::Engine;
use osakarukan_core::input::{Input, PAGE};
use osakarukan_core::keymap::{Press, State};
use osakarukan_core::{Converter, Source};
use osakarukan_ipc::pipe::{Listener, is_trusted};
use osakarukan_ipc::{Again, Answer, Item, Manage, Part, Reply, Request, Screen, read, write};

use crate::manage::Store;

/// 確定してから学習を保存するまでの時間。続けて打っている間は保存しない。
const SAVE_AFTER: Duration = Duration::from_secs(1);

struct Options {
    model: PathBuf,
    dictionary: PathBuf,
    /// 学習とユーザー辞書を置くフォルダー。
    data: PathBuf,
    threads: u32,
}

impl Options {
    /// 指定がなければ、実行ファイルと同じフォルダーのモデルと辞書を使う。
    fn parse() -> Result<Self> {
        let folder = std::env::current_exe()?;
        let folder = folder.parent().context("実行ファイルの場所が不明です")?;
        let mut options = Self {
            model: folder.join("model").join("model.gguf"),
            dictionary: folder.join("mozc.dict"),
            // OneDriveや別のPCと同期されない場所
            data: std::env::var_os("LOCALAPPDATA")
                .map(|path| PathBuf::from(path).join("osakarukan"))
                .context("LOCALAPPDATAがありません")?,
            threads: 2,
        };
        let mut args = std::env::args_os().skip(1);
        while let Some(name) = args.next() {
            let value = args.next().context("値がありません")?;
            match name.to_str() {
                Some("--model") => options.model = value.into(),
                Some("--dict") => options.dictionary = value.into(),
                Some("--data") => options.data = value.into(),
                Some("--threads") => options.threads = value.to_string_lossy().parse()?,
                _ => bail!("不明な引数です"),
            }
        }
        Ok(options)
    }

    fn engine(&self) -> Result<Engine> {
        let mut converter = Converter::load(&self.model, Some(&self.dictionary))?;
        converter.set_threads(self.threads);
        Ok(Engine::new(converter))
    }
}

/// 接続ごとの受信から、変換を行うスレッドへの連絡。
enum Event {
    Request(u64, Request, Sender<Reply>),
    Manage(Manage, Sender<Answer>),
    Closed(u64),
}

pub fn run() -> Result<()> {
    let options = Options::parse()?;
    // すでに動いていれば、モデルを読む前に終わる
    let mut listener = Listener::new().context("変換プロセスはすでに動いています")?;
    let (events, received) = channel();
    std::thread::spawn(move || {
        let mut id = 0_u64;
        loop {
            id += 1;
            if let Ok(pipe) = listener.accept() {
                let events = events.clone();
                std::thread::spawn(move || {
                    // 相手が切ったときも、壊れた依頼が来たときも、接続を閉じる
                    let _ = receive(id, pipe, &events);
                    let _ = events.send(Event::Closed(id));
                });
            }
        }
    });
    let mut engine = options.engine()?;
    let mut store = Store::open(options.data, &mut engine);
    convert(&mut engine, &mut store, &received)
}

fn receive(id: u64, mut pipe: File, events: &Sender<Event>) -> Result<()> {
    let (reply, replies) = channel();
    let (answer, answers) = channel();
    loop {
        let request = match read(&mut pipe)? {
            // 権限を絞ったアプリには、学習の一覧などを渡さない
            Request::Manage(_) if !is_trusted(&pipe) => bail!("許可していない依頼です"),
            Request::Manage(request) => {
                events.send(Event::Manage(request, answer.clone()))?;
                write(&mut pipe, &answers.recv()?)?;
                continue;
            }
            request => request,
        };
        events.send(Event::Request(id, request, reply.clone()))?;
        write(&mut pipe, &replies.recv()?)?;
    }
}

/// すべてのアプリの依頼を、1つのエンジンで順に処理する。
fn convert(engine: &mut Engine, store: &mut Store, events: &Receiver<Event>) -> Result<()> {
    let mut inputs: HashMap<u64, Input> = HashMap::new();
    loop {
        match events.recv_timeout(SAVE_AFTER) {
            Ok(Event::Request(id, request, reply)) => {
                let input = match inputs.entry(id) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(Input::new(store.style())?)
                    }
                };
                let is_press = matches!(request, Request::Press(_));
                let _ = reply.send(answer(engine, input, &request));
                if is_press {
                    // 次のキーが来るまでの間に、変換を進めておく
                    let _ = input.prepare(engine);
                }
            }
            Ok(Event::Manage(request, answer)) => {
                let _ = answer.send(store.answer(engine, &mut inputs, request));
            }
            Ok(Event::Closed(id)) => {
                inputs.remove(&id);
            }
            Err(RecvTimeoutError::Timeout) => {
                // 保存できなくても入力は続けられる。次の機会にもう一度試す
                if let Some(learning) = &mut engine.learning {
                    let _ = learning.save();
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

fn answer(engine: &mut Engine, input: &mut Input, request: &Request) -> Reply {
    let mut reply = Reply::default();
    match request {
        Request::Test(key) => {
            if let Ok(press) = Press::parse(key) {
                reply.consumed = input.consumes(press);
                if !reply.consumed {
                    // アプリに渡るキーは`Press`では来ないので、ここで伝える
                    let _ = input.press(engine, press);
                }
            }
        }
        Request::Press(key) => {
            if let Ok(press) = Press::parse(key) {
                match input.press(engine, press) {
                    Ok(response) => {
                        reply.consumed = response.consumed;
                        reply.commit = response.commit;
                        reply.again = response.reconvert.then_some(Again::Ask);
                    }
                    // 変換できなくても、打った文字は未確定のまま残す
                    Err(_) => reply.consumed = true,
                }
            }
        }
        Request::Discard => input.discard(),
        Request::Reconvert { selected, before } => {
            if let Ok(Some(target)) = input.reconvert(engine, selected, before) {
                reply.consumed = true;
                reply.again = Some(Again::Replace {
                    text: target.text,
                    before: target.before,
                });
            }
        }
        // `receive`が分けるので、ここには来ない
        Request::Manage(_) => {}
    }
    reply.screen = screen(input);
    reply
}

fn screen(input: &Input) -> Screen {
    let view = input.view();
    let page = view.selected.unwrap_or(0) / PAGE;
    Screen {
        on: input.state() != State::Off,
        parts: view
            .parts
            .into_iter()
            .map(|part| Part {
                text: part.text,
                focused: part.focused,
            })
            .collect(),
        cursor: view.cursor,
        page: (page, view.candidates.len().div_ceil(PAGE)),
        selected: view.selected.map(|index| index % PAGE),
        candidates: view
            .candidates
            .into_iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|item| Item {
                learned: item.source == Source::Learned,
                text: item.surface,
            })
            .collect(),
    }
}

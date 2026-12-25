use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use osakarukan_core::Converter;
use osakarukan_core::engine::Engine;
use osakarukan_core::input::Input;
use osakarukan_host::{Store, answer};
use osakarukan_ipc::pipe::{For, Listener, is_trusted};
use osakarukan_ipc::{Answer, Manage, Reply, Request, read, write};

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
    let listener = Listener::new(For::Normal).context("変換プロセスはすでに動いています")?;
    let (events, received) = channel();
    serve(listener, &events);
    // 同じ名前をほかのプロセスが使っていても、普通のアプリでは入力できるようにする
    if let Ok(listener) = Listener::new(For::Sandboxed) {
        serve(listener, &events);
    }
    let mut engine = options.engine()?;
    let mut store = Store::open(options.data, &mut engine);
    convert(&mut engine, &mut store, &received)
}

/// つながった相手ごとに、受け取るスレッドを始める。
fn serve(mut listener: Listener, events: &Sender<Event>) {
    // 2つの待ち受けで、同じ番号を使わない
    static LAST: AtomicU64 = AtomicU64::new(0);
    let events = events.clone();
    std::thread::spawn(move || {
        loop {
            if let Ok(pipe) = listener.accept() {
                let id = LAST.fetch_add(1, Ordering::Relaxed);
                let events = events.clone();
                std::thread::spawn(move || {
                    // 相手が切ったときも、壊れた依頼が来たときも、接続を閉じる
                    let _ = receive(id, pipe, &events);
                    let _ = events.send(Event::Closed(id));
                });
            }
        }
    });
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

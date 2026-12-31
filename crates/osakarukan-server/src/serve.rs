use std::collections::HashMap;
use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use osakarukan_core::engine::Engine;
use osakarukan_core::input::Input;
use osakarukan_host::{Done, Store, answer, screen};
use osakarukan_ipc::pipe::{For, Listener, end_now, is_trusted, raise_priority};
use osakarukan_ipc::{Answer, Field, Glance, Manage, Reply, Request, read, write};

use crate::watch::{Hints, Touched, Watchers, start_keyboard};

/// 確定してから学習を保存するまでの時間。続けて打っている間は保存しない。
const SAVE_AFTER: Duration = Duration::from_secs(1);
/// 変換してから、候補を前もって求めるまでの時間。すぐに確定するときは求めない。
const AHEAD_AFTER: Duration = Duration::from_millis(100);
/// 1つの依頼で変換を待つ上限。DLLは1.5秒で待つのをやめ、打っていた文字を失う。
const LIMIT: Duration = Duration::from_secs(1);
/// 候補に加える変換を待つ上限。この後のキーも待たせるので、短くする。
const SUGGEST_LIMIT: Duration = Duration::from_millis(700);
/// 変換を行うスレッドが動いているかを確かめる間隔。
const CHECK_EVERY: Duration = Duration::from_secs(1);
/// 続けてこの回数だけ動いていなければ、固まったとみなす。
///
/// 1回の処理は、重いときでも数秒で済む。打っている文字を失わせるので、長めに待つ。
const HUNG: u32 = 30;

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
}

/// 接続ごとの受信から、変換を行うスレッドへの連絡。
enum Event {
    Request(u64, Request, Sender<Reply>),
    Manage(Manage, Sender<Answer>),
    /// 変換モデルの読み込みが済んだ。
    Loaded(Done, Sender<Answer>),
    Focus(u64, bool),
    Field(u64, Field),
    Near(Touched, Instant),
    Watch(Sender<Glance>),
    Closed(u64),
}

pub fn run() -> Result<()> {
    let options = Options::parse()?;
    raise_priority();
    // すでに動いていれば、モデルを読む前に終わる
    let listener = Listener::new(For::Normal).context("変換プロセスはすでに動いています")?;
    let (events, received) = channel();
    serve(listener, &events);
    // 同じ名前をほかのプロセスが使っていても、普通のアプリでは入力できるようにする
    if let Ok(listener) = Listener::new(For::Sandboxed) {
        serve(listener, &events);
    }
    let (mut store, mut engine) = Store::open(
        &options.model,
        &options.dictionary,
        options.data,
        options.threads,
    )?;
    convert(&mut engine, &mut store, &received, &events)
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

fn tell(events: &Sender<Event>, event: Event) -> Result<()> {
    let sent = events.send(event);
    sent.map_err(|_| anyhow!("変換を行うスレッドが終わっています"))
}

fn receive(id: u64, mut pipe: File, events: &Sender<Event>) -> Result<()> {
    let (reply, replies) = channel();
    let (answer, answers) = channel();
    let hint = |touched, pipe: &mut File| -> Result<()> {
        let since = Instant::now();
        tell(events, Event::Near(touched, since))?;
        // この後に打つキーより先に届いたことだけを伝える
        Ok(write(pipe, &Reply::default())?)
    };
    loop {
        let request = match read(&mut pipe)? {
            // 権限を絞ったアプリには、学習の一覧などを渡さない
            Request::Manage(_) if !is_trusted(&pipe) => bail!("許可していない依頼です"),
            Request::Manage(request) => {
                tell(events, Event::Manage(request, answer.clone()))?;
                write(&mut pipe, &answers.recv()?)?;
                continue;
            }
            // 返事をしない。DLLは待たない
            Request::Focus(focused) => {
                tell(events, Event::Focus(id, focused))?;
                continue;
            }
            Request::Near { .. } | Request::Follow(_) | Request::Watch if !is_trusted(&pipe) => {
                bail!("許可していない依頼です")
            }
            Request::Field(field) => {
                tell(events, Event::Field(id, field))?;
                continue;
            }
            Request::Near { key, near } => {
                hint(Touched::Key { key, near }, &mut pipe)?;
                continue;
            }
            Request::Follow(index) => {
                hint(Touched::Following(index), &mut pipe)?;
                continue;
            }
            Request::Watch => {
                let (glance, glances) = channel();
                tell(events, Event::Watch(glance))?;
                drop((reply, answer));
                for glance in glances {
                    write(&mut pipe, &glance)?;
                }
                return Ok(());
            }
            request => request,
        };
        tell(events, Event::Request(id, request, reply.clone()))?;
        write(&mut pipe, &replies.recv()?)?;
    }
}

/// 次の語の候補は画面キーボードにしか出ないので、使わない間は、語のつながりを記録しない。
fn limit_following(engine: &mut Engine, store: &Store) {
    engine.set_following_enabled(store.keyboard() && store.following());
}

/// `beat`が増えなくなったら、`end`を1回呼ぶ。
///
/// 時刻ではなく回数で数えるので、PCがスリープしていた間は、固まったとみなさない。
fn watch_over(beat: Arc<AtomicU64>, every: Duration, end: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        let mut last = beat.load(Ordering::Relaxed);
        let mut still = 0;
        while still < HUNG {
            std::thread::sleep(every);
            let now = beat.load(Ordering::Relaxed);
            still = if now == last { still + 1 } else { 0 };
            last = now;
        }
        end();
    });
}

/// すべてのアプリの依頼を、1つのエンジンで順に処理する。
fn convert(
    engine: &mut Engine,
    store: &mut Store,
    events: &Receiver<Event>,
    loaded: &Sender<Event>,
) -> Result<()> {
    let mut inputs: HashMap<u64, Input> = HashMap::new();
    let mut watchers = Watchers::new(store.keyboard());
    let mut hints = Hints::default();
    // 次のキーがまだ届いていなければ、変換を進める入力先
    let mut due: Option<u64> = None;
    // 手が空いたら、候補を前もって求める入力先
    let mut ahead: Option<u64> = None;
    limit_following(engine, store);
    if store.keyboard() {
        start_keyboard();
    }
    // 固まったまま残ると、DLLが新しい変換プロセスを始められない
    let beat = Arc::new(AtomicU64::new(0));
    watch_over(beat.clone(), CHECK_EVERY, end_now);
    loop {
        // することがなくても、`SAVE_AFTER`ごとにここへ戻る
        beat.fetch_add(1, Ordering::Relaxed);
        let wait = if due.is_some() {
            Duration::ZERO
        } else if ahead.is_some() {
            AHEAD_AFTER
        } else {
            SAVE_AFTER
        };
        match events.recv_timeout(wait) {
            Ok(Event::Request(id, request, reply)) => {
                let input = match inputs.entry(id) {
                    std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        entry.insert(Input::new(store.style())?)
                    }
                };
                let is_press = matches!(request, Request::Press(_));
                // アプリに渡すキーは`Press`では来ないので、`Test`でも入力先を替える
                if (is_press || matches!(request, Request::Test(_))) && watchers.select(id) {
                    hints.move_to_another();
                }
                engine.limit(Some(LIMIT));
                if matches!(request, Request::Suggest) && due == Some(id) {
                    // まだ済んでいなければ、ここで済ませないと、変換が候補に加わらない
                    let begun = Instant::now();
                    while begun.elapsed() < SUGGEST_LIMIT
                        && matches!(input.prepare_suggestion(engine), Ok(false))
                    {
                    }
                }
                let request = hints.apply(request);
                let answer = answer(engine, input, &request, store.marks());
                // 予測だけを先に見せると、変換を加えたときに並びがずれて、押し間違える
                if !(is_press && answer.screen.is_typing()) {
                    watchers.show(id, &answer.screen);
                }
                let _ = reply.send(answer);
                engine.limit(None);
                if is_press {
                    (due, ahead) = (Some(id), None);
                }
            }
            Ok(Event::Manage(request, answer)) => {
                if let Some(job) = store.job(&request) {
                    match job {
                        // 読み込みを待つ間も、ほかのアプリで入力できるようにする
                        Ok(job) => {
                            let loaded = loaded.clone();
                            std::thread::spawn(move || {
                                let _ = loaded.send(Event::Loaded(job.run(), answer));
                            });
                        }
                        Err(error) => {
                            let _ = answer.send(Err(error));
                        }
                    }
                    continue;
                }
                let had_keyboard = store.keyboard();
                let _ = answer.send(store.answer(engine, &mut inputs, request));
                limit_following(engine, store);
                watchers.enable(store.keyboard());
                if store.keyboard() && !had_keyboard {
                    start_keyboard();
                }
            }
            Ok(Event::Loaded(done, answer)) => {
                let _ = answer.send(store.finish(engine, &mut inputs, done));
            }
            Ok(Event::Focus(id, focused)) => {
                let screen = inputs
                    .get(&id)
                    .map(|input| screen(input, store.marks()))
                    .unwrap_or_default();
                if watchers.focus(id, focused, screen) {
                    hints.move_to_another();
                }
            }
            Ok(Event::Field(id, field)) => watchers.field(id, field),
            Ok(Event::Near(touched, since)) => hints.add(touched, since),
            Ok(Event::Watch(glance)) => watchers.add(glance),
            Ok(Event::Closed(id)) => {
                watchers.focus(id, false, Default::default());
                inputs.remove(&id);
            }
            Err(RecvTimeoutError::Timeout) if due.is_some() => {
                let Some(id) = due.take() else { continue };
                let Some(input) = inputs.get_mut(&id) else {
                    continue;
                };
                if screen(input, store.marks()).is_typing() {
                    if let Ok(false) = input.prepare_suggestion(engine) {
                        // 次のキーが届いていれば、先に処理する
                        due = Some(id);
                        continue;
                    }
                    input.suggest(engine);
                    watchers.show(id, &screen(input, store.marks()));
                }
                // 次のキーが来るまでの間に、変換を進めておく
                if let Ok(false) = input.prepare(engine) {
                    due = Some(id);
                    continue;
                }
                ahead = input.can_prepare_candidates().then_some(id);
            }
            Err(RecvTimeoutError::Timeout) if ahead.is_some() => {
                if let Some(input) = ahead.take().and_then(|id| inputs.get_mut(&id)) {
                    // 求められなくても、一覧を開いたときに求める
                    let _ = input.prepare_candidates(engine);
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                store.retry(engine);
                // 保存できなくても入力は続けられる。次の機会にもう一度試す
                if let Some(learning) = &mut engine.learning {
                    let _ = learning.save();
                }
            }
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_stopped_thread_is_ended() {
        let every = Duration::from_millis(10);
        let beat = Arc::new(AtomicU64::new(0));
        let (ended, end) = channel();
        watch_over(beat.clone(), every, move || ended.send(()).unwrap());
        // 確かめる間隔より遅くても、動いていれば終えない
        for _ in 0..12 {
            beat.fetch_add(1, Ordering::Relaxed);
            assert!(end.recv_timeout(every * 5).is_err());
        }
        assert!(end.recv_timeout(Duration::from_secs(30)).is_ok());
    }
}

//! ほかのプログラムがCPUを使い切っている間も、入力できることを、本物のモデルで確かめる。
//!
//! 環境変数`OSAKARUKAN_MODEL`と`OSAKARUKAN_DICT`を指定し、`--ignored`で動かす。

#![cfg(windows)]

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use osakarukan_ipc::Request;
use osakarukan_ipc::pipe::{Client, TEST_NAME};

/// アプリの中のIMEが返事を待つ上限と同じ。
const TIMEOUT: Duration = Duration::from_millis(1500);
const LONG: Duration = Duration::from_secs(60);

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn connect() -> Client {
    let started = Instant::now();
    loop {
        match Client::connect() {
            Ok(client) => return client,
            Err(_) if started.elapsed() < LONG => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => panic!("{error}"),
        }
    }
}

#[test]
#[ignore = "モデルが必要。CPUをすべて使う"]
fn keys_are_answered_while_the_cpu_is_busy() {
    static IS_DONE: AtomicBool = AtomicBool::new(false);
    unsafe { std::env::set_var(TEST_NAME, format!("busy-{}", std::process::id())) };
    let file = |name| std::env::var_os(name).expect(name);
    let data = tempfile::tempdir().unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_osakarukan-server"))
        .arg("--model")
        .arg(file("OSAKARUKAN_MODEL"))
        .arg("--dict")
        .arg(file("OSAKARUKAN_DICT"))
        .arg("--data")
        .arg(data.path())
        .spawn()
        .unwrap();
    let _server = Process(server);
    let mut client = connect();
    let mut press = |key: &str| {
        let begun = Instant::now();
        let reply = client.request(&Request::Press(key.into()), LONG).unwrap();
        (reply, begun.elapsed())
    };
    press("Zenkaku");

    let count = std::thread::available_parallelism().unwrap().get();
    let busy: Vec<_> = (0..count)
        .map(|_| {
            std::thread::spawn(|| {
                while !IS_DONE.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let mut longest = Duration::ZERO;
    let mut commits = Vec::new();
    for _ in 0..3 {
        for key in "k y o u h a i i t e n k i d e s u Space Enter".split(' ') {
            let (reply, time) = press(key);
            longest = longest.max(time);
            if !reply.commit.is_empty() {
                commits.push(reply.commit);
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }
    IS_DONE.store(true, Ordering::Relaxed);
    busy.into_iter().for_each(|thread| thread.join().unwrap());
    println!("最も長い返事：{}ミリ秒", longest.as_millis());
    assert!(longest < TIMEOUT, "{longest:?}");
    assert_eq!(commits, ["今日はいい天気です"; 3]);
}

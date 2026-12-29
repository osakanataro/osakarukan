//! 変換モデルを読み込んでいる間も、ほかのアプリで入力できることを、本物のモデルで確かめる。
//!
//! 環境変数`OSAKARUKAN_MODEL`と`OSAKARUKAN_DICT`を指定し、`--ignored`で動かす。

#![cfg(windows)]

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, TEST_NAME};
use osakarukan_ipc::{Manage, Report, Request};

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
#[ignore = "本物のモデルが必要"]
fn keys_are_answered_while_a_model_is_loaded() {
    unsafe { std::env::set_var(TEST_NAME, format!("models-{}", std::process::id())) };
    let model = std::env::var("OSAKARUKAN_MODEL").expect("OSAKARUKAN_MODELがありません");
    let data = tempfile::tempdir().unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_osakarukan-server"))
        .args(["--model", &model, "--dict"])
        .arg(std::env::var_os("OSAKARUKAN_DICT").expect("OSAKARUKAN_DICTがありません"))
        .arg("--data")
        .arg(data.path())
        .spawn()
        .unwrap();
    let _server = Process(server);
    let mut client = connect();
    let mut press = |key: &str, timeout| {
        let reply = client.request(&Request::Press(key.into()), timeout);
        reply.expect("返事がない")
    };
    press("Zenkaku", LONG);

    let requests = [
        Manage::AddModel {
            name: "mine".into(),
            model,
            tokenizer: None,
            moves: false,
        },
        Manage::UseModel { name: None },
    ];
    for request in requests {
        let expected = match &request {
            Manage::AddModel { name, .. } => Some(name.clone()),
            _ => None,
        };
        let changing = std::thread::spawn(move || {
            let mut settings = connect();
            settings.manage(request, LONG).unwrap().unwrap()
        });
        let (mut words, mut longest) = (0, Duration::ZERO);
        let started = Instant::now();
        while !changing.is_finished() {
            let mut commit = String::new();
            for key in "g a k k o u Space Enter".split(' ') {
                let pressed = Instant::now();
                commit += &press(key, TIMEOUT).commit;
                longest = longest.max(pressed.elapsed());
            }
            assert_eq!(commit, "学校");
            words += 1;
        }
        let time = started.elapsed();
        println!("{expected:?}：{time:.0?}の間に{words}語、最も長い返事は{longest:.0?}");
        let Report::State(status) = changing.join().unwrap() else {
            panic!("状態が返らない");
        };
        assert_eq!(status.model, expected);
        // 終わるまで待たされていれば、読み込みの時間とほとんど同じになる
        assert!(longest < time / 2, "読み込みの間、入力が止まった");
    }
}

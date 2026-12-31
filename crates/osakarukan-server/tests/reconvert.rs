//! 本物のモデルと辞書で、選んだ文字の読みを当てられるかを測る。
//!
//! 環境変数`OSAKARUKAN_MODEL`と`OSAKARUKAN_DICT`を指定し、`--ignored`で動かす。

#![cfg(windows)]

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, TEST_NAME};
use osakarukan_ipc::{Again, Manage, Preferences, Request};

const TIMEOUT: Duration = Duration::from_secs(10);

/// 表記と、期待する読み。
const TEXTS: [(&str, &str); 24] = [
    ("漢字", "かんじ"),
    ("今日", "きょう"),
    ("会議", "かいぎ"),
    ("書いた", "かいた"),
    ("行った", "いった"),
    ("食べました", "たべました"),
    ("人々", "ひとびと"),
    ("東京都", "とうきょうと"),
    ("大人気", "だいにんき"),
    ("経緯", "けいい"),
    ("コンピューター", "こんぴゅーたー"),
    ("記者が帰社した", "きしゃがきしゃした"),
    ("今日はいい天気です", "きょうはいいてんきです"),
    ("新しい機能を追加した", "あたらしいきのうをついかした"),
    ("友達と映画を見る", "ともだちとえいがをみる"),
    ("資料を送ってください", "しりょうをおくってください"),
    ("電車の時間に遅れる", "でんしゃのじかんにおくれる"),
    ("お茶を飲む", "おちゃをのむ"),
    ("駅の近くの店", "えきのちかくのみせ"),
    ("間違いを直す", "まちがいをなおす"),
    ("確認をお願いします", "かくにんをおねがいします"),
    ("明日の朝", "あしたのあさ"),
    ("一番上", "いちばんうえ"),
    ("変換の速度を測る", "へんかんのそくどをはかる"),
];

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "本物のモデルが必要"]
fn readings_are_found_for_selected_text() {
    unsafe { std::env::set_var(TEST_NAME, format!("reconvert-{}", std::process::id())) };
    let data = tempfile::tempdir().unwrap();
    let server = Command::new(env!("CARGO_BIN_EXE_osakarukan-server"))
        .arg("--model")
        .arg(std::env::var_os("OSAKARUKAN_MODEL").expect("OSAKARUKAN_MODELがありません"))
        .arg("--dict")
        .arg(std::env::var_os("OSAKARUKAN_DICT").expect("OSAKARUKAN_DICTがありません"))
        .arg("--data")
        .arg(data.path())
        .spawn()
        .unwrap();
    let _server = Process(server);
    let started = Instant::now();
    let mut client = loop {
        match Client::connect() {
            Ok(client) => break client,
            Err(_) if started.elapsed() < TIMEOUT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => panic!("{error}"),
        }
    };
    let press = |client: &mut Client, key: &str| {
        let reply = client.request(&Request::Press(key.into()), TIMEOUT);
        reply.unwrap()
    };
    press(&mut client, "Zenkaku");

    // 変換キーは、何も入力していないときに、アプリの文字を求める
    for (style, key) in [
        ("atok", "Shift+Henkan"),
        ("google", "Henkan"),
        ("ms-ime", "Henkan"),
    ] {
        let preferences = Preferences {
            style: style.into(),
            learning: true,
            prediction: true,
            correction: false,
            keyboard: false,
            following: false,
            english: true,
            marks: false,
        };
        let mut settings = Client::connect().unwrap();
        settings
            .manage(Manage::Set(preferences), TIMEOUT)
            .unwrap()
            .unwrap();
        for key in "k i k a i Space Enter".split(' ') {
            press(&mut client, key);
        }
        let reply = client.request(&Request::Test(key.into()), TIMEOUT).unwrap();
        assert!(reply.consumed, "{style} {reply:?}");
        assert_eq!(press(&mut client, key).again, Some(Again::Ask), "{style}");
    }

    let mut times = Vec::new();
    let mut right = 0;
    for (text, expected) in TEXTS {
        let request = Request::Reconvert {
            selected: text.into(),
            before: String::new(),
        };
        let started = Instant::now();
        let mut reply = client.request(&request, TIMEOUT).unwrap();
        times.push(started.elapsed());
        let replace = Again::Replace {
            text: text.into(),
            before: false,
        };
        assert_eq!(reply.again, Some(replace), "{text}");
        let shown: String = reply.screen.parts.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(shown, text, "始めただけで文字が変わった");
        for _ in 0..reply.screen.parts.len() {
            press(&mut client, "F6");
            reply = press(&mut client, "Right");
        }
        let reading: String = reply.screen.parts.iter().map(|p| p.text.as_str()).collect();
        if reading == expected {
            right += 1;
        } else {
            println!("{text}：{reading}（期待は{expected}）");
        }
        // やめると元の文字に戻る
        assert_eq!(press(&mut client, "Escape").commit, text);
    }
    times.sort();
    println!(
        "読み {right}/{}　時間の中央値 {:?}　最長 {:?}",
        TEXTS.len(),
        times[times.len() / 2],
        times[times.len() - 1]
    );
    assert!(right * 10 >= TEXTS.len() * 8);
    follows_the_application_being_typed_into(client);
}

/// 日本語入力がオフのアプリに移ると、キーがアプリに渡るだけでも、画面キーボードの表示がオフになる。
fn follows_the_application_being_typed_into(mut on: Client) {
    let preferences = Preferences {
        style: "ms-ime".into(),
        learning: true,
        prediction: true,
        correction: false,
        keyboard: true,
        following: false,
        english: true,
        marks: false,
    };
    let mut settings = Client::connect().unwrap();
    let set = settings.manage(Manage::Set(preferences), TIMEOUT);
    set.unwrap().unwrap();
    let (sender, glances) = std::sync::mpsc::channel();
    let mut watcher = Client::connect().unwrap();
    std::thread::spawn(move || {
        watcher.watch(|glance| {
            let _ = sender.send(glance.screen.on);
        })
    });
    let latest = || {
        let mut last = None;
        while let Ok(is_on) = glances.recv_timeout(Duration::from_millis(300)) {
            last = Some(is_on);
        }
        last
    };
    on.request(&Request::Press("a".into()), TIMEOUT).unwrap();
    assert_eq!(latest(), Some(true));
    let mut off = Client::connect().unwrap();
    let test = Request::Test("a".into());
    assert!(!off.request(&test, TIMEOUT).unwrap().consumed);
    assert_eq!(latest(), Some(false));
}

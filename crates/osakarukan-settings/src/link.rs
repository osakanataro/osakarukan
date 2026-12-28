//! 変換プロセスとの接続。

use std::cell::RefCell;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, may_start_server};
use osakarukan_ipc::{Answer, Manage};

/// 変換プロセスは、始まってからモデルを読み終えるまで返事をしない。
const TIMEOUT: Duration = Duration::from_secs(10);
/// 変換モデルのファイルを写し、読み込んで確かめるまで待つ時間。
const MODEL_TIMEOUT: Duration = Duration::from_secs(120);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default)]
pub struct Link(RefCell<Option<Client>>);

impl Link {
    /// 依頼を送る。動いていなければ始める。エラーは画面に出せる文。
    pub fn ask(&self, request: Manage) -> Answer {
        let mut link = self.0.borrow_mut();
        let timeout = match request {
            Manage::AddModel { .. } | Manage::UseModel { .. } | Manage::RemoveModel { .. } => {
                MODEL_TIMEOUT
            }
            _ => TIMEOUT,
        };
        // 変換プロセスが入れ替わっていたら、1回だけつなぎ直す。
        // 前の依頼が届いていても、同じ依頼を2回行ってデータが変わることはない
        for _ in 0..2 {
            if link.is_none() {
                *link = Some(connect()?);
            }
            if let Some(client) = link.as_mut() {
                match client.manage(request.clone(), timeout) {
                    Ok(answer) => return answer,
                    Err(_) => *link = None,
                }
            }
        }
        Err(
            "変換プロセスから返事がありません。サインインし直してから、もう一度開いてください"
                .into(),
        )
    }
}

fn connect() -> Result<Client, String> {
    if let Ok(client) = Client::connect() {
        return Ok(client);
    }
    if !may_start_server() {
        return Err("管理者としてではなく、普通に開いてください".into());
    }
    let failed = || "変換プロセスを始められません".to_string();
    let program = std::env::current_exe()
        .map_err(|_| failed())?
        .with_file_name("osakarukan-server.exe");
    Command::new(program)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let started = Instant::now();
    while started.elapsed() < TIMEOUT {
        if let Ok(client) = Client::connect() {
            return Ok(client);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(failed())
}

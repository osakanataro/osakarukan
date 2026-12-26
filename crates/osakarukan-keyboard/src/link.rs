//! 変換プロセスとの接続。出すものを受け取り、触れたキーの近くにあったキーを伝える。

use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::Client;
use osakarukan_ipc::{Glance, Request};

const RETRY: Duration = Duration::from_secs(1);

/// 出すものを受け取り続ける。変換プロセスがない間は`None`を送る。
pub fn watch(glances: Sender<Option<Glance>>, wake: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        loop {
            if let Ok(mut client) = Client::connect() {
                let _ = client.watch(|glance| {
                    let _ = glances.send(Some(glance));
                    wake();
                });
            }
            if glances.send(None).is_err() {
                return;
            }
            wake();
            std::thread::sleep(RETRY);
        }
    });
}

#[derive(Default)]
pub struct Link {
    client: Option<Client>,
    failed: Option<Instant>,
}

impl Link {
    /// 次に打つキーについて伝える。伝えられなければ`false`。それでもキーは打てる。
    pub fn near(&mut self, key: &str, near: Vec<(char, u32)>) -> bool {
        const TIMEOUT: Duration = Duration::from_millis(100);
        if self.client.is_none() && self.failed.is_none_or(|time| time.elapsed() > RETRY) {
            self.client = Client::connect().ok();
        }
        let request = Request::Near {
            key: key.into(),
            near,
        };
        let told = self
            .client
            .as_mut()
            .is_some_and(|client| client.request(&request, TIMEOUT).is_ok());
        if !told {
            self.client = None;
            self.failed = Some(Instant::now());
        }
        told
    }
}

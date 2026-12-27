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
        self.tell(&Request::Near {
            key: key.into(),
            near,
        })
    }

    /// 次に打つ`STAND_IN`で、次に来そうな語を選ぶことを伝える。
    pub fn follow(&mut self, index: usize) -> bool {
        self.tell(&Request::Follow(index))
    }

    fn tell(&mut self, request: &Request) -> bool {
        const TIMEOUT: Duration = Duration::from_millis(100);
        if self.client.is_none() && self.failed.is_none_or(|time| time.elapsed() > RETRY) {
            self.client = Client::connect().ok();
            // 続けて打っていても、試してから時間がたてば、また試す
            self.failed = self.client.is_none().then(Instant::now);
        }
        let told = self
            .client
            .as_mut()
            .is_some_and(|client| client.request(request, TIMEOUT).is_ok());
        if !told && self.client.take().is_some() {
            self.failed = Some(Instant::now());
        }
        told
    }
}

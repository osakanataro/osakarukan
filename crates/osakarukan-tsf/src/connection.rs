//! 変換プロセスとの接続。

use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, may_start_server};
use osakarukan_ipc::{Field, Reply, Request};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW,
};
use windows::core::PCWSTR;

use crate::module_path;

/// 返事を待つ上限。この間、アプリの操作は止まる。
const TIMEOUT: Duration = Duration::from_millis(1500);
/// つながらなかったときに、次に試すまでの時間。打鍵のたびに待たせないため。
const RETRY: Duration = Duration::from_millis(500);
/// 変換プロセスを始め直すまでの時間。すぐ終わる場合に、何度も始めないため。
const RESTART: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Connection {
    client: Option<Client>,
    failed: Option<Instant>,
    started: Option<Instant>,
    /// 今の入力欄が、学習に記録しないことを望んでいるか。
    private: bool,
    /// `private`のうち、変換プロセスに伝えたもの。つないだ直後は`false`とみなされる。
    told: bool,
    /// 文字を入れる欄にいるか。
    focused: bool,
    /// 今の欄の種類。分からなければ`None`。
    field: Option<Field>,
    /// つなぎ直したので、変換プロセスは前の入力を知らない。
    renewed: bool,
    /// 後で受け取る返事。
    later: Later,
}

/// `Connection::ask_later`の返事。
#[derive(Default)]
pub enum Later {
    #[default]
    None,
    Waiting,
    Ready(Reply),
}

impl Connection {
    /// 依頼を送る。変換プロセスを使えなければ`None`。
    pub fn request(&mut self, request: &Request) -> Option<Reply> {
        self.connect();
        if self.told != self.private {
            // 伝えられなければ、記録されないように、このキーも送らない
            self.send(&Request::Private(self.private))?;
            self.told = self.private;
        }
        self.send(request)
    }

    /// 入力欄が記録しないことを望んでいるかを覚え、次の依頼の前に伝える。
    pub fn set_private(&mut self, private: bool) {
        self.private = private;
    }

    /// 文字を入れる欄にいるかを知らせる。返事は待たない。
    ///
    /// キーを打たなくても画面キーボードが出るように、欄に移ったときは、切れていればつなぎ直す。
    /// すぐにつながらなければ`false`。後でつながったときに知らせる。
    pub fn tell_focus(&mut self, focused: bool) -> bool {
        self.focused = focused;
        self.field = None;
        if self.tell(&Request::Focus(focused)) || !focused {
            return true;
        }
        self.failed = None;
        self.connect()
    }

    /// 移った欄の種類を知らせる。返事は待たない。つながっていなければ、つながったときに知らせる。
    pub fn tell_field(&mut self, field: Field) {
        self.field = Some(field);
        self.tell(&Request::Field(field));
    }

    /// 返事のない知らせを送る。
    fn tell(&mut self, request: &Request) -> bool {
        const SHORT: Duration = Duration::from_millis(50);
        let Some(client) = self.client.as_mut() else {
            return false;
        };
        let is_told = client.tell(request, SHORT).is_ok();
        if !is_told {
            self.drop_client();
        }
        is_told
    }

    /// 前に確かめてから、つなぎ直したか。
    pub fn take_renewed(&mut self) -> bool {
        std::mem::take(&mut self.renewed)
    }

    /// 依頼を送り、返事は`take_later`で受け取る。送れなければ`false`。
    pub fn ask_later(&mut self, request: &Request) -> bool {
        const SHORT: Duration = Duration::from_millis(50);
        self.receive();
        self.later = Later::None;
        let Some(client) = self.client.as_mut() else {
            return false;
        };
        if client.tell(request, SHORT).is_err() {
            self.drop_client();
            return false;
        }
        self.later = Later::Waiting;
        true
    }

    /// 届いていれば返事を渡す。アプリを待たせない。
    pub fn take_later(&mut self) -> Later {
        if matches!(self.later, Later::Waiting) {
            match self.client.as_ref().map(Client::has_reply) {
                Some(Ok(false)) => return Later::Waiting,
                Some(Ok(true)) => self.receive(),
                _ => self.drop_client(),
            }
        }
        std::mem::take(&mut self.later)
    }

    /// 次の返事と混ざらないように、待っている返事を受け取っておく。
    fn receive(&mut self) {
        if !matches!(self.later, Later::Waiting) {
            return;
        }
        let reply = self.client.as_mut().map(|client| client.reply(TIMEOUT));
        match reply {
            Some(Ok(reply)) => self.later = Later::Ready(reply),
            _ => self.drop_client(),
        }
    }

    /// 途中まで読んだ返事が残りうるので、つなぎ直す。
    fn drop_client(&mut self) {
        self.client = None;
        self.failed = Some(Instant::now());
        self.later = Later::None;
    }

    fn send(&mut self, request: &Request) -> Option<Reply> {
        self.receive();
        let reply = self.client.as_mut()?.request(request, TIMEOUT).ok();
        if reply.is_none() {
            self.drop_client();
        }
        reply
    }

    /// つながっていなければつなぐ。変換プロセスが動いていなければ始める。つながっていれば`true`。
    pub fn connect(&mut self) -> bool {
        let is_recent = |time: Option<Instant>, limit| time.is_some_and(|t| t.elapsed() < limit);
        if self.client.is_some() || is_recent(self.failed, RETRY) {
            return self.client.is_some();
        }
        self.client = Client::connect().ok();
        self.told = false;
        if self.client.is_some() {
            self.renewed = true;
            if self.focused {
                self.tell(&Request::Focus(true));
                if let Some(field) = self.field {
                    self.tell(&Request::Field(field));
                }
            }
            return self.client.is_some();
        }
        self.failed = Some(Instant::now());
        if !is_recent(self.started, RESTART) && may_start_server() {
            self.started = Some(Instant::now());
            start_server();
        }
        false
    }
}

/// DLLと同じフォルダーの変換プロセスを始める。
fn start_server() {
    let Some(path) = module_path() else { return };
    let path = path.with_file_name("osakarukan-server.exe");
    if !path.is_file() {
        return;
    }
    let wide = |text: &std::ffi::OsStr| text.encode_wide().chain([0]).collect::<Vec<u16>>();
    let folder = path.parent().map(|folder| wide(folder.as_os_str()));
    let (Some(folder), program) = (folder, wide(path.as_os_str())) else {
        return;
    };
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    unsafe {
        // アプリのハンドルは引き継がせない
        let created = CreateProcessW(
            PCWSTR(program.as_ptr()),
            None,
            None,
            None,
            false,
            CREATE_NO_WINDOW,
            None,
            PCWSTR(folder.as_ptr()),
            &startup,
            &mut process,
        );
        if created.is_ok() {
            let _ = CloseHandle(process.hThread);
            let _ = CloseHandle(process.hProcess);
        }
    }
}

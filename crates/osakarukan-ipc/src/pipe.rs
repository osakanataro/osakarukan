//! 名前付きパイプ。同じ利用者の、同じサインインの中だけでつながる。
//!
//! 待ち受けは2つある。普通のアプリ用には「中」の整合性レベルの印を付ける。
//! 権限を絞ったプロセスは、この印の付いたものを作れず、印の付いた待ち受けに加わることもできない。
//! 権限を絞ったアプリ用には印を付けられないので、つなぐ側が、
//! 普通のアプリ用と同じプロセスが待ち受けていることを確かめる。

use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use windows::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, LocalFree,
    WAIT_OBJECT_0,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_KERNEL_OBJECT,
};
use windows::Win32::Security::{
    ACL, GetAce, GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation,
    LABEL_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
    RevertToSelf, SECURITY_ATTRIBUTES, SYSTEM_MANDATORY_LABEL_ACE, TOKEN_INFORMATION_CLASS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenElevationType,
    TokenElevationTypeDefault, TokenIntegrityLevel, TokenIsAppContainer, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_CREATE_PIPE_INSTANCE, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_READ_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    PIPE_ACCESS_DUPLEX, READ_CONTROL, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT,
    SYNCHRONIZE, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, ImpersonateNamedPipeClient,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT, PeekNamedPipe,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemServices::{
    SECURITY_MANDATORY_MEDIUM_RID, SECURITY_MANDATORY_SYSTEM_RID, SYSTEM_MANDATORY_LABEL_ACE_TYPE,
};
use windows::Win32::System::Threading::{
    ABOVE_NORMAL_PRIORITY_CLASS, CreateEventW, GetCurrentProcess, GetCurrentProcessId,
    GetCurrentThread, OpenProcessToken, OpenThreadToken, SetPriorityClass, TerminateProcess,
    WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::{Answer, Glance, Manage, Reply, Request, encode, read};

const BUFFER: u32 = 64 * 1024;
/// 普通のアプリの整合性レベル。
const MEDIUM: u32 = SECURITY_MANDATORY_MEDIUM_RID as u32;
/// Windows自身の整合性レベル。
const SYSTEM: u32 = SECURITY_MANDATORY_SYSTEM_RID as u32;

/// テストのときだけ指定する環境変数。パイプの名前の後ろに付ける。
pub const TEST_NAME: &str = "OSAKARUKAN_TEST_PIPE";

fn owned(handle: HANDLE) -> OwnedHandle {
    // 開いたばかりの、ほかで閉じないハンドルだけを渡す
    unsafe { OwnedHandle::from_raw_handle(handle.0) }
}

fn raw(handle: &OwnedHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

/// このプロセスのトークンの情報を、`buffer`に読む。
fn token_information(class: TOKEN_INFORMATION_CLASS, buffer: &mut [u8]) -> Result<()> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    read_token(&owned(token), class, buffer)
}

fn read_token(
    token: &OwnedHandle,
    class: TOKEN_INFORMATION_CLASS,
    buffer: &mut [u8],
) -> Result<()> {
    let mut length = 0;
    unsafe {
        GetTokenInformation(
            raw(token),
            class,
            Some(buffer.as_mut_ptr().cast()),
            buffer.len() as u32,
            &mut length,
        )?;
    }
    Ok(())
}

/// 利用者を表すSIDの文字列。
fn sid_text(sid: PSID) -> Result<String> {
    let mut text = PWSTR::null();
    unsafe {
        ConvertSidToStringSidW(sid, &mut text)?;
        let result = text.to_string().map_err(|_| ErrorKind::InvalidData.into());
        LocalFree(Some(HLOCAL(text.0.cast())));
        result
    }
}

fn current_user() -> Result<String> {
    // 中のポインターが正しく並ぶように、8バイト単位で確保する
    let mut buffer = [0_u64; 64];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), 512) };
    token_information(TokenUser, bytes)?;
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

/// このプロセスを、普通のアプリより先に動かす。
///
/// ほかのアプリがCPUを使い切っていると、キーの返事が間に合わなくなるため。
pub fn raise_priority() {
    // できなくても、入力はできる
    let _ = unsafe { SetPriorityClass(GetCurrentProcess(), ABOVE_NORMAL_PRIORITY_CLASS) };
}

/// このプロセスを、後片付けをせずに今すぐ終える。
///
/// 普通に終えると、固まったスレッドの後片付けを待って、終われないことがある。
pub fn end_now() {
    let _ = unsafe { TerminateProcess(GetCurrentProcess(), 1) };
}

/// このプロセスから変換プロセスを始めてよいか。
///
/// 管理者として動くアプリから始めると、変換プロセスも管理者の権限を持ってしまう。
/// 権限を絞ったアプリから始めると、必要なファイルを読めない。
pub fn may_start_server() -> bool {
    let is_set = |class| {
        // 大きすぎても誤りになるので、ちょうどの大きさで読む
        let mut value = [0; 4];
        token_information(class, &mut value).map(|()| value != [0; 4])
    };
    match (is_set(TokenElevation), is_set(TokenIsAppContainer)) {
        (Ok(false), Ok(false)) => true,
        // UACを切ったPCや、組み込みのAdministratorでは、アプリはどれも管理者として動くので、
        // ほかに始められるものがない
        (Ok(true), Ok(false)) => !is_raised() && !is_system(),
        _ => false,
    }
}

/// UACで、普通の権限から管理者に上げて動いているか。分からなければ`true`。
fn is_raised() -> bool {
    let mut value = [0; 4];
    // 普通の権限と使い分けていないときだけ「標準」になる
    token_information(TokenElevationType, &mut value).is_err()
        || i32::from_ne_bytes(value) != TokenElevationTypeDefault.0
}

/// サインインの画面など、Windows自身として動いているか。分からなければ`true`。
fn is_system() -> bool {
    let mut token = HANDLE::default();
    let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
    let level = opened
        .map_err(Error::from)
        .and_then(|()| integrity(&owned(token)));
    level.map_or(true, |level| level >= SYSTEM)
}

/// つなぐ側に必要な権利。新しく待ち受ける権利は除く。
fn access() -> u32 {
    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0 & !FILE_CREATE_PIPE_INSTANCE.0
}

/// 待ち受けている相手を確かめるだけの権利。
fn look() -> u32 {
    (READ_CONTROL | SYNCHRONIZE | FILE_READ_ATTRIBUTES).0
}

/// 相手が普通の権限で動いているか。学習の一覧や設定は、そうでない相手には扱わせない。
///
/// 相手から1回以上受け取った後に呼ぶ。分からなければ`false`。
pub fn is_trusted(pipe: &File) -> bool {
    if unsafe { ImpersonateNamedPipeClient(HANDLE(pipe.as_raw_handle())) }.is_err() {
        return false;
    }
    let mut token = HANDLE::default();
    let opened = unsafe { OpenThreadToken(GetCurrentThread(), TOKEN_QUERY, true, &mut token) };
    if unsafe { RevertToSelf() }.is_err() {
        // 相手の権限のまま動き続けない
        std::process::abort();
    }
    if opened.is_err() {
        return false;
    }
    let token = owned(token);
    matches!(is_sandboxed(&token), Ok(false))
}

/// AppContainerの中で動いているか、整合性レベルが「中」より低いか。
fn is_sandboxed(token: &OwnedHandle) -> Result<bool> {
    let mut value = [0; 4];
    read_token(token, TokenIsAppContainer, &mut value)?;
    Ok(value != [0; 4] || integrity(token)? < MEDIUM)
}

/// このプロセスの権限が絞られているか。
fn am_sandboxed() -> Result<bool> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    is_sandboxed(&owned(token))
}

/// 整合性レベル。ブラウザーの描画プロセスなど、権限を絞ったプロセスは低い。
fn integrity(token: &OwnedHandle) -> Result<u32> {
    let mut buffer = [0_u64; 16];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), 128) };
    read_token(token, TokenIntegrityLevel, bytes)?;
    unsafe {
        Ok(level(
            (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid,
        ))
    }
}

/// 整合性レベルを表すSIDの、最後の数。
unsafe fn level(sid: PSID) -> u32 {
    unsafe {
        let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
        *GetSidSubAuthority(sid, last)
    }
}

/// どのアプリのための待ち受けか。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum For {
    /// 普通の権限のアプリ。
    Normal,
    /// ストアアプリのように、権限を絞ったアプリ。
    Sandboxed,
}

/// テストのときだけ付ける、名前の後ろ。利用者が使っているものと混ざらないようにする。
fn test_suffix() -> String {
    std::env::var(TEST_NAME).map_or(String::new(), |name| format!("-{name}"))
}

/// 画面キーボードのウィンドウの、クラスの名前。
pub fn keyboard_class() -> String {
    format!("osakarukan-keyboard{}", test_suffix())
}

fn pipe_name(user: &str, target: For) -> Result<HSTRING> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session)? };
    let test = test_suffix();
    let kind = match target {
        For::Normal => "",
        For::Sandboxed => "-sandboxed",
    };
    Ok(format!(r"\\.\pipe\osakarukan-{session}-{user}{kind}{test}").into())
}

/// 変換プロセスの側。
pub struct Listener {
    name: HSTRING,
    user: String,
    target: For,
    next: OwnedHandle,
}

impl Listener {
    /// 待ち受けを始める。変換プロセスがすでに動いていればエラー。
    pub fn new(target: For) -> Result<Self> {
        let user = current_user()?;
        let name = pipe_name(&user, target)?;
        let next = create(&name, &user, target, true)?;
        Ok(Self {
            name,
            user,
            target,
            next,
        })
    }

    /// DLLからの接続を1つ待つ。
    pub fn accept(&mut self) -> Result<File> {
        if let Err(error) = unsafe { ConnectNamedPipe(raw(&self.next), None) }
            && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            // つないですぐ切れた相手。次を待てるように作り直す
            self.next = create(&self.name, &self.user, self.target, false)?;
            return Err(error.into());
        }
        let next = create(&self.name, &self.user, self.target, false)?;
        Ok(File::from(std::mem::replace(&mut self.next, next)))
    }
}

fn create(name: &HSTRING, user: &str, target: For, first: bool) -> Result<OwnedHandle> {
    // 所有者と、接続できる人を、この利用者だけにする。
    // ストアアプリ（AC）には、同じ名前で待ち受ける権利を与えない
    let (allowed, label) = match target {
        // 権限を絞ったプロセスは、待ち受けている相手を確かめることだけができる
        For::Normal => (look(), "ME"),
        For::Sandboxed => (access(), "LW"),
    };
    let rule = format!("O:{user}D:P(A;;GA;;;{user})(A;;{allowed:#x};;;AC)S:(ML;;NW;;;{label})");
    let rule = HSTRING::from(rule);
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &rule,
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
    }
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor.0,
        bInheritHandle: false.into(),
    };
    let mut open = PIPE_ACCESS_DUPLEX;
    if first {
        open |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let handle = unsafe {
        CreateNamedPipeW(
            name,
            open,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&attributes),
        )
    };
    let error = Error::last_os_error();
    unsafe { LocalFree(Some(HLOCAL(descriptor.0))) };
    if handle.is_invalid() {
        return Err(error);
    }
    Ok(owned(handle))
}

/// DLLの側。どの操作も、決めた時間で必ず戻る。
pub struct Client {
    pipe: OwnedHandle,
    event: OwnedHandle,
}

impl Client {
    /// 動いている変換プロセスにつなぐ。相手が本物と確かめられなければエラー。
    pub fn connect() -> Result<Self> {
        Self::connect_as(if am_sandboxed()? {
            For::Sandboxed
        } else {
            For::Normal
        })
    }

    fn connect_as(target: For) -> Result<Self> {
        let user = current_user()?;
        let refused = || Err(ErrorKind::PermissionDenied.into());
        let rights = match target {
            For::Normal => access(),
            For::Sandboxed => look(),
        };
        let mut pipe = open(&pipe_name(&user, For::Normal)?, rights)?;
        // ほかの利用者や、権限を絞ったプロセスが同じ名前で待ち受けていたら、
        // 入力した文字を送らない
        if owner(&pipe)? != user || !label(&pipe)?.is_some_and(|level| level >= MEDIUM) {
            return refused();
        }
        if target == For::Sandboxed {
            let server = server_process(&pipe)?;
            pipe = open(&pipe_name(&user, target)?, access())?;
            if owner(&pipe)? != user || server_process(&pipe)? != server {
                return refused();
            }
        }
        let event = owned(unsafe { CreateEventW(None, true, false, PCWSTR::null())? });
        Ok(Self { pipe, event })
    }

    /// 変換プロセスの番号。止めるときに使う。
    pub fn server_process(&self) -> Result<u32> {
        server_process(&self.pipe)
    }

    /// 依頼を送り、返事を待つ。エラーになった後は、つなぎ直す必要がある。
    pub fn request(&mut self, request: &Request, timeout: Duration) -> Result<Reply> {
        self.send(request, timeout)
    }

    /// `tell`で送った依頼への返事が、届き始めているか。
    pub fn has_reply(&self) -> Result<bool> {
        let mut bytes = 0;
        unsafe { PeekNamedPipe(raw(&self.pipe), None, 0, None, Some(&mut bytes), None)? };
        Ok(bytes > 0)
    }

    /// `tell`で送った依頼への返事を待つ。
    pub fn reply(&mut self, timeout: Duration) -> Result<Reply> {
        read(&mut self.until(timeout))
    }

    /// 設定画面からの依頼を送る。
    pub fn manage(&mut self, request: Manage, timeout: Duration) -> Result<Answer> {
        self.send(&Request::Manage(request), timeout)
    }

    /// 依頼を送るだけで、返事は待たない。返事のある依頼なら、後で`reply`で受け取る。
    pub fn tell(&mut self, request: &Request, timeout: Duration) -> Result<()> {
        let bytes = encode(request)?;
        self.until(timeout).write_all(&bytes)
    }

    /// 画面キーボードに出すものを、接続が切れるまで受け取り続ける。
    pub fn watch(&mut self, mut see: impl FnMut(Glance)) -> Result<()> {
        const DAY: Duration = Duration::from_secs(24 * 60 * 60);
        self.tell(&Request::Watch, Duration::from_secs(1))?;
        loop {
            see(read(&mut self.until(DAY))?);
        }
    }

    fn until(&mut self, timeout: Duration) -> Timed<'_> {
        Timed {
            client: self,
            until: Instant::now() + timeout,
        }
    }

    fn send<T: DeserializeOwned>(&mut self, request: &Request, timeout: Duration) -> Result<T> {
        let mut stream = self.until(timeout);
        stream.write_all(&encode(request)?)?;
        read(&mut stream)
    }
}

fn open(name: &HSTRING, rights: u32) -> Result<OwnedHandle> {
    let give_up = Instant::now() + Duration::from_millis(50);
    loop {
        let opened = unsafe {
            CreateFileW(
                name,
                rights,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                // 相手がこのアプリの権限を借りられないようにする
                FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                None,
            )
        };
        match opened {
            Ok(handle) => return Ok(owned(handle)),
            Err(error)
                if error.code() == ERROR_PIPE_BUSY.to_hresult() && Instant::now() < give_up =>
            {
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn server_process(pipe: &OwnedHandle) -> Result<u32> {
    let mut id = 0;
    unsafe { GetNamedPipeServerProcessId(raw(pipe), &mut id)? };
    Ok(id)
}

/// 付いている整合性レベルの印。なければ`None`。
fn label(pipe: &OwnedHandle) -> Result<Option<u32>> {
    let mut list: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            raw(pipe),
            SE_KERNEL_OBJECT,
            LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            Some(&mut list),
            Some(&mut descriptor),
        )
        .ok()?;
        let mut found = None;
        if !list.is_null() {
            for index in 0..u32::from((*list).AceCount) {
                let mut entry = std::ptr::null_mut();
                if GetAce(list, index, &mut entry).is_err() {
                    continue;
                }
                let entry = entry.cast::<SYSTEM_MANDATORY_LABEL_ACE>();
                if u32::from((*entry).Header.AceType) == SYSTEM_MANDATORY_LABEL_ACE_TYPE {
                    found = Some(level(PSID((&raw mut (*entry).SidStart).cast())));
                }
            }
        }
        LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(found)
    }
}

fn owner(pipe: &OwnedHandle) -> Result<String> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        GetSecurityInfo(
            raw(pipe),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            Some(&mut descriptor),
        )
        .ok()?;
        let text = sid_text(sid);
        LocalFree(Some(HLOCAL(descriptor.0)));
        text
    }
}

struct Timed<'a> {
    client: &'a Client,
    until: Instant,
}

impl Timed<'_> {
    /// 読み書きを始め、終わるか時間が切れるまで待つ。
    fn run(
        &self,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> Result<usize> {
        let pipe = raw(&self.client.pipe);
        let mut overlapped = OVERLAPPED {
            hEvent: raw(&self.client.event),
            ..Default::default()
        };
        let mut length = 0;
        if let Err(error) = start(pipe, &mut overlapped) {
            if error.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(error.into());
            }
            let left = self.until.saturating_duration_since(Instant::now());
            let waited =
                unsafe { WaitForSingleObject(raw(&self.client.event), left.as_millis() as u32) };
            if waited != WAIT_OBJECT_0 {
                unsafe {
                    let _ = CancelIoEx(pipe, Some(&overlapped));
                    // 取り消しが済むまで、バッファーを手放さない
                    let _ = GetOverlappedResult(pipe, &overlapped, &mut length, true);
                }
                return Err(ErrorKind::TimedOut.into());
            }
        }
        unsafe { GetOverlappedResult(pipe, &overlapped, &mut length, true)? };
        Ok(length as usize)
    }
}

impl Read for Timed<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        self.run(|pipe, overlapped| unsafe { ReadFile(pipe, Some(buffer), None, Some(overlapped)) })
    }
}

impl Write for Timed<'_> {
    fn write(&mut self, buffer: &[u8]) -> Result<usize> {
        self.run(|pipe, overlapped| unsafe {
            WriteFile(pipe, Some(buffer), None, Some(overlapped))
        })
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod low;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::write;

    /// パイプの名前は1つなので、待ち受けを使うテストは1つずつ動かす。
    pub fn alone() -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let guard = ONE.lock().unwrap_or_else(|error| error.into_inner());
        // 利用者が使っている変換プロセスと、つながらないようにする
        unsafe { std::env::set_var(TEST_NAME, format!("ipc-{}", std::process::id())) };
        guard
    }

    #[test]
    fn talks_times_out_and_refuses_a_second_server() {
        let _only = alone();
        // テストは普通の権限で動かす
        assert!(may_start_server());
        assert!(!is_system());
        assert!(Client::connect().is_err());
        let mut listener = Listener::new(For::Normal).unwrap();
        assert!(Listener::new(For::Normal).is_err());

        let server = std::thread::spawn(move || {
            let mut pipe = listener.accept().unwrap();
            let request: Request = read(&mut pipe).unwrap();
            assert!(is_trusted(&pipe));
            let reply = Reply {
                consumed: request == Request::Press("a".into()),
                commit: "長い返事".repeat(20_000),
                ..Default::default()
            };
            write(&mut pipe, &reply).unwrap();
            // 2つ目の依頼には答えず、相手が切るのを待つ
            let _: Request = read(&mut pipe).unwrap();
            assert!(read::<Request>(&mut pipe).is_err());
        });
        let mut client = Client::connect().unwrap();
        let long = Duration::from_secs(5);
        let reply = client.request(&Request::Press("a".into()), long).unwrap();
        assert!(reply.consumed);
        assert_eq!(reply.commit.chars().count(), 80_000);

        let started = Instant::now();
        let error = client.request(&Request::Discard, Duration::from_millis(100));
        assert_eq!(error.unwrap_err().kind(), ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(client);
        server.join().unwrap();
    }
}

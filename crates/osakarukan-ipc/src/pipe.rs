//! 名前付きパイプ。同じ利用者の、同じサインインの中だけでつながる。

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
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, OWNER_SECURITY_INFORMATION,
    PSECURITY_DESCRIPTOR, PSID, RevertToSelf, SECURITY_ATTRIBUTES, TOKEN_INFORMATION_CLASS,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenIntegrityLevel,
    TokenIsAppContainer, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_CREATE_PIPE_INSTANCE, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_READ, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeServerProcessId, ImpersonateNamedPipeClient,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES,
    PIPE_WAIT,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::SystemServices::SECURITY_MANDATORY_MEDIUM_RID;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, GetCurrentProcessId, GetCurrentThread, OpenProcessToken,
    OpenThreadToken, WaitForSingleObject,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

use crate::{Answer, Manage, Reply, Request, encode, read};

const BUFFER: u32 = 64 * 1024;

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
    matches!(
        (is_set(TokenElevation), is_set(TokenIsAppContainer)),
        (Ok(false), Ok(false))
    )
}

/// つなぐ側に必要な権利。新しく待ち受ける権利は除く。
fn access() -> u32 {
    (FILE_GENERIC_READ | FILE_GENERIC_WRITE).0 & !FILE_CREATE_PIPE_INSTANCE.0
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
    let is_sandboxed = {
        let mut value = [0; 4];
        read_token(&token, TokenIsAppContainer, &mut value).map(|()| value != [0; 4])
    };
    matches!(is_sandboxed, Ok(false))
        && integrity(&token).is_ok_and(|level| level >= SECURITY_MANDATORY_MEDIUM_RID as u32)
}

/// 整合性レベル。ブラウザーの描画プロセスなど、権限を絞ったプロセスは低い。
fn integrity(token: &OwnedHandle) -> Result<u32> {
    let mut buffer = [0_u64; 16];
    let bytes = unsafe { std::slice::from_raw_parts_mut(buffer.as_mut_ptr().cast(), 128) };
    read_token(token, TokenIntegrityLevel, bytes)?;
    unsafe {
        let sid = (*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()).Label.Sid;
        let last = u32::from(*GetSidSubAuthorityCount(sid)) - 1;
        Ok(*GetSidSubAuthority(sid, last))
    }
}

fn pipe_name(user: &str) -> Result<HSTRING> {
    let mut session = 0;
    unsafe { ProcessIdToSessionId(GetCurrentProcessId(), &mut session)? };
    // テストが、利用者の使っている変換プロセスにつながらないようにする
    let test = std::env::var(TEST_NAME).map_or(String::new(), |name| format!("-{name}"));
    Ok(format!(r"\\.\pipe\osakarukan-{session}-{user}{test}").into())
}

/// 変換プロセスの側。
pub struct Listener {
    name: HSTRING,
    user: String,
    next: OwnedHandle,
}

impl Listener {
    /// 待ち受けを始める。変換プロセスがすでに動いていればエラー。
    pub fn new() -> Result<Self> {
        let user = current_user()?;
        let name = pipe_name(&user)?;
        let next = create(&name, &user, true)?;
        Ok(Self { name, user, next })
    }

    /// DLLからの接続を1つ待つ。
    pub fn accept(&mut self) -> Result<File> {
        if let Err(error) = unsafe { ConnectNamedPipe(raw(&self.next), None) }
            && error.code() != ERROR_PIPE_CONNECTED.to_hresult()
        {
            // つないですぐ切れた相手。次を待てるように作り直す
            self.next = create(&self.name, &self.user, false)?;
            return Err(error.into());
        }
        let next = create(&self.name, &self.user, false)?;
        Ok(File::from(std::mem::replace(&mut self.next, next)))
    }
}

fn create(name: &HSTRING, user: &str, first: bool) -> Result<OwnedHandle> {
    // 所有者と、接続できる人を、この利用者だけにする。
    // 権限を絞ったアプリ（AC、低い整合性レベル）には読み書きだけを許し、
    // 同じ名前で待ち受けて変換プロセスになりすますことは許さない
    let rule = format!(
        "O:{user}D:P(A;;GA;;;{user})(A;;{:#x};;;AC)S:(ML;;NW;;;LW)",
        access()
    );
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
    /// 動いている変換プロセスにつなぐ。
    pub fn connect() -> Result<Self> {
        let user = current_user()?;
        let name = pipe_name(&user)?;
        let give_up = Instant::now() + Duration::from_millis(50);
        let pipe = loop {
            let opened = unsafe {
                CreateFileW(
                    &name,
                    access(),
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    // 相手がこのアプリの権限を借りられないようにする
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            match opened {
                Ok(handle) => break owned(handle),
                Err(error)
                    if error.code() == ERROR_PIPE_BUSY.to_hresult() && Instant::now() < give_up =>
                {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(error.into()),
            }
        };
        // ほかの利用者が同じ名前で待ち受けていたら、入力した文字を送らない
        if owner(&pipe)? != user {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let event = owned(unsafe { CreateEventW(None, true, false, PCWSTR::null())? });
        Ok(Self { pipe, event })
    }

    /// 変換プロセスの番号。止めるときに使う。
    pub fn server_process(&self) -> Result<u32> {
        let mut id = 0;
        unsafe { GetNamedPipeServerProcessId(raw(&self.pipe), &mut id)? };
        Ok(id)
    }

    /// 依頼を送り、返事を待つ。エラーになった後は、つなぎ直す必要がある。
    pub fn request(&mut self, request: &Request, timeout: Duration) -> Result<Reply> {
        self.send(request, timeout)
    }

    /// 設定画面からの依頼を送る。
    pub fn manage(&mut self, request: Manage, timeout: Duration) -> Result<Answer> {
        self.send(&Request::Manage(request), timeout)
    }

    fn send<T: DeserializeOwned>(&mut self, request: &Request, timeout: Duration) -> Result<T> {
        let mut stream = Timed {
            client: self,
            until: Instant::now() + timeout,
        };
        stream.write_all(&encode(request)?)?;
        read(&mut stream)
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
mod tests {
    use super::*;
    use crate::write;

    /// パイプの名前は1つなので、待ち受けを使う確認は1つのテストにまとめる。
    #[test]
    fn talks_times_out_and_refuses_a_second_server() {
        // 利用者が使っている変換プロセスと、つながらないようにする
        unsafe { std::env::set_var(TEST_NAME, format!("ipc-{}", std::process::id())) };
        // テストは普通の権限で動かす
        assert!(may_start_server());
        assert!(Client::connect().is_err());
        let mut listener = Listener::new().unwrap();
        assert!(Listener::new().is_err());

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

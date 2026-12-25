//! 同じ利用者の、整合性レベルだけが低いプロセスからの、なりすましを確かめる。

use std::os::windows::ffi::OsStrExt;

use windows::Win32::Foundation::{WAIT_TIMEOUT, WIN32_ERROR};
use windows::Win32::Security::Authorization::ConvertStringSidToSidW;
use windows::Win32::Security::{
    DuplicateTokenEx, SID_AND_ATTRIBUTES, SecurityImpersonation, SetTokenInformation,
    TOKEN_ALL_ACCESS, TokenPrimary,
};
use windows::Win32::System::Pipes::WaitNamedPipeW;
use windows::Win32::System::SystemServices::{SE_GROUP_INTEGRITY, SECURITY_MANDATORY_LOW_RID};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, CreateProcessAsUserW, GetExitCodeProcess, PROCESS_INFORMATION, STARTUPINFOW,
    TerminateProcess,
};
use windows::core::w;

use super::*;

/// 子プロセスに、することを伝える環境変数。
const ROLE: &str = "OSAKARUKAN_TEST_ROLE";
const MADE: u32 = 40;
const REFUSED: u32 = 41;

struct Child(OwnedHandle);

impl Child {
    /// このテストのプログラムを、低い整合性レベルで動かす。
    fn start(role: &str) -> Self {
        unsafe {
            std::env::set_var(ROLE, role);
            let mut token = HANDLE::default();
            OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut token).unwrap();
            let token = owned(token);
            let mut low = HANDLE::default();
            DuplicateTokenEx(
                raw(&token),
                TOKEN_ALL_ACCESS,
                None,
                SecurityImpersonation,
                TokenPrimary,
                &mut low,
            )
            .unwrap();
            let low = owned(low);
            let mut sid = PSID::default();
            ConvertStringSidToSidW(w!("S-1-16-4096"), &mut sid).unwrap();
            let label = TOKEN_MANDATORY_LABEL {
                Label: SID_AND_ATTRIBUTES {
                    Sid: sid,
                    Attributes: SE_GROUP_INTEGRITY as u32,
                },
            };
            SetTokenInformation(
                raw(&low),
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size_of_val(&label) as u32,
            )
            .unwrap();
            LocalFree(Some(HLOCAL(sid.0)));

            let program = std::env::current_exe().unwrap();
            let mut command: Vec<u16> = "test --ignored --exact pipe::low::inside_a_low_process"
                .encode_utf16()
                .chain([0])
                .collect();
            let program: Vec<u16> = program.as_os_str().encode_wide().chain([0]).collect();
            let startup = STARTUPINFOW {
                cb: size_of::<STARTUPINFOW>() as u32,
                ..Default::default()
            };
            let mut process = PROCESS_INFORMATION::default();
            CreateProcessAsUserW(
                Some(raw(&low)),
                PCWSTR(program.as_ptr()),
                Some(PWSTR(command.as_mut_ptr())),
                None,
                None,
                false,
                CREATE_NO_WINDOW,
                None,
                PCWSTR::null(),
                &startup,
                &mut process,
            )
            .unwrap();
            drop(owned(process.hThread));
            Self(owned(process.hProcess))
        }
    }

    fn finish(&self) -> u32 {
        let mut code = 0;
        unsafe {
            assert_eq!(WaitForSingleObject(raw(&self.0), 20_000), WAIT_OBJECT_0);
            GetExitCodeProcess(raw(&self.0), &mut code).unwrap();
        }
        code
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(raw(&self.0), 0) == WAIT_TIMEOUT {
                let _ = TerminateProcess(raw(&self.0), 1);
                // 待ち受けが消えるまで、次の確認に進まない
                WaitForSingleObject(raw(&self.0), 5_000);
            }
        }
    }
}

/// 攻撃する側。`rule`を付けて、同じ名前で待ち受けようとする。
fn imitate(name: &HSTRING, rule: &str) -> Result<OwnedHandle> {
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            &HSTRING::from(rule),
            SDDL_REVISION_1,
            &mut descriptor,
            None,
        )?;
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: false.into(),
        };
        let handle = CreateNamedPipeW(
            name,
            PIPE_ACCESS_DUPLEX,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
            PIPE_UNLIMITED_INSTANCES,
            BUFFER,
            BUFFER,
            0,
            Some(&attributes),
        );
        let error = Error::last_os_error();
        LocalFree(Some(HLOCAL(descriptor.0)));
        if handle.is_invalid() {
            return Err(error);
        }
        Ok(owned(handle))
    }
}

#[test]
#[ignore = "a_low_process_cannot_pose_as_the_serverから動かす"]
fn inside_a_low_process() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.unwrap();
    let level = integrity(&owned(token)).unwrap();
    assert_eq!(level, SECURITY_MANDATORY_LOW_RID as u32);

    if role == "client" {
        // 低い権限のアプリからも、変換は使える
        let mut client = Client::connect().unwrap();
        let reply = client
            .request(&Request::Press("a".into()), Duration::from_secs(5))
            .unwrap();
        std::process::exit(if reply.consumed { MADE } else { REFUSED } as i32);
    }
    let user = current_user().unwrap();
    let open = format!("O:{user}D:P(A;;GA;;;WD)");
    let (target, rule) = match role.as_str() {
        "plain" => (For::Normal, open),
        "labelled" => (For::Normal, format!("{open}S:(ML;;NW;;;ME)")),
        "sandboxed" => (For::Sandboxed, open),
        _ => panic!("不明な役割"),
    };
    let Ok(_made) = imitate(&pipe_name(&user, target).unwrap(), &rule) else {
        std::process::exit(REFUSED as i32);
    };
    // 待っている間に、テストがつなぐ
    std::thread::sleep(Duration::from_millis(1500));
    std::process::exit(MADE as i32);
}

/// `child`が待ち受けを始めるか、終わるまで待つ。
fn wait(child: &Child, target: For) {
    let name = pipe_name(&current_user().unwrap(), target).unwrap();
    let missing = WIN32_ERROR(2).to_hresult();
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && unsafe { WaitForSingleObject(raw(&child.0), 5) } == WAIT_TIMEOUT
    {
        if unsafe { WaitNamedPipeW(&name, 1) }.as_bool()
            || windows::core::Error::from_thread().code() != missing
        {
            return;
        }
    }
}

#[test]
fn a_low_process_cannot_pose_as_the_server() {
    let _only = super::tests::alone();

    // 変換プロセスより先に待ち受けても、相手にされない
    for target in [For::Normal, For::Sandboxed] {
        // 1つの待ち受けには1回しかつなげないので、毎回始める
        let child = Child::start("plain");
        wait(&child, For::Normal);
        let error = Client::connect_as(target).err().unwrap();
        assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        assert_eq!(child.finish(), MADE);
    }
    // 普通のプロセスの印は、付けられない
    assert_eq!(Child::start("labelled").finish(), REFUSED);

    // 動いている変換プロセスと並んで待ち受けることも、できない
    let mut listener = Listener::new(For::Normal).unwrap();
    let server = std::thread::spawn(move || {
        // 下の2回の接続を受け取る
        for _ in 0..2 {
            listener.accept().unwrap();
        }
    });
    assert_eq!(Child::start("plain").finish(), REFUSED);
    assert!(Client::connect_as(For::Normal).is_ok());

    // 権限を絞ったアプリ用の名前では待ち受けられるが、相手にされない
    let child = Child::start("sandboxed");
    wait(&child, For::Sandboxed);
    let error = Client::connect_as(For::Sandboxed).err().unwrap();
    assert_eq!(error.kind(), ErrorKind::PermissionDenied);
    assert_eq!(child.finish(), MADE);
    server.join().unwrap();
}

#[test]
fn a_low_process_can_still_convert() {
    let _only = super::tests::alone();
    let mut normal = Listener::new(For::Normal).unwrap();
    let mut sandboxed = Listener::new(For::Sandboxed).unwrap();
    let child = Child::start("client");
    // 相手を確かめるためだけの接続からは、何も届かない
    let mut look = normal.accept().unwrap();
    assert!(read::<Request>(&mut look).is_err());
    let mut pipe = sandboxed.accept().unwrap();
    let request: Request = read(&mut pipe).unwrap();
    assert_eq!(request, Request::Press("a".into()));
    // 設定の操作は許さない
    assert!(!is_trusted(&pipe));
    let reply = Reply {
        consumed: true,
        ..Default::default()
    };
    crate::write(&mut pipe, &reply).unwrap();
    assert_eq!(child.finish(), MADE);
}

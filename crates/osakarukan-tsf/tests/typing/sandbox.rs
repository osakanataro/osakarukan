//! ストアアプリと同じように権限を絞ったプロセス（AppContainer）を始める。

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Security::Isolation::{CreateAppContainerProfile, DeleteAppContainerProfile};
use windows::Win32::Security::{
    FreeSid, GetTokenInformation, PSID, SECURITY_CAPABILITIES, TOKEN_QUERY, TokenIsAppContainer,
};
use windows::Win32::System::Threading::*;
use windows::core::{HSTRING, PCWSTR, PWSTR};

pub fn is_inside() -> bool {
    let (mut token, mut value, mut length) = (HANDLE::default(), 0_u32, 0);
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).unwrap();
        let value = Some((&raw mut value).cast());
        GetTokenInformation(token, TokenIsAppContainer, value, 4, &mut length).unwrap();
        let _ = CloseHandle(token);
    }
    value != 0
}

/// AppContainerを始めるのに必要な登録。テストが失敗しても消す。
struct Profile(HSTRING, PSID);

impl Profile {
    fn new() -> Self {
        let name = HSTRING::from(format!("osakarukan.test.{}", std::process::id()));
        let sid = unsafe { CreateAppContainerProfile(&name, &name, &name, None) }.unwrap();
        Self(name, sid)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        unsafe {
            FreeSid(self.1);
            let _ = DeleteAppContainerProfile(&self.0);
        }
    }
}

/// `program`を動かし、終わるのを待って終了コードを返す。`program`のフォルダーは使えるようにする。
pub fn run(program: &Path, arguments: &str, variables: &[(&str, &str)]) -> u32 {
    let folder = program.parent().unwrap();
    let granted = std::process::Command::new("icacls")
        .arg(folder)
        .args(["/grant", "*S-1-15-2-1:(OI)(CI)M", "/T", "/Q"])
        .output()
        .unwrap();
    assert!(granted.status.success());

    let mut environment: Vec<u16> = Vec::new();
    let inherited = std::env::vars_os().filter(|(name, _)| {
        !variables
            .iter()
            .any(|(other, _)| name.eq_ignore_ascii_case(other))
    });
    let added = variables
        .iter()
        .map(|(name, value)| (name.into(), value.into()));
    let mut all: Vec<_> = inherited.chain(added).collect();
    all.sort_by_key(|(name, _)| name.to_ascii_uppercase());
    for (name, value) in all {
        environment.extend(name.encode_wide().chain(['=' as u16]));
        environment.extend(value.encode_wide().chain([0]));
    }
    environment.push(0);

    let command = format!("\"{}\" {arguments}", program.display());
    let mut command: Vec<u16> = command.encode_utf16().chain([0]).collect();
    let profile = Profile::new();
    unsafe {
        let capabilities = SECURITY_CAPABILITIES {
            AppContainerSid: profile.1,
            ..Default::default()
        };
        let mut size = 0;
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut size);
        let mut buffer = vec![0_u64; size.div_ceil(8)];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
        InitializeProcThreadAttributeList(Some(list), 1, None, &mut size).unwrap();
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES as usize,
            Some((&raw const capabilities).cast::<c_void>()),
            size_of::<SECURITY_CAPABILITIES>(),
            None,
            None,
        )
        .unwrap();
        let startup = STARTUPINFOEXW {
            StartupInfo: STARTUPINFOW {
                cb: size_of::<STARTUPINFOEXW>() as u32,
                ..Default::default()
            },
            lpAttributeList: list,
        };
        let mut process = PROCESS_INFORMATION::default();
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(command.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            Some(environment.as_ptr().cast()),
            &HSTRING::from(folder),
            &startup.StartupInfo,
            &mut process,
        )
        .unwrap();
        let mut code = u32::MAX;
        if WaitForSingleObject(process.hProcess, 30_000) == WAIT_OBJECT_0 {
            GetExitCodeProcess(process.hProcess, &mut code).unwrap();
        } else {
            let _ = TerminateProcess(process.hProcess, code);
        }
        DeleteProcThreadAttributeList(list);
        let _ = CloseHandle(process.hThread);
        let _ = CloseHandle(process.hProcess);
        code
    }
}

//! 変換を行うスレッドが固まったら、変換プロセスが自分で終わり、始め直せることを、本物のモデルで確かめる。
//!
//! 環境変数`OSAKARUKAN_MODEL`と`OSAKARUKAN_DICT`を指定し、`--ignored`で動かす。

#![cfg(windows)]

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osakarukan_ipc::Request;
use osakarukan_ipc::pipe::{Client, TEST_NAME};
use windows::Win32::Foundation::{CloseHandle, FILETIME};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetThreadTimes, OpenThread, SuspendThread, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME,
};

const LONG: Duration = Duration::from_secs(60);

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 最初に始まったスレッドを止める。変換は、このスレッドで行う。
fn stop_first_thread(process: u32) {
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut first = None;
        let mut found = Thread32First(all, &mut entry);
        while found.is_ok() {
            if entry.th32OwnerProcessID == process {
                let access = THREAD_QUERY_LIMITED_INFORMATION | THREAD_SUSPEND_RESUME;
                let thread = OpenThread(access, false, entry.th32ThreadID).unwrap();
                let mut times = [FILETIME::default(); 4];
                let [begun, ended, kernel, user] = &mut times;
                GetThreadTimes(thread, begun, ended, kernel, user).unwrap();
                let begun = (begun.dwHighDateTime, begun.dwLowDateTime);
                if first.is_none_or(|(time, _)| begun < time) {
                    first = Some((begun, thread));
                }
            }
            found = Thread32Next(all, &mut entry);
        }
        let (_, thread) = first.unwrap();
        assert_eq!(SuspendThread(thread), 0);
        CloseHandle(all).unwrap();
    }
}

#[test]
#[ignore = "モデルが必要。固まったとみなすまで30秒ほど待つ"]
fn a_hung_process_ends_and_can_be_started_again() {
    unsafe { std::env::set_var(TEST_NAME, format!("hung-{}", std::process::id())) };
    let file = |name| std::env::var_os(name).expect(name);
    let data = tempfile::tempdir().unwrap();
    let start = || {
        let server = Command::new(env!("CARGO_BIN_EXE_osakarukan-server"))
            .arg("--model")
            .arg(file("OSAKARUKAN_MODEL"))
            .arg("--dict")
            .arg(file("OSAKARUKAN_DICT"))
            .arg("--data")
            .arg(data.path())
            .spawn()
            .unwrap();
        let mut server = Process(server);
        let started = Instant::now();
        let mut client = loop {
            match Client::connect() {
                Ok(client) => break client,
                Err(error) => assert!(started.elapsed() < LONG, "{error}"),
            }
            assert_eq!(server.0.try_wait().unwrap(), None);
            std::thread::sleep(Duration::from_millis(50));
        };
        let reply = client.request(&Request::Press("Zenkaku".into()), LONG);
        assert!(reply.unwrap().consumed);
        (server, client)
    };
    let (mut server, mut client) = start();
    stop_first_thread(server.0.id());
    let stopped = Instant::now();
    let limit = Duration::from_millis(1500);
    assert!(client.request(&Request::Press("a".into()), limit).is_err());
    while server.0.try_wait().unwrap().is_none() {
        assert!(stopped.elapsed() < LONG, "終わらない");
        std::thread::sleep(Duration::from_millis(100));
    }
    println!("終わるまで：{}秒", stopped.elapsed().as_secs());
    assert!(stopped.elapsed() > Duration::from_secs(20));
    start();
}

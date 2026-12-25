//! 設定画面。設定やデータには直接触れず、変換プロセスに依頼する。

#![windows_subsystem = "windows"]

#[cfg(windows)]
mod licenses;
#[cfg(windows)]
mod link;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    window::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows用のプログラムです");
}

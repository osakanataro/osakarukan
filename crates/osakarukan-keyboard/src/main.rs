//! 画面キーボード。フォーカスを奪わないウィンドウで、触れたキーをWindowsのキー入力として送る。
//!
//! `--wait`を付けると、文字を入れる欄にタッチするまで隠れている。

#![windows_subsystem = "windows"]

#[cfg(windows)]
mod board;
#[cfg(windows)]
mod keys;
#[cfg(windows)]
mod link;
#[cfg(windows)]
mod paint;
#[cfg(windows)]
mod password;
#[cfg(windows)]
mod send;
#[cfg(windows)]
mod window;

#[cfg(windows)]
fn main() -> windows::core::Result<()> {
    window::run(std::env::args().any(|arg| arg == "--wait"))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows用のプログラムです");
}

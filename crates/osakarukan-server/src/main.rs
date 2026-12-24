//! 変換を行うプロセス。アプリに読み込まれたDLLからキーを受け取り、画面に出すものを返す。
//!
//! 入力した文字は、画面にもファイルにも書かない（学習とユーザー辞書を除く）。

#![windows_subsystem = "windows"]

#[cfg(windows)]
mod manage;
#[cfg(windows)]
mod serve;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    serve::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Windows用のプログラムです");
}

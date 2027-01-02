//! タスクバーの入力の切り替えに出すアイコンを埋め込む。`register.rs`が、DLLの最初のアイコンとして登録する。

#[path = "../../icons/embed.rs"]
mod icon;

fn main() {
    icon::embed("input.ico", "cdylib");
    icon::load_from_system("cdylib");
}

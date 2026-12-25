//! 含まれる部品、モデル、辞書の作者と条件の一覧を開く。

use std::path::{Path, PathBuf};
use std::process::Command;

/// 設定画面と同じフォルダーにある一覧。
fn path_from(program: &Path) -> Option<PathBuf> {
    let path = program.with_file_name("licenses.txt");
    path.is_file().then_some(path)
}

/// 一覧をメモ帳で開く。開けなければ`false`。
pub fn open() -> bool {
    let Some(path) = std::env::current_exe().ok().and_then(|p| path_from(&p)) else {
        return false;
    };
    let Some(windows) = std::env::var_os("SystemRoot") else {
        return false;
    };
    let notepad = Path::new(&windows).join("System32").join("notepad.exe");
    Command::new(notepad).arg(path).spawn().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_beside_the_program() {
        let folder = tempfile::TempDir::new().unwrap();
        let program = folder.path().join("osakarukan-settings.exe");
        assert_eq!(path_from(&program), None);
        std::fs::write(folder.path().join("licenses.txt"), "x").unwrap();
        assert_eq!(
            path_from(&program),
            Some(folder.path().join("licenses.txt"))
        );
    }
}

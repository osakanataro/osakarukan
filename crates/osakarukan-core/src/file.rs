//! ファイルの安全な書き込み。

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Result;

/// 置き換える前に書く、同じフォルダーの別名。
pub(crate) fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.to_path_buf().into_os_string();
    name.push(".tmp");
    name.into()
}

/// 途中で止まっても元のファイルが壊れないように、別名で書いてから置き換える。
pub(crate) fn replace(path: &Path, parts: &[&[u8]]) -> Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let temporary = temporary_path(path);
    let mut file = File::create(&temporary)?;
    for part in parts {
        file.write_all(part)?;
    }
    file.sync_all()?;
    drop(file);
    fs::rename(&temporary, path)?;
    Ok(())
}

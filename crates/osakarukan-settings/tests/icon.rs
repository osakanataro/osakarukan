//! 設定画面のプログラムに、すべての大きさのアイコンが入っているか。

#![cfg(windows)]

use windows::Win32::System::LibraryLoader::{
    FindResourceW, LOAD_LIBRARY_AS_DATAFILE, LoadLibraryExW, LoadResource, LockResource,
    SizeofResource,
};
use windows::Win32::UI::WindowsAndMessaging::RT_GROUP_ICON;
use windows::core::{HSTRING, PCWSTR};

#[test]
fn has_every_size() {
    let path = HSTRING::from(env!("CARGO_BIN_EXE_osakarukan-settings"));
    let group = unsafe {
        let module = LoadLibraryExW(&path, None, LOAD_LIBRARY_AS_DATAFILE).unwrap();
        let found = FindResourceW(Some(module), PCWSTR(1 as _), RT_GROUP_ICON);
        let size = SizeofResource(Some(module), found) as usize;
        let data = LockResource(LoadResource(Some(module), found).unwrap());
        std::slice::from_raw_parts(data.cast::<u8>(), size)
    };
    let sizes: Vec<u8> = group[6..].chunks(14).map(|entry| entry[0]).collect();
    // 256は0と書く
    assert_eq!(sizes, [16, 20, 24, 32, 40, 48, 64, 0]);
}

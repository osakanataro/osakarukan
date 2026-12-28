//! PCへの登録と、その取り消し。

use windows::Win32::Foundation::{E_FAIL, ERROR_FILE_NOT_FOUND};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_InputProcessorProfiles, GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_TIP_KEYBOARD, GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT, GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED, ITfCategoryMgr, ITfInputProcessorProfileMgr,
};
use windows::core::{GUID, HSTRING, PCWSTR, Result, w};

use crate::{CLSID, PROFILE, module_path};

const NAME: &str = "osakarukan";
const JAPANESE: u16 = 0x0411;

const CATEGORIES: [GUID; 5] = [
    GUID_TFCAT_TIP_KEYBOARD,
    GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
    GUID_TFCAT_TIPCAP_IMMERSIVESUPPORT,
    GUID_TFCAT_TIPCAP_SYSTRAYSUPPORT,
    // 候補を自分で描くアプリでも使える
    GUID_TFCAT_TIPCAP_UIELEMENTENABLED,
];

fn class_key() -> String {
    format!(r"SOFTWARE\Classes\CLSID\{{{CLSID:?}}}")
}

fn set(path: &str, name: PCWSTR, value: &str) -> Result<()> {
    let mut key = HKEY::default();
    let value: Vec<u8> = value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            &HSTRING::from(path),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let result = RegSetValueExW(key, name, None, REG_SZ, Some(&value)).ok();
        let _ = RegCloseKey(key);
        result
    }
}

pub fn register() -> Result<()> {
    let path = module_path().ok_or(E_FAIL)?;
    let path = path.to_string_lossy();
    let key = class_key();
    set(&key, PCWSTR::null(), NAME)?;
    let server = format!(r"{key}\InprocServer32");
    set(&server, PCWSTR::null(), &path)?;
    set(&server, w!("ThreadingModel"), "Apartment")?;

    let wide = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    unsafe {
        let profiles: ITfInputProcessorProfileMgr =
            CoCreateInstance(&CLSID_TF_InputProcessorProfiles, None, CLSCTX_INPROC_SERVER)?;
        profiles.RegisterProfile(
            &CLSID,
            JAPANESE,
            &PROFILE,
            &wide(NAME),
            &wide(&path),
            0,
            HKL::default(),
            0,
            true,
            0,
        )?;
        let categories: ITfCategoryMgr =
            CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
        for category in &CATEGORIES {
            categories.RegisterCategory(&CLSID, category, &CLSID)?;
        }
    }
    Ok(())
}

/// 一部が登録されていなくても、残りをすべて消す。
pub fn unregister() -> Result<()> {
    unsafe {
        if let Ok(categories) =
            CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)
        {
            for category in &CATEGORIES {
                let _ = categories.UnregisterCategory(&CLSID, category, &CLSID);
            }
        }
        if let Ok(profiles) = CoCreateInstance::<_, ITfInputProcessorProfileMgr>(
            &CLSID_TF_InputProcessorProfiles,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            let _ = profiles.UnregisterProfile(&CLSID, JAPANESE, &PROFILE, 0);
        }
        // 上の2つは中身だけを消し、空のキーを残す
        let profile = delete_tree(&format!(r"SOFTWARE\Microsoft\CTF\TIP\{{{CLSID:?}}}"));
        delete_tree(&class_key()).and(profile)
    }
}

fn delete_tree(path: &str) -> Result<()> {
    match unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, &HSTRING::from(path)) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => result.ok(),
    }
}

//! 学習データを保存するときの保護。

use anyhow::Result;

/// ファイルに書く前と読んだ後に通す変換。
pub trait Protector: Send {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>>;
    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>>;
}

/// そのOSでの標準の保護。
pub fn default_protector() -> Box<dyn Protector> {
    #[cfg(windows)]
    return Box::new(Dpapi);
    // Androidではアプリ専用の領域に置き、バックアップの対象から外す
    #[cfg(not(windows))]
    return Box::new(AppPrivate);
}

/// アプリ専用の保存領域に任せ、暗号化はしない。
#[cfg(not(windows))]
pub struct AppPrivate;

#[cfg(not(windows))]
impl Protector for AppPrivate {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>> {
        Ok(plain.to_vec())
    }

    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>> {
        Ok(protected.to_vec())
    }
}

/// WindowsのDPAPI。同じPCの同じ利用者だけが復号できる。
#[cfg(windows)]
pub struct Dpapi;

#[cfg(windows)]
impl Protector for Dpapi {
    fn protect(&self, plain: &[u8]) -> Result<Vec<u8>> {
        dpapi(plain, true)
    }

    fn unprotect(&self, protected: &[u8]) -> Result<Vec<u8>> {
        dpapi(protected, false)
    }
}

#[cfg(windows)]
fn dpapi(input: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
    };

    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: 入力は呼び出しの間有効で、APIは書き換えない。出力はAPIが確保し、
    // 成功したときだけ読み、LocalFreeで解放する。
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &source,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        bytes.fill(0);
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}

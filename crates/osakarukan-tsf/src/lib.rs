//! アプリに読み込まれるテキストサービス。
//!
//! キーを変換プロセスに送り、返ってきた文字をアプリに出すだけで、変換はしない。
//! ここで落ちると入力先のアプリも落ちるので、処理を小さく保ち、パニックを外に出さない。

#![cfg(windows)]

mod attribute;
mod connection;
mod edit;
mod keys;
mod late;
mod local;
mod offer;
mod register;
mod service;
mod window;

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicPtr, Ordering};

use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, HINSTANCE, HMODULE,
    MAX_PATH, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::Win32::UI::TextServices::ITfTextInputProcessorEx;
use windows::core::{BOOL, GUID, HRESULT, IUnknown, Interface, Ref, Result, implement};

/// このテキストサービスのID。登録の内容と結び付くので変えない。
pub const CLSID: GUID = GUID::from_u128(0x4da9ee93_cda2_401e_a2b5_ffb450ac8938);
/// 日本語の入力方式としてのID。
pub const PROFILE: GUID = GUID::from_u128(0xb7d294b8_d8de_4d63_b4a7_3c77bf4c96c1);

static MODULE: AtomicPtr<c_void> = AtomicPtr::new(std::ptr::null_mut());
/// 使われているオブジェクトの数。0になるまでDLLを外させない。
static OBJECTS: AtomicIsize = AtomicIsize::new(0);

fn instance() -> HINSTANCE {
    HINSTANCE(MODULE.load(Ordering::Relaxed))
}

/// このDLLの場所。
fn module_path() -> Option<PathBuf> {
    let mut buffer = [0; MAX_PATH as usize * 4];
    let length = unsafe { GetModuleFileNameW(Some(HMODULE(instance().0)), &mut buffer) } as usize;
    (1..buffer.len())
        .contains(&length)
        .then(|| String::from_utf16_lossy(&buffer[..length]).into())
}

/// DLLを使っている間、数えておく。
struct Alive;

impl Alive {
    fn new() -> Self {
        OBJECTS.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        OBJECTS.fetch_sub(1, Ordering::Relaxed);
    }
}

/// パニックをエラーに変える。アプリを巻き込んで落とさないため。
///
/// アプリが成功と答えながら何も渡さなかったときの、番号が「成功」のエラーも、失敗と伝わるようにする。
fn guard<T>(run: impl FnOnce() -> Result<T>) -> Result<T> {
    let result = catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| Err(E_FAIL.into()));
    result.map_err(|error| match error.code() {
        code if code.is_ok() => E_FAIL.into(),
        _ => error,
    })
}

fn code(result: Result<()>) -> HRESULT {
    result.map_or_else(|error| error.code(), |()| S_OK)
}

#[implement(IClassFactory)]
struct Factory(Alive);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        id: *const GUID,
        object: *mut *mut c_void,
    ) -> Result<()> {
        guard(|| {
            if object.is_null() {
                return Err(E_POINTER.into());
            }
            unsafe { *object = std::ptr::null_mut() };
            if outer.is_some() {
                return Err(CLASS_E_NOAGGREGATION.into());
            }
            let service: ITfTextInputProcessorEx = service::TextService::new().into();
            unsafe { service.query(id, object).ok() }
        })
    }

    fn LockServer(&self, lock: BOOL) -> Result<()> {
        OBJECTS.fetch_add(if lock.as_bool() { 1 } else { -1 }, Ordering::Relaxed);
        Ok(())
    }
}

#[unsafe(no_mangle)]
extern "system" fn DllMain(module: HINSTANCE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        MODULE.store(module.0, Ordering::Relaxed);
        let _ = unsafe { DisableThreadLibraryCalls(HMODULE(module.0)) };
    }
    true.into()
}

/// # Safety
/// COMの決まりどおりに、有効なポインターを渡すこと。
#[unsafe(no_mangle)]
unsafe extern "system" fn DllGetClassObject(
    class: *const GUID,
    id: *const GUID,
    object: *mut *mut c_void,
) -> HRESULT {
    code(guard(|| {
        if object.is_null() || class.is_null() || id.is_null() {
            return Err(E_POINTER.into());
        }
        unsafe {
            *object = std::ptr::null_mut();
            if *class != CLSID {
                return Err(CLASS_E_CLASSNOTAVAILABLE.into());
            }
            let factory: IClassFactory = Factory(Alive::new()).into();
            factory.query(id, object).ok()
        }
    }))
}

#[unsafe(no_mangle)]
extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECTS.load(Ordering::Relaxed) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

/// PCに登録する。`regsvr32`から、管理者の権限で呼ばれる。
#[unsafe(no_mangle)]
extern "system" fn DllRegisterServer() -> HRESULT {
    code(guard(|| {
        register::register().inspect_err(|_| {
            // 途中で失敗したら、半端な登録を残さない
            let _ = register::unregister();
        })
    }))
}

/// 登録を消す。
#[unsafe(no_mangle)]
extern "system" fn DllUnregisterServer() -> HRESULT {
    code(guard(register::unregister))
}

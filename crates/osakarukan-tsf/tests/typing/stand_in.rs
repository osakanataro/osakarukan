//! `ITfThreadMgr`の代役。
//!
//! Windowsは、PCに登録されて有効になったテキストサービスにしか、キーを受け取る登録
//! （`AdviseKeyEventSink`）を許さない。登録せずに試すため、その呼び出しだけをここで受け止め、
//! ほかは本物に渡す。キーはテストが直接送る。

use windows::Win32::Foundation::{E_NOTIMPL, HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::IEnumGUID;
use windows::Win32::UI::TextServices::*;
use windows::core::{BOOL, BSTR, GUID, IUnknown, Interface, PCWSTR, Ref, Result, implement};

pub struct Real(ITfThreadMgr);
// SAFETY: このテストはTSFを1つのスレッドだけで使う
unsafe impl Send for Real {}
unsafe impl Sync for Real {}

#[implement(
    ITfThreadMgr,
    ITfKeystrokeMgr,
    ITfSource,
    ITfCompartmentMgr,
    ITfUIElementMgr,
    Agile = false
)]
pub struct StandIn(Real);

impl StandIn {
    pub fn of(real: &ITfThreadMgr) -> ITfThreadMgr {
        Self(Real(real.clone())).into()
    }
}

impl StandIn {
    fn real<T: Interface>(&self) -> Result<T> {
        self.0.0.cast()
    }
}

impl ITfSource_Impl for StandIn_Impl {
    fn AdviseSink(&self, id: *const GUID, sink: Ref<IUnknown>) -> Result<u32> {
        unsafe { self.real::<ITfSource>()?.AdviseSink(id, sink.ok()?) }
    }
    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        unsafe { self.real::<ITfSource>()?.UnadviseSink(cookie) }
    }
}

impl ITfUIElementMgr_Impl for StandIn_Impl {
    fn BeginUIElement(
        &self,
        element: Ref<ITfUIElement>,
        show: *mut BOOL,
        id: *mut u32,
    ) -> Result<()> {
        let real = self.real::<ITfUIElementMgr>()?;
        unsafe { real.BeginUIElement(element.ok()?, show, id) }
    }
    fn UpdateUIElement(&self, id: u32) -> Result<()> {
        unsafe { self.real::<ITfUIElementMgr>()?.UpdateUIElement(id) }
    }
    fn EndUIElement(&self, id: u32) -> Result<()> {
        unsafe { self.real::<ITfUIElementMgr>()?.EndUIElement(id) }
    }
    fn GetUIElement(&self, id: u32) -> Result<ITfUIElement> {
        unsafe { self.real::<ITfUIElementMgr>()?.GetUIElement(id) }
    }
    fn EnumUIElements(&self) -> Result<IEnumTfUIElements> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfCompartmentMgr_Impl for StandIn_Impl {
    fn GetCompartment(&self, id: *const GUID) -> Result<ITfCompartment> {
        unsafe { self.real::<ITfCompartmentMgr>()?.GetCompartment(id) }
    }
    fn ClearCompartment(&self, _: u32, _: *const GUID) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn EnumCompartments(&self) -> Result<IEnumGUID> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfThreadMgr_Impl for StandIn_Impl {
    fn Activate(&self) -> Result<u32> {
        Err(E_NOTIMPL.into())
    }
    fn Deactivate(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn CreateDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        Err(E_NOTIMPL.into())
    }
    fn EnumDocumentMgrs(&self) -> Result<IEnumTfDocumentMgrs> {
        Err(E_NOTIMPL.into())
    }
    fn GetFocus(&self) -> Result<ITfDocumentMgr> {
        unsafe { self.0.0.GetFocus() }
    }
    fn SetFocus(&self, _: Ref<ITfDocumentMgr>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn AssociateFocus(&self, _: HWND, _: Ref<ITfDocumentMgr>) -> Result<ITfDocumentMgr> {
        Err(E_NOTIMPL.into())
    }
    fn IsThreadFocus(&self) -> Result<BOOL> {
        unsafe { self.0.0.IsThreadFocus() }
    }
    fn GetFunctionProvider(&self, _: *const GUID) -> Result<ITfFunctionProvider> {
        Err(E_NOTIMPL.into())
    }
    fn EnumFunctionProviders(&self) -> Result<IEnumTfFunctionProviders> {
        Err(E_NOTIMPL.into())
    }
    fn GetGlobalCompartment(&self) -> Result<ITfCompartmentMgr> {
        unsafe { self.0.0.GetGlobalCompartment() }
    }
}

impl ITfKeystrokeMgr_Impl for StandIn_Impl {
    fn AdviseKeyEventSink(&self, _: u32, sink: Ref<ITfKeyEventSink>, _: BOOL) -> Result<()> {
        sink.ok().map(|_| ())
    }
    fn UnadviseKeyEventSink(&self, _: u32) -> Result<()> {
        Ok(())
    }
    fn GetForeground(&self) -> Result<GUID> {
        Err(E_NOTIMPL.into())
    }
    fn TestKeyDown(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn TestKeyUp(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn KeyDown(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn KeyUp(&self, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn GetPreservedKey(&self, _: Ref<ITfContext>, _: *const TF_PRESERVEDKEY) -> Result<GUID> {
        Err(E_NOTIMPL.into())
    }
    fn IsPreservedKey(&self, _: *const GUID, _: *const TF_PRESERVEDKEY) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
    fn PreserveKey(
        &self,
        _: u32,
        _: *const GUID,
        _: *const TF_PRESERVEDKEY,
        _: &PCWSTR,
        _: u32,
    ) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn UnpreserveKey(&self, _: *const GUID, _: *const TF_PRESERVEDKEY) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn SetPreservedKeyDescription(&self, _: *const GUID, _: &PCWSTR, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetPreservedKeyDescription(&self, _: *const GUID) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn SimulatePreservedKey(&self, _: Ref<ITfContext>, _: *const GUID) -> Result<BOOL> {
        Err(E_NOTIMPL.into())
    }
}

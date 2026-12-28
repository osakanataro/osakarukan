//! 種類を名乗る入力欄。ブラウザーのように、シークレットウィンドウやパスワードの欄だと知らせる。
//!
//! TSFが用意する入力欄は種類を知らせないので、その問い合わせだけに答え、ほかは本物に渡す。

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;

use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, HWND, POINT, RECT};
use windows::Win32::System::Com::{CoTaskMemAlloc, IDataObject, IEnumGUID};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_UNKNOWN};
use windows::Win32::UI::TextServices::*;
use windows::core::{
    BOOL, BSTR, GUID, HRESULT, IUnknown, Interface, OutRef, PCWSTR, Ref, Result, implement,
};

/// 名乗る種類。空なら知らせない。
pub type Scopes = Rc<RefCell<Vec<InputScope>>>;

thread_local! {
    static FAIL: Cell<u32> = const { Cell::new(0) };
    static REFUSE: Cell<bool> = const { Cell::new(false) };
}

/// 成功と答えながら、未確定の文字を作らせないようにする。
pub fn refuse(is_refusing: bool) {
    REFUSE.set(is_refusing);
}

/// これから`count`回目にカーソルを動かすとき、1回だけ断る。
pub fn fail_at(count: u32) {
    FAIL.set(count);
}

type Held = (ITfContext, u32, ITfEditSession);

thread_local! {
    static HELD: RefCell<Option<Vec<Held>>> = const { RefCell::new(None) };
}

/// これから、書き換えをすぐには許さず、後回しにする。
pub fn hold() {
    HELD.set(Some(Vec::new()));
}

/// 後回しにした書き換えを行う。
pub fn release() {
    for (context, client, session) in HELD.take().unwrap_or_default() {
        let flags = TF_ES_SYNC | TF_ES_READWRITE;
        // 終わった入力への書き換えは、失敗してよい
        let _ = unsafe { context.RequestEditSession(client, &session, flags) };
    }
}

thread_local! {
    static PLACE: Cell<Option<RECT>> = const {
        Cell::new(Some(RECT {
            left: 100,
            top: 100,
            right: 110,
            bottom: 120,
        }))
    };
}

/// 文字の位置。`None`なら、文字の配置がまだ決まっていないと答える。
pub fn place(place: Option<RECT>) {
    PLACE.set(place);
}

#[implement(ITfContextView, Agile = false)]
struct View;

impl ITfContextView_Impl for View_Impl {
    fn GetRangeFromPoint(&self, _: u32, _: *const POINT, _: u32) -> Result<ITfRange> {
        Err(E_NOTIMPL.into())
    }
    fn GetTextExt(
        &self,
        _: u32,
        _: Ref<ITfRange>,
        place: *mut RECT,
        is_clipped: *mut BOOL,
    ) -> Result<()> {
        let found = PLACE.get().ok_or(TS_E_NOLAYOUT)?;
        unsafe {
            *place = found;
            *is_clipped = false.into();
        }
        Ok(())
    }
    fn GetScreenExt(&self) -> Result<RECT> {
        Err(E_NOTIMPL.into())
    }
    fn GetWnd(&self) -> Result<HWND> {
        Err(E_NOTIMPL.into())
    }
}

pub struct Inner {
    real: ITfContext,
    scopes: Scopes,
}
// SAFETY: このテストはTSFを1つのスレッドだけで使う
unsafe impl Send for Inner {}
unsafe impl Sync for Inner {}

#[implement(
    ITfContext,
    ITfCompartmentMgr,
    ITfContextComposition,
    ITfInsertAtSelection,
    ITfSource,
    Agile = false
)]
pub struct Field(Inner);

impl Field {
    pub fn of(real: &ITfContext, scopes: &Scopes) -> ITfContext {
        Self(Inner {
            real: real.clone(),
            scopes: scopes.clone(),
        })
        .into()
    }

    fn real<T: Interface>(&self) -> Result<T> {
        self.0.real.cast()
    }
}

impl ITfContext_Impl for Field_Impl {
    fn RequestEditSession(
        &self,
        client: u32,
        session: Ref<ITfEditSession>,
        flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    ) -> Result<HRESULT> {
        let session = session.ok()?;
        let is_write = flags & TF_ES_READWRITE == TF_ES_READWRITE;
        if is_write && HELD.with_borrow(Option::is_some) {
            if flags & TF_ES_SYNC == TF_ES_SYNC {
                return Ok(TF_E_SYNCHRONOUS);
            }
            let held = (self.0.real.clone(), client, session.clone());
            HELD.with_borrow_mut(|list| list.get_or_insert_default().push(held));
            return Ok(TF_S_ASYNC);
        }
        unsafe { self.0.real.RequestEditSession(client, session, flags) }
    }
    fn InWriteSession(&self, client: u32) -> Result<BOOL> {
        unsafe { self.0.real.InWriteSession(client) }
    }
    fn GetSelection(
        &self,
        cookie: u32,
        index: u32,
        count: u32,
        selection: *mut TF_SELECTION,
        fetched: *mut u32,
    ) -> Result<()> {
        unsafe {
            let selection = std::slice::from_raw_parts_mut(selection, count as usize);
            self.0.real.GetSelection(cookie, index, selection, fetched)
        }
    }
    fn SetSelection(&self, cookie: u32, count: u32, selection: *const TF_SELECTION) -> Result<()> {
        let left = FAIL.get();
        FAIL.set(left.saturating_sub(1));
        if left == 1 {
            return Err(E_FAIL.into());
        }
        unsafe {
            let selection = std::slice::from_raw_parts(selection, count as usize);
            self.0.real.SetSelection(cookie, selection)
        }
    }
    fn GetStart(&self, cookie: u32) -> Result<ITfRange> {
        unsafe { self.0.real.GetStart(cookie) }
    }
    fn GetEnd(&self, cookie: u32) -> Result<ITfRange> {
        unsafe { self.0.real.GetEnd(cookie) }
    }
    fn GetActiveView(&self) -> Result<ITfContextView> {
        Ok(View.into())
    }
    fn EnumViews(&self) -> Result<IEnumTfContextViews> {
        Err(E_NOTIMPL.into())
    }
    fn GetStatus(&self) -> Result<TS_STATUS> {
        unsafe { self.0.real.GetStatus() }
    }
    fn GetProperty(&self, id: *const GUID) -> Result<ITfProperty> {
        unsafe { self.0.real.GetProperty(id) }
    }
    fn GetAppProperty(&self, id: *const GUID) -> Result<ITfReadOnlyProperty> {
        let scopes = self.0.scopes.borrow().clone();
        if scopes.is_empty() || unsafe { *id } != GUID_PROP_INPUTSCOPE {
            return Err(E_FAIL.into());
        }
        Ok(Answer(scopes).into())
    }
    fn TrackProperties(
        &self,
        _: *const *const GUID,
        _: u32,
        _: *const *const GUID,
        _: u32,
    ) -> Result<ITfReadOnlyProperty> {
        Err(E_NOTIMPL.into())
    }
    fn EnumProperties(&self) -> Result<IEnumTfProperties> {
        Err(E_NOTIMPL.into())
    }
    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        unsafe { self.0.real.GetDocumentMgr() }
    }
    fn CreateRangeBackup(&self, _: u32, _: Ref<ITfRange>) -> Result<ITfRangeBackup> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfSource_Impl for Field_Impl {
    fn AdviseSink(&self, id: *const GUID, sink: Ref<IUnknown>) -> Result<u32> {
        unsafe { self.real::<ITfSource>()?.AdviseSink(id, sink.ok()?) }
    }
    fn UnadviseSink(&self, cookie: u32) -> Result<()> {
        unsafe { self.real::<ITfSource>()?.UnadviseSink(cookie) }
    }
}

impl ITfCompartmentMgr_Impl for Field_Impl {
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

impl ITfContextComposition_Impl for Field_Impl {
    fn StartComposition(
        &self,
        cookie: u32,
        range: Ref<ITfRange>,
        sink: Ref<ITfCompositionSink>,
    ) -> Result<ITfComposition> {
        if REFUSE.get() {
            return Err(windows::core::Error::empty());
        }
        let real = self.real::<ITfContextComposition>()?;
        unsafe { real.StartComposition(cookie, range.ok()?, sink.ok()?) }
    }
    fn EnumCompositions(&self) -> Result<IEnumITfCompositionView> {
        Err(E_NOTIMPL.into())
    }
    fn FindComposition(&self, _: u32, _: Ref<ITfRange>) -> Result<IEnumITfCompositionView> {
        Err(E_NOTIMPL.into())
    }
    fn TakeOwnership(
        &self,
        _: u32,
        _: Ref<ITfCompositionView>,
        _: Ref<ITfCompositionSink>,
    ) -> Result<ITfComposition> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfInsertAtSelection_Impl for Field_Impl {
    fn InsertTextAtSelection(
        &self,
        cookie: u32,
        flags: INSERT_TEXT_AT_SELECTION_FLAGS,
        text: &PCWSTR,
        length: i32,
    ) -> Result<ITfRange> {
        unsafe {
            let text = if text.is_null() {
                &[]
            } else {
                std::slice::from_raw_parts(text.0, length as usize)
            };
            self.real::<ITfInsertAtSelection>()?
                .InsertTextAtSelection(cookie, flags, text)
        }
    }
    fn InsertEmbeddedAtSelection(&self, _: u32, _: u32, _: Ref<IDataObject>) -> Result<ITfRange> {
        Err(E_NOTIMPL.into())
    }
}

/// 種類の問い合わせへの答え。
#[implement(ITfReadOnlyProperty, ITfInputScope, Agile = false)]
struct Answer(Vec<InputScope>);

impl ITfReadOnlyProperty_Impl for Answer_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(GUID_PROP_INPUTSCOPE)
    }
    fn EnumRanges(&self, _: u32, _: OutRef<IEnumTfRanges>, _: Ref<ITfRange>) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetValue(&self, _: u32, _: Ref<ITfRange>) -> Result<VARIANT> {
        let scope: IUnknown = Answer(self.0.clone()).into();
        Ok(VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VT_UNKNOWN,
                    Anonymous: VARIANT_0_0_0 {
                        punkVal: ManuallyDrop::new(Some(scope)),
                    },
                    ..Default::default()
                }),
            },
        })
    }
    fn GetContext(&self) -> Result<ITfContext> {
        Err(E_NOTIMPL.into())
    }
}

impl ITfInputScope_Impl for Answer_Impl {
    fn GetInputScopes(&self, scopes: *mut *mut InputScope, count: *mut u32) -> Result<()> {
        unsafe {
            // 受け取った側が解放する
            let list: *mut InputScope = CoTaskMemAlloc(size_of_val(self.0.as_slice())).cast();
            list.copy_from_nonoverlapping(self.0.as_ptr(), self.0.len());
            *scopes = list;
            *count = self.0.len() as u32;
        }
        Ok(())
    }
    fn GetPhrase(&self, _: *mut *mut BSTR, _: *mut u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }
    fn GetRegularExpression(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetSRGS(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
    fn GetXML(&self) -> Result<BSTR> {
        Err(E_NOTIMPL.into())
    }
}

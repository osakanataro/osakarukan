//! 候補を自分で描くアプリの代役。候補の一覧の知らせを受けて、中身を読む。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use windows::Win32::UI::TextServices::{
    ITfCandidateListUIElement, ITfSource, ITfThreadMgr, ITfUIElementMgr, ITfUIElementSink,
    ITfUIElementSink_Impl,
};
use windows::core::{BOOL, Interface, Result, implement};

/// 知らせを受けたときに読んだ中身。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Told {
    Begun(Vec<String>, u32),
    Updated(Vec<String>, u32),
    Ended,
}

struct Inner {
    elements: ITfUIElementMgr,
    /// 候補のウィンドウを出してもらうか。
    wants_window: Cell<bool>,
    told: RefCell<Vec<Told>>,
    list: RefCell<Option<ITfCandidateListUIElement>>,
}

struct Shared(Rc<Inner>);
// SAFETY: このテストはTSFを1つのスレッドだけで使う
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

#[implement(ITfUIElementSink, Agile = false)]
struct Sink(Shared);

impl Sink {
    fn read(&self, id: u32) -> Result<(Vec<String>, u32)> {
        unsafe {
            let list = self.0.0.elements.GetUIElement(id)?;
            let list: ITfCandidateListUIElement = list.cast()?;
            let texts = (0..list.GetCount()?).map(|index| list.GetString(index));
            let texts = texts.map(|text| text.map(|text| String::from_utf16_lossy(&text)));
            let read = (texts.collect::<Result<_>>()?, list.GetSelection()?);
            self.0.0.list.replace(Some(list));
            Ok(read)
        }
    }
}

impl ITfUIElementSink_Impl for Sink_Impl {
    fn BeginUIElement(&self, id: u32, show: *mut BOOL) -> Result<()> {
        let (texts, selected) = self.read(id)?;
        let inner = &self.0.0;
        inner.told.borrow_mut().push(Told::Begun(texts, selected));
        unsafe { *show = inner.wants_window.get().into() };
        Ok(())
    }

    fn UpdateUIElement(&self, id: u32) -> Result<()> {
        let (texts, selected) = self.read(id)?;
        let told = Told::Updated(texts, selected);
        self.0.0.told.borrow_mut().push(told);
        Ok(())
    }

    fn EndUIElement(&self, _: u32) -> Result<()> {
        self.0.0.told.borrow_mut().push(Told::Ended);
        Ok(())
    }
}

pub struct Drawer {
    inner: Rc<Inner>,
    source: ITfSource,
    cookie: u32,
}

impl Drawer {
    pub fn new(manager: &ITfThreadMgr) -> Self {
        let inner = Rc::new(Inner {
            elements: manager.cast().unwrap(),
            wants_window: Cell::new(false),
            told: RefCell::default(),
            list: RefCell::default(),
        });
        let sink: ITfUIElementSink = Sink(Shared(inner.clone())).into();
        let source: ITfSource = manager.cast().unwrap();
        let cookie = unsafe { source.AdviseSink(&ITfUIElementSink::IID, &sink) }.unwrap();
        Self {
            inner,
            source,
            cookie,
        }
    }

    pub fn want_window(&self, wants: bool) {
        self.inner.wants_window.set(wants);
    }

    /// 前に呼んでから受けた知らせ。
    pub fn take(&self) -> Vec<Told> {
        self.inner.told.take()
    }

    pub fn list(&self) -> ITfCandidateListUIElement {
        self.inner.list.borrow().clone().unwrap()
    }
}

impl Drop for Drawer {
    fn drop(&mut self) {
        unsafe { self.source.UnadviseSink(self.cookie).unwrap() };
    }
}

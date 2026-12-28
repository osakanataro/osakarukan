//! 候補の一覧を、TSFを通してアプリにも渡す。
//!
//! 全画面のゲームなど、候補を自分で描くアプリでは、候補のウィンドウを出さない。
//! 渡すのは今のページの候補だけで、アプリの側から候補を選ぶことはできない。

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use osakarukan_ipc::Screen;
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL};
use windows::Win32::UI::TextServices::{
    ITfCandidateListUIElement, ITfCandidateListUIElement_Impl, ITfContext, ITfDocumentMgr,
    ITfThreadMgr, ITfUIElement_Impl, ITfUIElementMgr, TF_CLUIE_COUNT, TF_CLUIE_CURRENTPAGE,
    TF_CLUIE_DOCUMENTMGR, TF_CLUIE_PAGEINDEX, TF_CLUIE_SELECTION, TF_CLUIE_STRING,
};
use windows::core::{BOOL, BSTR, GUID, Interface, Result, implement};

use crate::local::Local;
use crate::window::Window;
use crate::{Alive, edit, guard};

/// 候補の一覧としてのID。
const LIST: GUID = GUID::from_u128(0xa1c35204_0156_4e5b_b3fb_d0a23d69bbb8);

const ALL: u32 = TF_CLUIE_DOCUMENTMGR
    | TF_CLUIE_COUNT
    | TF_CLUIE_SELECTION
    | TF_CLUIE_STRING
    | TF_CLUIE_PAGEINDEX
    | TF_CLUIE_CURRENTPAGE;

/// アプリに見せる中身。アプリは、知らせを受けている間に読みに来る。
struct Shared {
    window: Rc<Window>,
    screen: RefCell<Screen>,
    document: RefCell<Option<ITfDocumentMgr>>,
    /// 前に知らせたときから変わったところ。
    changed: Cell<u32>,
    /// 候補のウィンドウを出すか。アプリが決める。
    is_own: Cell<bool>,
}

/// アプリに渡している候補の一覧。
pub struct Offer {
    shared: Rc<Shared>,
    begun: RefCell<Option<(ITfUIElementMgr, u32)>>,
}

impl Offer {
    pub fn new(window: Rc<Window>) -> Self {
        Self {
            shared: Rc::new(Shared {
                window,
                screen: RefCell::default(),
                document: RefCell::default(),
                changed: Cell::new(ALL),
                is_own: Cell::new(true),
            }),
            begun: RefCell::default(),
        }
    }

    /// 候補を渡す。候補のウィンドウも出すなら`true`。
    pub fn give(&self, manager: &ITfThreadMgr, context: &ITfContext, screen: &Screen) -> bool {
        let shared = &self.shared;
        let document = unsafe { context.GetDocumentMgr() }.ok();
        let is_moved = *shared.document.borrow() != document;
        let mut changed = difference(&shared.screen.borrow(), screen);
        if is_moved {
            changed |= TF_CLUIE_DOCUMENTMGR;
        }
        shared.screen.replace(screen.clone());
        shared.document.replace(document);

        let begun = self.begun.borrow().clone();
        if let Some((elements, id)) = begun {
            if changed != 0 {
                shared.changed.set(changed);
                let _ = unsafe { elements.UpdateUIElement(id) };
            }
            return shared.is_own.get();
        }
        shared.changed.set(ALL);
        shared.is_own.set(true);
        let Ok(elements) = manager.cast::<ITfUIElementMgr>() else {
            return true;
        };
        let list: ITfCandidateListUIElement = List(Local::new(shared.clone()), Alive::new()).into();
        let (mut is_own, mut id) = (BOOL::from(true), 0);
        // 受け取ってもらえなくても、候補のウィンドウは出す
        if unsafe { elements.BeginUIElement(&list, &mut is_own, &mut id) }.is_ok() {
            shared.is_own.set(is_own.as_bool());
            self.begun.replace(Some((elements, id)));
        }
        shared.is_own.get()
    }

    /// 候補がなくなったことを知らせる。
    pub fn end(&self) {
        let begun = self.begun.borrow_mut().take();
        if let Some((elements, id)) = begun {
            let _ = unsafe { elements.EndUIElement(id) };
        }
        // アプリが一覧を持ち続けても、入力した文字を残さない
        self.shared.screen.take();
        self.shared.document.take();
    }
}

/// 選んでいる位置。選んでいないことを伝える決まりがないので、先頭とする。
/// 範囲の外の値を返すと、確かめずに使うアプリが落ちるおそれがある。
fn selection(screen: &Screen) -> u32 {
    screen.selected.unwrap_or(0) as u32
}

/// 候補の変わったところ。
fn difference(old: &Screen, new: &Screen) -> u32 {
    let texts = |screen: &Screen| -> Vec<String> {
        let items = screen.candidates.iter();
        items.map(|item| item.text.clone()).collect()
    };
    [
        (old.candidates.len() != new.candidates.len(), TF_CLUIE_COUNT),
        (selection(old) != selection(new), TF_CLUIE_SELECTION),
        (texts(old) != texts(new), TF_CLUIE_STRING),
    ]
    .into_iter()
    .filter(|(is_changed, _)| *is_changed)
    .fold(0, |all, (_, flag)| all | flag)
}

#[implement(ITfCandidateListUIElement, Agile = false)]
struct List(Local<Rc<Shared>>, Alive);

impl ITfUIElement_Impl for List_Impl {
    fn GetDescription(&self) -> Result<BSTR> {
        Ok("osakarukan 候補の一覧".into())
    }

    fn GetGUID(&self) -> Result<GUID> {
        Ok(LIST)
    }

    /// アプリが、候補のウィンドウを出すか隠すかを途中で変える。
    fn Show(&self, show: BOOL) -> Result<()> {
        guard(|| {
            let shared = &self.0;
            shared.is_own.set(show.as_bool());
            if !show.as_bool() {
                shared.window.hide();
                return Ok(());
            }
            let screen = shared.screen.borrow().clone();
            if !screen.candidates.is_empty() && shared.window.last_place().is_none() {
                // 正しい位置には、次に候補が変わったときに移る
                shared.window.show(&screen, edit::pointer());
            }
            Ok(())
        })
    }

    fn IsShown(&self) -> Result<BOOL> {
        guard(|| Ok(self.0.window.last_place().is_some().into()))
    }
}

impl ITfCandidateListUIElement_Impl for List_Impl {
    fn GetUpdatedFlags(&self) -> Result<u32> {
        guard(|| Ok(self.0.changed.get()))
    }

    fn GetDocumentMgr(&self) -> Result<ITfDocumentMgr> {
        guard(|| self.0.document.borrow().clone().ok_or(E_FAIL.into()))
    }

    fn GetCount(&self) -> Result<u32> {
        guard(|| Ok(self.0.screen.borrow().candidates.len() as u32))
    }

    fn GetSelection(&self) -> Result<u32> {
        guard(|| Ok(selection(&self.0.screen.borrow())))
    }

    fn GetString(&self, index: u32) -> Result<BSTR> {
        guard(|| {
            let screen = self.0.screen.borrow();
            let item = screen.candidates.get(index as usize).ok_or(E_INVALIDARG)?;
            Ok(item.text.as_str().into())
        })
    }

    /// ページの始まりの位置。渡すのは今のページだけなので、1ページしかない。
    fn GetPageIndex(&self, starts: *mut u32, size: u32, count: *mut u32) -> Result<()> {
        guard(|| {
            if count.is_null() {
                return Err(E_INVALIDARG.into());
            }
            unsafe { *count = 1 };
            // 数だけを尋ねるときは、置き場所を渡さない
            if !starts.is_null() && size > 0 {
                unsafe { *starts = 0 };
            }
            Ok(())
        })
    }

    fn SetPageIndex(&self, _: *const u32, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetCurrentPage(&self) -> Result<u32> {
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use osakarukan_ipc::Item;

    use super::*;

    fn screen(texts: &[&str], selected: Option<usize>) -> Screen {
        let item = |text: &&str| Item {
            text: text.to_string(),
            learned: false,
        };
        Screen {
            candidates: texts.iter().map(item).collect(),
            selected,
            ..Default::default()
        }
    }

    #[test]
    fn tells_only_what_changed() {
        let old = screen(&["漢字", "感じ"], Some(0));
        assert_eq!(difference(&old, &old), 0);
        let next = screen(&["漢字", "感じ"], Some(1));
        assert_eq!(difference(&old, &next), TF_CLUIE_SELECTION);
        let page = screen(&["幹事", "監事"], Some(0));
        assert_eq!(difference(&old, &page), TF_CLUIE_STRING);
        let less = screen(&["漢字"], None);
        assert_eq!(difference(&old, &less), TF_CLUIE_COUNT | TF_CLUIE_STRING);
    }
}

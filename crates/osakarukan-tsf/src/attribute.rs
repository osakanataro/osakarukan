//! 未確定の文字の見た目。アプリが、文字に付いた印からここに問い合わせる。

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use windows::Win32::Foundation::{E_INVALIDARG, E_NOTIMPL, S_FALSE};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfDisplayAttributeInfo,
    ITfDisplayAttributeInfo_Impl, TF_ATTR_INPUT, TF_ATTR_TARGET_CONVERTED, TF_DISPLAYATTRIBUTE,
    TF_LS_DOT, TF_LS_SOLID,
};
use windows::core::{BSTR, GUID, Result, implement};

use crate::Alive;

/// 入力中の文字と、選んでいない文節。
pub const PLAIN: GUID = GUID::from_u128(0xf6cdc89d_2fae_47b7_8359_2e9f1028be8d);
/// 選んでいる文節。
pub const FOCUSED: GUID = GUID::from_u128(0x6576c92d_5eeb_4d70_a74f_411279ab1cb5);

const ALL: [GUID; 2] = [PLAIN, FOCUSED];

pub fn find(id: GUID) -> Result<ITfDisplayAttributeInfo> {
    if ALL.contains(&id) {
        Ok(Attribute(id, Alive::new()).into())
    } else {
        Err(E_INVALIDARG.into())
    }
}

pub fn all() -> IEnumTfDisplayAttributeInfo {
    Attributes(AtomicUsize::new(0), Alive::new()).into()
}

#[implement(ITfDisplayAttributeInfo, Agile = false)]
struct Attribute(GUID, Alive);

impl ITfDisplayAttributeInfo_Impl for Attribute_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(self.0)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        let name = if self.0 == FOCUSED {
            "osakarukan 選んでいる文節"
        } else {
            "osakarukan 未確定の文字"
        };
        Ok(name.into())
    }

    fn GetAttributeInfo(&self, info: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        if info.is_null() {
            return Err(E_INVALIDARG.into());
        }
        // 色はアプリのまま、下線だけで区別する
        let is_focused = self.0 == FOCUSED;
        let attribute = TF_DISPLAYATTRIBUTE {
            lsStyle: if is_focused { TF_LS_SOLID } else { TF_LS_DOT },
            fBoldLine: is_focused.into(),
            bAttr: if is_focused {
                TF_ATTR_TARGET_CONVERTED
            } else {
                TF_ATTR_INPUT
            },
            ..Default::default()
        };
        unsafe { info.write(attribute) };
        Ok(())
    }

    fn SetAttributeInfo(&self, _: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

#[implement(IEnumTfDisplayAttributeInfo, Agile = false)]
struct Attributes(AtomicUsize, Alive);

impl IEnumTfDisplayAttributeInfo_Impl for Attributes_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(Attributes(AtomicUsize::new(self.0.load(Relaxed)), Alive::new()).into())
    }

    fn Next(
        &self,
        count: u32,
        out: *mut Option<ITfDisplayAttributeInfo>,
        fetched: *mut u32,
    ) -> Result<()> {
        if out.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let mut written = 0;
        while written < count && self.0.load(Relaxed) < ALL.len() {
            unsafe {
                out.add(written as usize)
                    .write(Some(find(ALL[self.0.load(Relaxed)])?))
            };
            self.0.store(self.0.load(Relaxed) + 1, Relaxed);
            written += 1;
        }
        if !fetched.is_null() {
            unsafe { *fetched = written };
        }
        if written == count {
            Ok(())
        } else {
            Err(S_FALSE.into())
        }
    }

    fn Reset(&self) -> Result<()> {
        self.0.store(0, Relaxed);
        Ok(())
    }

    fn Skip(&self, count: u32) -> Result<()> {
        self.0.store(
            (self.0.load(Relaxed) + count as usize).min(ALL.len()),
            Relaxed,
        );
        Ok(())
    }
}

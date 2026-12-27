//! ブラウザーのパスワードの欄を見分ける。
//!
//! ブラウザーは、パスワードの欄ではIMEに欄がないように見せるので、変換プロセスからは分からない。
//! Windowsの支援技術のための仕組みに、パスワードの欄かどうかだけを尋ねる。打った文字は読まない。

use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2};
use windows::core::Result;

/// 答えない相手を待つ上限（ミリ秒）。
const TIMEOUT: u32 = 500;

/// 尋ねるための窓口。答えを待つ間も、画面キーボードは止まらない。
pub struct Asker(SyncSender<()>);

impl Asker {
    /// 答えが分かるたびに`tell`を呼ぶ。
    pub fn new(tell: impl Fn(bool) + Send + 'static) -> Self {
        let (sender, questions) = sync_channel(1);
        std::thread::spawn(move || {
            // 使えなければ、これまでどおりに動く
            let _ = answer(&questions, tell);
        });
        Self(sender)
    }

    /// 前の問いがまだ残っていれば、何もしない。
    pub fn ask(&self) {
        let _ = self.0.try_send(());
    }
}

fn answer(questions: &Receiver<()>, tell: impl Fn(bool)) -> Result<()> {
    // 使わない人のために、尋ねられるまで何も用意しない
    if questions.recv().is_err() {
        return Ok(());
    }
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(TIMEOUT)?;
        automation.SetTransactionTimeout(TIMEOUT)?;
        loop {
            let element = automation.GetFocusedElement();
            let is_password = element.and_then(|element| element.CurrentIsPassword());
            tell(is_password.is_ok_and(|is| is.as_bool()));
            if questions.recv().is_err() {
                return Ok(());
            }
        }
    }
}

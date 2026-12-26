//! アプリを待たせずに、少し後で行う仕事。

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

/// 確かめる間隔（ミリ秒）。Windowsのタイマーで最も短い。
const EVERY: u32 = 10;

type Work = Rc<dyn Fn() -> bool>;

thread_local! {
    // テキストサービスはスレッドに1つなので、仕事もスレッドに1つ
    static WORK: RefCell<Option<Work>> = RefCell::default();
}

/// `false`を返すまで、繰り返し行う仕事。アプリのメッセージの処理の合間に動く。
#[derive(Default)]
pub struct Late(Cell<usize>);

impl Late {
    pub fn start(&self, work: impl Fn() -> bool + 'static) {
        self.stop();
        let timer = unsafe { SetTimer(None, 0, EVERY, Some(tick)) };
        if timer != 0 {
            self.0.set(timer);
            WORK.set(Some(Rc::new(work)));
        }
    }

    pub fn stop(&self) {
        let timer = self.0.take();
        if timer != 0 {
            let _ = unsafe { KillTimer(None, timer) };
        }
        // 仕事がこのDLLの物を持っているので、残さない。借りたまま捨てない
        let work = WORK.take();
        drop(work);
    }
}

extern "system" fn tick(_: HWND, _: u32, timer: usize, _: u32) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let Some(work) = WORK.with_borrow(Clone::clone) else {
            // 止めた後に届いた知らせ
            let _ = unsafe { KillTimer(None, timer) };
            return;
        };
        if work() {
            return;
        }
        let _ = unsafe { KillTimer(None, timer) };
        // 仕事の間に、次の仕事が始まっていれば残す
        let is_same =
            WORK.with_borrow(|now| now.as_ref().is_some_and(|now| Rc::ptr_eq(now, &work)));
        let ended = if is_same { WORK.take() } else { None };
        drop(ended);
    }));
}

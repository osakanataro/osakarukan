//! アプリを待たせずに、少し後で行う仕事。

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

type Work = Rc<dyn Fn() -> bool>;

struct Entry {
    /// `Late`との対応。タイマーの番号は、止めた後にほかで使われることがある。
    id: u64,
    timer: usize,
    work: Work,
}

thread_local! {
    static WORKS: RefCell<Vec<Entry>> = RefCell::default();
    static LAST: Cell<u64> = const { Cell::new(0) };
    /// 届いたタイマーの数。
    static TICKS: Cell<u64> = const { Cell::new(0) };
}

/// 始めてからこれだけ経っても1回も動かなければ、タイマーが届いていない。
const OVERDUE: Duration = Duration::from_millis(200);
/// 続けてこの回数だけ届かなければ、知らせを配らないアプリとみなす。忙しいだけのこともあるので、1回では決めない。
const MISSES: u32 = 2;

/// `false`を返すまで、繰り返し行う仕事。アプリのメッセージの処理の合間に動く。
#[derive(Default)]
pub struct Late {
    id: Cell<u64>,
    /// 最後に始めた時刻と、そのときの`TICKS`。
    started: Cell<Option<(Instant, u64)>>,
    misses: Cell<u32>,
}

impl Late {
    /// `every`ミリ秒ごとに`work`を行う。前の仕事は止める。
    pub fn start(&self, every: u32, work: impl Fn() -> bool + 'static) {
        self.stop();
        let timer = unsafe { SetTimer(None, 0, every, Some(tick)) };
        if timer == 0 {
            return;
        }
        let id = LAST.get() + 1;
        LAST.set(id);
        self.id.set(id);
        self.started.set(Some((Instant::now(), TICKS.get())));
        let work = Rc::new(work);
        WORKS.with_borrow_mut(|works| works.push(Entry { id, timer, work }));
    }

    pub fn stop(&self) {
        if let Some((started, ticks)) = self.started.take() {
            if ticks != TICKS.get() {
                self.misses.set(0);
            } else if started.elapsed() > OVERDUE {
                self.misses.set(self.misses.get().saturating_add(1));
            }
        }
        end(self.id.take());
    }

    /// 仕事が動く見込みがあるか。タイマーの知らせを配らないアプリでは`false`。
    pub fn works(&self) -> bool {
        self.misses.get() < MISSES
    }
}

/// 仕事を取り除く。仕事がこのDLLの物を持っているので、残さない。
fn end(id: u64) {
    let ended = WORKS.with_borrow_mut(|works| {
        let at = works.iter().position(|entry| entry.id == id)?;
        Some(works.swap_remove(at))
    });
    if let Some(entry) = &ended {
        let _ = unsafe { KillTimer(None, entry.timer) };
    }
    // 借りたまま捨てない
    drop(ended);
}

extern "system" fn tick(_: HWND, _: u32, timer: usize, _: u32) {
    TICKS.set(TICKS.get() + 1);
    let _ = catch_unwind(AssertUnwindSafe(|| {
        let found = WORKS.with_borrow(|works| {
            let entry = works.iter().find(|entry| entry.timer == timer)?;
            Some((entry.id, entry.work.clone()))
        });
        // 止めた後に届いた知らせなら、何もしない
        if let Some((id, work)) = found
            && !work()
        {
            end(id);
        }
    }));
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};

    use super::*;

    fn pump(time: u64) {
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(time) {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe { DispatchMessageW(&message) };
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn an_application_without_timers_is_noticed() {
        let late = Late::default();
        for _ in 0..MISSES {
            assert!(late.works());
            late.start(10, || true);
            std::thread::sleep(OVERDUE + Duration::from_millis(50));
            late.stop();
        }
        assert!(!late.works());
        // すぐに止めたときは、数えない
        late.start(10, || true);
        late.stop();
        assert!(!late.works());
        // 届くようになったら、元に戻る
        late.start(10, || true);
        pump(100);
        late.stop();
        assert!(late.works());
    }

    #[test]
    fn two_works_do_not_disturb_each_other() {
        let count = |limit: u32| {
            let count = Rc::new(Cell::new(0));
            let counted = count.clone();
            let work = move || {
                counted.set(counted.get() + 1);
                counted.get() < limit
            };
            (count, work)
        };
        let (first, second) = (Late::default(), Late::default());
        let (short, work) = count(2);
        first.start(10, work);
        let (long, work) = count(1000);
        second.start(10, work);
        pump(200);
        assert_eq!(short.get(), 2);
        assert!(long.get() > 3);
        // 終わった仕事を止めても、もう一方は続く
        first.stop();
        let before = long.get();
        pump(100);
        assert!(long.get() > before);
        second.stop();
        let before = long.get();
        pump(100);
        assert_eq!(long.get(), before);
        assert_eq!(Rc::strong_count(&long), 1);
    }
}

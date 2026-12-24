use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::thread::{self, ThreadId};

/// 作ったスレッドでだけ使える値。
///
/// TSFはテキストサービスを、作ったスレッドからしか呼ばない。その決まりが破られたときは、
/// データを壊す代わりにパニックを起こす（呼び出しの入口の`guard`がエラーに変える）。
pub struct Local<T> {
    value: ManuallyDrop<T>,
    thread: ThreadId,
}

// SAFETY: ほかのスレッドからは、`deref`でも`drop`でも`value`に触れない。
unsafe impl<T> Send for Local<T> {}
// SAFETY: 同上。
unsafe impl<T> Sync for Local<T> {}

impl<T> Local<T> {
    pub fn new(value: T) -> Self {
        Self {
            value: ManuallyDrop::new(value),
            thread: thread::current().id(),
        }
    }
}

impl<T> Deref for Local<T> {
    type Target = T;

    fn deref(&self) -> &T {
        assert_eq!(self.thread, thread::current().id());
        &self.value
    }
}

impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        // 別のスレッドで片付けると壊れるので、そのときは残しておく
        if self.thread == thread::current().id() {
            unsafe { ManuallyDrop::drop(&mut self.value) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::Local;

    #[test]
    fn other_threads_cannot_touch_the_value() {
        let value = Rc::new(1);
        let local = Local::new(value.clone());
        assert_eq!(**local, 1);
        std::thread::scope(|scope| {
            assert!(scope.spawn(|| **local).join().is_err());
        });
        std::thread::spawn(move || drop(local)).join().unwrap();
        assert_eq!(Rc::strong_count(&value), 2);
        drop(Local::new(value.clone()));
        assert_eq!(Rc::strong_count(&value), 2);
    }
}

//! 画面キーボードとの連絡。

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use osakarukan_ipc::{Glance, Request, Screen};

/// 画面キーボードで触れたキー。同じキーが、この後すぐにDLLから届く。
pub struct Hint {
    pub key: String,
    pub near: Vec<(char, u32)>,
    pub since: Instant,
}

impl Hint {
    /// DLLから届いたキーに、触れた場所の近くのキーを添える。
    pub fn apply(hint: &mut Option<Self>, key: String) -> Request {
        const FRESH: Duration = Duration::from_secs(1);
        match hint.take() {
            Some(hint) if hint.key == key && hint.since.elapsed() < FRESH => Request::Touch {
                key,
                near: hint.near,
            },
            _ => Request::Press(key),
        }
    }
}

/// 画面キーボードと、そこに出すもの。
pub struct Watchers {
    list: Vec<Sender<Glance>>,
    now: Glance,
    /// 今の入力先の番号。
    current: Option<u64>,
}

impl Watchers {
    pub fn new(enabled: bool) -> Self {
        Self {
            list: Vec::new(),
            now: Glance {
                enabled,
                ..Default::default()
            },
            current: None,
        }
    }

    pub fn add(&mut self, watcher: Sender<Glance>) {
        if watcher.send(self.now.clone()).is_ok() {
            self.list.push(watcher);
        }
    }

    pub fn enable(&mut self, enabled: bool) {
        self.change(|now| now.enabled = enabled);
    }

    /// 入力先`id`に出ているもの。
    pub fn show(&mut self, id: u64, screen: &Screen) {
        self.current = Some(id);
        // だれも見ていなければ、入力した文字を写さない
        if !self.list.is_empty() {
            self.change(|now| now.screen = screen.clone());
        }
    }

    pub fn focus(&mut self, id: u64, focused: bool, screen: Screen) {
        // 前の入力先からの「離れた」は、次の入力先の「移った」より後に届くことがある
        if !focused && self.current != Some(id) {
            return;
        }
        self.current = Some(id);
        self.change(|now| (now.focused, now.screen) = (focused, screen));
    }

    fn change(&mut self, change: impl FnOnce(&mut Glance)) {
        let before = self.now.clone();
        change(&mut self.now);
        if self.now != before {
            self.list
                .retain(|watcher| watcher.send(self.now.clone()).is_ok());
        }
        if self.list.is_empty() {
            self.now.screen = Screen::default();
        }
    }
}

/// 同じフォルダーの画面キーボードを始める。すでに動いていれば、始めた方がすぐに終わる。
pub fn start_keyboard() {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(program) = std::env::current_exe() else {
        return;
    };
    // なくても、ほかの入力はできる
    let _ = Command::new(program.with_file_name("osakarukan-keyboard.exe"))
        .arg("--wait")
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    fn on() -> Screen {
        Screen {
            on: true,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_current_application_is_shown() {
        let mut watchers = Watchers::new(true);
        let (sender, glances) = channel();
        watchers.add(sender);
        assert!(glances.recv().unwrap().enabled);
        watchers.focus(1, true, Screen::default());
        assert!(glances.recv().unwrap().focused);
        watchers.show(1, &on());
        assert!(glances.recv().unwrap().screen.on);
        watchers.focus(2, true, Screen::default());
        assert!(!glances.recv().unwrap().screen.on);
        // 後から届いた、前の入力先の知らせでは変わらない
        watchers.focus(1, false, Screen::default());
        assert!(glances.try_recv().is_err());
        watchers.focus(2, false, Screen::default());
        assert!(!glances.recv().unwrap().focused);
        // 変わらなければ送らない
        watchers.enable(true);
        assert!(glances.try_recv().is_err());
    }

    #[test]
    fn typed_text_is_not_kept_without_a_keyboard() {
        let mut watchers = Watchers::new(false);
        watchers.show(1, &on());
        watchers.focus(1, true, on());
        assert_eq!(watchers.now.screen, Screen::default());
    }

    #[test]
    fn hints_are_used_only_for_the_same_key() {
        let hint = |since| {
            Some(Hint {
                key: "t".into(),
                near: vec![('r', 100)],
                since,
            })
        };
        let now = Instant::now();
        let mut fresh = hint(now);
        let touched = Hint::apply(&mut fresh, "t".into());
        assert!(matches!(touched, Request::Touch { near, .. } if near == [('r', 100)]));
        assert!(fresh.is_none());
        assert!(matches!(
            Hint::apply(&mut hint(now), "y".into()),
            Request::Press(_)
        ));
        if let Some(old) = now.checked_sub(Duration::from_secs(5)) {
            assert!(matches!(
                Hint::apply(&mut hint(old), "t".into()),
                Request::Press(_)
            ));
        }
    }
}

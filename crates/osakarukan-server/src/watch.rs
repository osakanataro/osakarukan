//! 画面キーボードとの連絡。

use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use osakarukan_ipc::{Field, Glance, Request, STAND_IN, Screen};

/// 画面キーボードで触れたもの。
pub enum Touched {
    Key {
        key: String,
        near: Vec<(char, u32)>,
    },
    /// 次に来そうな語の、何番目か。
    Following(usize),
}

/// 画面キーボードからの知らせ。同じキーか代わりのキーが、この後すぐにDLLから届く。
pub struct Hint {
    pub touched: Touched,
    pub since: Instant,
}

impl Hint {
    /// DLLから届いたキーに、触れた場所の近くのキーを添える。代わりのキーは、元の文字に戻す。
    pub fn apply(hint: &mut Option<Self>, request: Request) -> Request {
        const FRESH: Duration = Duration::from_secs(1);
        let fits = |hint: &Self, sent: &str| {
            let is_same = matches!(&hint.touched, Touched::Key { key, .. } if key == sent);
            (is_same || sent == STAND_IN) && hint.since.elapsed() < FRESH
        };
        match request {
            // この後に`Press`が来るので、まだ使わない
            Request::Test(key) => match hint {
                Some(hint) if fits(hint, &key) => Request::Test(match &hint.touched {
                    Touched::Key { key, .. } => key.clone(),
                    // 日本語入力がオンの間は、必ず受け取るキー
                    Touched::Following(_) => "a".into(),
                }),
                _ => Request::Test(key),
            },
            Request::Press(key) => match hint.take() {
                Some(hint) if fits(&hint, &key) => match hint.touched {
                    Touched::Key { key, near } => Request::Touch { key, near },
                    Touched::Following(index) => Request::Follow(index),
                },
                _ => Request::Press(key),
            },
            request => request,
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

    /// 入力先`id`が移った欄の種類。
    pub fn field(&mut self, id: u64, field: Field) {
        if self.current == Some(id) {
            self.change(|now| now.field = (now.field.0 + 1, field));
        }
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
        watchers.field(2, Field::Number);
        assert_eq!(glances.recv().unwrap().field, (1, Field::Number));
        // 同じ種類の別の欄に移ったことも伝える
        watchers.field(2, Field::Number);
        assert_eq!(glances.recv().unwrap().field, (2, Field::Number));
        // 後から届いた、前の入力先の知らせでは変わらない
        watchers.focus(1, false, Screen::default());
        watchers.field(1, Field::Password);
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
                touched: Touched::Key {
                    key: "t".into(),
                    near: vec![('r', 100)],
                },
                since,
            })
        };
        let now = Instant::now();
        let mut fresh = hint(now);
        let press = |key: &str| Request::Press(key.into());
        let touched = Hint::apply(&mut fresh, press("t"));
        assert!(matches!(touched, Request::Touch { near, .. } if near == [('r', 100)]));
        assert!(fresh.is_none());
        assert!(matches!(
            Hint::apply(&mut hint(now), press("y")),
            Request::Press(_)
        ));
        let mut stand_in = hint(now);
        let tested = Hint::apply(&mut stand_in, Request::Test(STAND_IN.into()));
        assert!(matches!(tested, Request::Test(key) if key == "t"));
        let pressed = Hint::apply(&mut stand_in, press(STAND_IN));
        assert!(matches!(pressed, Request::Touch { key, .. } if key == "t"));
        let follow = || {
            Some(Hint {
                touched: Touched::Following(2),
                since: now,
            })
        };
        let pressed = Hint::apply(&mut follow(), press(STAND_IN));
        assert!(matches!(pressed, Request::Follow(2)));
        // 物理キーボードのキーが先に届いたら、そのキーを打つ
        let pressed = Hint::apply(&mut follow(), press("k"));
        assert!(matches!(pressed, Request::Press(key) if key == "k"));
        if let Some(old) = now.checked_sub(Duration::from_secs(5)) {
            assert!(matches!(
                Hint::apply(&mut hint(old), press("t")),
                Request::Press(_)
            ));
        }
    }
}

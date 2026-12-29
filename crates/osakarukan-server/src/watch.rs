//! 画面キーボードとの連絡。

use std::collections::VecDeque;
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

struct Hint {
    touched: Touched,
    since: Instant,
}

impl Hint {
    /// DLLから届いたキー`sent`の知らせか。
    fn fits(&self, sent: &str) -> bool {
        /// 変換を待つ間に続けて打つと、届くまでに時間がかかる。
        const FRESH: Duration = Duration::from_secs(3);
        match &self.touched {
            // 代わりのキーで送るのは、キーボードの配列にない文字だけ
            Touched::Key { key, .. } if sent == STAND_IN => !key.is_ascii(),
            Touched::Key { key, .. } => key == sent && self.since.elapsed() < FRESH,
            Touched::Following(_) => sent == STAND_IN,
        }
    }
}

/// 画面キーボードからの知らせ。同じキーか代わりのキーが、この後に同じ順でDLLから届く。
#[derive(Default)]
pub struct Hints(VecDeque<Hint>);

impl Hints {
    pub fn add(&mut self, touched: Touched, since: Instant) {
        /// これより古いものは、キーがほかへ渡り、もう届かない。
        const LOST: Duration = Duration::from_secs(10);
        self.0.retain(|hint| hint.since.elapsed() < LOST);
        self.0.push_back(Hint { touched, since });
    }

    /// 入力先が替わった。前の入力先に届かなかったキーの知らせを、次のキーに使わない。
    ///
    /// 新しい入力先で触れたキーの知らせは、入力先が替わったことより先に届きうるので残す。
    pub fn move_to_another(&mut self) {
        const JUST_NOW: Duration = Duration::from_millis(500);
        self.0.retain(|hint| hint.since.elapsed() < JUST_NOW);
    }

    /// DLLから届いたキーに、触れた場所の近くのキーを添える。代わりのキーは、元の文字に戻す。
    pub fn apply(&mut self, request: Request) -> Request {
        let find = |sent: &str| {
            let found = self.0.iter().position(|hint| hint.fits(sent));
            // 配列によっては、英数字の記号も代わりのキーで届く
            found.or_else(|| (sent == STAND_IN && !self.0.is_empty()).then_some(0))
        };
        match request {
            // この後に`Press`が来るので、まだ使わない
            Request::Test(key) => match find(&key).map(|at| &self.0[at].touched) {
                Some(Touched::Key { key, .. }) => Request::TestTouch(key.clone()),
                // 日本語入力がオンの間は、必ず受け取るキー
                Some(Touched::Following(_)) => Request::Test("a".into()),
                None => Request::Test(key),
            },
            Request::Press(key) => {
                let Some(at) = find(&key) else {
                    return Request::Press(key);
                };
                // 前に残っているものは、届かなかったキーの知らせ
                match self.0.drain(..=at).next_back().map(|hint| hint.touched) {
                    Some(Touched::Key { key, near }) => Request::Touch { key, near },
                    Some(Touched::Following(index)) => Request::Follow(index),
                    None => Request::Press(key),
                }
            }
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

    /// キーが届いた入力先を、今の入力先とみなす。替わったら`true`。
    pub fn select(&mut self, id: u64) -> bool {
        self.current.replace(id) != Some(id)
    }

    /// 入力先`id`に出ているもの。裏のアプリの片付けなどでは、今の入力先の表示を変えない。
    pub fn show(&mut self, id: u64, screen: &Screen) {
        if *self.current.get_or_insert(id) != id {
            return;
        }
        // だれも見ていなければ、入力した文字を写さない
        if !self.list.is_empty() {
            self.change(|now| now.screen = screen.clone());
        }
    }

    /// 欄に移ったか、離れた。入力先が替わったら`true`。
    pub fn focus(&mut self, id: u64, focused: bool, screen: Screen) -> bool {
        // 前の入力先からの「離れた」は、次の入力先の「移った」より後に届くことがある
        if !focused && self.current != Some(id) {
            return false;
        }
        let is_moved = self.select(id);
        self.change(|now| (now.focused, now.screen) = (focused, screen));
        is_moved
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
        watchers.show(1, &on());
        watchers.focus(1, false, Screen::default());
        watchers.field(1, Field::Password);
        assert!(glances.try_recv().is_err());
        watchers.focus(2, false, Screen::default());
        assert!(!glances.recv().unwrap().focused);
        // 変わらなければ送らない
        watchers.enable(true);
        assert!(glances.try_recv().is_err());
        // 移ったことが届かなくても、キーを打った所に合わせる
        watchers.select(1);
        watchers.show(1, &on());
        assert!(glances.recv().unwrap().screen.on);
    }

    #[test]
    fn typed_text_is_not_kept_without_a_keyboard() {
        let mut watchers = Watchers::new(false);
        watchers.show(1, &on());
        watchers.focus(1, true, on());
        assert_eq!(watchers.now.screen, Screen::default());
    }

    fn touched(key: &str) -> Touched {
        Touched::Key {
            key: key.into(),
            near: vec![('r', 100)],
        }
    }

    fn press(key: &str) -> Request {
        Request::Press(key.into())
    }

    #[test]
    fn hints_are_used_only_for_the_same_key() {
        let now = Instant::now();
        let mut hints = Hints::default();
        hints.add(touched("t"), now);
        // 物理キーボードのキーが先に届いても、知らせは残る
        assert!(matches!(hints.apply(press("y")), Request::Press(_)));
        let tested = hints.apply(Request::Test("t".into()));
        assert!(matches!(tested, Request::TestTouch(key) if key == "t"));
        let pressed = hints.apply(press("t"));
        assert!(matches!(pressed, Request::Touch { near, .. } if near == [('r', 100)]));
        assert!(matches!(hints.apply(press("t")), Request::Press(_)));

        hints.add(Touched::Following(2), now);
        assert!(matches!(hints.apply(press("k")), Request::Press(key) if key == "k"));
        assert!(matches!(hints.apply(press(STAND_IN)), Request::Follow(2)));
        if let Some(old) = now.checked_sub(Duration::from_secs(5)) {
            hints.add(touched("t"), old);
            assert!(matches!(hints.apply(press("t")), Request::Press(_)));
        }
    }

    #[test]
    fn lost_hints_do_not_shift_the_keys_of_the_next_application() {
        let now = Instant::now();
        let Some(old) = now.checked_sub(Duration::from_secs(2)) else {
            return;
        };
        let mut hints = Hints::default();
        // 「…」に触れたが、キーはどこにも届かなかった
        hints.add(touched("…"), old);
        hints.add(touched("〜"), now);
        hints.move_to_another();
        let pressed = hints.apply(press(STAND_IN));
        assert!(matches!(pressed, Request::Touch { key, .. } if key == "〜"));
        assert!(hints.0.is_empty());
    }

    #[test]
    fn hints_wait_in_order_while_a_conversion_is_running() {
        let mut hints = Hints::default();
        // 先に知らせだけが続けて届き、キーは後から届く
        for key in ["k", "a", "…", "a", "〜"] {
            hints.add(touched(key), Instant::now());
        }
        for (sent, meant) in [
            ("k", "k"),
            ("a", "a"),
            (STAND_IN, "…"),
            ("a", "a"),
            (STAND_IN, "〜"),
        ] {
            let tested = hints.apply(Request::Test(sent.into()));
            assert!(matches!(tested, Request::TestTouch(key) if key == meant));
            let pressed = hints.apply(press(sent));
            assert!(matches!(pressed, Request::Touch { key, .. } if key == meant));
        }
        // 届かなかったキーがあっても、代わりのキーは別の文字にならない
        hints.add(touched("k"), Instant::now());
        hints.add(touched("…"), Instant::now());
        let pressed = hints.apply(press(STAND_IN));
        assert!(matches!(pressed, Request::Touch { key, .. } if key == "…"));
        assert!(hints.0.is_empty());
    }
}

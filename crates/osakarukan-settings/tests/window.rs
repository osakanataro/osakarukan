//! 本物の変換プロセスにつないで設定画面を開き、部品を操作する。
//!
//! 先に`cargo build --release`を行い、次の環境変数を指定して`--ignored`で動かす。
//! - `OSAKARUKAN_BUILD`：変換プロセスがあるフォルダー
//! - `OSAKARUKAN_MODEL`、`OSAKARUKAN_DICT`：モデルと辞書
//! - `OSAKARUKAN_SHOTS`：画面の画像（BMP）を置くフォルダー。なくてもよい

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, TEST_NAME};
use osakarukan_ipc::{Learned, Manage, Report, Request, Status, Word};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::Controls::{EM_REPLACESEL, EM_SETSEL, TCM_GETITEMCOUNT, TCM_SETCURFOCUS};
use windows::Win32::UI::Input::KeyboardAndMouse::{IsWindowEnabled, VK_DOWN, VK_UP};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

const TIMEOUT: Duration = Duration::from_secs(10);

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn variable(name: &str) -> PathBuf {
    let value = std::env::var_os(name);
    value.unwrap_or_else(|| panic!("{name}がありません")).into()
}

fn wait<T>(what: &str, mut find: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = find() {
            return found;
        }
        assert!(started.elapsed() < TIMEOUT, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// このプロセスが出した、見えているウィンドウ。
fn find(process: u32, class: PCWSTR) -> Option<HWND> {
    let mut after = None;
    while let Ok(window) = unsafe { FindWindowExW(None, after, class, None) } {
        let mut owner = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut owner)) };
        if owner == process && unsafe { IsWindowVisible(window) }.as_bool() {
            return Some(window);
        }
        after = Some(window);
    }
    None
}

/// 保存先を選ぶ画面の、ファイル名の欄。
fn file_name(dialog: HWND) -> Option<HWND> {
    unsafe extern "system" fn check(window: HWND, found: LPARAM) -> BOOL {
        let mut class = [0; 32];
        let length = unsafe { GetClassNameW(window, &mut class) } as usize;
        let is_edit = String::from_utf16_lossy(&class[..length]) == "Edit";
        if is_edit && unsafe { IsWindowVisible(window) }.as_bool() {
            unsafe { *(found.0 as *mut Option<HWND>) = Some(window) };
            return false.into();
        }
        true.into()
    }
    let mut found: Option<HWND> = None;
    let target = LPARAM(&raw mut found as isize);
    let _ = unsafe { EnumChildWindows(Some(dialog), Some(check), target) };
    found
}

struct Screen {
    main: HWND,
    process: u32,
}

impl Screen {
    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(Some(self.main), id) }.unwrap()
    }

    fn send(&self, id: i32, message: u32, wide: usize) -> isize {
        unsafe { SendMessageW(self.item(id), message, Some(WPARAM(wide)), None).0 }
    }

    fn click(&self, id: i32) {
        assert!(self.is_enabled(id), "{id}を押せない");
        self.send(id, BM_CLICK, 0);
    }

    fn is_enabled(&self, id: i32) -> bool {
        unsafe { IsWindowEnabled(self.item(id)) }.as_bool()
    }

    fn write(&self, id: i32, text: &str) {
        let text = HSTRING::from(text);
        let text = LPARAM(text.as_ptr() as isize);
        unsafe { SendMessageW(self.item(id), WM_SETTEXT, None, Some(text)) };
    }

    fn message(&self) -> String {
        self.read(901)
    }

    fn read(&self, id: i32) -> String {
        let mut buffer = [0; 200];
        let length = unsafe { GetWindowTextW(self.item(id), &mut buffer) };
        String::from_utf16_lossy(&buffer[..length as usize])
    }

    /// 選択肢のうち、選んでいるもの。ほかのプロセスの部品なので、`GetWindowTextW`では読めない。
    fn chosen(&self, id: i32) -> String {
        let mut buffer = [0_u16; 200];
        let to = LPARAM(buffer.as_mut_ptr() as isize);
        let size = WPARAM(buffer.len());
        let length =
            unsafe { SendMessageW(self.item(id), WM_GETTEXT, Some(size), Some(to)).0 } as usize;
        String::from_utf16_lossy(&buffer[..length])
    }

    fn rows(&self, id: i32) -> isize {
        self.send(id, windows::Win32::UI::Controls::LVM_GETITEMCOUNT, 0)
    }

    /// 一覧の先頭の行を選ぶ。
    fn choose_first(&self, id: i32, button: i32) {
        self.send(id, WM_KEYDOWN, VK_DOWN.0.into());
        assert!(
            self.is_enabled(button) || {
                self.send(id, WM_KEYDOWN, VK_DOWN.0.into());
                self.is_enabled(button)
            }
        );
    }

    /// 記録を`path`に書き出す。確認と、保存先を選ぶ画面に答える。
    fn export(&self, path: &Path) {
        unsafe { PostMessageW(Some(self.item(206)), BM_CLICK, WPARAM(0), LPARAM(0)).unwrap() };
        let question = wait("確認が出ない", || find(self.process, w!("#32770")));
        let yes = WPARAM(IDYES.0 as usize);
        unsafe { PostMessageW(Some(question), WM_COMMAND, yes, LPARAM(0)).unwrap() };
        self.answer_file(path, Some(question));
        wait("書き出しが終わらない", || {
            (self.message() == "記録を書き出しました").then_some(())
        });
    }

    /// 調整ファイルを読み込む。
    fn tune(&self, path: &Path, message: &str) {
        unsafe { PostMessageW(Some(self.item(108)), BM_CLICK, WPARAM(0), LPARAM(0)).unwrap() };
        self.answer_file(path, None);
        wait("読み込みが終わらない", || {
            (self.message() == message).then_some(())
        });
    }

    /// 変換モデルを追加する。
    fn add_model(&self, path: &Path, is_done: impl Fn(&str) -> bool) {
        unsafe { PostMessageW(Some(self.item(114)), BM_CLICK, WPARAM(0), LPARAM(0)).unwrap() };
        self.answer_file(path, None);
        self.answer_question(true);
        wait("モデルの追加が終わらない", || {
            is_done(&self.message()).then_some(())
        });
        unsafe { SendMessageW(self.main, WM_NULL, None, None) };
    }

    /// ファイルを選ぶ画面に答える。
    fn answer_file(&self, path: &Path, before: Option<HWND>) {
        let (dialog, field) = wait("ファイルを選ぶ画面が出ない", || {
            let dialog = find(self.process, w!("#32770")).filter(|found| Some(*found) != before)?;
            Some((dialog, file_name(dialog)?))
        });
        std::thread::sleep(Duration::from_millis(500));
        let name = HSTRING::from(path);
        let text = LPARAM(name.as_ptr() as isize);
        unsafe {
            // 打ったときと同じように入れないと、初めの名前のまま保存される
            SendMessageW(field, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
            SendMessageW(field, EM_REPLACESEL, Some(WPARAM(1)), Some(text));
            std::thread::sleep(Duration::from_millis(300));
            let mut buffer = [0; 600];
            let to = LPARAM(buffer.as_mut_ptr() as isize);
            let length = SendMessageW(field, WM_GETTEXT, Some(WPARAM(buffer.len())), Some(to)).0;
            assert_eq!(buffer[..length as usize], name[..]);
            let ok = WPARAM(IDOK.0 as usize);
            PostMessageW(Some(dialog), WM_COMMAND, ok, LPARAM(0)).unwrap();
        }
    }

    /// 確認の画面が出る操作を行い、`yes`か「いいえ」で答える。
    fn click_and_answer(&self, id: i32, yes: bool) {
        assert!(self.is_enabled(id));
        unsafe { PostMessageW(Some(self.item(id)), BM_CLICK, WPARAM(0), LPARAM(0)).unwrap() };
        self.answer_question(yes);
        // 操作が終わるまで待つ
        unsafe { SendMessageW(self.main, WM_NULL, None, None) };
    }

    /// 確認の画面に、`yes`か「いいえ」で答える。ファイルを選ぶ画面には答えない。
    fn answer_question(&self, yes: bool) {
        let answer = if yes { IDYES } else { IDNO };
        let question = wait("確認が出ない", || {
            let found = find(self.process, w!("#32770"))?;
            let button = unsafe { GetDlgItem(Some(found), answer.0) };
            button.is_ok().then_some(found)
        });
        let command = WPARAM(answer.0 as usize);
        unsafe { PostMessageW(Some(question), WM_COMMAND, command, LPARAM(0)).unwrap() };
        wait("確認が閉じない", || {
            find(self.process, w!("#32770")).is_none().then_some(())
        });
    }

    fn save(&self, name: &str) {
        let Some(folder) = std::env::var_os("OSAKARUKAN_SHOTS") else {
            return;
        };
        unsafe {
            let _ = UpdateWindow(self.main);
            std::thread::sleep(Duration::from_millis(400));
        }
        save(self.main, &Path::new(&folder).join(name));
    }
}

fn save(window: HWND, path: &Path) {
    unsafe {
        let mut place = RECT::default();
        GetWindowRect(window, &mut place).unwrap();
        let (width, height) = (place.right - place.left, place.bottom - place.top);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(dc, bitmap.into());
        // 2は、画面に出ているとおりに描く指定（PW_RENDERFULLCONTENT）
        assert!(PrintWindow(window, dc, PRINT_WINDOW_FLAGS(2)).as_bool());
        SelectObject(dc, previous);
        let header = BITMAPINFOHEADER {
            biSize: 40,
            biWidth: width,
            biHeight: height,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut info = BITMAPINFO {
            bmiHeader: header,
            ..Default::default()
        };
        let mut pixels = vec![0_u8; (width * height * 4) as usize];
        let buffer = Some(pixels.as_mut_ptr().cast());
        GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            buffer,
            &mut info,
            DIB_RGB_COLORS,
        );
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        let mut file = b"BM".to_vec();
        file.extend((54 + pixels.len() as u32).to_le_bytes());
        file.extend([0; 4]);
        file.extend(54_u32.to_le_bytes());
        file.extend(40_u32.to_le_bytes());
        file.extend(width.to_le_bytes());
        file.extend(height.to_le_bytes());
        file.extend(1_u16.to_le_bytes());
        file.extend(32_u16.to_le_bytes());
        file.extend([0; 24]);
        file.extend(pixels);
        std::fs::write(path, file).unwrap();
    }
}

fn ask(client: &mut Client, request: Manage) -> Report {
    client.manage(request, TIMEOUT).unwrap().unwrap()
}

fn status(client: &mut Client) -> Status {
    match ask(client, Manage::State) {
        Report::State(status) => status,
        other => panic!("{other:?}"),
    }
}

fn learned(client: &mut Client) -> Vec<Learned> {
    match ask(client, Manage::Learned { query: "".into() }) {
        Report::Learned(page) => page.items,
        other => panic!("{other:?}"),
    }
}

fn words(client: &mut Client) -> Vec<Word> {
    match ask(client, Manage::Words { query: "".into() }) {
        Report::Words(page) => page.items,
        other => panic!("{other:?}"),
    }
}

/// 文字を打ち、2番目の候補を選んで確定する。
fn teach(client: &mut Client, keys: &str) {
    let keys = keys.chars().map(String::from);
    for key in keys.chain(["Space", "Space", "Enter"].map(String::from)) {
        let reply = client.request(&Request::Press(key), TIMEOUT).unwrap();
        assert!(reply.consumed);
    }
}

#[test]
#[ignore = "本物のモデルが必要"]
fn settings_can_be_changed_from_the_window() {
    // 利用者が使っている変換プロセスと、つながらないようにする
    unsafe { std::env::set_var(TEST_NAME, format!("settings-{}", std::process::id())) };
    let data = tempfile::tempdir().unwrap();
    let start = || {
        let server = Command::new(variable("OSAKARUKAN_BUILD").join("osakarukan-server.exe"))
            .arg("--model")
            .arg(variable("OSAKARUKAN_MODEL"))
            .arg("--dict")
            .arg(variable("OSAKARUKAN_DICT"))
            .arg("--data")
            .arg(data.path())
            .spawn();
        Process(server.unwrap())
    };
    let server = start();
    let mut client = wait("変換プロセスにつながらない", || {
        Client::connect().ok()
    });
    let on = Request::Press("Zenkaku".into());
    assert!(client.request(&on, TIMEOUT).unwrap().screen.on);
    teach(&mut client, "kanji");
    teach(&mut client, "kikai");
    // 打ち直し：「kikao」を「kikai」に2回、「kikaii」を「kikai」に1回直す
    for keys in ["kikao", "kikao", "kikaii"] {
        let fix: &[&str] = if keys == "kikao" {
            &["Backspace", "i", "Enter"]
        } else {
            &["Backspace", "Enter"]
        };
        for key in keys
            .chars()
            .map(String::from)
            .chain(fix.iter().map(|key| key.to_string()))
        {
            assert!(
                client
                    .request(&Request::Press(key), TIMEOUT)
                    .unwrap()
                    .consumed
            );
        }
    }
    assert_eq!(learned(&mut client).len(), 2);

    let window = Command::new(env!("CARGO_BIN_EXE_osakarukan-settings"))
        .spawn()
        .unwrap();
    let process = window.id();
    let _window = Process(window);
    let class = HSTRING::from(format!(
        "osakarukan-settings-{}",
        std::env::var(TEST_NAME).unwrap()
    ));
    let main = wait("設定画面が出ない", || {
        find(process, PCWSTR(class.as_ptr()))
    });
    let screen = Screen { main, process };
    wait("設定を読めない", || {
        screen.is_enabled(101).then_some(())
    });
    assert_eq!(screen.send(100, TCM_GETITEMCOUNT, 0), 4);

    // 全般：初期値と、切り替え
    assert_eq!(screen.send(101, CB_GETCURSEL, 0), 0);
    assert_eq!(screen.send(102, BM_GETCHECK, 0), 1);
    assert_eq!(screen.send(103, BM_GETCHECK, 0), 1);
    assert_eq!(screen.send(105, BM_GETCHECK, 0), 0);
    assert_eq!(screen.send(117, BM_GETCHECK, 0), 1);
    let version = concat!("バージョン ", env!("CARGO_PKG_VERSION"));
    assert!(screen.read(112).starts_with(version));
    screen.save("general.bmp");
    assert_eq!(screen.send(107, BM_GETCHECK, 0), 0);
    screen.click(102);
    screen.click(103);
    screen.click(105);
    screen.click(107);
    assert_eq!(screen.send(111, BM_GETCHECK, 0), 1);
    screen.click(111);
    screen.click(117);
    let now = status(&mut client).preferences;
    assert!(!now.prediction && !now.learning && now.correction && now.marks && !now.following);
    assert!(!now.english);
    // 画面キーボードは、オンにすると動き出し、オフにすると終わる
    assert_eq!(screen.send(106, BM_GETCHECK, 0), 0);
    let class = std::env::var(TEST_NAME).unwrap();
    let class = HSTRING::from(format!("osakarukan-keyboard-{class}"));
    let is_running = || unsafe { FindWindowW(&class, None) }.is_ok();
    screen.click(106);
    assert!(status(&mut client).preferences.keyboard);
    wait("画面キーボードが動かない", || {
        is_running().then_some(())
    });
    screen.click(106);
    wait("画面キーボードが終わらない", || {
        (!is_running()).then_some(())
    });
    screen.click(102);
    screen.click(103);
    // キー割り当ては、矢印キーで選ぶ
    screen.send(101, WM_KEYDOWN, VK_DOWN.0.into());
    let now = status(&mut client).preferences;
    assert!(now.prediction && now.learning);
    assert_eq!(now.style, "atok");
    let saved = std::fs::read_to_string(data.path().join("settings.txt")).unwrap();
    assert_eq!(
        saved,
        "style=atok\nlearning=on\nprediction=on\nenglish=off\ncorrection=on\nkeyboard=off\nmarks=on\nfollowing=off\n"
    );

    // 調整ファイル：読み込み、使えないファイル、外す
    assert!(!screen.is_enabled(109));
    let tuning = data.path().join("mine.txt");
    std::fs::write(
        &tuning,
        "# osakarukan-tuning 1\nword\tきかい\t喜界\nslip\tk\to\ti\n",
    )
    .unwrap();
    screen.tune(&tuning, "調整ファイルを読み込みました");
    assert_eq!(status(&mut client).tuning, Some((1, 1)));
    // 読み込んだ知らせより少し後に変わる
    wait("調整ファイルの件数が出ない", || {
        (screen.read(110) == "使用中：語1件、打ち間違い1件").then_some(())
    });
    screen.save("tuned.bmp");
    let wrong = data.path().join("wrong.txt");
    std::fs::write(&wrong, "きかい\t喜界\n").unwrap();
    screen.tune(&wrong, "調整ファイルではありません");
    assert_eq!(status(&mut client).tuning, Some((1, 1)));
    for key in "kikai".chars().map(String::from).chain(["Space".into()]) {
        client.request(&Request::Press(key), TIMEOUT).unwrap();
    }
    let reply = client.request(&Request::Press("Space".into()), TIMEOUT);
    let found = reply.unwrap().screen.candidates;
    assert!(found.iter().any(|item| item.text == "喜界"));
    client.request(&Request::Discard, TIMEOUT).unwrap();
    screen.click_and_answer(109, true);
    assert_eq!(status(&mut client).tuning, None);
    assert!(!data.path().join("tuning.txt").exists());

    // 変換モデル：追加、使えないファイル、切り替え、削除
    assert_eq!(screen.send(113, CB_GETCOUNT, 0), 1);
    assert_eq!(screen.chosen(113), "jinen-v2-xsmall-Q5_K_M（同梱）");
    assert!(!screen.is_enabled(115));
    // 「はい」ではブラウザーが開くので、断るほうだけを試す
    screen.click_and_answer(116, false);
    let model = data.path().join("another.gguf");
    std::fs::copy(variable("OSAKARUKAN_MODEL"), &model).unwrap();
    screen.add_model(&model, |message| message.ends_with("切り替えました"));
    let now = status(&mut client);
    assert_eq!(
        (now.models, now.model),
        (vec!["another".to_string()], Some("another".into()))
    );
    assert_eq!(screen.send(113, CB_GETCURSEL, 0), 1);
    screen.save("model.bmp");
    let wrong = data.path().join("wrong.gguf");
    std::fs::write(&wrong, "text").unwrap();
    screen.add_model(&wrong, |message| message.ends_with("ではありません"));
    assert_eq!(status(&mut client).models.len(), 1);
    screen.send(113, WM_KEYDOWN, VK_UP.0.into());
    assert_eq!(status(&mut client).model, None);
    assert!(!screen.is_enabled(115));
    screen.send(113, WM_KEYDOWN, VK_DOWN.0.into());
    assert_eq!(status(&mut client).model.as_deref(), Some("another"));
    for key in "gakkou".chars().map(String::from).chain(["Space".into()]) {
        client.request(&Request::Press(key), TIMEOUT).unwrap();
    }
    let reply = client.request(&Request::Press("Enter".into()), TIMEOUT);
    assert_eq!(reply.unwrap().commit, "学校");
    screen.click_and_answer(115, false);
    assert_eq!(status(&mut client).models.len(), 1);
    screen.click_and_answer(115, true);
    let now = status(&mut client);
    assert_eq!((now.models.len(), now.model), (0, None));
    assert!(model.exists() && !data.path().join("models/another").exists());

    // 打ち直し：一覧と、種類ごとの回数
    screen.send(100, TCM_SETCURFOCUS, 3);
    assert_eq!(screen.rows(402), 2);
    assert_eq!(
        screen.read(401),
        "全部で3回：隣のキー 2回（66%）、余分なキー 1回（33%）"
    );
    screen.save("revisions.bmp");

    // 学習：検索、1件の無効化と解除、全削除
    screen.send(100, TCM_SETCURFOCUS, 1);
    assert_eq!(screen.rows(202), 2);
    assert!(!screen.is_enabled(203) && !screen.is_enabled(204));
    screen.write(201, "かん");
    assert_eq!(screen.rows(202), 1);
    screen.choose_first(202, 203);
    screen.click(203);
    let disabled = |client: &mut Client| -> Vec<bool> {
        let list = learned(client);
        let of = |reading| list.iter().find(|item| item.reading == reading);
        ["かんじ", "きかい"].map(|r| of(r).unwrap().disabled).into()
    };
    assert_eq!(disabled(&mut client), [true, false]);
    screen.write(201, "");
    screen.save("learning.bmp");
    // 書き出し：無効にした語と、打ち直しも含む
    let file = data.path().join("records.txt");
    screen.export(&file);
    assert!(!data.path().join("records.txt.osakarukan-tmp").exists());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("# osakarukan-records 1\r\n"));
    let count = |start| text.lines().filter(|line| line.starts_with(start)).count();
    assert_eq!((count("word\t"), count("slip\t")), (2, 2));
    assert!(
        text.lines()
            .any(|l| l.starts_with("word\tかんじ\t") && l.ends_with("\toff"))
    );
    screen.write(201, "かん");
    screen.choose_first(202, 204);
    screen.click(204);
    assert_eq!(disabled(&mut client), [false, false]);
    screen.click_and_answer(205, false);
    assert_eq!(learned(&mut client).len(), 2);
    assert!(data.path().join("learning.dat").exists());

    // ユーザー辞書：登録、誤りの表示、削除。学習の全削除では消えない
    screen.send(100, TCM_SETCURFOCUS, 2);
    screen.click(306);
    assert_eq!(screen.message(), "読みと表記を入力してください");
    screen.write(303, "オオサカルカン");
    screen.write(304, "osakarukan");
    screen.write(305, "名前");
    // 検索の欄でのEnterでは、登録しない
    screen.send(301, WM_LBUTTONDOWN, 1);
    screen.send(301, WM_LBUTTONUP, 0);
    unsafe { SendMessageW(main, WM_COMMAND, Some(WPARAM(IDOK.0 as usize)), None) };
    assert!(words(&mut client).is_empty());
    screen.click(306);
    assert_eq!(screen.message(), "登録しました");
    assert_eq!(words(&mut client)[0].reading, "おおさかるかん");
    assert_eq!(screen.rows(302), 1);
    screen.save("words.bmp");
    screen.send(100, TCM_SETCURFOCUS, 1);
    screen.click_and_answer(205, true);
    assert!(learned(&mut client).is_empty());
    assert!(!data.path().join("learning.dat").exists());
    assert_eq!(words(&mut client).len(), 1);
    // 打ち直しの記録も、学習の全削除で消える
    screen.send(100, TCM_SETCURFOCUS, 3);
    assert_eq!(screen.rows(402), 0);
    assert_eq!(screen.read(401), "まだ記録がありません");
    screen.send(100, TCM_SETCURFOCUS, 2);
    screen.choose_first(302, 307);
    screen.click_and_answer(307, false);
    assert_eq!(words(&mut client).len(), 1);
    screen.click_and_answer(307, true);
    assert!(words(&mut client).is_empty());

    // もう一度開いても、2つ目の画面は出ない
    let mut second = Command::new(env!("CARGO_BIN_EXE_osakarukan-settings"))
        .spawn()
        .unwrap();
    let code = wait("2つ目の設定画面が終わらない", || {
        second.try_wait().unwrap()
    });
    assert!(code.success());
    assert!(unsafe { IsWindowVisible(main) }.as_bool());

    // 変換プロセスを始め直しても、設定が残る
    let before = status(&mut client).preferences;
    assert_eq!(before.style, "atok");
    drop(client);
    drop(server);
    let _server = start();
    let mut client = wait("変換プロセスにつながらない", || {
        Client::connect().ok()
    });
    assert_eq!(status(&mut client).preferences, before);
    screen.send(100, TCM_SETCURFOCUS, 0);
    assert_eq!(screen.message(), "");
    assert_eq!(screen.send(101, CB_GETCURSEL, 0), 1);
}

//! 本物の変換プロセスとつなぎ、タッチを模擬して画面キーボードを操作する。
//!
//! 先に`cargo build --release`を行い、次の環境変数を指定して`--ignored`で動かす。
//! 数秒の間、テスト用のウィンドウが前面に出る。
//! - `OSAKARUKAN_BUILD`：変換プロセスと画面キーボードがあるフォルダー
//! - `OSAKARUKAN_MODEL`、`OSAKARUKAN_DICT`：モデルと辞書
//! - `OSAKARUKAN_SHOTS`：画面の画像（BMP）を置くフォルダー。なくてもよい

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::{Client, TEST_NAME};
use osakarukan_ipc::{Field, Manage, Preferences, Reply, Request, STAND_IN};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows::Win32::UI::Controls::EM_GETSEL;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContext};
use windows::Win32::UI::Input::Pointer::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, w};

const TIMEOUT: Duration = Duration::from_secs(10);
const TAP: Duration = Duration::from_millis(40);
const HOLD: Duration = Duration::from_millis(650);

struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// 変換プロセスが始めた画面キーボード。
struct Started(u32);

impl Drop for Started {
    fn drop(&mut self) {
        unsafe {
            if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, self.0) {
                let _ = TerminateProcess(process, 1);
                let _ = CloseHandle(process);
            }
        }
    }
}

fn variable(name: &str) -> PathBuf {
    let value = std::env::var_os(name);
    value.unwrap_or_else(|| panic!("{name}がありません")).into()
}

fn pump() {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

fn pass(time: Duration) {
    let started = Instant::now();
    while started.elapsed() < time {
        pump();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait<T>(what: &str, mut find: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = find() {
            return found;
        }
        assert!(started.elapsed() < TIMEOUT, "{what}");
        pass(Duration::from_millis(20));
    }
}

fn place(window: HWND) -> RECT {
    let mut place = RECT::default();
    unsafe { GetWindowRect(window, &mut place) }.unwrap();
    place
}

/// 指で触れ、`hold`だけ待ち、`step`だけ横に動かして離す。
///
/// `window`がそこに見えていなければ、ほかのアプリに触れないように止める。
fn touch(window: HWND, x: f32, y: f32, hold: Duration, step: f32) {
    let corner = place(window);
    let at = |x: f32| POINT {
        x: corner.left + x as i32,
        y: corner.top + y as i32,
    };
    assert_eq!(unsafe { WindowFromPoint(at(x)) }, window, "隠れている");
    let send = |x: f32, flags| {
        let contact = POINTER_FLAG_INCONTACT | POINTER_FLAG_INRANGE;
        let flags = if flags == POINTER_FLAG_UP {
            flags
        } else {
            flags | contact
        };
        let info = POINTER_TOUCH_INFO {
            pointerInfo: POINTER_INFO {
                pointerType: PT_TOUCH,
                pointerFlags: flags,
                ptPixelLocation: at(x),
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe { InjectTouchInput(&[info]) }.unwrap();
    };
    send(x, POINTER_FLAG_DOWN);
    let started = Instant::now();
    // 触れ続けていることを知らせないと、離したことにされる。本物の画面と同じくらい細かく送る
    while started.elapsed() < hold {
        pass(Duration::from_millis(4));
        send(x, POINTER_FLAG_UPDATE);
    }
    if step != 0.0 {
        send(x + step, POINTER_FLAG_UPDATE);
        pass(Duration::from_millis(30));
    }
    send(x + step, POINTER_FLAG_UP);
    pass(Duration::from_millis(60));
}

struct Keyboard {
    main: HWND,
    scale: f32,
    left: f32,
    unit: f32,
    row: f32,
}

impl Keyboard {
    fn new(main: HWND) -> Self {
        let scale = unsafe { GetDpiForWindow(main) } as f32 / 96.0;
        let place = place(main);
        let whole = (place.right - place.left) as f32;
        let width = whole.min(960.0 * scale);
        Self {
            main,
            scale,
            left: (whole - width) / 2.0,
            unit: width / 10.0,
            row: ((place.bottom - place.top) as f32 - 40.0 * scale) / 4.0,
        }
    }

    /// 上から`row`段目の、左端からキー`x`個分の位置に触れる。
    fn key(&self, row: usize, x: f32, hold: Duration, step: f32) {
        let y = 40.0 * self.scale + (row as f32 + 0.5) * self.row;
        let x = self.left + x * self.unit;
        touch(self.main, x, y, hold, step * self.unit);
    }

    fn tap(&self, row: usize, x: f32) {
        self.key(row, x, TAP, 0.0);
    }

    fn strip(&self, x: f32) {
        touch(self.main, x, 20.0 * self.scale, TAP, 0.0);
    }
}

fn find(title: &str) -> HWND {
    let name = format!("osakarukan-keyboard-{}", std::env::var(TEST_NAME).unwrap());
    let find = || unsafe { FindWindowW(&HSTRING::from(&name), &HSTRING::from(title)) }.ok();
    wait("画面キーボードが動いていない", find)
}

fn is_shown(window: HWND) -> bool {
    unsafe { IsWindowVisible(window) }.as_bool()
}

/// アプリが使える範囲の下端。
fn work_bottom() -> i32 {
    let mut area = RECT::default();
    let found = Some((&raw mut area).cast());
    unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, found, Default::default()) }.unwrap();
    area.bottom
}

fn text(field: HWND) -> String {
    let mut buffer = [0; 200];
    let length = unsafe { GetWindowTextW(field, &mut buffer) };
    String::from_utf16_lossy(&buffer[..length as usize])
}

/// DLLの代わりに、アプリに届いたキーを変換プロセスに送る。
fn press(client: &mut Client, key: &str) -> Reply {
    let request = Request::Press(key.into());
    client.request(&request, TIMEOUT).unwrap()
}

fn shoot(window: HWND, name: &str) {
    pass(Duration::from_millis(200));
    if let Some(folder) = std::env::var_os("OSAKARUKAN_SHOTS") {
        save(window, &Path::new(&folder).join(name));
    }
}

#[test]
#[ignore = "本物のモデルが必要"]
fn types_by_touch() {
    // 利用者が使っている変換プロセスとつながらず、ほかのアプリにキーを送らないようにする
    unsafe {
        std::env::set_var(TEST_NAME, format!("touch-{}", std::process::id()));
        std::env::set_var("OSAKARUKAN_TEST_TARGET", std::process::id().to_string());
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2).unwrap();
        InitializeTouchInjection(1, TOUCH_FEEDBACK_NONE).unwrap();
    }
    let data = tempfile::tempdir().unwrap();
    std::fs::write(
        data.path().join("settings.txt"),
        "learning=on\nkeyboard=on\n",
    )
    .unwrap();
    let server = Command::new(variable("OSAKARUKAN_BUILD").join("osakarukan-server.exe"))
        .arg("--model")
        .arg(variable("OSAKARUKAN_MODEL"))
        .arg("--dict")
        .arg(variable("OSAKARUKAN_DICT"))
        .arg("--data")
        .arg(data.path())
        .spawn()
        .unwrap();
    let _server = Process(server);
    let mut client = wait("変換プロセスにつながらない", || {
        Client::connect().ok()
    });
    // 設定がオンなら、変換プロセスが画面キーボードを始める
    let main = find("osakarukan の画面キーボード");
    let button = find("osakarukan の画面キーボードを出す");
    let mut process = 0;
    unsafe { GetWindowThreadProcessId(main, Some(&mut process)) };
    let _keyboard = Started(process);
    assert!(!is_shown(main));

    let field = unsafe {
        let style = WS_POPUP | WS_VISIBLE | WS_BORDER;
        let field = CreateWindowExW(
            WS_EX_TOPMOST,
            w!("EDIT"),
            None,
            style,
            200,
            100,
            600,
            60,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        // PCに入っているIMEに変換させず、届いたキーをそのまま見る
        ImmAssociateContext(field, HIMC::default());
        field
    };
    let bottom = work_bottom();
    pass(Duration::from_millis(300));
    touch(field, 300.0, 30.0, TAP, 0.0);
    wait("入力欄に触れても出ない", || {
        is_shown(main).then_some(())
    });
    // アプリの入力欄が隠れないように、画面の下を空けてもらう
    wait("画面の下が空かない", || {
        (work_bottom() == place(main).top).then_some(())
    });
    let keyboard = Keyboard::new(main);
    let expect = |expected: &str| {
        let started = Instant::now();
        while text(field) != expected {
            assert!(
                started.elapsed() < TIMEOUT,
                "{expected}ではなく{}",
                text(field)
            );
            pass(Duration::from_millis(20));
        }
    };
    let focused = || unsafe { GetForegroundWindow() } == field;
    assert!(focused());

    keyboard.tap(0, 0.5);
    expect("q");
    // オフのままでも、画面キーボードの英字だと伝わり、英単語として扱う
    let reply = press(&mut client, "q");
    assert!(reply.consumed && !reply.screen.on, "{reply:?}");
    assert_eq!(reply.screen.parts[0].text, "q");
    assert!(
        !client
            .request(&Request::Discard, TIMEOUT)
            .unwrap()
            .screen
            .on
    );
    keyboard.tap(2, 0.7);
    keyboard.tap(0, 1.5);
    expect("qW");
    // 配列にない文字
    keyboard.tap(3, 0.6);
    keyboard.tap(2, 0.7);
    keyboard.tap(1, 3.5);
    expect("qW「");
    keyboard.tap(2, 9.3);
    expect("qW");
    keyboard.tap(3, 0.6);
    shoot(main, "keyboard-off.bmp");

    // 数字の欄では、数字の並びから始まる
    client.request(&Request::Discard, TIMEOUT).unwrap();
    let mut enter = |field| {
        client.tell(&Request::Field(field), TIMEOUT).unwrap();
        pass(Duration::from_millis(150));
    };

    enter(Field::Number);
    keyboard.tap(0, 0.5);
    expect("qW1");
    keyboard.tap(2, 9.3);
    expect("qW");
    enter(Field::Search);
    shoot(main, "keyboard-search.bmp");

    // 日本語入力がオンのとき
    press(&mut client, "ImeOn");
    pass(Duration::from_millis(100));
    keyboard.key(3, 6.2, HOLD, 0.0);
    expect("qW,");
    keyboard.key(0, 4.5, HOLD, 0.0);
    expect("qW,5");
    keyboard.key(1, 7.5, TAP, 0.0);
    expect("qW,5k");
    for key in ["k", "a", "n"] {
        press(&mut client, key);
    }
    shoot(main, "keyboard-typing.bmp");
    // 予測の1つ目に触れると、選んでから番号で確定する
    keyboard.strip(keyboard.left + 20.0);
    wait("候補を選べない", || {
        text(field).ends_with('1').then_some(())
    });
    let reply = press(&mut client, "Tab");
    assert!(reply.screen.selected.is_some(), "{reply:?}");
    assert!(!press(&mut client, "1").commit.is_empty());
    let clause = |reply: &Reply| {
        let part = reply.screen.parts.iter().find(|part| part.focused);
        part.map(|part| part.text.clone()).unwrap_or_default()
    };
    let mut before = String::new();
    for key in ["k", "i", "k", "a", "i", "Space", "Space"] {
        before = clause(&press(&mut client, key));
    }
    shoot(main, "keyboard-candidates.bmp");
    // 変換した後は、Shiftの場所のキーで、矢印のキーを文節の長さを変えるキーにできる
    let selected = || {
        let (mut from, mut to) = (0u32, 0u32);
        let (first, last) = (WPARAM(&raw mut from as usize), LPARAM(&raw mut to as isize));
        unsafe { SendMessageW(field, EM_GETSEL, Some(first), Some(last)) };
        to - from
    };
    keyboard.tap(2, 0.7);
    shoot(main, "keyboard-resizing.bmp");
    assert_eq!(selected(), 0);
    keyboard.tap(3, 7.4);
    // アプリには、Shiftと左矢印が届く
    wait("短くするキーが届かない", || {
        (selected() == 1).then_some(())
    });
    let reply = press(&mut client, "Shift+Left");
    assert_ne!(clause(&reply), before);
    keyboard.tap(3, 8.2);
    wait("長くするキーが届かない", || {
        (selected() == 0).then_some(())
    });
    keyboard.tap(2, 0.7);
    // 確定した直後は、よく続けて使う語を選べる
    press(&mut client, "Enter");
    for word in ["arigatou", "gozaimasu"]
        .repeat(2)
        .into_iter()
        .chain(["arigatou"])
    {
        for key in word.chars() {
            press(&mut client, &key.to_string());
        }
        press(&mut client, "Enter");
    }
    shoot(main, "keyboard-following.bmp");
    keyboard.strip(keyboard.left + 20.0);
    pass(Duration::from_millis(100));
    let reply = press(&mut client, STAND_IN);
    assert_eq!(reply.commit, "ございます");
    assert!(focused(), "画面キーボードがフォーカスを奪った");

    // 閉じると同じ欄では出ず、右端のボタンで出せる
    let width = place(main);
    keyboard.strip((width.right - width.left) as f32 - 20.0);
    wait("閉じない", || (!is_shown(main)).then_some(()));
    wait("画面の下が戻らない", || {
        (work_bottom() == bottom).then_some(())
    });
    wait("ボタンが出ない", || is_shown(button).then_some(()));
    pass(Duration::from_millis(600));
    assert!(!is_shown(main), "閉じた後に勝手に出た");
    shoot(button, "keyboard-button.bmp");
    touch(button, 20.0, 20.0, TAP, 0.0);
    wait("ボタンで出ない", || is_shown(main).then_some(()));
    assert!(focused(), "ボタンがフォーカスを奪った");
    keyboard.strip((width.right - width.left) as f32 - 20.0);
    wait("閉じない", || (!is_shown(main)).then_some(()));

    // 閉じた後でも、別の欄に触れれば出る
    let other = unsafe {
        let style = WS_POPUP | WS_VISIBLE | WS_BORDER;
        let (top, class) = (WS_EX_TOPMOST, w!("EDIT"));
        let made = CreateWindowExW(
            top, class, None, style, 200, 200, 600, 60, None, None, None, None,
        );
        made.unwrap()
    };
    unsafe { ImmAssociateContext(other, HIMC::default()) };
    pass(Duration::from_millis(300));
    touch(other, 300.0, 30.0, TAP, 0.0);
    wait("別の欄に触れても出ない", || {
        is_shown(main).then_some(())
    });
    keyboard.strip((width.right - width.left) as f32 - 20.0);
    wait("閉じない", || (!is_shown(main)).then_some(()));
    // 1つのウィンドウの中の欄は、アプリから届く知らせで見分ける
    pass(Duration::from_millis(600));
    assert!(!is_shown(main), "閉じた後に勝手に出た");
    client.tell(&Request::Field(Field::Plain), TIMEOUT).unwrap();
    wait("欄を移っても出ない", || {
        is_shown(main).then_some(())
    });
    keyboard.strip((width.right - width.left) as f32 - 20.0);
    wait("閉じない", || (!is_shown(main)).then_some(()));

    // 設定をオフにすると終わる
    let preferences = Preferences {
        style: "ms-ime".into(),
        learning: true,
        prediction: true,
        correction: false,
        keyboard: false,
        following: false,
        english: true,
        marks: false,
    };
    let answer = client.manage(Manage::Set(preferences), TIMEOUT);
    answer.unwrap().unwrap();
    wait("終わらない", || {
        (!unsafe { IsWindow(Some(main)) }.as_bool()).then_some(())
    });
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

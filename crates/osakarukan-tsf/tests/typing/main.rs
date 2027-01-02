//! DLLをPCに登録せずに読み込み、本物の変換プロセスとモデルで文字を入れる。
//!
//! 先に`cargo build --release`を行い、次の環境変数を指定して`--ignored`で動かす。
//! - `OSAKARUKAN_BUILD`：DLLと変換プロセスがあるフォルダー
//! - `OSAKARUKAN_MODEL`：モデル（`tokenizer.json`と同じフォルダーにあるもの）
//! - `OSAKARUKAN_DICT`：辞書
//! - `OSAKARUKAN_SHOTS`：画面の画像（BMP）を置くフォルダー。なくてもよい
//! - `OSAKARUKAN_SHOT`：候補ウィンドウの画像（BMP）の保存先。なくてもよい

#![cfg(windows)]

mod drawer;
mod field;
mod sandbox;
mod stand_in;

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use drawer::{Drawer, Told};
use osakarukan_ipc::pipe::{Client, For, Listener, TEST_NAME, keyboard_class};
use osakarukan_ipc::{Glance, KEYBOARD_TITLE, Manage, Preferences, Report, Request, STAND_IN_CODE};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS,
    DeleteDC, DeleteObject, GetDC, GetDIBits, GetUpdateRect, ReleaseDC, SelectObject, ValidateRect,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IClassFactory,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
use windows::Win32::UI::Input::KeyboardAndMouse::SetKeyboardState;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_ThreadMgr, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, GUID_PROP_ATTRIBUTE, IS_PASSWORD, IS_PRIVATE, IS_SEARCH,
    ITfCategoryMgr, ITfClientId, ITfCompartmentMgr, ITfContext, ITfDocumentMgr, ITfEditSession,
    ITfEditSession_Impl, ITfKeyEventSink, ITfTextInputProcessorEx, ITfThreadMgr,
    ITfThreadMgrEventSink, ITfThreadMgrEx, TF_CLUIE_SELECTION, TF_ES_READ, TF_ES_READWRITE,
    TF_ES_SYNC, TF_SELECTION, TF_TMAE_NOACTIVATETIP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW, GetWindowRect,
    GetWindowThreadProcessId, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, RegisterClassW,
    WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_POPUP, WS_VISIBLE,
};
use windows::core::{GUID, HRESULT, HSTRING, Interface, PCWSTR, PWSTR, Result, implement, s, w};

const CLSID: GUID = GUID::from_u128(0x4da9ee93_cda2_401e_a2b5_ffb450ac8938);
const PLAIN: GUID = GUID::from_u128(0xf6cdc89d_2fae_47b7_8359_2e9f1028be8d);
const FOCUSED: GUID = GUID::from_u128(0x6576c92d_5eeb_4d70_a74f_411279ab1cb5);

const ZENKAKU: u16 = 0xF3;
const ENTER: u16 = 0x0D;
const SPACE: u16 = 0x20;
const EISU: u16 = 0xF0;
const ESCAPE: u16 = 0x1B;
const BACKSPACE: u16 = 0x08;
const TAB: u16 = 0x09;
const DOWN: u16 = 0x28;
const HENKAN: u16 = 0x1C;

struct Probe(Box<dyn Fn(u32)>);
// SAFETY: このテストはTSFを1つのスレッドだけで使う
unsafe impl Send for Probe {}
unsafe impl Sync for Probe {}

#[implement(ITfEditSession, Agile = false)]
struct Read(Probe);

impl ITfEditSession_Impl for Read_Impl {
    fn DoEditSession(&self, cookie: u32) -> Result<()> {
        (self.0.0)(cookie);
        Ok(())
    }
}

struct App {
    manager: ITfThreadMgr,
    client: u32,
    context: ITfContext,
    /// テキストサービスから見える入力欄。種類を`scopes`で変えられる。
    seen: ITfContext,
    scopes: field::Scopes,
    document: ITfDocumentMgr,
    service: ITfTextInputProcessorEx,
    slowest: std::cell::Cell<Duration>,
}

thread_local! {
    /// 描画とタイマーの知らせを配らないアプリのまねをする。
    static IS_DEAF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn pump() {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        if IS_DEAF.get() && matches!(message.message, WM_PAINT | WM_TIMER) {
            // 描かれるまで届き続けるので、描いたことにする
            let _ = unsafe { ValidateRect(Some(message.hwnd), None) };
            continue;
        }
        unsafe { DispatchMessageW(&message) };
    }
}

fn number(value: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                Anonymous: VARIANT_0_0_0 { lVal: value },
                ..Default::default()
            }),
        },
    }
}

impl App {
    fn new(dll: &Path) -> Self {
        unsafe {
            let library = LoadLibraryW(&HSTRING::from(dll)).unwrap();
            let entry = GetProcAddress(library, s!("DllGetClassObject")).unwrap();
            type Entry =
                unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
            let entry: Entry = std::mem::transmute(entry);
            let mut factory = std::ptr::null_mut();
            entry(&CLSID, &IClassFactory::IID, &mut factory).unwrap();
            let factory = IClassFactory::from_raw(factory);
            let service: ITfTextInputProcessorEx = factory.CreateInstance(None).unwrap();

            let starter: ITfThreadMgrEx =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            // PCに入っているosakarukanが動き出し、その変換プロセスとつながるのを防ぐ
            let mut client = 0;
            starter
                .ActivateEx(&mut client, TF_TMAE_NOACTIVATETIP)
                .unwrap();
            let manager: ITfThreadMgr = starter.cast().unwrap();
            let (document, context) = document(&manager, client);
            manager.SetFocus(&document).unwrap();
            // テキストサービスとしてのIDを渡す
            let ids: ITfClientId = manager.cast().unwrap();
            let service_client = ids.GetClientId(&CLSID).unwrap();
            // 前に使っていたIMEが、オンのまま残した状態
            let compartments: ITfCompartmentMgr = manager.cast().unwrap();
            let open = compartments.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE);
            open.unwrap().SetValue(client, &number(1)).unwrap();
            service
                .ActivateEx(&stand_in::StandIn::of(&manager), service_client, 0)
                .unwrap();
            let scopes = field::Scopes::default();
            Self {
                manager,
                client,
                seen: field::Field::of(&context, &scopes),
                scopes,
                context,
                document,
                service,
                slowest: Default::default(),
            }
        }
    }

    /// 1つのキーを押す。IMEが処理したかを返す。
    fn key(&self, key: u16) -> bool {
        self.code(key.into())
    }

    /// 上の16ビットに文字が入ることもあるキー。
    fn code(&self, key: usize) -> bool {
        self.send(key, false)
    }

    /// `is_repeated`は、押し続けている間の繰り返し。
    fn send(&self, key: usize, is_repeated: bool) -> bool {
        let sink: ITfKeyEventSink = self.service.cast().unwrap();
        let started = Instant::now();
        let (key, flags) = (WPARAM(key), LPARAM(isize::from(is_repeated) << 30));
        let is_used = unsafe {
            sink.OnTestKeyDown(&self.seen, key, flags)
                .unwrap()
                .as_bool()
                && sink.OnKeyDown(&self.seen, key, flags).unwrap().as_bool()
        };
        self.slowest.set(self.slowest.get().max(started.elapsed()));
        pump();
        is_used
    }

    fn type_keys(&self, keys: &str) {
        for key in keys.to_uppercase().bytes() {
            assert!(self.key(key.into()), "{}", key as char);
            // 人が打つ速さに近づけ、先行変換が進む時間を作る
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    /// 文章の全体と、文字ごとの印。
    fn read(&self) -> (String, Vec<GUID>) {
        let found = Rc::new(std::cell::RefCell::new((String::new(), Vec::new())));
        let (result, context) = (found.clone(), self.context.clone());
        let work = move |cookie| unsafe {
            let categories: ITfCategoryMgr =
                CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let property = context.GetProperty(&GUID_PROP_ATTRIBUTE).unwrap();
            let range = context.GetStart(cookie).unwrap();
            let mut text = Vec::new();
            loop {
                let (mut unit, mut length, mut moved) = ([0_u16; 1], 0, 0);
                range
                    .ShiftEnd(cookie, 1, &mut moved, std::ptr::null())
                    .unwrap();
                range.GetText(cookie, 0, &mut unit, &mut length).unwrap();
                if length == 0 {
                    break;
                }
                let value = property.GetValue(cookie, &range).unwrap();
                let value = &value.Anonymous.Anonymous;
                let mark = if value.vt == VT_I4 {
                    categories.GetGUID(value.Anonymous.lVal as u32).unwrap()
                } else {
                    GUID::zeroed()
                };
                result.borrow_mut().1.push(mark);
                text.push(unit[0]);
                range
                    .ShiftStart(cookie, 1, &mut moved, std::ptr::null())
                    .unwrap();
            }
            result.borrow_mut().0 = String::from_utf16(&text).unwrap();
        };
        let session: ITfEditSession = Read(Probe(Box::new(work))).into();
        unsafe {
            self.context
                .RequestEditSession(self.client, &session, TF_ES_SYNC | TF_ES_READ)
                .unwrap()
                .unwrap();
        }
        found.take()
    }

    fn text(&self) -> String {
        self.read().0
    }

    /// アプリの文章の`start`から`end`まで（UTF-16での位置）を選ぶ。
    fn choose(&self, start: i32, end: i32) {
        let context = self.context.clone();
        let work = move |cookie| unsafe {
            let range = context.GetStart(cookie).unwrap();
            let mut moved = 0;
            range
                .ShiftEnd(cookie, end, &mut moved, std::ptr::null())
                .unwrap();
            range
                .ShiftStart(cookie, start, &mut moved, std::ptr::null())
                .unwrap();
            let mut selection = TF_SELECTION {
                range: std::mem::ManuallyDrop::new(Some(range)),
                ..Default::default()
            };
            context
                .SetSelection(cookie, std::slice::from_ref(&selection))
                .unwrap();
            std::mem::ManuallyDrop::drop(&mut selection.range);
        };
        let session: ITfEditSession = Read(Probe(Box::new(work))).into();
        unsafe {
            self.context
                .RequestEditSession(self.client, &session, TF_ES_SYNC | TF_ES_READWRITE)
                .unwrap()
                .unwrap();
        }
    }

    fn is_open(&self) -> bool {
        let compartments: ITfCompartmentMgr = self.manager.cast().unwrap();
        unsafe {
            let value = compartments
                .GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)
                .and_then(|compartment| compartment.GetValue())
                .unwrap();
            value.Anonymous.Anonymous.Anonymous.lVal != 0
        }
    }
}

/// アプリやWindowsの側から、日本語入力のオンとオフを切り替える。
fn switch(app: &App, on: bool) {
    let compartments: ITfCompartmentMgr = app.manager.cast().unwrap();
    unsafe {
        let switch = compartments.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE);
        switch
            .unwrap()
            .SetValue(app.client, &number(on.into()))
            .unwrap();
    }
    pump();
}

/// アプリやWindowsが、日本語入力のオンとオフを切り替えたときは、それに従う。
fn follows_the_switch(app: &App, before: &str) {
    let switch = |on| switch(app, on);
    switch(false);
    assert!(!app.key(b'A'.into()));
    // 変換プロセスもオフになっていなければ、ここで逆にオフになる
    assert!(app.key(ZENKAKU) && app.is_open());
    switch(false);
    switch(true);
    app.type_keys("kak");
    assert_eq!(app.text(), format!("{before}かk"));
    // 打ちかけの文字は、見えているまま確定する
    switch(false);
    let (text, marks) = app.read();
    assert_eq!(text, format!("{before}かk"));
    assert!(marks.iter().all(|mark| *mark == GUID::zeroed()));
    assert!(candidate_window().is_none());
    assert!(!app.key(b'A'.into()));
    assert!(!app.is_open());
    // 前の入力の続きにはならない
    switch(true);
    app.type_keys("a");
    assert_eq!(app.text(), format!("{before}かkあ"));
    assert!(app.key(ESCAPE));
    // キーで切り替えても、食い違わない
    assert!(app.key(ZENKAKU) && !app.is_open());
    assert!(app.key(ZENKAKU) && app.is_open());
    let end = app.text().encode_utf16().count() as i32;
    app.choose(before.encode_utf16().count() as i32, end);
    clear(app);
    assert_eq!(app.text(), before);
}

fn document(manager: &ITfThreadMgr, client: u32) -> (ITfDocumentMgr, ITfContext) {
    unsafe {
        let document = manager.CreateDocumentMgr().unwrap();
        let (mut context, mut cookie) = (None, 0);
        document
            .CreateContext(client, 0, None, &mut context, &mut cookie)
            .unwrap();
        let context = context.unwrap();
        document.Push(&context).unwrap();
        (document, context)
    }
}

/// 画面キーボードと同じように、出すものを受け取る。
fn watch() -> std::sync::mpsc::Receiver<Glance> {
    let (sender, glances) = std::sync::mpsc::channel();
    let mut client = Client::connect().unwrap();
    std::thread::spawn(move || {
        client.watch(|glance| {
            let _ = sender.send(glance);
        })
    });
    glances.recv().unwrap();
    glances
}

fn candidate_window() -> Option<HWND> {
    // 利用者が使っているIMEの候補ウィンドウもあるので、このプロセスのものを探す
    let mut after = None;
    while let Ok(window) = unsafe { FindWindowExW(None, after, w!("osakarukan_candidates"), None) }
    {
        let mut process = 0;
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if process == std::process::id() && unsafe { IsWindowVisible(window) }.as_bool() {
            return Some(window);
        }
        after = Some(window);
    }
    None
}

/// ウィンドウの見た目をBMPに保存する。
fn save(window: HWND, path: &Path) {
    unsafe {
        let mut area = RECT::default();
        GetWindowRect(window, &mut area).unwrap();
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(dc, bitmap.into());
        assert!(PrintWindow(window, dc, PRINT_WINDOW_FLAGS(0)).as_bool());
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
        let lines = GetDIBits(
            dc,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        assert_eq!(lines, height);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);

        let mut file = b"BM".to_vec();
        for value in [
            54 + pixels.len() as u32,
            0,
            54,
            40,
            width as u32,
            height as u32,
        ] {
            file.extend(value.to_le_bytes());
        }
        file.extend([1, 0, 32, 0]);
        file.extend([0; 24]);
        file.extend(pixels);
        std::fs::write(path, file).unwrap();
    }
}

fn variable(name: &str) -> PathBuf {
    std::env::var_os(name)
        .unwrap_or_else(|| panic!("{name}がありません"))
        .into()
}

/// 始めた変換プロセスを、テストが途中で失敗しても止める。
struct Server(u32);

impl Server {
    /// 実行ファイルが`folder`にあるか。
    fn is_from(&self, folder: &Path) -> bool {
        let mut buffer = [0; 1024];
        let mut length = buffer.len() as u32;
        let path = unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, self.0).unwrap();
            let name = PWSTR(buffer.as_mut_ptr());
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, name, &mut length).unwrap();
            let _ = CloseHandle(process);
            PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize]))
        };
        let real = |path: &Path| path.canonicalize().unwrap();
        real(path.parent().unwrap()) == real(folder)
    }

    /// DLLが始めた変換プロセスを待つ。
    fn wait() -> Self {
        let started = Instant::now();
        loop {
            if let Ok(client) = Client::connect() {
                return Self(client.server_process().unwrap());
            }
            assert!(started.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let id = self.0.to_string();
        let _ = std::process::Command::new("taskkill")
            .args(["/F", "/PID", &id])
            .output();
    }
}

/// 空のフォルダーを作る。前のテストのものが残っていれば、その学習を引き継がないように消す。
///
/// 終わるときはDLLを読み込んだままなので、使い終わったフォルダーを自分では消せない。
fn empty_folder(kind: &str) -> PathBuf {
    let start = format!("osakarukan-{kind}-");
    for entry in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&start) {
            // 並んで動いているテストは、DLLを使っているので消せない。その場合は触らない
            let is_free = !entry.path().join("osakarukan.dll").exists()
                || std::fs::remove_file(entry.path().join("osakarukan.dll")).is_ok();
            if is_free {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }
    let folder = std::env::temp_dir().join(format!("{start}{}", std::process::id()));
    std::fs::create_dir(&folder).expect("前のテストのフォルダーが残っている");
    folder
}

#[test]
#[ignore = "本物のモデルが必要"]
fn types_into_an_application_without_registration() {
    // 利用者が使っている変換プロセスと、つながらないようにする
    unsafe { std::env::set_var(TEST_NAME, format!("typing-{}", std::process::id())) };
    assert!(
        Client::connect().is_err(),
        "変換プロセスがすでに動いています"
    );
    let folder = empty_folder("typing");
    std::fs::create_dir(folder.join("model")).unwrap();
    let build = variable("OSAKARUKAN_BUILD");
    for name in ["osakarukan.dll", "osakarukan-server.exe"] {
        std::fs::copy(build.join(name), folder.join(name)).unwrap();
    }
    let model = variable("OSAKARUKAN_MODEL");
    std::fs::copy(&model, folder.join("model/model.gguf")).unwrap();
    let tokenizer = model.with_file_name("tokenizer.json");
    std::fs::copy(tokenizer, folder.join("model/tokenizer.json")).unwrap();
    let dictionary = variable("OSAKARUKAN_DICT");
    std::fs::copy(&dictionary, folder.join("mozc.dict")).unwrap();
    let english = dictionary.with_file_name("english.dict");
    std::fs::copy(english, folder.join("english.dict")).unwrap();
    // 変換プロセスに引き継がれ、学習の保存先がテスト用のフォルダーになる
    unsafe { std::env::set_var("LOCALAPPDATA", &folder) };
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap() };
    unsafe { SetKeyboardState(&[0; 256]).unwrap() };

    let app = App::new(&folder.join("osakarukan.dll"));
    let server = Server::wait();
    assert!(
        server.is_from(&folder),
        "別の場所の変換プロセスとつながった"
    );
    // モデルを読み終えるまで待つ
    std::thread::sleep(Duration::from_secs(3));

    assert!(!app.is_open());
    // オフの間は、文字のキーをアプリに渡す
    assert!(!app.key(b'A'.into()));
    assert!(app.key(ZENKAKU));
    assert!(app.is_open());
    // 1文字目は変換プロセスとの最初のやり取りを含むので、速さはここから測る
    app.slowest.take();

    app.type_keys("kyouhaiitenkidesu");
    let (text, marks) = app.read();
    assert_eq!(text, "きょうはいいてんきです");
    assert!(marks.iter().all(|mark| *mark == PLAIN));
    println!("打鍵の最長 {:?}", app.slowest.take());
    assert!(app.key(SPACE));
    println!("変換 {:?}", app.slowest.take());
    let (text, marks) = app.read();
    assert_eq!(text, "今日はいい天気です");
    assert_eq!(marks[0], FOCUSED);
    assert!(app.key(ENTER));
    let (text, marks) = app.read();
    assert_eq!(text, "今日はいい天気です");
    assert!(marks.iter().all(|mark| *mark == GUID::zeroed()));
    assert!(candidate_window().is_none());

    // 打つのをやめると、変換を加えた候補が出る。語の途中では、よく使う続きが先頭になる
    let glances = watch();
    let before = app.text();
    let started = Instant::now();
    app.type_keys("ariga");
    println!("候補が出るまでの打鍵の最長 {:?}", app.slowest.take());
    let typed = Instant::now();
    while candidate_window().is_none() && started.elapsed() < Duration::from_secs(5) {
        pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    println!("打ち終わってから候補まで {:?}", typed.elapsed());
    let window = candidate_window().expect("候補が見えない");
    if let Some(folder) = std::env::var_os("OSAKARUKAN_SHOTS") {
        save(window, &Path::new(&folder).join("typing.bmp"));
    }
    let last = glances
        .try_iter()
        .last()
        .expect("画面キーボードに伝わらない");
    let shown: Vec<_> = last.screen.candidates.iter().map(|c| &c.text).collect();
    assert_eq!(shown[..2], ["ありがとう", "有賀"]);
    assert!(app.key(TAB));
    assert_eq!(app.text(), format!("{before}ありがとう"));
    while app.key(ESCAPE) {}
    pump();
    assert!(candidate_window().is_none());
    // 文では、変換だけが出る。待たずに次のキーを打っても、順番は乱れない
    app.type_keys("kyouhaiitenki");
    assert!(app.key(TAB));
    assert_eq!(app.text(), format!("{before}今日はいい天気"));
    while app.key(ESCAPE) {}

    // 確定した後の表示をアプリが断っても、確定した文字は1回だけ入る
    for refused in [1, 2] {
        app.type_keys("ai");
        assert!(app.key(SPACE));
        let converted = app.text();
        field::fail_at(refused);
        assert!(app.key(b'U'.into()));
        assert_eq!(app.text(), format!("{converted}う"));
        assert!(app.key(ESCAPE));
        assert_eq!(app.text(), converted);
        app.choose(
            before.encode_utf16().count() as i32,
            converted.encode_utf16().count() as i32,
        );
        clear(&app);
        assert_eq!(app.text(), before);
    }

    // 未確定の文字を作れなかったキーを、変換プロセスだけが持ち続けない
    field::refuse(true);
    let sink: ITfKeyEventSink = app.service.cast().unwrap();
    let (key, none) = (WPARAM(b'A'.into()), LPARAM(0));
    assert!(unsafe { sink.OnKeyDown(&app.seen, key, none) }.is_err());
    field::refuse(false);
    assert_eq!(app.text(), before);
    app.type_keys("u");
    assert_eq!(app.text(), format!("{before}う"));
    assert!(app.key(ESCAPE));
    assert_eq!(app.text(), before);

    follows_the_switch(&app, &before);

    // 半角の英字では、単語の間だけ下線を付け、続きを候補に出す
    assert!(app.key(EISU));
    assert!(!app.key(SPACE));
    app.type_keys("tomo");
    assert_eq!(app.text(), format!("{before}tomo"));
    assert!(app.key(TAB) && app.key(ENTER));
    assert_eq!(app.text(), format!("{before}tomorrow"));
    app.type_keys("xyz");
    assert!(app.key(SPACE));
    let typed = format!("{before}tomorrowxyz ");
    assert_eq!(app.text(), typed);
    assert!(!app.key(SPACE));
    assert!(app.key(EISU));
    let length = |text: &str| text.encode_utf16().count() as i32;
    app.choose(length(&before), length(&typed));
    clear(&app);
    assert_eq!(app.text(), before);
    predicts_words_touched_while_off(&app);

    // 候補から選ぶと学習し、次は先頭に印付きで出る
    app.type_keys("kanji");
    assert!(app.key(SPACE));
    let first = app.text();
    assert!(app.key(SPACE));
    let window = candidate_window().expect("候補が見えない");
    let chosen = app.text();
    assert_ne!(first, chosen);
    assert!(app.key(ENTER));
    app.type_keys("kanji");
    assert!(app.key(SPACE) && app.key(SPACE));
    if let Some(path) = std::env::var_os("OSAKARUKAN_SHOT") {
        save(window, Path::new(&path));
    }
    while app.key(ESCAPE) {}
    assert_eq!(app.text(), chosen);
    println!("候補 {:?}", app.slowest.take());

    waits_for_the_place_of_the_text(&app);
    lets_the_application_draw_the_candidates(&app);
    shows_the_candidates_again_after_coming_back(&app);
    shows_candidates_in_a_deaf_application(&app);
    stops_the_rest_of_a_held_enter(&app);

    // 設定画面での変更が、つながっているアプリにすぐ効く
    let set = |style: &str, learning| {
        let preferences = Preferences {
            style: style.into(),
            learning,
            prediction: true,
            correction: false,
            keyboard: false,
            following: false,
            english: true,
            marks: false,
        };
        let request = Manage::Set(preferences);
        let mut client = Client::connect().unwrap();
        client
            .manage(request, Duration::from_secs(3))
            .unwrap()
            .unwrap();
    };
    let convert = || {
        app.type_keys("kanji");
        assert!(app.key(SPACE));
        let text = app.text();
        while app.key(ESCAPE) {}
        text
    };
    let word = |text: &str| text.replace("今日はいい天気です", "");
    let (learned, plain) = (word(&chosen), word(&first));
    assert_eq!(convert(), format!("{chosen}{learned}"));
    set("ms-ime", false);
    assert_eq!(convert(), format!("{chosen}{plain}"));
    // 変換中の下矢印は、ATOK風では確定、MS-IME風では次の候補
    set("atok", true);
    app.type_keys("kanji");
    assert!(app.key(SPACE) && app.key(DOWN));
    assert!(app.read().1.iter().all(|mark| *mark == GUID::zeroed()));
    let chosen = app.text();
    set("ms-ime", true);
    let chosen = reconverts(&app, &chosen);

    let chosen = keeps_private_fields_out(&app, &chosen);
    let chosen = offers_the_next_word(&app, &chosen);

    // 未確定のまま別の欄に移ると、見えていた文字が残り、移った先には持ち込まない
    app.type_keys("ai");
    let glances = watch();
    let (other, other_context) = document(&app.manager, app.client);
    // テストは画面の前面に出ないので、TSFからの通知の代わりに直接伝える
    let focus: ITfThreadMgrEventSink = app.service.cast().unwrap();
    unsafe { focus.OnSetFocus(&other, &app.document).unwrap() };
    pump();
    let left = app.read();
    assert_eq!(left.0, format!("{chosen}あい"));
    assert!(left.1.iter().all(|mark| *mark == GUID::zeroed()));
    unsafe { focus.OnSetFocus(&app.document, &other).unwrap() };
    // 後回しにされた文字を、移った先に持ち込まない。確定した文字は、元の欄に1回だけ入る
    let leave = || {
        unsafe { focus.OnSetFocus(&other, &app.document).unwrap() };
        field::release();
        pump();
        unsafe { focus.OnSetFocus(&app.document, &other).unwrap() };
    };
    field::hold();
    assert!(app.key(b'E'.into()));
    assert_eq!(app.text(), format!("{chosen}あい"));
    leave();
    assert_eq!(app.text(), format!("{chosen}あい"));
    app.type_keys("o");
    field::hold();
    assert!(app.key(ENTER));
    leave();
    let (text, marks) = app.read();
    assert_eq!(text, format!("{chosen}あいお"));
    assert!(marks.iter().all(|mark| *mark == GUID::zeroed()));
    let length = |text: &str| text.encode_utf16().count() as i32;
    app.choose(length(&text) - 1, length(&text));
    clear(&app);
    app.type_keys("u");
    assert_eq!(app.text(), format!("{chosen}あいう"));
    assert!(app.key(ENTER));
    drop(other_context);
    // 画面キーボードには、欄に移ったことと、打っている文字が伝わる
    std::thread::sleep(Duration::from_millis(200));
    let seen: Vec<_> = glances.try_iter().collect();
    assert!(seen.iter().any(|glance| glance.focused), "{seen:?}");
    assert!(seen.iter().any(|glance| glance.field.0 > 0), "{seen:?}");
    let typed = |glance: &Glance| glance.screen.parts.iter().any(|part| part.text == "う");
    assert!(seen.iter().any(typed), "{seen:?}");
    // キーのない文字は、文字のまま送られてくる
    assert!(app.code(0x300C << 16 | 0xE7));
    assert!(app.text().ends_with('「'), "{}", app.text());
    // 打っている途中では、代わりのキーで届く
    let near = Request::Near {
        key: "」".into(),
        near: Vec::new(),
    };
    let mut keyboard = Client::connect().unwrap();
    keyboard.request(&near, Duration::from_secs(1)).unwrap();
    assert!(app.code(STAND_IN_CODE.into()));
    assert!(app.text().ends_with("「」"), "{}", app.text());
    while app.key(ESCAPE) {}

    // 入力が禁止された欄では、何もしない
    let compartments: ITfCompartmentMgr = app.context.cast().unwrap();
    let disabled = unsafe { compartments.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_DISABLED) };
    let disabled = disabled.unwrap();
    unsafe { disabled.SetValue(app.client, &number(1)).unwrap() };
    assert!(!app.key(b'A'.into()));
    unsafe { disabled.SetValue(app.client, &number(0)).unwrap() };

    // 変換プロセスが落ちても、アプリは固まらず、文字も残る
    app.type_keys("e");
    std::thread::sleep(Duration::from_millis(1500));
    assert!(folder.join("osakarukan/learning.dat").exists());
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    app.slowest.take();
    // 文字を残して終えたときのキーは、押し続けている間も、アプリに渡さない
    assert!(app.key(ENTER));
    println!("変換プロセスが落ちた後のキー {:?}", app.slowest.take());
    assert_eq!(app.text(), format!("{chosen}あいうえ"));
    assert!(!app.is_open());
    assert!(app.send(ENTER.into(), true));
    // 押し直せば渡す
    assert!(!app.key(ENTER));
    assert!(!app.send(ENTER.into(), true));
    assert_eq!(app.text(), format!("{chosen}あいうえ"));

    continues_after_a_restart(&app, &folder);

    unsafe { app.service.Deactivate().unwrap() };
    unsafe { app.manager.Deactivate().unwrap() };
    let _ = std::fs::remove_dir_all(&folder);
}

/// 権限を絞ったアプリ（AppContainer）の中で、このテスト自身を動かす。
#[test]
#[ignore = "本物のモデルが必要"]
fn types_into_a_sandboxed_application() {
    let name = format!("sandbox-{}", std::process::id());
    let folder = empty_folder("sandbox");
    let build = variable("OSAKARUKAN_BUILD");
    std::fs::copy(build.join("osakarukan.dll"), folder.join("osakarukan.dll")).unwrap();
    let program = folder.join("typing.exe");
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    // 別のテストと並んで動くので、環境変数はこのプロセスでは変えない
    let mut child = std::process::Command::new(build.join("osakarukan-server.exe"))
        .env(TEST_NAME, &name)
        .arg("--model")
        .arg(variable("OSAKARUKAN_MODEL"))
        .arg("--dict")
        .arg(variable("OSAKARUKAN_DICT"))
        .arg("--data")
        .arg(folder.join("data"))
        .spawn()
        .unwrap();
    let server = Server(child.id());
    std::thread::sleep(Duration::from_secs(3));

    let arguments = "--ignored --exact --nocapture inside_a_sandbox";
    let code = sandbox::run(&program, arguments, &[(TEST_NAME, &name)]);
    let log = std::fs::read_to_string(folder.join("log.txt")).unwrap_or_default();
    drop(server);
    child.wait().unwrap();
    let _ = std::fs::remove_dir_all(&folder);
    println!("{log}");
    assert_eq!(code, 0, "{log}");
    assert!(log.ends_with("終わり\n"), "{log}");
}

/// 上のテストが、AppContainerの中で動かす部分。
#[test]
#[ignore = "types_into_a_sandboxed_applicationから動かす"]
fn inside_a_sandbox() {
    use std::io::Write;
    // 普通の権限で動かしたときは、何も確かめない
    if !sandbox::is_inside() {
        return;
    }
    let folder = std::env::current_exe().unwrap();
    let folder = folder.parent().unwrap().to_path_buf();
    let mut log = std::fs::File::create(folder.join("log.txt")).unwrap();
    let panics = log.try_clone().unwrap();
    std::panic::set_hook(Box::new(move |info| {
        let _ = writeln!(&panics, "{info}");
    }));
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap() };
    unsafe { SetKeyboardState(&[0; 256]).unwrap() };

    // 学習の一覧と設定は扱えない
    for request in [
        Manage::State,
        Manage::Learned { query: "".into() },
        Manage::ClearLearning,
    ] {
        let mut client = Client::connect().unwrap();
        assert!(client.manage(request, Duration::from_secs(3)).is_err());
    }
    // 変換プロセスになりすませない
    assert!(Listener::new(For::Normal).is_err());
    assert!(Listener::new(For::Sandboxed).is_err());
    writeln!(log, "設定は扱えない").unwrap();

    let app = App::new(&folder.join("osakarukan.dll"));
    assert!(app.key(ZENKAKU));
    app.slowest.take();
    app.type_keys("kyouhaiitenkidesu");
    assert_eq!(app.text(), "きょうはいいてんきです");
    writeln!(log, "打鍵の最長 {:?}", app.slowest.take()).unwrap();
    assert!(app.key(SPACE));
    writeln!(log, "変換 {:?}", app.slowest.take()).unwrap();
    assert_eq!(app.text(), "今日はいい天気です");
    assert!(app.key(ENTER));
    app.type_keys("kanji");
    assert!(app.key(SPACE) && app.key(SPACE));
    assert!(candidate_window().is_some());
    assert!(app.key(ENTER));
    unsafe { app.service.Deactivate().unwrap() };
    unsafe { app.manager.Deactivate().unwrap() };
    writeln!(log, "終わり").unwrap();
}

/// 文字の位置が後から分かるアプリで、候補を一瞬でも違う場所に出さない。
fn waits_for_the_place_of_the_text(app: &App) {
    const PLACE: RECT = RECT {
        left: 200,
        top: 150,
        right: 210,
        bottom: 170,
    };
    let corner = || {
        let mut area = RECT::default();
        unsafe { GetWindowRect(candidate_window()?, &mut area).unwrap() };
        Some((area.left, area.top))
    };
    let wait = |limit| {
        let started = Instant::now();
        while corner().is_none() && started.elapsed() < Duration::from_millis(limit) {
            pump();
            std::thread::sleep(Duration::from_millis(2));
        }
        (corner(), started.elapsed())
    };
    let place = Some((PLACE.left, PLACE.bottom));

    field::place(None);
    app.type_keys("kanji");
    assert!(app.key(SPACE) && app.key(SPACE));
    assert_eq!(wait(100).0, None);
    field::place(Some(PLACE));
    let (found, time) = wait(2000);
    println!("位置が分かってから候補まで {time:?}");
    assert_eq!(found, place);
    // 出ている間に次の候補を選んでも、消えたり動いたりしない
    field::place(None);
    assert!(app.key(SPACE));
    assert_eq!(corner(), place);
    while app.key(ESCAPE) {}
    assert_eq!(corner(), None);

    // 位置を知らせないアプリでも、候補は出る
    app.type_keys("kanji");
    assert!(app.key(SPACE) && app.key(SPACE));
    let (found, time) = wait(3000);
    println!("位置が分からないときの候補まで {time:?}");
    assert!(found.is_some());
    while app.key(ESCAPE) {}
    field::place(Some(PLACE));
}

fn wait_for_candidates(limit: u64) -> bool {
    let started = Instant::now();
    while candidate_window().is_none() && started.elapsed() < Duration::from_millis(limit) {
        pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    candidate_window().is_some()
}

/// ほかのアプリに移ると候補を隠し、戻ると出し直す。
fn shows_the_candidates_again_after_coming_back(app: &App) {
    let sink: ITfKeyEventSink = app.service.cast().unwrap();
    let turn = |is_front: bool| unsafe { sink.OnSetFocus(is_front).unwrap() };
    let before = app.text();
    // 打っている途中
    app.type_keys("koushou");
    assert!(wait_for_candidates(3000));
    turn(false);
    assert!(candidate_window().is_none());
    turn(true);
    assert!(wait_for_candidates(3000));
    // 候補を選んでいる途中
    assert!(app.key(SPACE) && app.key(SPACE));
    assert!(wait_for_candidates(1000));
    let chosen = app.text();
    turn(false);
    assert!(candidate_window().is_none());
    turn(true);
    assert!(wait_for_candidates(1000));
    assert_eq!(app.text(), chosen);
    while app.key(ESCAPE) {}
    // 入力が終わっていれば、出さない
    turn(false);
    turn(true);
    assert!(!wait_for_candidates(200));
    assert_eq!(app.text(), before);
}

/// 描画とタイマーの知らせを配らないアプリでも、候補が見える。
fn shows_candidates_in_a_deaf_application(app: &App) {
    IS_DEAF.set(true);
    app.type_keys("koushou");
    assert!(app.key(SPACE) && app.key(SPACE));
    let window = candidate_window().expect("候補が見えない");
    assert!(!unsafe { GetUpdateRect(window, None, false) }.as_bool());
    while app.key(ESCAPE) {}
    // タイマーが届かないと分かった後は、打っている途中でも出る
    for key in ["k", "o", "u", "s"] {
        app.type_keys(key);
        std::thread::sleep(Duration::from_millis(250));
    }
    assert!(candidate_window().is_some());
    while app.key(ESCAPE) {}
    IS_DEAF.set(false);
}

/// 確定に使ったEnterを押し続けても、アプリに渡さない。押し直せば渡す。
fn stops_the_rest_of_a_held_enter(app: &App) {
    let before = app.text();
    app.type_keys("a");
    assert!(app.key(ENTER));
    assert!(app.send(ENTER.into(), true) && app.send(ENTER.into(), true));
    assert!(!app.key(ENTER) && !app.send(ENTER.into(), true));
    // 消し続けると、確定した文字も消せる
    app.type_keys("i");
    assert!(app.key(BACKSPACE) && !app.send(BACKSPACE.into(), true));
    let length = |text: &str| text.encode_utf16().count() as i32;
    app.choose(length(&before), length(&app.text()));
    clear(app);
    assert_eq!(app.text(), before);
}

/// 候補を自分で描くアプリには中身だけを渡し、読み上げるだけのアプリにはウィンドウも出す。
fn lets_the_application_draw_the_candidates(app: &App) {
    let before = app.text();
    let settle = || {
        // 位置が分からないときに候補を出すまでの時間より長く待つ
        let started = Instant::now();
        while started.elapsed() < Duration::from_millis(500) {
            pump();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let drawer = Drawer::new(&app.manager);
    let convert = || {
        // ほかの確認で使う語を学習させない
        app.type_keys("koushou");
        settle();
        assert!(app.key(SPACE) && app.key(SPACE));
        settle();
    };

    convert();
    assert!(candidate_window().is_none(), "候補のウィンドウが出た");
    let told = drawer.take();
    println!("アプリへの知らせ {told:?}");
    assert!(matches!(told[0], Told::Begun(..)));
    let (texts, selected) = match told.last() {
        Some(Told::Begun(texts, selected) | Told::Updated(texts, selected)) => (texts, *selected),
        last => panic!("候補が渡らない {last:?}"),
    };
    let chosen = |index: u32| format!("{before}{}", texts[index as usize]);
    assert!(texts.len() > 1);
    assert_eq!(app.text(), chosen(selected));
    // 次の候補を選ぶと、選んでいる位置だけが変わる
    let list = drawer.list();
    assert!(app.key(SPACE));
    assert_eq!(drawer.take(), [Told::Updated(texts.clone(), selected + 1)]);
    assert_eq!(app.text(), chosen(selected + 1));
    unsafe {
        assert_eq!(list.GetUpdatedFlags().unwrap(), TF_CLUIE_SELECTION);
        let (mut starts, mut pages) = ([9; 2], 0);
        list.GetPageIndex(&mut [], &mut pages).unwrap();
        list.GetPageIndex(&mut starts, &mut pages).unwrap();
        assert_eq!((pages, starts), (1, [0, 9]));
        assert_eq!(list.GetDocumentMgr().unwrap(), app.document);
        assert!(list.GetString(texts.len() as u32).is_err());
        // 途中で、ウィンドウを出すように、また隠すように変えられる
        assert!(!list.IsShown().unwrap().as_bool());
        list.Show(true).unwrap();
        assert!(list.IsShown().unwrap().as_bool() && candidate_window().is_some());
        list.Show(false).unwrap();
        assert!(!list.IsShown().unwrap().as_bool() && candidate_window().is_none());
        assert!(app.key(SPACE));
        settle();
        assert!(candidate_window().is_none());
    }
    drawer.take();
    while app.key(ESCAPE) {}
    assert_eq!(drawer.take().last(), Some(&Told::Ended));
    // 終わった後に、入力した文字を残さない
    assert_eq!(unsafe { list.GetCount() }.unwrap(), 0);

    drawer.want_window(true);
    convert();
    assert!(candidate_window().is_some());
    assert!(matches!(drawer.take()[0], Told::Begun(..)));
    // 確定しても終わりを知らせる
    assert!(app.key(ENTER));
    assert!(candidate_window().is_none());
    assert_eq!(drawer.take().last(), Some(&Told::Ended));
    app.choose(
        before.encode_utf16().count() as i32,
        app.text().encode_utf16().count() as i32,
    );
    clear(app);
    assert_eq!(app.text(), before);
}

/// 続けて確定した語の組を覚え、画面キーボードで次の語を選べる。カーソルを動かしたら、つなげない。
/// 選んでいる文字を消す。
fn clear(app: &App) {
    let context = app.context.clone();
    let work = move |cookie| unsafe {
        let mut selection = [TF_SELECTION::default()];
        let mut count = 0;
        context
            .GetSelection(cookie, u32::MAX, &mut selection, &mut count)
            .unwrap();
        let [selection] = selection;
        let range = std::mem::ManuallyDrop::into_inner(selection.range).unwrap();
        range.SetText(cookie, 0, &[]).unwrap();
    };
    let session: ITfEditSession = Read(Probe(Box::new(work))).into();
    unsafe {
        app.context
            .RequestEditSession(app.client, &session, TF_ES_SYNC | TF_ES_READWRITE)
            .unwrap()
            .unwrap();
    }
}

/// 日本語入力がオフのまま、画面キーボードで打つ英単語にも候補を出す。
fn predicts_words_touched_while_off(app: &App) {
    let before = app.text();
    let mut keyboard = Client::connect().unwrap();
    let mut touch = |c: char| {
        let near = Request::Near {
            key: c.to_string(),
            near: Vec::new(),
        };
        keyboard.request(&near, Duration::from_secs(5)).unwrap();
        app.key(c.to_ascii_uppercase() as u16)
    };
    assert!(app.key(ZENKAKU));
    assert!(!app.is_open());
    // 画面キーボードが出ていなければ、オフのときの文字は変換プロセスに尋ねない
    assert!(!touch('t'));
    let window = keyboard_window();
    // 物理キーボードの文字は、出ていてもアプリに渡す
    assert!(!app.key(b'X'.into()));
    for c in "tomo".chars() {
        assert!(touch(c), "{c}");
        assert!(!app.is_open());
    }
    assert_eq!(app.text(), format!("{before}tomo"));
    assert!(app.key(TAB) && app.key(SPACE));
    assert_eq!(app.text(), format!("{before}tomorrow "));
    assert!(!app.key(SPACE) && !app.is_open());
    // 打っている途中に「あ」に替えると、打った文字は残る
    assert!(touch('o') && touch('k') && app.key(ZENKAKU));
    assert!(app.is_open());
    let typed = format!("{before}tomorrow ok");
    assert_eq!(app.text(), typed);
    unsafe { DestroyWindow(window) }.unwrap();
    let length = |text: &str| text.encode_utf16().count() as i32;
    app.choose(length(&before), length(&typed));
    clear(app);
    assert_eq!(app.text(), before);
}

/// 画面キーボードの代わりの、見えるウィンドウ。
fn keyboard_window() -> HWND {
    unsafe extern "system" fn procedure(
        window: HWND,
        message: u32,
        wide: WPARAM,
        long: LPARAM,
    ) -> LRESULT {
        unsafe { DefWindowProcW(window, message, wide, long) }
    }
    let name = HSTRING::from(keyboard_class());
    let class = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        lpszClassName: PCWSTR(name.as_ptr()),
        ..Default::default()
    };
    let (style, title) = (WS_POPUP | WS_VISIBLE, HSTRING::from(KEYBOARD_TITLE));
    unsafe {
        RegisterClassW(&class);
        CreateWindowExW(
            WS_EX_NOACTIVATE,
            &name,
            &title,
            style,
            0,
            0,
            10,
            10,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    }
}

/// 変換プロセスが始め直されても、見えている文字は消えず、打たなくても欄にいることが伝わる。
fn continues_after_a_restart(app: &App, folder: &Path) {
    let start = || {
        // `Server`が止める
        #[expect(clippy::zombie_processes)]
        std::process::Command::new(folder.join("osakarukan-server.exe"))
            .spawn()
            .unwrap();
        let server = Server::wait();
        assert!(server.is_from(folder));
        server
    };
    let server = start();
    std::thread::sleep(Duration::from_secs(3));
    let before = app.text();
    assert!(app.key(ZENKAKU));
    app.type_keys("ai");
    drop(server);
    std::thread::sleep(Duration::from_millis(300));

    // 欄に触れただけで、キーは打たない
    let keys: ITfKeyEventSink = app.service.cast().unwrap();
    unsafe { keys.OnSetFocus(true).unwrap() };
    let server = start();
    let glances = watch();
    let started = Instant::now();
    while !glances.try_iter().any(|glance| glance.focused) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "つなぎ直さない"
        );
        pump();
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(app.text(), format!("{before}あい"));
    // 残した文字があるので、このキーもアプリに渡さない
    assert!(app.key(b'U'.into()));
    let (text, marks) = app.read();
    assert_eq!(text, format!("{before}あい"));
    assert!(marks.iter().all(|mark| *mark == GUID::zeroed()));
    assert!(!app.is_open());
    // 続けて使える
    assert!(app.key(ZENKAKU));
    app.type_keys("u");
    assert_eq!(app.text(), format!("{before}あいう"));
    assert!(app.key(ENTER));

    // 伝わらなかったオンは、その後のオフが伝われば忘れる
    switch(app, false);
    drop(server);
    std::thread::sleep(Duration::from_millis(300));
    switch(app, true);
    let _server = start();
    std::thread::sleep(Duration::from_secs(3));
    switch(app, false);
    assert!(!app.key(b'A'.into()));
    assert!(!app.key(SPACE));
    assert!(!app.is_open());
}

fn offers_the_next_word(app: &App, before: &str) -> String {
    let set = |keyboard| {
        let preferences = Preferences {
            style: "ms-ime".into(),
            learning: true,
            prediction: true,
            correction: false,
            keyboard,
            following: true,
            english: true,
            marks: false,
        };
        let mut client = Client::connect().unwrap();
        let answer = client.manage(Manage::Set(preferences), Duration::from_secs(3));
        answer.unwrap().unwrap();
    };
    let glances = watch();
    let shown = || {
        std::thread::sleep(Duration::from_millis(150));
        pump();
        let last = glances.try_iter().last();
        last.map(|glance| glance.screen.following)
            .unwrap_or_default()
    };
    let enter = |keys: &str| {
        app.type_keys(keys);
        assert!(app.key(ENTER));
        shown()
    };
    // 画面キーボードを使わない間は、記録しない
    for _ in 0..3 {
        enter("arigatou");
        enter("gozaimasu");
    }
    set(true);
    for _ in 0..2 {
        assert_eq!(enter("arigatou"), [""; 0]);
        enter("gozaimasu");
    }
    assert_eq!(enter("arigatou")[..1], ["ございます"]);
    let text = app.text();
    assert!(candidate_window().is_none(), "物理キーボードの候補に出た");
    let follow = |index| {
        let mut keyboard = Client::connect().unwrap();
        let request = Request::Follow(index);
        keyboard.request(&request, Duration::from_secs(1)).unwrap();
        assert!(app.code(STAND_IN_CODE.into()));
    };
    follow(0);
    assert_eq!(app.text(), format!("{text}ございます"));

    // カーソルを動かすと候補が消え、代わりのキーが届いても何も入らない
    assert_eq!(enter("arigatou")[..1], ["ございます"]);
    let text = app.text();
    let end = text.encode_utf16().count() as i32;
    app.choose(0, 0);
    std::thread::sleep(Duration::from_millis(150));
    let last = glances.try_iter().last().expect("候補が残っている");
    assert!(last.screen.following.is_empty(), "{last:?}");
    follow(0);
    assert_eq!(app.text(), text);
    app.choose(end, end);
    set(false);
    assert!(app.text().starts_with(before));
    text
}

/// 確定した文字の再変換。`before`は今の文章で、終わった後の文章を返す。
fn reconverts(app: &App, before: &str) -> String {
    app.slowest.take();
    app.type_keys("kikai");
    assert!(app.key(SPACE) && app.key(ENTER));
    let whole = app.text();
    let word = whole.strip_prefix(before).unwrap();
    let length = |text: &str| text.encode_utf16().count() as i32;

    // 直前に確定した文字：始めただけでは変わらず、候補が出る。やめると元のまま
    assert!(app.key(HENKAN));
    let (text, marks) = app.read();
    assert_eq!(text, whole);
    let first = marks.iter().position(|mark| *mark == FOCUSED).unwrap();
    assert_eq!(
        first as i32,
        length(before),
        "確定済みのほかの文字まで含めた"
    );
    assert!(candidate_window().is_some());
    assert!(app.key(ESCAPE));
    let (text, marks) = app.read();
    assert_eq!(text, whole);
    assert!(marks.iter().all(|mark| *mark == GUID::zeroed()));
    assert!(candidate_window().is_none());

    // 別の候補を選ぶと、その語だけが置き換わる
    assert!(app.key(HENKAN) && app.key(SPACE) && app.key(ENTER));
    let changed = app.text();
    let other = changed.strip_prefix(before).unwrap();
    assert_ne!(other, word);
    println!("直前の確定の再変換 {word}→{other} {:?}", app.slowest.take());

    // 選んだ文字：文の途中でも、選んだ範囲だけが置き換わる
    assert!(changed.starts_with("今日はいい天気です"));
    app.choose(5, 7);
    assert!(app.key(HENKAN));
    let (text, marks) = app.read();
    assert_eq!(text, changed);
    let marked = marks.iter().filter(|mark| **mark != GUID::zeroed());
    assert_eq!(marked.count(), 2);
    assert!(app.key(SPACE) && app.key(ENTER));
    let replaced = app.text();
    println!("選んだ文字の再変換 {replaced} {:?}", app.slowest.take());
    assert!(replaced.starts_with("今日はいい") && replaced != changed);
    assert!(replaced.ends_with(&changed["今日はいい天気".len()..]));

    // 読めない文字では何もせず、キーをアプリに渡す
    app.choose(0, 0);
    assert!(!app.key(HENKAN));
    assert_eq!(app.text(), replaced);
    let end = length(&replaced);
    app.choose(end, end);
    replaced
}

/// 記録しない欄での入力。`before`は今の文章で、終わった後の文章を返す。
fn keeps_private_fields_out(app: &App, before: &str) -> String {
    let learned = |query: &str| {
        let mut client = Client::connect().unwrap();
        let request = Manage::Learned {
            query: query.into(),
        };
        let report = client.manage(request, Duration::from_secs(3)).unwrap();
        let Ok(Report::Learned(page)) = report else {
            panic!("学習の一覧を読めない");
        };
        page.total
    };
    // 候補から選んで確定する
    let choose = |keys: &str| {
        app.type_keys(keys);
        assert!(app.key(SPACE) && app.key(SPACE) && app.key(ENTER));
    };
    assert_eq!(learned("こうえん"), 0);

    // ChromeとEdgeは1つだけ、Firefoxはほかの種類の後に付けて知らせる
    for scopes in [vec![IS_PRIVATE], vec![IS_SEARCH, IS_PRIVATE]] {
        app.scopes.replace(scopes);
        choose("kouen");
        assert_eq!(learned("こうえん"), 0);
    }
    // パスワードの欄では何もしない
    app.scopes.replace(vec![IS_PASSWORD, IS_PRIVATE]);
    let text = app.text();
    assert!(!app.key(b'A'.into()));
    assert_eq!(app.text(), text);
    // 普通の欄に戻ると、また記録する
    app.scopes.replace(vec![IS_SEARCH]);
    choose("kouen");
    assert_eq!(learned("こうえん"), 1);
    app.scopes.take();

    let after = app.text();
    assert!(after.starts_with(before));
    after
}

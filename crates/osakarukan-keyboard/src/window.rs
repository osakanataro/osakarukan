//! 画面キーボードのウィンドウと、隠れている間に出しておくボタン。

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use osakarukan_ipc::pipe::keyboard_class;
use osakarukan_ipc::{Field, Glance, KEYBOARD_TITLE, STAND_IN, Screen};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromWindow, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, LASTINPUTINFO, ReleaseCapture, SetCapture,
};
use windows::Win32::UI::Input::Pointer::EnableMouseInPointer;
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, ABN_POSCHANGED, APPBARDATA,
    SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Result};

use crate::board::{Area, Board, Size, Typed};
use crate::keys::{FOLLOW, LETTERS, Look, MODE, SHIFT, SYMBOLS, Shift, character};
use crate::link::{self, Link};
use crate::paint::{Canvas, Colors, text_width};
use crate::password::Asker;
use crate::send;

/// 拡大していないときの寸法。
const ROW: f32 = 56.0;
const STRIP: f32 = 40.0;
const MAX_WIDTH: f32 = 960.0;
const GAP: f32 = 3.0;
const MIN_CHOICE: f32 = 48.0;
const CLOSE: f32 = 52.0;
const BUTTON: f32 = 52.0;
/// キーの部分が、画面の高さに占める割合の上限。
const MAX_SCREEN: f32 = 0.4;

const LOOK: usize = 1;
const HOLD: usize = 2;
/// タッチと入力欄の様子を見る間隔（ミリ秒）。
const LOOK_EVERY: u32 = 250;
/// 変換プロセスがなくなってから、終わるまでの時間。
const LONELY: Duration = Duration::from_secs(60);

/// 打ったキーの候補が届くのを待つ上限。
const STALE: Duration = Duration::from_millis(500);

const GLANCE: u32 = WM_APP + 1;
/// 2つ目を開いたときに、先に動いている方が受け取る。
const SHOW: u32 = WM_APP + 2;
const DOCK: u32 = WM_APP + 3;
/// パスワードの欄にいるかの答え。
const PASSWORD: u32 = WM_APP + 4;
/// 指の知らせに付く、取り消しの印。
const POINTER_MESSAGE_FLAG_CANCELED: u32 = 0x8000;

/// 候補の帯に触れている指。
#[derive(Clone, Copy)]
struct Drag {
    pointer: u32,
    from: f32,
    scroll: f32,
    has_moved: bool,
    /// 触れている間に候補が替わった。見えていたものと違うものを選ばない。
    is_stale: bool,
}

struct State {
    board: Board,
    /// 長押しの時計を合わせた時刻。
    timer: Option<Instant>,
    link: Link,
    colors: Colors,
    scale: f32,
    /// ウィンドウの中の大きさ。
    size: (i32, i32),
    screen: Screen,
    /// 最後にキーを打った時刻。その後の`screen`が届くまで持つ。
    typed: Option<Instant>,
    /// 候補の、送っていないときの位置。
    items: Vec<Area>,
    scroll: f32,
    drag: Option<Drag>,
    closing: Option<u32>,
    enabled: bool,
    focused: bool,
    /// ブラウザーのパスワードの欄にいる。このとき`focused`は偽になる。
    is_password: bool,
    /// 変換プロセスが知らせた欄で、日本語を入力できるか。
    is_allowed: bool,
    /// 並びを合わせた欄の番号。
    field: u64,
    /// 変換プロセスがなくなった時刻。
    lonely: Option<Instant>,
    is_shown: bool,
    /// 入力欄に触れて出したか。欄から離れたら隠す。
    is_automatic: bool,
    /// 欄にいる間に閉じられた。同じ欄では、もう出さない。
    is_dismissed: bool,
    /// 最後に縦線が出ていたウィンドウ。欄を移ったかを見分ける。
    caret: Option<HWND>,
    /// 欄にいないことが続いた回数。
    away: u32,
    is_docked: bool,
    /// ボタンの縦の位置。画面の作業領域の上からの割合。
    button_at: f32,
    button_drag: Option<(u32, i32, bool)>,
}

struct App {
    main: HWND,
    button: HWND,
    glances: Receiver<Option<Glance>>,
    asker: Asker,
    state: RefCell<State>,
}

pub fn run(is_waiting: bool) -> Result<()> {
    let name = keyboard_class();
    let class_name = HSTRING::from(&name);
    unsafe {
        let _only = CreateMutexW(None, false, &HSTRING::from(format!("Local\\{name}")))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if !is_waiting && let Ok(other) = FindWindowW(&class_name, None) {
                PostMessageW(Some(other), SHOW, WPARAM(0), LPARAM(0))?;
            }
            return Ok(());
        }
        let _ = EnableMouseInPointer(true);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: windows::core::PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let create = |title: &HSTRING| {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                &class_name,
                title,
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance),
                None,
            )
        };
        let main = create(&HSTRING::from(KEYBOARD_TITLE))?;
        let button = create(&HSTRING::from(format!("{KEYBOARD_TITLE}を出す")))?;
        let (sender, glances) = channel();
        let target = main.0 as isize;
        let asker = Asker::new(move |is_password| {
            let main = HWND(target as *mut c_void);
            let answer = WPARAM(is_password.into());
            let _ = PostMessageW(Some(main), PASSWORD, answer, LPARAM(0));
        });
        let app = Box::into_raw(Box::new(App {
            main,
            button,
            glances,
            asker,
            state: RefCell::new(State::new(is_waiting)),
        }));
        // これより後は、メッセージの処理の中からも使う。プロセスが終わるまで残す
        for window in [main, button] {
            SetWindowLongPtrW(window, GWLP_USERDATA, app as isize);
        }
        link::watch(sender, move || {
            let main = HWND(target as *mut c_void);
            let _ = PostMessageW(Some(main), GLANCE, WPARAM(0), LPARAM(0));
        });
        if !is_waiting {
            (*app).show(false);
        }
        SetTimer(Some(main), LOOK, LOOK_EVERY, None);
        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    Ok(())
}

unsafe extern "system" fn procedure(
    window: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    let app = unsafe { (GetWindowLongPtrW(window, GWLP_USERDATA) as *const App).as_ref() };
    if let Some(app) = app
        && app.handle(window, message, wide, long)
    {
        return LRESULT(0);
    }
    match message {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_POINTERACTIVATE => LRESULT(PA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(window, message, wide, long) },
    }
}

impl State {
    fn new(is_waiting: bool) -> Self {
        Self {
            board: Board::default(),
            timer: None,
            link: Link::default(),
            colors: Colors::current(),
            scale: 1.0,
            size: (0, 0),
            screen: Screen::default(),
            typed: None,
            items: Vec::new(),
            scroll: 0.0,
            drag: None,
            closing: None,
            enabled: is_waiting,
            focused: false,
            is_password: false,
            is_allowed: true,
            field: 0,
            lonely: None,
            is_shown: false,
            is_automatic: false,
            is_dismissed: false,
            caret: None,
            away: 0,
            is_docked: false,
            button_at: 0.7,
            button_drag: None,
        }
    }

    fn strip(&self) -> f32 {
        STRIP * self.scale
    }

    /// 候補を出す範囲。
    fn bar(&self) -> Area {
        let cells = self.board.cells();
        let left = cells.first().map_or(0.0, |cell| cell.area.left);
        Area {
            left,
            top: 0.0,
            right: self.close().left,
            bottom: self.strip(),
        }
    }

    /// 閉じるボタンの範囲。
    fn close(&self) -> Area {
        let right = self.size.0 as f32;
        Area {
            left: right - CLOSE * self.scale,
            top: 0.0,
            right,
            bottom: self.strip(),
        }
    }

    /// 帯に出すもの。候補か、何も入力していないときの、次に来そうな語。
    fn texts(&self) -> Vec<String> {
        if self.is_password {
            return Vec::new();
        }
        if self.screen.candidates.is_empty() {
            return self.screen.following.clone();
        }
        (0..self.screen.candidates.len())
            .map(|index| self.item_text(index))
            .collect()
    }

    /// 候補が`before`から替わっていれば、触れている指では選ばせない。
    fn drop_stale(&mut self, before: &[String]) {
        let is_changed = self.drag.is_some() && self.texts() != before;
        if let Some(drag) = &mut self.drag {
            drag.is_stale |= is_changed;
        }
    }

    /// 候補を並べ直し、選んでいるものが見えるように送る。
    ///
    /// 触れている間に位置が変われば、指の下の候補が触れたときと違うので、選ばせない。
    fn arrange_items(&mut self) {
        let places = |state: &Self| {
            let rights = state.items.iter().map(|area| area.right);
            (state.scroll, rights.collect::<Vec<_>>())
        };
        let before = places(self);
        let mut left = self.bar().left;
        self.items.clear();
        for text in self.texts() {
            let width = text_width(&text, 18.0 * self.scale) + 24.0 * self.scale;
            self.items.push(Area {
                left,
                top: 0.0,
                right: left + width,
                bottom: self.strip(),
            });
            left += width;
        }
        self.scroll = 0.0;
        if let Some(area) = self.screen.selected.and_then(|index| self.items.get(index)) {
            self.scroll = (area.right - self.bar().right).max(0.0);
        }
        let is_moved = places(self) != before;
        if let Some(drag) = &mut self.drag {
            drag.is_stale |= is_moved;
        }
    }

    fn item_text(&self, index: usize) -> String {
        let item = &self.screen.candidates[index];
        // 予測は数字キーでは選べないので、番号を付けない
        let number = match self.screen.selected {
            Some(_) => format!("{} ", index + 1),
            None => String::new(),
        };
        format!(
            "{number}{}{}",
            item.text,
            if item.learned { " ★" } else { "" }
        )
    }

    fn accept(&mut self, glance: Option<Glance>) {
        let glance = match glance {
            Some(glance) => {
                self.lonely = None;
                self.enabled = glance.enabled;
                glance
            }
            None => {
                self.lonely.get_or_insert_with(Instant::now);
                Glance::default()
            }
        };
        let before = self.texts();
        self.typed = None;
        self.focused = glance.focused;
        self.is_password &= !glance.focused;
        self.screen = glance.screen;
        let (number, mut field) = glance.field;
        self.is_allowed = field != Field::Password;
        if self.is_password {
            field = Field::Password;
        }
        let is_allowed = field != Field::Password;
        let mut look = Look {
            is_on: self.screen.on && is_allowed,
            is_allowed,
            is_composing: !self.screen.parts.is_empty(),
            is_converting: self.screen.parts.iter().any(|part| part.focused),
            enter: match field {
                Field::Search => "検索",
                Field::Url => "移動",
                _ => "改行",
            },
            ..self.board.look().clone()
        };
        if self.field != number {
            self.field = number;
            // 閉じたのは、前の欄でのこと
            self.is_dismissed = false;
            look.shift = Shift::Off;
            look.page = if field == Field::Number {
                SYMBOLS
            } else {
                LETTERS
            };
        }
        self.board.set_look(look);
        self.drop_stale(&before);
        self.arrange_items();
    }

    /// パスワードの欄に移ったか、離れた。変わったら`true`。
    fn set_password(&mut self, is_password: bool) -> bool {
        // 答えが届く前に、ほかの欄に移っていることがある
        let is_password = is_password && !self.focused;
        if self.is_password == is_password {
            return false;
        }
        let before = self.texts();
        self.is_password = is_password;
        self.drop_stale(&before);
        self.is_dismissed &= !is_password;
        let look = if is_password {
            Look {
                is_allowed: false,
                ..Look::default()
            }
        } else {
            Look {
                is_on: self.screen.on && self.is_allowed,
                is_allowed: self.is_allowed,
                ..self.board.look().clone()
            }
        };
        self.board.set_look(look);
        self.arrange_items();
        true
    }

    /// 触れた候補を選ぶキー。予測は、選んでいる状態にしてから番号で確定する。
    fn choose(&self, x: f32) -> Vec<Typed> {
        // 打ったばかりで、まだ前のキーの候補が見えている
        if self.typed.is_some_and(|time| time.elapsed() < STALE) {
            return Vec::new();
        }
        if x < self.bar().left {
            return Vec::new();
        }
        let x = x + self.scroll;
        let Some(index) = self.items.iter().position(|area| x < area.right) else {
            return Vec::new();
        };
        let key = |name: &str| Typed {
            name: name.into(),
            near: Vec::new(),
        };
        if self.screen.candidates.is_empty() {
            return vec![key(&format!("{FOLLOW}{index}"))];
        }
        let number = key(&(index + 1).to_string());
        match self.screen.selected {
            Some(_) => vec![number],
            None => vec![key("Tab"), number],
        }
    }

    fn down(&mut self, at: (f32, f32), pointer: u32, now: Instant) -> Vec<Typed> {
        if at.1 >= self.strip() {
            return self.board.down(at, pointer, now).into_iter().collect();
        }
        if at.0 >= self.close().left {
            self.closing = Some(pointer);
        } else {
            self.drag = Some(Drag {
                pointer,
                from: at.0,
                scroll: self.scroll,
                has_moved: false,
                is_stale: false,
            });
        }
        Vec::new()
    }

    fn moved(&mut self, at: (f32, f32), pointer: u32, now: Instant) {
        let (scale, end) = (self.scale, self.bar().right);
        if let Some(drag) = self.drag.as_mut().filter(|drag| drag.pointer == pointer) {
            drag.has_moved |= (at.0 - drag.from).abs() > 10.0 * scale;
            if drag.has_moved {
                let most = self.items.last().map_or(0.0, |area| area.right - end);
                let scroll = drag.scroll + drag.from - at.0;
                self.scroll = scroll.clamp(0.0, most.max(0.0));
            }
        } else {
            self.board.moved(at, pointer, now);
        }
    }

    /// 打つキーと、閉じるかどうか。
    fn up(&mut self, at: (f32, f32), pointer: u32, now: Instant) -> (Vec<Typed>, bool) {
        self.moved(at, pointer, now);
        if self.closing == Some(pointer) {
            self.closing = None;
            let area = self.close();
            return (Vec::new(), at.0 >= area.left && at.1 < area.bottom);
        }
        if let Some(drag) = self.drag.filter(|drag| drag.pointer == pointer) {
            self.drag = None;
            let is_tap = !drag.has_moved && !drag.is_stale && at.0 < self.bar().right;
            return (
                if is_tap {
                    self.choose(at.0)
                } else {
                    Vec::new()
                },
                false,
            );
        }
        let typed = self.board.up(at, pointer, now);
        (typed.into_iter().collect(), false)
    }

    fn cancel(&mut self) {
        self.board.release();
        self.drag = None;
        self.closing = None;
    }

    /// Windowsが取り消した指だけを、なかったことにする。
    fn cancel_pointer(&mut self, pointer: u32) {
        self.board.cancel(pointer);
        self.drag = self.drag.filter(|drag| drag.pointer != pointer);
        self.closing = self.closing.filter(|closing| *closing != pointer);
        self.button_drag = self.button_drag.filter(|drag| drag.0 != pointer);
    }

    fn draw(&self, canvas: &Canvas) {
        let (colors, scale) = (self.colors, self.scale);
        let whole = Area {
            left: 0.0,
            top: 0.0,
            right: self.size.0 as f32,
            bottom: self.size.1 as f32,
        };
        canvas.plate(whole, colors.back, 0.0, None);
        let strip = Area {
            bottom: self.strip(),
            ..whole
        };
        canvas.plate(strip, colors.strip, 0.0, None);
        canvas.clip(Some(self.bar()));
        for (index, (area, text)) in self.items.iter().zip(self.texts()).enumerate() {
            let area = Area {
                left: area.left - self.scroll,
                right: area.right - self.scroll,
                ..*area
            };
            if self.screen.selected == Some(index) {
                canvas.plate(area, colors.selected, 0.0, None);
            }
            canvas.text(&text, area, colors.text, 18.0 * scale);
        }
        canvas.clip(None);
        canvas.text("✕", self.close(), colors.note, 16.0 * scale);

        let look = self.board.look();
        let is_shifted = if look.is_converting {
            look.is_resizing
        } else {
            look.shift != Shift::Off
        };
        for (index, cell) in self.board.cells().iter().enumerate() {
            let is_plain = cell.key.character().is_some();
            let is_lit = cell.key.name == SHIFT && is_shifted;
            let color = if is_lit || self.board.pressed() == Some(index) {
                colors.selected
            } else if is_plain || cell.key.name == "Space" {
                colors.key
            } else {
                colors.special
            };
            canvas.plate(cell.area, color, 6.0 * scale, None);
            let is_sign = ["⇧", "⇪", "⌫"].contains(&cell.key.label.as_str());
            let size = if is_plain || is_sign { 22.0 } else { 16.0 };
            let text = if self.board.is_enabled(&cell.key) {
                colors.text
            } else {
                colors.line
            };
            canvas.text(&cell.key.label, cell.area, text, size * scale);
        }
        for (key, area, is_chosen) in self.board.choices() {
            let color = if is_chosen {
                colors.selected
            } else {
                colors.strip
            };
            canvas.plate(area, color, 0.0, Some(colors.line));
            canvas.text(&key.label, area, colors.text, 22.0 * scale);
        }
    }
}

/// 指やペンの、画面での位置。
fn point(long: LPARAM) -> POINT {
    POINT {
        x: i32::from(long.0 as i16),
        y: i32::from((long.0 >> 16) as i16),
    }
}

/// 最後の操作が、タッチかペンだったか。このとき、Windowsはマウスの矢印を消している。
fn is_touching() -> bool {
    let mut info = CURSORINFO {
        cbSize: size_of::<CURSORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetCursorInfo(&mut info) }.is_ok() && info.flags == CURSOR_SUPPRESSED
}

/// 前面のアプリで、文字を入れる縦線が出ているウィンドウ。
fn caret() -> Option<HWND> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let is_known = unsafe { GetGUIThreadInfo(0, &mut info) }.is_ok();
    (is_known && !info.hwndCaret.is_invalid()).then_some(info.hwndCaret)
}

/// 少し前に、キーかマウスかタッチの操作があったか。
fn is_active() -> bool {
    const RECENT: u32 = 1000;
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        ..Default::default()
    };
    let is_known = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    is_known && unsafe { GetTickCount() }.wrapping_sub(info.dwTime) < RECENT
}

impl App {
    /// 処理したら`true`。
    fn handle(&self, window: HWND, message: u32, wide: WPARAM, long: LPARAM) -> bool {
        match message {
            WM_PAINT if window == self.main => {
                let state = self.state.borrow();
                let (width, height) = state.size;
                Canvas::paint(window, width, height, |canvas| state.draw(canvas));
            }
            WM_PAINT => self.paint_button(),
            WM_ERASEBKGND => {}
            WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP => {
                let pointer = wide.0 as u16 as u32;
                // 手のひらと見分けられたときなど
                let is_cancelled = (wide.0 >> 16) as u32 & POINTER_MESSAGE_FLAG_CANCELED != 0;
                if message == WM_POINTERUP && is_cancelled {
                    self.cancel_pointer(pointer);
                } else if window == self.main {
                    self.touch(message, pointer, point(long));
                } else {
                    self.touch_button(message, pointer, point(long));
                }
            }
            // 出した直後に触れると、マウスの操作として届くことがある
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP => {
                self.touch_as_mouse(window, message, long)
            }
            WM_POINTERCAPTURECHANGED => {
                self.cancel_pointer(wide.0 as u16 as u32);
            }
            WM_TIMER if wide.0 == LOOK => self.look(),
            WM_TIMER if wide.0 == HOLD => {
                let typed = self.state.borrow_mut().board.tick(Instant::now());
                self.after(typed.into_iter().collect());
            }
            GLANCE => {
                let mut state = self.state.borrow_mut();
                for glance in self.glances.try_iter() {
                    state.accept(glance);
                }
                drop(state);
                self.redraw();
            }
            PASSWORD => {
                self.state.borrow_mut().set_password(wide.0 != 0);
                self.redraw();
            }
            SHOW => self.show(false),
            DOCK if wide.0 == ABN_POSCHANGED as usize => self.place(),
            WM_DISPLAYCHANGE | WM_DPICHANGED if window == self.main => {
                self.place();
                if unsafe { IsWindowVisible(self.button) }.as_bool() {
                    self.place_button();
                }
            }
            // 置いた先の画面の拡大率が違った
            WM_DPICHANGED => self.place_button(),
            _ => return false,
        }
        true
    }

    fn cancel_pointer(&self, pointer: u32) {
        self.state.borrow_mut().cancel_pointer(pointer);
        self.redraw();
    }

    fn redraw(&self) {
        let _ = unsafe { InvalidateRect(Some(self.main), None, false) };
    }

    fn touch_as_mouse(&self, window: HWND, message: u32, long: LPARAM) {
        // 普通のタッチやマウスには使われない番号
        const MOUSE: u32 = u32::MAX;
        let message = match message {
            WM_LBUTTONDOWN => WM_POINTERDOWN,
            WM_LBUTTONUP => WM_POINTERUP,
            _ => WM_POINTERUPDATE,
        };
        let mut at = point(long);
        unsafe {
            let _ = ClientToScreen(window, &mut at);
            // ウィンドウの外で離しても届くようにする
            if message == WM_POINTERDOWN {
                SetCapture(window);
            } else if message == WM_POINTERUP {
                let _ = ReleaseCapture();
            }
        }
        if window == self.main {
            self.touch(message, MOUSE, at);
        } else {
            self.touch_button(message, MOUSE, at);
        }
    }

    fn touch(&self, message: u32, pointer: u32, mut at: POINT) {
        let _ = unsafe { ScreenToClient(self.main, &mut at) };
        let (at, now) = ((at.x as f32, at.y as f32), Instant::now());
        let mut state = self.state.borrow_mut();
        // 時計の知らせは、指の知らせが続く間は届かない
        let mut typed: Vec<_> = state.board.tick(now).into_iter().collect();
        let (more, closes) = match message {
            WM_POINTERDOWN => (state.down(at, pointer, now), false),
            WM_POINTERUP => state.up(at, pointer, now),
            _ => {
                // 触れていないマウスの動きでは、描き直さない
                if state.board.pressed().is_none() && state.drag.is_none() {
                    return;
                }
                state.moved(at, pointer, now);
                (Vec::new(), false)
            }
        };
        drop(state);
        typed.extend(more);
        self.after(typed);
        if closes {
            self.hide(true);
        }
    }

    /// キーを送り、長押しの時計を合わせ、描き直す。
    fn after(&self, typed: Vec<Typed>) {
        let mut state = self.state.borrow_mut();
        let Look {
            is_on,
            is_allowed,
            is_composing,
            ..
        } = *state.board.look();
        if !typed.is_empty() {
            state.typed = Some(Instant::now());
        }
        for key in typed {
            if key.name == MODE {
                send::press(if is_on { "ImeOff" } else { "ImeOn" });
                continue;
            }
            if let Some(index) = key.name.strip_prefix(FOLLOW) {
                if index.parse().is_ok_and(|index| state.link.follow(index)) {
                    send::press(STAND_IN);
                }
                continue;
            }
            // 未確定の文字の途中にも入るように、必ずIMEに届くキーで送る
            let is_unusual = character(&key.name).is_some_and(|c| send::key_of(c).is_none());
            let needs_ime = is_composing && is_unusual;
            // オフの間は、英単語の続きを出すために、画面キーボードの英字だと伝える
            let is_letter = |c: char| c.is_ascii_alphabetic();
            let is_word = !is_on && is_allowed && character(&key.name).is_some_and(is_letter);
            // 割り当ての種類によらず文節の長さを変えるために、画面キーボードのキーだと伝える
            let is_resizing = key.name.starts_with("Shift+");
            let is_told = (needs_ime || is_word || is_resizing || is_on && !key.near.is_empty())
                && state.link.near(&key.name, key.near);
            send::press(if needs_ime && is_told {
                STAND_IN
            } else {
                &key.name
            });
        }
        let due = state.board.due();
        // 指が動くたびに合わせ直すと、いつまでも鳴らない
        let is_same = std::mem::replace(&mut state.timer, due) == due;
        drop(state);
        self.redraw();
        if is_same {
            return;
        }
        unsafe {
            match due {
                Some(due) => {
                    let left = due.saturating_duration_since(Instant::now());
                    SetTimer(Some(self.main), HOLD, left.as_millis() as u32 + 1, None);
                }
                None => {
                    let _ = KillTimer(Some(self.main), HOLD);
                }
            }
        }
    }

    /// タッチと入力欄の様子に合わせて、出したり隠したりする。
    fn look(&self) {
        let mut state = self.state.borrow_mut();
        let is_touching = is_touching();
        let caret = caret();
        if caret.is_some() && state.caret != caret {
            state.caret = caret;
            state.is_dismissed = false;
        }
        let is_known = state.focused || caret.is_some();
        if is_known {
            // 出したままのキーの色や表示も、欄に合わせて直す
            if state.set_password(false) {
                self.redraw();
            }
        } else if (state.enabled || state.is_shown)
            && (state.is_password || (is_active() && (is_touching || state.is_shown)))
        {
            // 尋ねると相手のアプリに少し手間をかけるので、要るときだけにする
            self.asker.ask();
        }
        let is_field = is_known || state.is_password;
        state.away = if is_field { 0 } else { state.away + 1 };
        // 欄から欄へ移る途中で隠さない
        let has_left = state.away >= 2;
        state.is_dismissed &= !has_left;
        let is_over = state.lonely.is_some_and(|since| since.elapsed() > LONELY);
        let (is_shown, enabled) = (state.is_shown, state.enabled && !is_over);
        let opens = enabled && !is_shown && is_touching && is_field && !state.is_dismissed;
        let closes = is_shown && state.is_automatic && (has_left || !enabled);
        drop(state);
        if opens {
            self.show(true);
        } else if closes {
            self.hide(false);
        }
        let is_shown = self.state.borrow().is_shown;
        if !is_shown && !enabled {
            unsafe { PostQuitMessage(0) };
        }
        self.show_button(enabled && is_touching && !is_shown);
    }

    fn show(&self, is_automatic: bool) {
        let mut state = self.state.borrow_mut();
        state.colors = Colors::current();
        state.is_automatic = is_automatic;
        state.is_dismissed = false;
        state.is_shown = true;
        drop(state);
        self.show_button(false);
        // 作業領域を分けてもらい、アプリの入力欄がキーの下に隠れないようにする
        if !self.state.borrow().is_docked {
            let docked = self.dock(ABM_NEW, &mut self.bar_data());
            self.state.borrow_mut().is_docked = docked;
        }
        self.place();
        let _ = unsafe { ShowWindow(self.main, SW_SHOWNOACTIVATE) };
        self.redraw();
    }

    fn hide(&self, is_dismissed: bool) {
        let mut state = self.state.borrow_mut();
        state.cancel();
        state.is_dismissed = is_dismissed;
        state.is_shown = false;
        let is_docked = std::mem::take(&mut state.is_docked);
        drop(state);
        let _ = unsafe { ShowWindow(self.main, SW_HIDE) };
        if is_docked {
            self.dock(ABM_REMOVE, &mut self.bar_data());
        }
    }

    fn bar_data(&self) -> APPBARDATA {
        APPBARDATA {
            cbSize: size_of::<APPBARDATA>() as u32,
            hWnd: self.main,
            uCallbackMessage: DOCK,
            uEdge: ABE_BOTTOM,
            ..Default::default()
        }
    }

    fn dock(&self, message: u32, data: &mut APPBARDATA) -> bool {
        unsafe { SHAppBarMessage(message, data) != 0 }
    }

    /// 前面のアプリがある画面の、全体と作業領域。
    fn monitor(&self) -> (RECT, RECT) {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            let monitor = MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY);
            let _ = GetMonitorInfoW(monitor, &mut info);
        }
        (info.rcMonitor, info.rcWork)
    }

    /// 画面の下端に置く。
    fn place(&self) {
        if !self.state.borrow().is_shown {
            return;
        }
        let (whole, work) = self.monitor();
        // 拡大率は、置いた先の画面で決まる
        let move_to = |area: &RECT| unsafe {
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let mut now = RECT::default();
            let _ = GetWindowRect(self.main, &mut now);
            if now == *area {
                return (width, height);
            }
            let flags = SWP_NOACTIVATE;
            let top = Some(HWND_TOPMOST);
            let _ = SetWindowPos(self.main, top, area.left, area.top, width, height, flags);
            (width, height)
        };
        // 出ている間に動かすと、その瞬間に触れた指が外れる
        let is_there = unsafe {
            IsWindowVisible(self.main).as_bool()
                && MonitorFromWindow(self.main, MONITOR_DEFAULTTOPRIMARY)
                    == MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY)
        };
        if !is_there {
            move_to(&RECT {
                top: whole.bottom - 1,
                ..whole
            });
        }
        let scale = unsafe { GetDpiForWindow(self.main) }.max(96) as f32 / 96.0;
        let limit = (whole.bottom - whole.top) as f32 * MAX_SCREEN / 4.0;
        let row = (ROW * scale).min(limit);
        let height = (STRIP * scale + 4.0 * row) as i32;
        let is_docked = self.state.borrow().is_docked;
        let area = if is_docked {
            let mut data = self.bar_data();
            data.rc = RECT {
                top: whole.bottom - height,
                ..whole
            };
            self.dock(ABM_QUERYPOS, &mut data);
            // タスクバーがあれば、その上に置く
            data.rc.top = data.rc.bottom - height;
            self.dock(ABM_SETPOS, &mut data);
            data.rc
        } else {
            RECT {
                top: work.bottom - height,
                ..work
            }
        };
        let size = move_to(&area);
        let mut state = self.state.borrow_mut();
        (state.scale, state.size) = (scale, size);
        let width = (size.0 as f32).min(MAX_WIDTH * scale);
        state.board.resize(Size {
            left: (size.0 as f32 - width) / 2.0,
            strip: STRIP * scale,
            width,
            row,
            gap: GAP * scale,
            min_choice: MIN_CHOICE * scale,
        });
        state.arrange_items();
        drop(state);
        self.redraw();
    }

    fn show_button(&self, is_shown: bool) {
        let is_visible = unsafe { IsWindowVisible(self.button) }.as_bool();
        if is_shown == is_visible {
            return;
        }
        if is_shown {
            self.state.borrow_mut().colors = Colors::current();
            self.place_button();
        }
        let command = if is_shown { SW_SHOWNOACTIVATE } else { SW_HIDE };
        let _ = unsafe { ShowWindow(self.button, command) };
    }

    /// 画面の右端に置く。
    fn place_button(&self) {
        let (_, work) = self.monitor();
        let scale = unsafe { GetDpiForWindow(self.button) }.max(96) as f32 / 96.0;
        let size = (BUTTON * scale) as i32;
        let room = (work.bottom - work.top - size).max(0) as f32;
        let top = work.top + (room * self.state.borrow().button_at) as i32;
        let place = Some(HWND_TOPMOST);
        let left = work.right - size;
        let _ = unsafe { SetWindowPos(self.button, place, left, top, size, size, SWP_NOACTIVATE) };
    }

    fn paint_button(&self) {
        let colors = self.state.borrow().colors;
        let mut place = RECT::default();
        let _ = unsafe { GetClientRect(self.button, &mut place) };
        let area = Area {
            left: 0.0,
            top: 0.0,
            right: place.right as f32,
            bottom: place.bottom as f32,
        };
        Canvas::paint(self.button, place.right, place.bottom, |canvas| {
            canvas.plate(area, colors.key, 0.0, Some(colors.line));
            canvas.text("あ", area, colors.text, area.width() * 0.45);
        });
    }

    /// 触れて離すと画面キーボードを出す。縦に動かすと、じゃまにならない所へ移せる。
    fn touch_button(&self, message: u32, pointer: u32, at: POINT) {
        let drag = self.state.borrow().button_drag;
        match (message, drag) {
            (WM_POINTERDOWN, _) => {
                self.state.borrow_mut().button_drag = Some((pointer, at.y, false));
            }
            (WM_POINTERUPDATE, Some((id, from, has_moved))) if id == pointer => {
                let (_, work) = self.monitor();
                let mut place = RECT::default();
                let _ = unsafe { GetClientRect(self.button, &mut place) };
                if !has_moved && (at.y - from).abs() < place.bottom / 4 {
                    return;
                }
                let room = (work.bottom - work.top - place.bottom).max(1) as f32;
                let top = (at.y - work.top - place.bottom / 2) as f32;
                let mut state = self.state.borrow_mut();
                state.button_at = (top / room).clamp(0.0, 1.0);
                state.button_drag = Some((id, from, true));
                drop(state);
                self.place_button();
            }
            (WM_POINTERUP, Some((id, _, has_moved))) if id == pointer => {
                self.state.borrow_mut().button_drag = None;
                if !has_moved {
                    self.show(false);
                }
            }
            _ => {}
        }
    }
}

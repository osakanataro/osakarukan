//! 候補の一覧を出すウィンドウ。アプリからフォーカスを奪わない。

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};

use osakarukan_ipc::Screen;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DeleteObject, EndPaint, FillRect,
    FrameRect, GetDC, GetMonitorInfoW, GetTextExtentPoint32W, HDC, HFONT, InvalidateRect,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, PAINTSTRUCT, ReleaseDC, SelectObject,
    SetBkMode, SetTextColor, TRANSPARENT, TextOutW, UpdateWindow,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, CreateWindowExW, DefWindowProcW, DestroyWindow, GA_ROOT, GetAncestor,
    HWND_TOPMOST, IsWindow, IsWindowVisible, MA_NOACTIVATE, RegisterClassExW, SW_HIDE,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos, ShowWindow, UnregisterClassW, WM_MOUSEACTIVATE,
    WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::instance;

const CLASS: PCWSTR = w!("osakarukan_candidates");

#[derive(Clone, Copy)]
struct Colors {
    text: COLORREF,
    faint: COLORREF,
    paper: COLORREF,
    selected: COLORREF,
    border: COLORREF,
}

impl Colors {
    const LIGHT: Self = Self {
        text: COLORREF(0x0020_2020),
        faint: COLORREF(0x0078_7878),
        paper: COLORREF(0x00FF_FFFF),
        selected: COLORREF(0x00F7_E6D5),
        border: COLORREF(0x00B4_B4B4),
    };
    /// 画面キーボードの候補の帯と同じ色。
    const DARK: Self = Self {
        text: COLORREF(0x00FF_FFFF),
        faint: COLORREF(0x00CC_CCCC),
        paper: COLORREF(0x0026_2626),
        selected: COLORREF(0x0073_4C2B),
        border: COLORREF(0x0060_6060),
    };

    /// Windowsの設定に合わせる。調べられなければ、明るい色にする。
    fn current() -> Self {
        let (mut light, mut size) = (1_u32, 4_u32);
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some((&raw mut light).cast()),
                Some(&mut size),
            )
        };
        if read.is_ok() && light == 0 {
            Self::DARK
        } else {
            Self::LIGHT
        }
    }
}

impl Default for Colors {
    fn default() -> Self {
        Self::LIGHT
    }
}

/// 96dpiでの寸法。
const FONT: i32 = 18;
const PADDING: i32 = 6;

#[derive(Default)]
struct Content {
    screen: Screen,
    dpi: i32,
    colors: Colors,
}

impl Content {
    fn scale(&self, length: i32) -> i32 {
        length * self.dpi / 96
    }

    /// 1行ごとの、番号、候補、添え書き。
    fn rows(&self) -> impl Iterator<Item = [String; 3]> {
        let items = self.screen.candidates.iter().enumerate();
        items.map(|(index, item)| {
            let note = if item.learned { "学習" } else { "" };
            [(index + 1).to_string(), item.text.clone(), note.into()]
        })
    }

    /// 2ページ以上あるときの、今の位置。
    fn footer(&self) -> Option<String> {
        let (page, pages) = self.screen.page;
        (pages > 1).then(|| format!("{}/{pages}", page + 1))
    }
}

thread_local! {
    // テキストサービスはスレッドに1つなので、ウィンドウの中身もスレッドに1つ
    static CONTENT: RefCell<Content> = RefCell::default();
}

/// 候補のウィンドウ、その持ち主（入力先のウィンドウ）、今の候補の番号、最後に出した文字の位置、
/// 今の入力で文字の上に出したときの、その行の位置。
pub struct Window(
    Cell<HWND>,
    Cell<HWND>,
    Cell<u32>,
    Cell<RECT>,
    Cell<Option<(i32, i32)>>,
);

/// 一覧の上端と、文字の上に出すか。`was_above`なら、下に入るようになっても上のままにする。
fn beside(place: &RECT, height: i32, area: &RECT, was_above: bool) -> (i32, bool) {
    let above = place.top - height;
    let fits_below = place.bottom + height <= area.bottom;
    if fits_below && !(was_above && above >= area.top) {
        (place.bottom, false)
    } else {
        // 文字を隠さないようにする
        (above.max(area.top), true)
    }
}

impl Window {
    pub fn new() -> Self {
        Self(
            Cell::default(),
            Cell::default(),
            Cell::default(),
            Cell::default(),
            Cell::default(),
        )
    }

    /// 新しい入力を始める。前の入力で、文字の上と下のどちらに出したかを忘れる。
    pub fn start_over(&self) {
        self.4.take();
    }

    /// 今出ている候補の、文字の位置。出ていなければ`None`。
    pub fn last_place(&self) -> Option<RECT> {
        let is_shown = unsafe { IsWindowVisible(self.0.get()) }.as_bool();
        is_shown.then(|| self.3.get())
    }

    /// 今の候補の番号。隠すか、新しい候補を出すと進む。
    pub fn number(&self) -> u32 {
        self.2.get()
    }

    /// これより前に尋ねた位置が後から届いても、出さないようにする。
    pub fn renew(&self) -> u32 {
        self.2.set(self.2.get().wrapping_add(1));
        self.2.get()
    }

    /// `place`（文字の位置）の下に出す。
    pub fn show(&self, screen: &Screen, place: RECT) {
        self.3.set(place);
        let anchor = POINT {
            x: place.left,
            y: place.bottom,
        };
        let monitor = unsafe { MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST) };
        let (mut dpi, mut unused) = (96, 96);
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused) };
        let content = Content {
            screen: screen.clone(),
            dpi: dpi as i32,
            colors: Colors::current(),
        };
        let size = measure(&content);
        CONTENT.with_borrow_mut(|current| *current = content);

        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut x, mut y) = (anchor.x, anchor.y);
        if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            let area = info.rcWork;
            x = x.min(area.right - size.cx).max(area.left);
            // 候補の数が変わるたびに、同じ行の上と下を行き来しないようにする
            let line = (place.top, place.bottom);
            let is_above;
            (y, is_above) = beside(&place, size.cy, &area, self.4.get() == Some(line));
            self.4.set(is_above.then_some(line));
        }
        // スタートメニューなどは普通のウィンドウより手前にあるので、入力先を持ち主にする。
        // 持ち主が閉じると、候補のウィンドウも消える
        let owner = unsafe { GetAncestor(GetFocus(), GA_ROOT) };
        let is_alive = unsafe { IsWindow(Some(self.0.get())) }.as_bool();
        if !is_alive || owner != self.1.get() {
            if is_alive {
                let _ = unsafe { DestroyWindow(self.0.get()) };
            }
            self.0.set(create(owner));
            self.1.set(owner);
        }
        unsafe {
            let _ = SetWindowPos(
                self.0.get(),
                Some(HWND_TOPMOST),
                x,
                y,
                size.cx,
                size.cy,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = InvalidateRect(Some(self.0.get()), None, false);
            // 描画の知らせを配らないアプリでも見えるように、待たずに描く
            let _ = UpdateWindow(self.0.get());
        }
    }

    pub fn hide(&self) {
        self.renew();
        if !self.0.get().is_invalid() {
            let _ = unsafe { ShowWindow(self.0.get(), SW_HIDE) };
        }
        // 見えない間に、入力した文字を残さない
        CONTENT.with_borrow_mut(|content| content.screen = Screen::default());
    }

    pub fn close(&self) {
        self.hide();
        let window = self.0.take();
        if !window.is_invalid() {
            unsafe {
                let _ = DestroyWindow(window);
                // DLLが外された後に呼ばれないようにする。ほかのスレッドが使用中なら残る
                let _ = UnregisterClassW(CLASS, Some(instance()));
            }
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let window = self.0.take();
        if !window.is_invalid() {
            let _ = unsafe { DestroyWindow(window) };
        }
    }
}

fn create(owner: HWND) -> HWND {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DROPSHADOW,
        lpfnWndProc: Some(procedure),
        hInstance: instance(),
        lpszClassName: CLASS,
        ..Default::default()
    };
    unsafe {
        // 登録済みなら失敗するが、そのまま使える
        RegisterClassExW(&class);
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            w!("osakarukan"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            (!owner.is_invalid()).then_some(owner),
            None,
            Some(instance()),
            None,
        )
        .unwrap_or_default()
    }
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                let dc = BeginPaint(window, &mut paint);
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    CONTENT.with_borrow(|content| draw(dc, content));
                }));
                let _ = EndPaint(window, &paint);
            }
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(window, message, w, l) },
    }
}

/// 候補の文字のフォントを選んで`run`を行う。
fn with_font<T>(dc: HDC, content: &Content, run: impl FnOnce() -> T) -> T {
    unsafe {
        let font: HFONT = CreateFontW(
            -content.scale(FONT),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            Default::default(),
            Default::default(),
            Default::default(),
            0,
            w!("Yu Gothic UI"),
        );
        let previous = SelectObject(dc, font.into());
        let result = run();
        SelectObject(dc, previous);
        let _ = DeleteObject(font.into());
        result
    }
}

fn width(dc: HDC, text: &str) -> i32 {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut size = SIZE::default();
    let _ = unsafe { GetTextExtentPoint32W(dc, &text, &mut size) };
    size.cx
}

/// 列の幅。番号、候補、添え書きの順。
fn columns(dc: HDC, content: &Content) -> [i32; 3] {
    let mut widths = [0; 3];
    for row in content.rows() {
        for (widest, text) in widths.iter_mut().zip(&row) {
            *widest = (*widest).max(width(dc, text));
        }
    }
    widths
}

fn row_height(content: &Content) -> i32 {
    content.scale(FONT + 2 * PADDING)
}

fn measure(content: &Content) -> SIZE {
    unsafe {
        let dc = GetDC(None);
        let columns = with_font(dc, content, || columns(dc, content));
        ReleaseDC(None, dc);
        let gaps = columns.iter().filter(|width| **width > 0).count() as i32 + 1;
        let rows = content.screen.candidates.len() + usize::from(content.footer().is_some());
        SIZE {
            cx: columns.iter().sum::<i32>() + gaps * 2 * content.scale(PADDING),
            cy: rows as i32 * row_height(content) + 2,
        }
    }
}

fn fill(dc: HDC, area: &RECT, color: COLORREF, frame: bool) {
    unsafe {
        let brush = CreateSolidBrush(color);
        if frame {
            FrameRect(dc, area, brush);
        } else {
            FillRect(dc, area, brush);
        }
        let _ = DeleteObject(brush.into());
    }
}

fn draw(dc: HDC, content: &Content) {
    let colors = content.colors;
    let size = measure(content);
    let whole = RECT {
        left: 0,
        top: 0,
        right: size.cx,
        bottom: size.cy,
    };
    fill(dc, &whole, colors.paper, false);
    let (height, gap) = (row_height(content), 2 * content.scale(PADDING));
    let write = |x: i32, y: i32, color: COLORREF, text: &str| unsafe {
        SetTextColor(dc, color);
        let text: Vec<u16> = text.encode_utf16().collect();
        let _ = TextOutW(dc, x, y + content.scale(PADDING) / 2, &text);
    };
    with_font(dc, content, || {
        unsafe { SetBkMode(dc, TRANSPARENT) };
        let [number_width, text_width, _] = columns(dc, content);
        let mut top = 1;
        for (index, [number, text, note]) in content.rows().enumerate() {
            if content.screen.selected == Some(index) {
                let row = RECT {
                    left: 1,
                    top,
                    right: size.cx - 1,
                    bottom: top + height,
                };
                fill(dc, &row, colors.selected, false);
            }
            write(gap, top, colors.faint, &number);
            write(gap + number_width + gap, top, colors.text, &text);
            write(
                gap + number_width + gap + text_width + gap,
                top,
                colors.faint,
                &note,
            );
            top += height;
        }
        if let Some(footer) = content.footer() {
            write(
                size.cx - gap - width(dc, &footer),
                top,
                colors.faint,
                &footer,
            );
        }
    });
    fill(dc, &whole, colors.border, true);
}

#[cfg(test)]
mod tests {
    use osakarukan_ipc::Item;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, GetPixel, GetUpdateRect,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

    use super::*;

    fn screen(count: usize) -> Screen {
        let item = |index| Item {
            text: format!("候補{index}"),
            learned: false,
        };
        Screen {
            candidates: (0..count).map(item).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn the_list_stays_on_one_side_of_the_text() {
        let area = RECT {
            left: 0,
            top: 0,
            right: 1000,
            bottom: 800,
        };
        let at = |top| RECT {
            left: 100,
            top,
            right: 110,
            bottom: top + 20,
        };
        assert_eq!(beside(&at(100), 300, &area, false), (120, false));
        assert_eq!(beside(&at(700), 300, &area, false), (400, true));
        // 短くなって下に入るようになっても、上のまま
        assert_eq!(beside(&at(700), 60, &area, true), (640, true));
        assert_eq!(beside(&at(700), 60, &area, false), (720, false));
        // 上には入らなくなったら、下に移す
        assert_eq!(beside(&at(50), 60, &area, true), (70, false));
    }

    #[test]
    fn the_list_is_drawn_at_once_and_does_not_jump() {
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTONEAREST) };
        assert!(unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool());
        let window = Window::new();
        let bottom = |count| {
            window.show(&screen(count), place(info.rcWork.bottom));
            let mut area = RECT::default();
            unsafe { GetWindowRect(window.0.get(), &mut area).unwrap() };
            // 描画の知らせを処理しなくても、描き終わっている
            assert!(!unsafe { GetUpdateRect(window.0.get(), None, false) }.as_bool());
            area.bottom
        };
        // 2件なら下に入り、9件なら入らない位置
        fn place(bottom: i32) -> RECT {
            RECT {
                left: 100,
                top: bottom - 170,
                right: 110,
                bottom: bottom - 150,
            }
        }
        let top = place(info.rcWork.bottom).top;
        assert!(bottom(2) > top);
        assert_eq!(bottom(9), top);
        assert_eq!(bottom(2), top);
        window.start_over();
        assert!(bottom(2) > top);
        window.close();
    }

    #[test]
    fn colors_follow_the_theme() {
        for colors in [Colors::LIGHT, Colors::DARK] {
            let content = Content {
                screen: Screen {
                    selected: Some(1),
                    ..screen(3)
                },
                dpi: 96,
                colors,
            };
            unsafe {
                let screen = GetDC(None);
                let dc = CreateCompatibleDC(Some(screen));
                let size = measure(&content);
                let bitmap = CreateCompatibleBitmap(screen, size.cx, size.cy);
                let previous = SelectObject(dc, bitmap.into());
                draw(dc, &content);
                let row = row_height(&content);
                assert_eq!(GetPixel(dc, 0, 0), colors.border);
                assert_eq!(GetPixel(dc, 2, 2), colors.paper);
                assert_eq!(GetPixel(dc, 2, row + 3), colors.selected);
                SelectObject(dc, previous);
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(dc);
                ReleaseDC(None, screen);
            }
        }
    }
}

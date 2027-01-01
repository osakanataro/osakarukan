//! 画面。「全般」「学習」「ユーザー辞書」「打ち直し」の4つのタブがある。

use std::cell::{Cell, RefCell};
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use osakarukan_ipc::pipe::{TEST_NAME, may_start_server};
use osakarukan_ipc::{Learned, Manage, Page, Preferences, Report, Status, Word};
use windows::Win32::Foundation::{
    COLORREF, CloseHandle, E_ACCESSDENIED, ERROR_ALREADY_EXISTS, FILETIME, GetLastError, HINSTANCE,
    HWND, LPARAM, LRESULT, RECT, SYSTEMTIME, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontIndirectW,
    CreateSolidBrush, DeleteDC, DeleteObject, GetDC, GetPixel, HBRUSH, HDC, HFONT, ReleaseDC,
    SelectObject, SetBkMode, TRANSPARENT, UpdateWindow,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, GetSaveFileNameW, OFN_FILEMUSTEXIST, OFN_HIDEREADONLY, OFN_NOCHANGEDIR,
    OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Controls::{
    BST_CHECKED, BST_UNCHECKED, EM_SETCUEBANNER, EM_SETLIMITTEXT, ICC_LISTVIEW_CLASSES,
    ICC_TAB_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, LVCF_FMT, LVCF_TEXT, LVCF_WIDTH,
    LVCFMT_LEFT, LVCOLUMNW, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_GETNEXTITEM,
    LVM_INSERTCOLUMNW, LVM_INSERTITEMW, LVM_SETCOLUMNWIDTH, LVM_SETEXTENDEDLISTVIEWSTYLE,
    LVM_SETITEMTEXTW, LVN_ITEMCHANGED, LVNI_SELECTED, LVS_EX_FULLROWSELECT, LVS_REPORT,
    LVS_SHOWSELALWAYS, NMHDR, SetWindowTheme, TCIF_TEXT, TCITEMW, TCM_GETCURSEL, TCM_INSERTITEMW,
    TCN_SELCHANGE,
};
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForWindow, SystemParametersInfoForDpi,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, Result, w};

use crate::link::Link;

/// `STATIC`で`&`をそのまま出す。
const SS_NOPREFIX: u32 = 0x80;
/// `STATIC`の文字を右に寄せる。
const SS_RIGHT: u32 = 0x2;
/// 拡大していないときの、画面の中の大きさ。
const SIZE: (i32, i32) = (620, 470);
const TITLE: PCWSTR = w!("osakarukan の設定");
const STYLES: [(&str, &str); 3] = [
    ("ms-ime", "MS-IME風"),
    ("atok", "ATOK風"),
    ("google", "Google日本語入力風"),
];

const TABS: u16 = 100;
const STYLE: u16 = 101;
const PREDICTION: u16 = 102;
const LEARNING: u16 = 103;
const LICENSES: u16 = 104;
const CORRECTION: u16 = 105;
const KEYBOARD: u16 = 106;
const MARKS: u16 = 107;
const TUNE: u16 = 108;
const UNTUNE: u16 = 109;
const TUNED: u16 = 110;
const FOLLOWING: u16 = 111;
const VERSION: u16 = 112;
const MODEL: u16 = 113;
const ADD_MODEL: u16 = 114;
const REMOVE_MODEL: u16 = 115;
const GET_MODEL: u16 = 116;
const ENGLISH: u16 = 117;

/// 追加できる、大きいモデルのファイル。
const SMALL: PCWSTR = w!(
    "https://huggingface.co/togatogah/jinen-v2-small.gguf/resolve/main/jinen-v2-small-Q5_K_M.gguf"
);
const SEARCH: u16 = 201;
const LEARNED: u16 = 202;
const DISABLE: u16 = 203;
const ENABLE: u16 = 204;
const CLEAR: u16 = 205;
const EXPORT: u16 = 206;
const FILTER: u16 = 301;
const WORDS: u16 = 302;
const READING: u16 = 303;
const SURFACE: u16 = 304;
const NOTE: u16 = 305;
const ADD: u16 = 306;
const REMOVE: u16 = 307;
const KINDS: u16 = 401;
const REVISIONS: u16 = 402;
/// 読み込む調整ファイルの大きさの上限。変換プロセスでも確かめる。
const MAX_TUNING: u64 = 400_000;

const LABEL: u16 = 900;
const MESSAGE: u16 = 901;

/// この設定画面の版。調整中の版では、インストーラーを作るときに指定した識別符が後ろに付く。
fn version() -> String {
    let number = env!("CARGO_PKG_VERSION");
    match option_env!("OSAKARUKAN_TAG") {
        Some(tag) if !tag.is_empty() => format!("バージョン {number}-{tag}"),
        _ => format!("バージョン {number}"),
    }
}

/// ファイルを選ぶ画面で扱うもの。
enum Kind {
    /// この名前で書き出す。
    Records(String),
    Tuning,
    Model,
}

/// 部品と、拡大していないときの位置。
struct Control {
    window: HWND,
    /// どのタブに出すか。`None`はいつも出す。
    tab: Option<usize>,
    at: (i32, i32, i32, i32),
    id: u16,
}

struct Window {
    main: HWND,
    link: Link,
    controls: RefCell<Vec<Control>>,
    font: Cell<HFONT>,
    /// タブの中の背景。文字の背景をこれに合わせる。
    back: Cell<HBRUSH>,
    status: RefCell<Option<Status>>,
    learned: RefCell<Vec<Learned>>,
    words: RefCell<Vec<Word>>,
    /// 一覧を作り直している間は、選択の変化を無視する。
    filling: Cell<bool>,
}

/// すでに開いている設定画面があれば、前に出して`true`。
///
/// 2つ開くと、古い方の操作で、新しい方での変更が元に戻ってしまう。
fn is_open(only: &HSTRING) -> Result<bool> {
    unsafe {
        // プロセスが終わるまで持ち続ける
        let held = match CreateMutexW(None, false, only) {
            Ok(held) => held,
            // 管理者として開かれた画面のもの。その画面では何も変えられないので、こちらも開く
            Err(error) if error.code() == E_ACCESSDENIED => return Ok(false),
            Err(error) => return Err(error),
        };
        if GetLastError() != ERROR_ALREADY_EXISTS {
            if !may_start_server() {
                // 管理者として開くと使えないので、普通に開くじゃまをしない
                let _ = CloseHandle(held);
            }
            return Ok(false);
        }
        if let Ok(other) = FindWindowW(only, None) {
            if IsIconic(other).as_bool() {
                let _ = ShowWindow(other, SW_RESTORE);
            }
            let _ = SetForegroundWindow(other);
        }
    }
    Ok(true)
}

pub fn run() -> Result<()> {
    let test = std::env::var(TEST_NAME).map_or(String::new(), |name| format!("-{name}"));
    let name = HSTRING::from(format!("osakarukan-settings{test}"));
    if is_open(&name)? {
        return Ok(());
    }
    unsafe {
        let classes = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_TAB_CLASSES,
        };
        let _ = InitCommonControlsEx(&classes);
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(procedure),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // `build.rs`が埋め込んだもの
            hIcon: LoadIconW(Some(instance), PCWSTR(1 as _))?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut c_void),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&class);
        let main = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            &name,
            TITLE,
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            None,
            None,
            Some(instance),
            None,
        )?;
        let window = Box::new(Window {
            main,
            link: Link::default(),
            controls: RefCell::default(),
            font: Cell::default(),
            back: Cell::default(),
            status: RefCell::default(),
            learned: RefCell::default(),
            words: RefCell::default(),
            filling: Cell::default(),
        });
        window.build(instance)?;
        window.arrange(None);
        // これより後は、メッセージの処理の中からも使う。`WM_NCDESTROY`で手放す
        let window = Box::into_raw(window);
        SetWindowLongPtrW(main, GWLP_USERDATA, window as isize);
        (*window).show_tab();
        let _ = ShowWindow(main, SW_SHOWNORMAL);
        (*window).load();

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            if !IsDialogMessageW(main, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    Ok(())
}

unsafe extern "system" fn procedure(
    main: HWND,
    message: u32,
    wide: WPARAM,
    long: LPARAM,
) -> LRESULT {
    let pointer = unsafe { GetWindowLongPtrW(main, GWLP_USERDATA) } as *mut Window;
    // 確認の画面を出している間にも呼ばれるので、共有の参照だけを使う
    if let Some(window) = unsafe { pointer.as_ref() } {
        match message {
            WM_COMMAND => {
                window.command(wide.0 as u16, (wide.0 >> 16) as u32);
                return LRESULT(0);
            }
            WM_NOTIFY => {
                let header = unsafe { &*(long.0 as *const NMHDR) };
                if header.code == TCN_SELCHANGE {
                    window.show_tab();
                    window.load();
                } else if header.code == LVN_ITEMCHANGED && !window.filling.get() {
                    window.update_buttons();
                }
            }
            WM_CTLCOLORSTATIC if long.0 != window.control(MESSAGE).0 as isize => {
                unsafe { SetBkMode(HDC(wide.0 as *mut c_void), TRANSPARENT) };
                return LRESULT(window.back.get().0 as isize);
            }
            WM_DPICHANGED => {
                let place = unsafe { *(long.0 as *const RECT) };
                window.arrange(Some(place));
                return LRESULT(0);
            }
            WM_NCDESTROY => unsafe {
                SetWindowLongPtrW(main, GWLP_USERDATA, 0);
                let window = Box::from_raw(pointer);
                let _ = DeleteObject(window.font.get().into());
                let _ = DeleteObject(window.back.get().into());
                PostQuitMessage(0);
            },
            _ => {}
        }
    }
    unsafe { DefWindowProcW(main, message, wide, long) }
}

/// 途中で失敗しても、前からあるファイルを壊さないように、別名で書いてから置き換える。
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".osakarukan-tmp");
    let written = std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

impl Window {
    fn build(&self, instance: HINSTANCE) -> Result<()> {
        let tabs = self.add(
            instance,
            None,
            TABS,
            w!("SysTabControl32"),
            "",
            WS_TABSTOP.0,
            (10, 10, 600, 420),
        )?;
        for (index, name) in ["全般", "学習", "ユーザー辞書", "打ち直し"]
            .into_iter()
            .enumerate()
        {
            let mut name = wide(name);
            let item = TCITEMW {
                mask: TCIF_TEXT,
                pszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            send(tabs, TCM_INSERTITEMW, index, &raw const item as isize);
        }

        let label = |tab, text: &str, at| {
            self.add(
                instance,
                Some(tab),
                LABEL,
                w!("STATIC"),
                text,
                SS_NOPREFIX,
                at,
            )
        };
        let button = |tab, id, text: &str, at| {
            self.add(
                instance,
                Some(tab),
                id,
                w!("BUTTON"),
                text,
                WS_TABSTOP.0,
                at,
            )
        };
        let check = |id, text: &str, at| {
            let style = WS_TABSTOP.0 | BS_AUTOCHECKBOX as u32;
            self.add(instance, Some(0), id, w!("BUTTON"), text, style, at)
        };
        let edit = |tab, id, hint: PCWSTR, at| {
            let style = WS_TABSTOP.0 | WS_BORDER.0 | ES_AUTOHSCROLL as u32;
            let edit = self.add(instance, Some(tab), id, w!("EDIT"), "", style, at)?;
            send(edit, EM_SETLIMITTEXT, 200, 0);
            send(edit, EM_SETCUEBANNER, 1, hint.0 as isize);
            Ok::<_, windows::core::Error>(())
        };

        label(0, "キー割り当て", (30, 54, 110, 20))?;
        let style = WS_TABSTOP.0 | WS_VSCROLL.0 | CBS_DROPDOWNLIST as u32;
        let list = self.add(
            instance,
            Some(0),
            STYLE,
            w!("COMBOBOX"),
            "",
            style,
            (145, 50, 220, 200),
        )?;
        for (_, name) in STYLES {
            let name = wide(name);
            send(list, CB_ADDSTRING, 0, name.as_ptr() as isize);
        }
        self.add(
            instance,
            Some(0),
            VERSION,
            w!("STATIC"),
            &version(),
            SS_NOPREFIX | SS_RIGHT,
            (375, 54, 220, 20),
        )?;
        check(PREDICTION, "予測変換を使う", (30, 84, 200, 24))?;
        check(
            ENGLISH,
            "画面キーボードの「A」でも、英単語の候補を出す",
            (240, 84, 355, 24),
        )?;
        check(CORRECTION, "隣のキーの打ち間違いを補う", (30, 112, 540, 24))?;
        label(
            0,
            "1文字だけ隣のキーを打ったとみて、正しい語も候補に加えます。",
            (49, 137, 530, 20),
        )?;
        check(LEARNING, "学習を使う", (30, 162, 540, 24))?;
        label(
            0,
            "オフの間は、記録も利用もしません。今までの記録は残り、オンに戻すとまた使えます。",
            (49, 186, 530, 20),
        )?;
        check(
            MARKS,
            "候補のうち、学習した語に印を付ける",
            (30, 211, 540, 24),
        )?;
        check(
            KEYBOARD,
            "タッチしたときに画面キーボードを出す",
            (30, 238, 540, 24),
        )?;
        label(
            0,
            "Windowsのタッチ キーボードも出るときは、Windowsの設定で出ないようにしてください。",
            (49, 262, 530, 20),
        )?;
        check(
            FOLLOWING,
            "画面キーボードで、確定した後に次の語の候補を出す",
            (30, 287, 540, 24),
        )?;
        label(0, "変換モデル", (30, 322, 110, 20))?;
        self.add(
            instance,
            Some(0),
            MODEL,
            w!("COMBOBOX"),
            "",
            style,
            (145, 318, 220, 200),
        )?;
        button(0, ADD_MODEL, "追加...", (375, 317, 104, 28))?;
        button(0, REMOVE_MODEL, "削除...", (485, 317, 110, 28))?;
        let get = "smallモデルをダウンロード...";
        button(0, GET_MODEL, get, (145, 350, 220, 28))?;
        button(0, TUNE, "調整ファイル...", (30, 384, 120, 28))?;
        button(0, UNTUNE, "外す", (158, 384, 70, 28))?;
        self.add(
            instance,
            Some(0),
            TUNED,
            w!("STATIC"),
            "",
            SS_NOPREFIX,
            (238, 390, 240, 20),
        )?;
        button(0, LICENSES, "ライセンス...", (485, 384, 110, 28))?;

        edit(1, SEARCH, w!("読みか表記で検索"), (25, 48, 570, 24))?;
        self.list(
            instance,
            1,
            LEARNED,
            (25, 80, 570, 265),
            &[
                ("読み", 165),
                ("表記", 165),
                ("回数", 50),
                ("最後に使った日", 105),
                ("状態", 60),
            ],
        )?;
        button(1, DISABLE, "無効にする", (25, 353, 110, 28))?;
        button(1, ENABLE, "有効に戻す", (143, 353, 110, 28))?;
        button(1, EXPORT, "記録を書き出す...", (300, 353, 140, 28))?;
        button(1, CLEAR, "すべて削除...", (485, 353, 110, 28))?;
        label(
            1,
            "無効にした語は、記録を残したまま、学習による候補に出なくなります。",
            (25, 392, 570, 20),
        )?;

        edit(2, FILTER, w!("読み、表記、メモで検索"), (25, 48, 570, 24))?;
        self.list(
            instance,
            2,
            WORDS,
            (25, 80, 570, 235),
            &[("読み", 180), ("表記", 180), ("メモ", 185)],
        )?;
        button(2, REMOVE, "削除...", (485, 323, 110, 28))?;
        label(2, "読み", (25, 366, 130, 18))?;
        label(2, "表記", (163, 366, 130, 18))?;
        label(2, "メモ（なくてもよい）", (301, 366, 176, 18))?;
        edit(2, READING, w!(""), (25, 386, 130, 24))?;
        edit(2, SURFACE, w!(""), (163, 386, 130, 24))?;
        edit(2, NOTE, w!(""), (301, 386, 176, 24))?;
        button(2, ADD, "登録", (485, 384, 110, 28))?;

        self.add(
            instance,
            Some(3),
            KINDS,
            w!("STATIC"),
            "",
            SS_NOPREFIX,
            (25, 48, 570, 40),
        )?;
        self.list(
            instance,
            3,
            REVISIONS,
            (25, 92, 570, 250),
            &[
                ("打ったキー", 85),
                ("直したキー", 85),
                ("種類", 95),
                ("回数", 50),
                ("最後の日", 90),
                ("修正の候補", 140),
            ],
        )?;
        label(
            3,
            "消してから打ち直して確定したキーの記録です。直前の1つのキーも含めて表示します。\n\
             くり返し同じように直したものを「修正の候補」に出します。\n\
             今は記録するだけで、入力には使いません。「学習」のすべて削除で一緒に消えます。",
            (25, 350, 570, 62),
        )?;

        self.add(
            instance,
            None,
            MESSAGE,
            w!("STATIC"),
            "",
            SS_NOPREFIX,
            (14, 442, 594, 20),
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn add(
        &self,
        instance: HINSTANCE,
        tab: Option<usize>,
        id: u16,
        class: PCWSTR,
        text: &str,
        style: u32,
        at: (i32, i32, i32, i32),
    ) -> Result<HWND> {
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class,
                &HSTRING::from(text),
                WS_CHILD | WS_CLIPSIBLINGS | WINDOW_STYLE(style),
                0,
                0,
                0,
                0,
                Some(self.main),
                Some(HMENU(id as usize as *mut c_void)),
                Some(instance),
                None,
            )?
        };
        let control = Control {
            window,
            tab,
            at,
            id,
        };
        self.controls.borrow_mut().push(control);
        Ok(window)
    }

    fn list(
        &self,
        instance: HINSTANCE,
        tab: usize,
        id: u16,
        at: (i32, i32, i32, i32),
        columns: &[(&str, i32)],
    ) -> Result<()> {
        let style = WS_TABSTOP.0 | WS_BORDER.0 | LVS_REPORT | LVS_SHOWSELALWAYS;
        let list = self.add(instance, Some(tab), id, w!("SysListView32"), "", style, at)?;
        let _ = unsafe { SetWindowTheme(list, w!("Explorer"), None) };
        let full = LVS_EX_FULLROWSELECT as usize;
        send(list, LVM_SETEXTENDEDLISTVIEWSTYLE, full, full as isize);
        for (index, (name, width)) in columns.iter().enumerate() {
            let mut name = wide(name);
            let column = LVCOLUMNW {
                mask: LVCF_FMT | LVCF_TEXT | LVCF_WIDTH,
                fmt: LVCFMT_LEFT,
                cx: *width,
                pszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            send(list, LVM_INSERTCOLUMNW, index, &raw const column as isize);
        }
        Ok(())
    }

    /// 画面の拡大率に合わせて、文字と部品の大きさを決める。
    fn arrange(&self, place: Option<RECT>) {
        unsafe {
            let dpi = GetDpiForWindow(self.main);
            let scale = |value: i32| value * dpi as i32 / 96;
            let mut metrics = NONCLIENTMETRICSW {
                cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
                ..Default::default()
            };
            let _ = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&raw mut metrics).cast()),
                0,
                dpi,
            );
            let font = CreateFontIndirectW(&metrics.lfMessageFont);
            let style = WINDOW_STYLE(GetWindowLongW(self.main, GWL_STYLE) as u32);
            let mut outer = RECT {
                right: scale(SIZE.0),
                bottom: scale(SIZE.1),
                ..Default::default()
            };
            let _ = AdjustWindowRectExForDpi(&mut outer, style, false, WS_EX_CONTROLPARENT, dpi);
            let mut flags = SWP_NOZORDER | SWP_NOACTIVATE;
            if place.is_none() {
                flags |= SWP_NOMOVE;
            }
            let place = place.unwrap_or_default();
            let (width, height) = (outer.right - outer.left, outer.bottom - outer.top);
            let _ = SetWindowPos(self.main, None, place.left, place.top, width, height, flags);
            for control in self.controls.borrow().iter() {
                let (x, y, width, height) = control.at;
                send(control.window, WM_SETFONT, font.0 as usize, 1);
                let _ = MoveWindow(
                    control.window,
                    scale(x),
                    scale(y),
                    scale(width),
                    scale(height),
                    true,
                );
                let columns: &[i32] = match control.id {
                    LEARNED => &[165, 165, 50, 105, 60],
                    WORDS => &[180, 180, 185],
                    REVISIONS => &[85, 85, 95, 50, 90, 140],
                    _ => &[],
                };
                for (index, width) in columns.iter().enumerate() {
                    send(
                        control.window,
                        LVM_SETCOLUMNWIDTH,
                        index,
                        scale(*width) as isize,
                    );
                }
            }
            let _ = DeleteObject(self.font.replace(font).into());
            let back = CreateSolidBrush(self.tab_color());
            let _ = DeleteObject(self.back.replace(back).into());
        }
    }

    /// タブの中の背景の色。Windowsの見た目の設定で変わるので、描かせて調べる。
    fn tab_color(&self) -> COLORREF {
        let tabs = self.control(TABS);
        unsafe {
            let mut area = RECT::default();
            let _ = GetClientRect(tabs, &mut area);
            let screen = GetDC(None);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, area.right, area.bottom);
            let previous = SelectObject(dc, bitmap.into());
            send(tabs, WM_PRINTCLIENT, dc.0 as usize, PRF_CLIENT as isize);
            let color = GetPixel(dc, area.right / 2, area.bottom / 2);
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            ReleaseDC(None, screen);
            color
        }
    }

    fn control(&self, id: u16) -> HWND {
        let controls = self.controls.borrow();
        let found = controls.iter().find(|control| control.id == id);
        found.map(|control| control.window).unwrap_or_default()
    }

    fn tab(&self) -> usize {
        send(self.control(TABS), TCM_GETCURSEL, 0, 0).max(0) as usize
    }

    fn show_tab(&self) {
        let tab = self.tab();
        let controls: Vec<(HWND, bool)> = {
            let controls = self.controls.borrow();
            let shown = |control: &Control| control.tab.is_none_or(|t| t == tab);
            controls.iter().map(|c| (c.window, shown(c))).collect()
        };
        for (window, shown) in controls {
            let _ = unsafe { ShowWindow(window, if shown { SW_SHOWNA } else { SW_HIDE }) };
        }
        // タブの枠を、ほかの部品の後ろにする
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        let tabs = self.control(TABS);
        let _ = unsafe { SetWindowPos(tabs, Some(HWND_BOTTOM), 0, 0, 0, 0, flags) };
    }

    fn say(&self, text: &str) {
        let _ = unsafe { SetWindowTextW(self.control(MESSAGE), &HSTRING::from(text)) };
    }

    /// 出ている知らせを残したまま、一覧を読み直す。
    fn keep_message(&self, load: impl Fn(&Self)) {
        let message = self.text(MESSAGE);
        load(self);
        self.say(&message);
    }

    /// 依頼を送る。失敗したら理由を画面に出す。
    fn ask(&self, request: Manage) -> Option<Report> {
        self.link
            .ask(request)
            .map_err(|reason| self.say(&reason))
            .ok()
    }

    /// 今のタブの中身を読み直す。
    fn load(&self) {
        self.say("");
        match self.tab() {
            1 => self.load_learned(),
            2 => self.load_words(),
            3 => self.load_revisions(),
            _ => {
                let report = self.ask(Manage::State);
                self.show_status(report);
            }
        }
    }

    fn show_status(&self, report: Option<Report>) {
        if let Some(Report::State(status)) = report {
            if !status.learning_works {
                self.say("学習データを読めないため、学習は止まっています。「学習」のすべて削除で直せます");
            } else if !status.words_work {
                self.say("ユーザー辞書を読めません。user.tsvの内容を確認してください");
            } else if status.model_failed {
                self.say(&format!(
                    "選んだ変換モデルを読めないため、{}を使っています",
                    with_mark(&status.bundled)
                ));
            }
            *self.status.borrow_mut() = Some(status);
        }
        // 変更できなかったときは、画面を前の状態に戻す
        let status = self.status.borrow().clone();
        for id in [
            STYLE, PREDICTION, ENGLISH, CORRECTION, LEARNING, MARKS, KEYBOARD, FOLLOWING, MODEL,
            ADD_MODEL,
        ] {
            let _ = unsafe { EnableWindow(self.control(id), status.is_some()) };
        }
        let tuning = status.as_ref().and_then(|status| status.tuning);
        let tuned = match tuning {
            Some((words, slips)) => format!("使用中：語{words}件、打ち間違い{slips}件"),
            None => "調整ファイルは使っていません".to_string(),
        };
        let _ = unsafe { SetWindowTextW(self.control(TUNED), &HSTRING::from(tuned)) };
        let _ = unsafe { EnableWindow(self.control(TUNE), status.is_some()) };
        let _ = unsafe { EnableWindow(self.control(UNTUNE), tuning.is_some()) };
        let is_added = status.as_ref().is_some_and(|status| status.model.is_some());
        let _ = unsafe { EnableWindow(self.control(REMOVE_MODEL), is_added) };
        if let Some(Status {
            preferences,
            bundled,
            models,
            model,
            ..
        }) = status
        {
            let list = self.control(MODEL);
            send(list, CB_RESETCONTENT, 0, 0);
            for name in std::iter::once(&with_mark(&bundled)).chain(&models) {
                let name = wide(name);
                send(list, CB_ADDSTRING, 0, name.as_ptr() as isize);
            }
            let current = models.iter().position(|name| Some(name) == model.as_ref());
            send(list, CB_SETCURSEL, current.map_or(0, |at| at + 1), 0);
            let style = STYLES.iter().position(|(id, _)| *id == preferences.style);
            send(self.control(STYLE), CB_SETCURSEL, style.unwrap_or(0), 0);
            for (id, on) in [
                (PREDICTION, preferences.prediction),
                (ENGLISH, preferences.english),
                (CORRECTION, preferences.correction),
                (LEARNING, preferences.learning),
                (KEYBOARD, preferences.keyboard),
                (MARKS, preferences.marks),
                (FOLLOWING, preferences.following),
            ] {
                let check = if on { BST_CHECKED } else { BST_UNCHECKED };
                send(self.control(id), BM_SETCHECK, check.0 as usize, 0);
            }
        }
    }

    fn set(&self) {
        let is_on = |id| send(self.control(id), BM_GETCHECK, 0, 0) == BST_CHECKED.0 as isize;
        let style = send(self.control(STYLE), CB_GETCURSEL, 0, 0).max(0) as usize;
        let preferences = Preferences {
            style: STYLES[style.min(STYLES.len() - 1)].0.to_string(),
            learning: is_on(LEARNING),
            prediction: is_on(PREDICTION),
            english: is_on(ENGLISH),
            correction: is_on(CORRECTION),
            keyboard: is_on(KEYBOARD),
            marks: is_on(MARKS),
            following: is_on(FOLLOWING),
        };
        self.say("");
        let report = self.ask(Manage::Set(preferences));
        if report.is_some() {
            self.say("保存しました");
        }
        self.show_status(report);
    }

    /// 変換モデルについての依頼を送る。ファイルが大きいと、しばらく待つ。
    fn change_model(&self, request: Manage, done: &str) {
        self.say("変換モデルを読み込んでいます...");
        let report = unsafe {
            let _ = UpdateWindow(self.control(MESSAGE));
            let cursor = SetCursor(LoadCursorW(None, IDC_WAIT).ok());
            let report = self.ask(request);
            SetCursor(Some(cursor));
            report
        };
        if report.is_some() {
            self.say(done);
        }
        self.show_status(report);
    }

    fn use_model(&self) {
        let index = send(self.control(MODEL), CB_GETCURSEL, 0, 0);
        let name = {
            let status = self.status.borrow();
            let models = status.as_ref().map(|status| &status.models);
            let index = usize::try_from(index - 1).ok();
            index.and_then(|index| models?.get(index).cloned())
        };
        self.change_model(Manage::UseModel { name }, "変換モデルを切り替えました");
    }

    fn add_model(&self) {
        self.say("");
        let Some(path) = self.choose_file(Kind::Model) else {
            return;
        };
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let question = format!(
            "「{file}」を、変換モデルとして追加しますか？\n\n\
             信頼できる配布元のファイルだけを追加してください。\n\
             細工されたファイルを読み込むと、このPCが害を受けるおそれがあります。"
        );
        if !self.confirm(&question) {
            return;
        }
        let name = path.file_stem().unwrap_or_default();
        let request = Manage::AddModel {
            name: name.to_string_lossy().into_owned(),
            model: path.to_string_lossy().into_owned(),
            tokenizer: None,
            moves: false,
        };
        self.change_model(request, "変換モデルを追加し、切り替えました");
    }

    fn remove_model(&self) {
        let names = {
            let status = self.status.borrow();
            let status = status.as_ref();
            status.and_then(|s| Some((s.model.clone()?, with_mark(&s.bundled))))
        };
        let Some((name, bundled)) = names else { return };
        let question = format!(
            "変換モデル「{name}」を削除して、{bundled}に戻しますか？\n\
             追加したときに選んだ、元のファイルは消えません。"
        );
        if self.confirm(&question) {
            self.change_model(Manage::RemoveModel { name }, "変換モデルを削除しました");
        }
    }

    /// ダウンロードはブラウザーに任せる。osakarukanは通信しない。
    fn get_model(&self) {
        self.say("");
        let url = unsafe { SMALL.to_string() }.unwrap_or_default();
        let question = format!(
            "変換モデル「jinen-v2-small」（約81MB）を、ブラウザーでダウンロードしますか？\n\
             同梱のモデルより大きく、変換は遅くなります。\n\n{url}\n\n\
             ダウンロードしたファイルを「追加...」で選ぶと、使えます。"
        );
        if self.confirm(&question) {
            let opened = unsafe {
                ShellExecuteW(
                    Some(self.main),
                    w!("open"),
                    SMALL,
                    None,
                    None,
                    SW_SHOWNORMAL,
                )
            };
            // 32以下は失敗
            if opened.0 as usize <= 32 {
                self.say("ブラウザーを開けませんでした");
            }
        }
    }

    fn load_learned(&self) {
        let query = self.text(SEARCH);
        let page = match self.ask(Manage::Learned { query }) {
            Some(Report::Learned(page)) => page,
            _ => Page {
                total: 0,
                items: Vec::new(),
            },
        };
        let rows = page.items.iter().map(|item| {
            vec![
                item.reading.clone(),
                item.surface.clone(),
                item.count.to_string(),
                date(item.last_used),
                if item.disabled { "無効" } else { "" }.to_string(),
            ]
        });
        self.fill(LEARNED, rows, page.total);
        *self.learned.borrow_mut() = page.items;
        self.update_buttons();
    }

    fn load_words(&self) {
        let query = self.text(FILTER);
        let page = match self.ask(Manage::Words { query }) {
            Some(Report::Words(page)) => page,
            _ => Page {
                total: 0,
                items: Vec::new(),
            },
        };
        let rows = page.items.iter().map(|item| {
            vec![
                item.reading.clone(),
                item.surface.clone(),
                item.note.clone(),
            ]
        });
        self.fill(WORDS, rows, page.total);
        *self.words.borrow_mut() = page.items;
        self.update_buttons();
    }

    fn load_revisions(&self) {
        let query = String::new();
        let Some(Report::Revisions(found)) = self.ask(Manage::Revisions { query }) else {
            return;
        };
        let all: u32 = found.kinds.iter().map(|(_, count)| count).sum();
        let kinds: Vec<String> = found
            .kinds
            .iter()
            .map(|(name, count)| format!("{name} {count}回（{}%）", count * 100 / all))
            .collect();
        let summary = if kinds.is_empty() {
            "まだ記録がありません".to_string()
        } else {
            format!("全部で{all}回：{}", kinds.join("、"))
        };
        let _ = unsafe { SetWindowTextW(self.control(KINDS), &HSTRING::from(summary)) };
        let rows = found.page.items.iter().map(|item| {
            let likely = if item.is_likely {
                format!("{} → {}", item.typed, item.meant)
            } else {
                String::new()
            };
            vec![
                item.typed.clone(),
                item.meant.clone(),
                item.kind.clone(),
                item.count.to_string(),
                date(item.last_used),
                likely,
            ]
        });
        self.fill(REVISIONS, rows, found.page.total);
    }

    fn fill(&self, id: u16, rows: impl ExactSizeIterator<Item = Vec<String>>, total: usize) {
        let list = self.control(id);
        self.filling.set(true);
        send(list, WM_SETREDRAW, 0, 0);
        send(list, LVM_DELETEALLITEMS, 0, 0);
        let shown = rows.len();
        for (row, columns) in rows.enumerate() {
            for (column, text) in columns.iter().enumerate() {
                let mut text = wide(text);
                let item = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: row as i32,
                    iSubItem: column as i32,
                    pszText: PWSTR(text.as_mut_ptr()),
                    ..Default::default()
                };
                let (message, index) = if column == 0 {
                    (LVM_INSERTITEMW, 0)
                } else {
                    (LVM_SETITEMTEXTW, row)
                };
                send(list, message, index, &raw const item as isize);
            }
        }
        send(list, WM_SETREDRAW, 1, 0);
        self.filling.set(false);
        if shown < total {
            self.say(&format!(
                "{total}件のうち{shown}件を表示しています。検索で絞り込めます"
            ));
        }
    }

    /// 一覧で選んでいる行。
    fn selected(&self, id: u16) -> Vec<usize> {
        let list = self.control(id);
        let mut rows = Vec::new();
        let mut from = usize::MAX;
        while let Ok(row) =
            usize::try_from(send(list, LVM_GETNEXTITEM, from, LVNI_SELECTED as isize))
        {
            rows.push(row);
            from = row;
        }
        rows
    }

    fn update_buttons(&self) {
        let (mut can_disable, mut can_enable) = (false, false);
        let selected = self.selected(LEARNED);
        {
            let learned = self.learned.borrow();
            for item in selected.iter().filter_map(|row| learned.get(*row)) {
                can_disable |= !item.disabled;
                can_enable |= item.disabled;
            }
        }
        let can_remove = !self.selected(WORDS).is_empty();
        for (id, can) in [
            (DISABLE, can_disable),
            (ENABLE, can_enable),
            (REMOVE, can_remove),
        ] {
            let _ = unsafe { EnableWindow(self.control(id), can) };
        }
    }

    fn command(&self, id: u16, code: u32) {
        match (id, code) {
            (STYLE, CBN_SELCHANGE)
            | (
                PREDICTION | ENGLISH | CORRECTION | LEARNING | KEYBOARD | MARKS | FOLLOWING,
                BN_CLICKED,
            ) => self.set(),
            (SEARCH, EN_CHANGE) => {
                self.say("");
                self.load_learned();
            }
            (FILTER, EN_CHANGE) => {
                self.say("");
                self.load_words();
            }
            (DISABLE, BN_CLICKED) => self.set_disabled(true),
            (ENABLE, BN_CLICKED) => self.set_disabled(false),
            (EXPORT, BN_CLICKED) => self.export(),
            (CLEAR, BN_CLICKED) => self.clear(),
            (TUNE, BN_CLICKED) => self.tune(),
            (UNTUNE, BN_CLICKED) => self.untune(),
            (MODEL, CBN_SELCHANGE) => self.use_model(),
            (ADD_MODEL, BN_CLICKED) => self.add_model(),
            (REMOVE_MODEL, BN_CLICKED) => self.remove_model(),
            (GET_MODEL, BN_CLICKED) => self.get_model(),
            (LICENSES, BN_CLICKED) => {
                if !crate::licenses::open() {
                    self.say("licenses.txtを開けません");
                }
            }
            (ADD, BN_CLICKED) => self.add_word(),
            (REMOVE, BN_CLICKED) => self.remove_words(),
            _ => {}
        }
        // Enterは、語を入力しているときだけ登録に使う
        let focus = unsafe { GetFocus() };
        let is_word = [READING, SURFACE, NOTE, ADD]
            .iter()
            .any(|id| self.control(*id) == focus);
        if id == IDOK.0 as u16 && self.tab() == 2 && is_word {
            self.add_word();
        }
    }

    fn set_disabled(&self, disabled: bool) {
        let items: Vec<Learned> = {
            let learned = self.learned.borrow();
            let rows = self.selected(LEARNED);
            let chosen = rows.iter().filter_map(|row| learned.get(*row));
            chosen
                .filter(|item| item.disabled != disabled)
                .cloned()
                .collect()
        };
        self.say("");
        let mut changed = 0;
        for item in items {
            let request = Manage::SetDisabled {
                reading: item.reading,
                surface: item.surface,
                disabled,
            };
            match self.ask(request) {
                Some(Report::Changed(true)) => changed += 1,
                Some(_) => {}
                // そこまでに変えた分を、一覧に出す
                None => return self.keep_message(Self::load_learned),
            }
        }
        self.load_learned();
        let done = if disabled {
            "無効にしました"
        } else {
            "有効に戻しました"
        };
        self.say(&format!("{changed}件を{done}"));
    }

    fn clear(&self) {
        let question = "学習した記録と打ち直しの記録を、無効にした語も含めてすべて削除し、初期状態に戻します。\n\
                        元に戻すことはできません。ユーザー辞書は消えません。\n\n削除しますか？";
        if self.confirm(question) {
            self.say("");
            if self.ask(Manage::ClearLearning).is_some() {
                self.load_learned();
                self.say("学習した記録をすべて削除しました");
            }
        }
    }

    /// 学習と打ち直しの記録を、利用者が選んだファイルに書く。
    fn export(&self) {
        let question = "学習した語と打ち直しの記録を、1つのファイルに書き出します。\n\
                        ファイルは暗号化されず、誰でも読めます。人名など、入力した語が含まれます。\n\
                        ユーザー辞書は含みません。\n\n書き出しますか？";
        if !self.confirm(question) {
            return;
        }
        self.say("");
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .map_or(0, |time| time.as_secs());
        let day = date(now as i64).replace('/', "");
        let name = format!("osakarukan-records-windows-{day}.txt");
        let Some(path) = self.choose_file(Kind::Records(name)) else {
            return;
        };
        let mut lines = Vec::new();
        loop {
            let skip = lines.len();
            let Some(Report::Export(page)) = self.ask(Manage::Export { skip }) else {
                return;
            };
            let is_last = page.items.is_empty() || skip + page.items.len() >= page.total;
            lines.extend(page.items);
            if is_last {
                break;
            }
        }
        match write_whole(&path, &(lines.join("\r\n") + "\r\n")) {
            Ok(()) => self.say("記録を書き出しました"),
            Err(_) => self.say("ファイルに書き込めません。ほかの場所を選んでください"),
        }
    }

    /// 調整ファイルを選んでもらい、変換プロセスに渡す。
    fn tune(&self) {
        self.say("");
        let Some(path) = self.choose_file(Kind::Tuning) else {
            return;
        };
        let is_small = std::fs::metadata(&path).is_ok_and(|file| file.len() <= MAX_TUNING);
        let text = std::fs::read_to_string(&path).ok().filter(|_| is_small);
        let Some(text) = text.filter(|text| !text.is_empty()) else {
            self.say("調整ファイルを読めません");
            return;
        };
        let report = self.ask(Manage::Tune { text });
        if report.is_some() {
            self.say("調整ファイルを読み込みました");
            self.show_status(report);
        }
    }

    fn untune(&self) {
        if !self.confirm(
            "調整ファイルを外して、使う前の状態に戻しますか？\n学習した記録は変わりません。",
        ) {
            return;
        }
        self.say("");
        let report = self.ask(Manage::Tune {
            text: String::new(),
        });
        if report.is_some() {
            self.say("調整ファイルを外しました");
            self.show_status(report);
        }
    }

    /// 読み込むファイルか、書き出す先を尋ねる。やめたら`None`。
    fn choose_file(&self, kind: Kind) -> Option<PathBuf> {
        let is_new = matches!(kind, Kind::Records(_));
        let (filter, extension) = match kind {
            Kind::Model => (w!("変換モデル (*.gguf)\0*.gguf\0"), w!("gguf")),
            _ => (w!("テキスト ファイル (*.txt)\0*.txt\0"), w!("txt")),
        };
        let name = match kind {
            Kind::Records(name) => name,
            _ => String::new(),
        };
        let flags = if is_new {
            OFN_OVERWRITEPROMPT
        } else {
            OFN_FILEMUSTEXIST
        };
        let mut path = wide(&name);
        path.resize(1024, 0);
        let mut request = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.main,
            lpstrFilter: filter,
            lpstrFile: PWSTR(path.as_mut_ptr()),
            nMaxFile: path.len() as u32,
            lpstrDefExt: extension,
            Flags: OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | flags,
            ..Default::default()
        };
        let is_chosen = unsafe {
            if is_new {
                GetSaveFileNameW(&mut request)
            } else {
                GetOpenFileNameW(&mut request)
            }
        };
        if !is_chosen.as_bool() {
            return None;
        }
        let length = path.iter().position(|unit| *unit == 0)?;
        Some(OsString::from_wide(&path[..length]).into())
    }

    fn add_word(&self) {
        let word = Word {
            reading: self.text(READING),
            surface: self.text(SURFACE),
            note: self.text(NOTE),
        };
        self.say("");
        let Some(Report::Changed(is_new)) = self.ask(Manage::AddWord(word)) else {
            return;
        };
        if !is_new {
            self.say("同じ読みと表記の語が、すでに登録されています");
            return;
        }
        for id in [READING, SURFACE, NOTE] {
            let _ = unsafe { SetWindowTextW(self.control(id), w!("")) };
        }
        self.load_words();
        self.say("登録しました");
        let _ = unsafe { SetFocus(Some(self.control(READING))) };
    }

    fn remove_words(&self) {
        let words: Vec<Word> = {
            let words = self.words.borrow();
            let rows = self.selected(WORDS);
            rows.iter()
                .filter_map(|row| words.get(*row))
                .cloned()
                .collect()
        };
        let question = format!("選んだ{}件をユーザー辞書から削除しますか？", words.len());
        if words.is_empty() || !self.confirm(&question) {
            return;
        }
        self.say("");
        for Word {
            reading, surface, ..
        } in words
        {
            if self.ask(Manage::RemoveWord { reading, surface }).is_none() {
                return self.keep_message(Self::load_words);
            }
        }
        self.load_words();
        self.say("削除しました");
    }

    /// 取り消せない操作の前に尋ねる。初めに選ばれているのは「いいえ」。
    fn confirm(&self, question: &str) -> bool {
        let style = MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2;
        let question = HSTRING::from(question);
        unsafe { MessageBoxW(Some(self.main), &question, TITLE, style) == IDYES }
    }

    fn text(&self, id: u16) -> String {
        let control = self.control(id);
        let mut buffer = vec![0; unsafe { GetWindowTextLengthW(control) } as usize + 1];
        let length = unsafe { GetWindowTextW(control, &mut buffer) };
        String::from_utf16_lossy(&buffer[..length as usize])
    }
}

fn send(window: HWND, message: u32, wide: usize, long: isize) -> isize {
    unsafe { SendMessageW(window, message, Some(WPARAM(wide)), Some(LPARAM(long))).0 }
}

/// 同梱のモデルの、画面に出す名前。
fn with_mark(bundled: &str) -> String {
    format!("{bundled}（同梱）")
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// 1970年からの秒数を、このPCの時刻での日付にする。
fn date(seconds: i64) -> String {
    let ticks = (seconds.max(0) as u64 + 11_644_473_600) * 10_000_000;
    let time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut world, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        if FileTimeToSystemTime(&time, &mut world).is_err()
            || SystemTimeToTzSpecificLocalTime(None, &world, &mut local).is_err()
        {
            return String::new();
        }
    }
    format!("{}/{:02}/{:02}", local.wYear, local.wMonth, local.wDay)
}

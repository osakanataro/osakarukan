//! 描画。ちらつかないように、裏で描いてから写す。

use windows::Win32::Foundation::{COLORREF, HWND, RECT};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{PCWSTR, w};

use crate::board::Area;

/// 色。Android版と同じにする。
#[derive(Clone, Copy, PartialEq)]
pub struct Colors {
    pub text: COLORREF,
    pub note: COLORREF,
    pub selected: COLORREF,
    pub line: COLORREF,
    pub strip: COLORREF,
    pub back: COLORREF,
    pub key: COLORREF,
    pub special: COLORREF,
}

const fn gray(value: u32) -> COLORREF {
    COLORREF(value << 16 | value << 8 | value)
}

impl Colors {
    const LIGHT: Self = Self {
        text: gray(0x20),
        note: gray(0x44),
        selected: COLORREF(0x00FA_E3CF),
        line: gray(0xB0),
        strip: gray(0xF5),
        back: COLORREF(0x00EA_E6E4),
        key: gray(0xFF),
        special: COLORREF(0x00D6_CFCB),
    };
    const DARK: Self = Self {
        text: gray(0xFF),
        note: gray(0xCC),
        selected: COLORREF(0x0073_4C2B),
        line: gray(0x60),
        strip: gray(0x26),
        back: gray(0x18),
        key: gray(0x3C),
        special: gray(0x2A),
    };

    /// Windowsの設定に合わせる。
    pub fn current() -> Self {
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

pub struct Canvas {
    dc: HDC,
}

impl Canvas {
    /// 裏で描く。
    pub fn paint(window: HWND, width: i32, height: i32, draw: impl FnOnce(&Canvas)) {
        let mut paint = PAINTSTRUCT::default();
        unsafe {
            let screen = BeginPaint(window, &mut paint);
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = CreateCompatibleBitmap(screen, width, height);
            let previous = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            draw(&Canvas { dc });
            let _ = BitBlt(screen, 0, 0, width, height, Some(dc), 0, 0, SRCCOPY);
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteDC(dc);
            let _ = EndPaint(window, &paint);
        }
    }

    /// 角を`round`だけ丸めて塗る。`line`があれば枠を付ける。
    pub fn plate(&self, area: Area, color: COLORREF, round: f32, line: Option<COLORREF>) {
        let place = rect(area);
        unsafe {
            let brush = CreateSolidBrush(color);
            let pen = CreatePen(PS_SOLID, 1, line.unwrap_or(color));
            let before = (
                SelectObject(self.dc, brush.into()),
                SelectObject(self.dc, pen.into()),
            );
            let round = (round * 2.0) as i32;
            let _ = RoundRect(
                self.dc,
                place.left,
                place.top,
                place.right,
                place.bottom,
                round,
                round,
            );
            SelectObject(self.dc, before.0);
            SelectObject(self.dc, before.1);
            let _ = DeleteObject(brush.into());
            let _ = DeleteObject(pen.into());
        }
    }

    pub fn text(&self, text: &str, area: Area, color: COLORREF, size: f32) {
        let mut text: Vec<u16> = text.encode_utf16().collect();
        let mut place = rect(area);
        with_font(self.dc, is_sign(&text), size, || unsafe {
            SetTextColor(self.dc, color);
            let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
            DrawTextW(self.dc, &mut text, &mut place, format);
        });
    }

    /// これより後は、`area`の外に描かない。`None`で元に戻す。
    pub fn clip(&self, area: Option<Area>) {
        unsafe {
            SelectClipRgn(self.dc, None);
            if let Some(area) = area.map(rect) {
                IntersectClipRect(self.dc, area.left, area.top, area.right, area.bottom);
            }
        }
    }
}

/// 画面に出したときの文字の幅。
pub fn text_width(text: &str, size: f32) -> f32 {
    let text: Vec<u16> = text.encode_utf16().collect();
    let mut found = Default::default();
    unsafe {
        let dc = GetDC(None);
        with_font(dc, false, size, || {
            let _ = GetTextExtentPoint32W(dc, &text, &mut found);
        });
        ReleaseDC(None, dc);
    }
    found.cx as f32
}

/// 日本語のフォントにない、キーの記号か。
fn is_sign(text: &[u16]) -> bool {
    const SIGNS: [u16; 6] = [0x21E7, 0x21EA, 0x232B, 0x25C0, 0x25B6, 0x2715];
    text.first().is_some_and(|c| SIGNS.contains(c))
}

fn with_font(dc: HDC, is_sign: bool, size: f32, run: impl FnOnce()) {
    let name: PCWSTR = if is_sign {
        w!("Segoe UI Symbol")
    } else {
        w!("Yu Gothic UI")
    };
    unsafe {
        let font = CreateFontW(
            -size as i32,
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
            CLEARTYPE_QUALITY,
            0,
            name,
        );
        let previous = SelectObject(dc, font.into());
        run();
        SelectObject(dc, previous);
        let _ = DeleteObject(font.into());
    }
}

fn rect(area: Area) -> RECT {
    RECT {
        left: area.left.round() as i32,
        top: area.top.round() as i32,
        right: area.right.round() as i32,
        bottom: area.bottom.round() as i32,
    }
}

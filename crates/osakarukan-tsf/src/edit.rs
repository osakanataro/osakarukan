//! アプリの文章の読み書き。TSFの決まりで、許可された間（編集セッション）だけ行える。

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::rc::Rc;

use osakarukan_ipc::{Again, Reply};
use windows::Win32::Foundation::{E_FAIL, HWND, POINT, RECT};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4, VT_UNKNOWN, VariantClear,
};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{
    GUID_PROP_ATTRIBUTE, GUID_PROP_INPUTSCOPE, IS_DATE_FULLDATE, IS_DIGITS, IS_NUMBER,
    IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN, IS_PASSWORD, IS_PRIVATE, IS_SEARCH,
    IS_TELEPHONE_FULLTELEPHONENUMBER, IS_TELEPHONE_LOCALNUMBER, IS_TIME_FULLTIME, IS_URL,
    ITfComposition, ITfCompositionSink, ITfContext, ITfContextComposition, ITfEditSession,
    ITfEditSession_Impl, ITfInputScope, ITfInsertAtSelection, ITfRange, InputScope, TF_AE_NONE,
    TF_ANCHOR_END, TF_ANCHOR_START, TF_CONTEXT_EDIT_CONTEXT_FLAGS, TF_DEFAULT_SELECTION,
    TF_ES_ASYNCDONTCARE, TF_ES_READ, TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_QUERYONLY, TF_SELECTION,
    TF_SELECTIONSTYLE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ES_PASSWORD, GWL_STYLE, GetClassNameW, GetCursorPos, GetWindowLongW,
};
use windows::core::{Interface, Result, implement};

use crate::local::Local;
use crate::{Alive, guard};

type Work = Box<dyn Fn(u32) -> Result<()>>;

#[implement(ITfEditSession, Agile = false)]
struct Session(Local<Work>, Alive);

impl ITfEditSession_Impl for Session_Impl {
    fn DoEditSession(&self, cookie: u32) -> Result<()> {
        guard(|| (self.0)(cookie))
    }
}

fn request(
    context: &ITfContext,
    client: u32,
    flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    work: Work,
) -> Result<()> {
    let session: ITfEditSession = Session(Local::new(work), Alive::new()).into();
    unsafe { context.RequestEditSession(client, &session, flags)?.ok() }
}

/// 文章を書き換える。すぐに反映できないアプリでは、できるようになったときに反映させる。
///
/// 書き換えを始めてから失敗したら、同じ文字が2回入らないように、やり直さない。
fn write(
    context: &ITfContext,
    client: u32,
    work: impl Fn(u32) -> Result<()> + 'static,
) -> Result<()> {
    let work = Rc::new(work);
    let has_begun = Rc::new(Cell::new(false));
    let run = |flags| {
        let (work, begun) = (work.clone(), has_begun.clone());
        let work = Box::new(move |cookie| {
            begun.set(true);
            work(cookie)
        });
        request(context, client, flags | TF_ES_READWRITE, work)
    };
    run(TF_ES_SYNC).or_else(|error| {
        if has_begun.get() {
            return Err(error);
        }
        run(TF_ES_ASYNCDONTCARE)
    })
}

/// 未確定の文字の範囲。
pub type Composition = Rc<RefCell<Option<ITfComposition>>>;

/// 今の欄での入力。欄を移るか、入力を終えると進む。
#[derive(Default)]
pub struct Turn {
    number: Cell<u32>,
    /// アプリの都合で、後回しになっている書き込みの数。
    waiting: Cell<u32>,
}

impl Turn {
    /// 後回しになっている書き込みに、未確定の文字を作らせない。後回しがあれば`true`。
    pub fn end(&self) -> bool {
        self.number.set(self.number.get().wrapping_add(1));
        self.waiting.get() > 0
    }
}

/// 後回しになったかもしれない、1つの書き込み。行われても、行われずに捨てられても、数を戻す。
struct Waiting {
    turn: Rc<Turn>,
    /// 行う前なら`None`、後回しにした後なら`Some(true)`。
    is_late: Cell<Option<bool>>,
}

impl Waiting {
    /// 書き込みを頼んだ後に、まだ行われていなければ数える。
    fn count(&self) {
        if self.is_late.get().is_none() {
            self.is_late.set(Some(true));
            self.turn.waiting.set(self.turn.waiting.get() + 1);
        }
    }

    fn done(&self) {
        if self.is_late.replace(Some(false)) == Some(true) {
            self.turn.waiting.set(self.turn.waiting.get() - 1);
        }
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.done();
    }
}

/// 文字に付ける印の番号。
#[derive(Clone, Copy)]
pub struct Marks {
    pub plain: u32,
    pub focused: u32,
}

/// 変換プロセスの返事をアプリの文章に反映する。途中まで反映して失敗したら`false`。
pub fn update(
    context: &ITfContext,
    client: u32,
    composition: &Composition,
    turn: &Rc<Turn>,
    sink: &ITfCompositionSink,
    marks: Marks,
    reply: &Rc<Reply>,
) -> Result<bool> {
    let has_changed = Rc::new(Cell::new(false));
    let editor = Editor {
        context: context.clone(),
        composition: composition.clone(),
        sink: sink.clone(),
        marks,
        has_changed: has_changed.clone(),
    };
    let (shown, now, number) = (reply.clone(), turn.clone(), turn.number.get());
    let own = composition.borrow().clone();
    let waiting = Rc::new(Waiting {
        turn: turn.clone(),
        is_late: Cell::default(),
    });
    let begun = waiting.clone();
    let work = move |cookie| {
        begun.done();
        if now.number.get() == number {
            editor.apply(cookie, &shown)
        } else {
            editor.commit_only(cookie, &shown, own.clone())
        }
    };
    match write(context, client, work) {
        Err(_) if has_changed.get() => Ok(false),
        Ok(()) => {
            waiting.count();
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

/// 候補を出す位置を調べて`show`に伝える。未確定の文字がなければ、何も伝えない。
pub fn locate(
    context: &ITfContext,
    client: u32,
    composition: &Composition,
    reply: &Reply,
    show: impl Fn(Option<RECT>) + 'static,
) -> Result<()> {
    // 文字の配置が決まってから位置を尋ねるように、別の編集セッションにする
    let (target, composition) = (context.clone(), composition.clone());
    let start = focused_start(reply);
    let find = move |cookie| {
        // 待つ間に、確定や取り消しで終わっていることがある
        let composition = composition.borrow().clone();
        if let Some(composition) = composition {
            show(position(&target, cookie, &composition, start));
        }
        Ok(())
    };
    request(
        context,
        client,
        TF_ES_ASYNCDONTCARE | TF_ES_READ,
        Box::new(find),
    )
}

/// 未確定の状態を、文字をそのまま残して終える。
pub fn finish(client: u32, composition: ITfComposition) -> Result<()> {
    let context = unsafe { composition.GetRange()?.GetContext()? };
    let target = context.clone();
    let work = move |cookie| unsafe {
        let marks = target.GetProperty(&GUID_PROP_ATTRIBUTE)?;
        let _ = marks.Clear(cookie, &composition.GetRange()?);
        composition.EndComposition(cookie)
    };
    write(&context, client, work)
}

/// 選んでいる文節の始まり（UTF-16での位置）。
fn focused_start(reply: &Reply) -> i32 {
    let parts = reply.screen.parts.iter();
    if !reply.screen.parts.iter().any(|part| part.focused) {
        return 0;
    }
    parts
        .take_while(|part| !part.focused)
        .map(|part| part.text.encode_utf16().count() as i32)
        .sum()
}

fn position(
    context: &ITfContext,
    cookie: u32,
    composition: &ITfComposition,
    start: i32,
) -> Option<RECT> {
    unsafe {
        let whole = composition.GetRange().ok()?;
        let range = part_of(&whole, cookie, start, start + 1).ok()?;
        let view = context.GetActiveView().ok()?;
        let (mut place, mut is_clipped) = (RECT::default(), false.into());
        view.GetTextExt(cookie, &range, &mut place, &mut is_clipped)
            .ok()?;
        (place != RECT::default()).then_some(place)
    }
}

/// 文字の位置が分からないときの代わり。
pub fn pointer() -> RECT {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    RECT {
        left: point.x,
        top: point.y,
        right: point.x,
        bottom: point.y + 20,
    }
}

/// `whole`の`start`から`end`まで（UTF-16での位置）の範囲。
fn part_of(whole: &ITfRange, cookie: u32, start: i32, end: i32) -> Result<ITfRange> {
    unsafe {
        let range = whole.Clone()?;
        range.Collapse(cookie, TF_ANCHOR_START)?;
        let mut moved = 0;
        range.ShiftEnd(cookie, end, &mut moved, std::ptr::null())?;
        range.ShiftStart(cookie, start, &mut moved, std::ptr::null())?;
        Ok(range)
    }
}

struct Editor {
    context: ITfContext,
    composition: Composition,
    sink: ITfCompositionSink,
    marks: Marks,
    /// アプリの文字を書き換えたか。
    has_changed: Rc<Cell<bool>>,
}

impl Editor {
    /// 欄を移った後に、前の欄に確定した文字だけを入れる。
    fn commit_only(&self, cookie: u32, reply: &Reply, own: Option<ITfComposition>) -> Result<()> {
        if reply.commit.is_empty() {
            return Ok(());
        }
        let reply = Reply {
            commit: reply.commit.clone(),
            ..Default::default()
        };
        let editor = Self {
            context: self.context.clone(),
            // 今の欄の未確定の文字には触れない
            composition: Rc::new(RefCell::new(own)),
            sink: self.sink.clone(),
            marks: self.marks,
            has_changed: self.has_changed.clone(),
        };
        editor.apply(cookie, &reply)
    }

    fn apply(&self, cookie: u32, reply: &Reply) -> Result<()> {
        if let Some(Again::Replace { text, before }) = &reply.again {
            self.adopt(cookie, text, *before)?;
        }
        let text: String = reply.screen.parts.iter().map(|p| p.text.as_str()).collect();
        if !reply.commit.is_empty() {
            let range = self.write(cookie, &reply.commit)?;
            // 印やカーソルを直せなくても、必ず終える。終えないと、次のキーが確定した文字を置き換える
            let is_at_end = unsafe {
                if let Ok(marks) = self.context.GetProperty(&GUID_PROP_ATTRIBUTE) {
                    let _ = marks.Clear(cookie, &range);
                }
                range.Collapse(cookie, TF_ANCHOR_END).is_ok()
            };
            let is_moved = is_at_end && self.select(cookie, range.clone()).is_ok();
            self.finish(cookie)?;
            if is_at_end && !is_moved && !text.is_empty() {
                // カーソルが動かなくても、続きは確定した文字の後ろに入れる
                *self.composition.borrow_mut() = Some(self.compose(cookie, &range)?);
            }
        }
        if text.is_empty() {
            if self.composition.borrow().is_some() {
                self.write(cookie, "")?;
                self.finish(cookie)?;
            }
            return Ok(());
        }

        let range = self.write(cookie, &text)?;
        let property = unsafe { self.context.GetProperty(&GUID_PROP_ATTRIBUTE)? };
        let mut start = 0;
        for part in &reply.screen.parts {
            let end = start + part.text.encode_utf16().count() as i32;
            let mark = if part.focused {
                self.marks.focused
            } else {
                self.marks.plain
            };
            let place = part_of(&range, cookie, start, end)?;
            unsafe { property.SetValue(cookie, &place, &number(mark as i32))? };
            start = end;
        }
        let cursor = text
            .chars()
            .take(reply.screen.cursor)
            .map(char::len_utf16)
            .sum::<usize>() as i32;
        self.select(cookie, part_of(&range, cookie, cursor, cursor)?)
    }

    /// 未確定の範囲の文字を置き換える。範囲がなければ、カーソルの位置に作る。
    fn write(&self, cookie: u32, text: &str) -> Result<ITfRange> {
        let current = self.composition.borrow().clone();
        let composition = match current {
            Some(composition) => composition,
            None => {
                let new = self.start(cookie)?;
                *self.composition.borrow_mut() = Some(new.clone());
                new
            }
        };
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let range = composition.GetRange()?;
            range.SetText(cookie, 0, &text)?;
            self.has_changed.set(true);
            Ok(range)
        }
    }

    /// アプリの`text`を、未確定の文字にする。`before`ならカーソルの直前、でなければ選択範囲。
    ///
    /// 調べた後に文章が変わっていたら、別の文字を消さないようにエラーにする。
    fn adopt(&self, cookie: u32, text: &str, before: bool) -> Result<()> {
        let range = selection(&self.context, cookie)?;
        if before {
            let length = text.encode_utf16().count() as i32;
            let mut moved = 0;
            unsafe {
                range.Collapse(cookie, TF_ANCHOR_START)?;
                range.ShiftStart(cookie, -length, &mut moved, std::ptr::null())?;
            }
        }
        if read(&range, cookie)?.as_deref() != Some(text) {
            return Err(E_FAIL.into());
        }
        let composition = self.compose(cookie, &range)?;
        *self.composition.borrow_mut() = Some(composition);
        Ok(())
    }

    fn start(&self, cookie: u32) -> Result<ITfComposition> {
        unsafe {
            let insert: ITfInsertAtSelection = self.context.cast()?;
            let range = insert.InsertTextAtSelection(cookie, TF_IAS_QUERYONLY, &[])?;
            self.compose(cookie, &range)
        }
    }

    fn compose(&self, cookie: u32, range: &ITfRange) -> Result<ITfComposition> {
        unsafe {
            let context: ITfContextComposition = self.context.cast()?;
            context.StartComposition(cookie, range, &self.sink)
        }
    }

    fn finish(&self, cookie: u32) -> Result<()> {
        // 先に外しておき、自分で終えたことを`OnCompositionTerminated`で区別できるようにする
        let composition = self.composition.borrow_mut().take();
        match composition {
            Some(composition) => unsafe { composition.EndComposition(cookie) },
            None => Ok(()),
        }
    }

    fn select(&self, cookie: u32, range: ITfRange) -> Result<()> {
        let mut selection = TF_SELECTION {
            range: ManuallyDrop::new(Some(range)),
            style: TF_SELECTIONSTYLE {
                ase: TF_AE_NONE,
                fInterimChar: false.into(),
            },
        };
        let result = unsafe {
            self.context
                .SetSelection(cookie, std::slice::from_ref(&selection))
        };
        unsafe { ManuallyDrop::drop(&mut selection.range) };
        result
    }
}

fn selection(context: &ITfContext, cookie: u32) -> Result<ITfRange> {
    let mut selection = [TF_SELECTION::default()];
    let mut count = 0;
    unsafe { context.GetSelection(cookie, TF_DEFAULT_SELECTION, &mut selection, &mut count)? };
    let [selection] = selection;
    ManuallyDrop::into_inner(selection.range).ok_or(E_FAIL.into())
}

/// 再変換のために調べる長さの上限（UTF-16）。
const MAX_TEXT: usize = 256;

/// 範囲の文字。長すぎれば`None`。
fn read(range: &ITfRange, cookie: u32) -> Result<Option<String>> {
    let mut buffer = [0; MAX_TEXT + 1];
    let mut length = 0;
    unsafe { range.GetText(cookie, 0, &mut buffer, &mut length)? };
    let length = length as usize;
    Ok((length <= MAX_TEXT).then(|| String::from_utf16_lossy(&buffer[..length])))
}

/// 選んでいる文字と、その前の文（最大100文字）。調べられないアプリと、長すぎる選択では`None`。
pub fn surroundings(context: &ITfContext, client: u32) -> Option<(String, String)> {
    const BEFORE: i32 = 100;
    let found = Rc::new(RefCell::new(None));
    let (result, target) = (found.clone(), context.clone());
    let work = move |cookie| {
        let range = selection(&target, cookie)?;
        let selected = read(&range, cookie)?;
        let mut moved = 0;
        unsafe {
            range.Collapse(cookie, TF_ANCHOR_START)?;
            range.ShiftStart(cookie, -BEFORE, &mut moved, std::ptr::null())?;
        }
        let before = read(&range, cookie)?.unwrap_or_default();
        *result.borrow_mut() = selected.map(|selected| (selected, before));
        Ok(())
    };
    request(context, client, TF_ES_SYNC | TF_ES_READ, Box::new(work)).ok()?;
    found.take()
}

/// 文章が変わったとの知らせの中で、カーソルが`text`の直後にあるか。調べられなければ`None`。
pub fn is_after(context: &ITfContext, cookie: u32, text: &str) -> Option<bool> {
    let range = selection(context, cookie).ok()?;
    if !unsafe { range.IsEmpty(cookie) }.ok()?.as_bool() {
        return Some(false);
    }
    let length = text.encode_utf16().count();
    if length > MAX_TEXT {
        return None;
    }
    let mut moved = 0;
    unsafe { range.ShiftStart(cookie, -(length as i32), &mut moved, std::ptr::null()) }.ok()?;
    Some(read(&range, cookie).ok()?.as_deref() == Some(text))
}

/// 整数のVARIANT。
pub fn number(value: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                Anonymous: VARIANT_0_0_0 { lVal: value },
                ..Default::default()
            }),
        },
    }
}

/// VARIANTの整数。整数でなければ0。
pub fn number_of(value: &VARIANT) -> i32 {
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        if inner.vt == VT_I4 {
            inner.Anonymous.lVal
        } else {
            0
        }
    }
}

/// 入力欄の種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Plain,
    /// シークレットウィンドウなど、記録しないことを望んでいる欄。
    Private,
    /// パスワードや暗証番号の欄。
    Password,
}

/// 種類を知らせない欄が、Windowsの標準の部品で、文字を伏せているか。
///
/// 自分で描く欄は、ここでは見分けられない。
fn is_hidden(context: &ITfContext) -> bool {
    let window = unsafe { context.GetActiveView().and_then(|view| view.GetWnd()) };
    let window = window.ok().filter(|window| !window.is_invalid());
    hides_text(window.unwrap_or_else(|| unsafe { GetFocus() }))
}

fn hides_text(window: HWND) -> bool {
    let mut name = [0; 256];
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    // `Edit`のほか、`RichEdit50W`や`WindowsForms10.EDIT.app...`など。ほかの部品では、同じ値が別の意味になる
    let name = String::from_utf16_lossy(&name[..length]).to_ascii_lowercase();
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) };
    name.contains("edit") && style & ES_PASSWORD != 0
}

/// カーソルの位置にある欄の種類。アプリの文章を読めないときは`None`。
pub fn field(context: &ITfContext, client: u32) -> Option<Field> {
    let found = Rc::new(Cell::new(None));
    let (result, target) = (found.clone(), context.clone());
    let work = move |cookie| {
        // 種類を知らせないアプリも多い
        let scopes = scopes(&target, cookie).unwrap_or_default();
        let has = |scope| scopes.contains(&scope);
        result.set(Some(
            if has(IS_PASSWORD)
                || has(IS_NUMERIC_PASSWORD)
                || has(IS_NUMERIC_PIN)
                || is_hidden(&target)
            {
                Field::Password
            } else if has(IS_PRIVATE) {
                Field::Private
            } else {
                Field::Plain
            },
        ));
        Ok(())
    };
    let _ = request(context, client, TF_ES_SYNC | TF_ES_READ, Box::new(work));
    found.get()
}

/// 移ってきた欄の種類を調べて`tell`に伝える。アプリの準備ができてから調べる。
pub fn describe(context: &ITfContext, client: u32, tell: impl Fn(osakarukan_ipc::Field) + 'static) {
    use osakarukan_ipc::Field;
    let target = context.clone();
    let work = move |cookie| {
        let scopes = scopes(&target, cookie).unwrap_or_default();
        let has = |list: &[InputScope]| list.iter().any(|scope| scopes.contains(scope));
        tell(
            if has(&[IS_PASSWORD, IS_NUMERIC_PASSWORD, IS_NUMERIC_PIN]) || is_hidden(&target) {
                Field::Password
            } else if has(&[
                IS_NUMBER,
                IS_DIGITS,
                IS_TELEPHONE_FULLTELEPHONENUMBER,
                IS_TELEPHONE_LOCALNUMBER,
                IS_DATE_FULLDATE,
                IS_TIME_FULLTIME,
            ]) {
                Field::Number
            } else if has(&[IS_SEARCH]) {
                Field::Search
            } else if has(&[IS_URL]) {
                Field::Url
            } else {
                Field::Plain
            },
        );
        Ok(())
    };
    // 調べられない欄では、画面キーボードの並びを変えない
    let _ = request(
        context,
        client,
        TF_ES_ASYNCDONTCARE | TF_ES_READ,
        Box::new(work),
    );
}

fn scopes(context: &ITfContext, cookie: u32) -> Result<Vec<InputScope>> {
    unsafe {
        let range = selection(context, cookie)?;
        let mut value = context
            .GetAppProperty(&GUID_PROP_INPUTSCOPE)?
            .GetValue(cookie, &range)?;
        let inner = &value.Anonymous.Anonymous;
        let scope = if inner.vt == VT_UNKNOWN {
            (*inner.Anonymous.punkVal).clone()
        } else {
            None
        };
        let _ = VariantClear(&mut value);
        let Some(scope) = scope else {
            return Ok(Vec::new());
        };
        let (mut list, mut count) = (std::ptr::null_mut(), 0);
        scope
            .cast::<ITfInputScope>()?
            .GetInputScopes(&mut list, &mut count)?;
        if list.is_null() {
            return Ok(Vec::new());
        }
        let found = std::slice::from_raw_parts(list, count as usize).to_vec();
        CoTaskMemFree(Some(list.cast()));
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::WPARAM;

    use super::*;

    #[test]
    fn standard_password_fields_are_recognized() {
        use windows::Win32::UI::Controls::EM_SETPASSWORDCHAR;
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::{PCWSTR, w};
        let create = |class: PCWSTR, style: i32| unsafe {
            let style = WS_POPUP | WINDOW_STYLE(style as u32);
            CreateWindowExW(
                Default::default(),
                class,
                w!(""),
                style,
                0,
                0,
                9,
                9,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let plain = create(w!("EDIT"), 0);
        let hidden = create(w!("EDIT"), ES_PASSWORD);
        let other = create(w!("BUTTON"), ES_PASSWORD);
        assert!(hides_text(hidden));
        assert!(!hides_text(plain) && !hides_text(other) && !hides_text(HWND::default()));
        // 「表示する」ボタンなどで、途中で変わる
        let set = |window, mark: usize| unsafe {
            SendMessageW(window, EM_SETPASSWORDCHAR, Some(WPARAM(mark)), None)
        };
        set(hidden, 0);
        set(plain, '*' as usize);
        assert!(!hides_text(hidden) && hides_text(plain));
        for window in [plain, hidden, other] {
            let _ = unsafe { DestroyWindow(window) };
        }
    }

    #[test]
    fn writes_are_counted_until_they_run_or_are_dropped() {
        let turn = Rc::new(Turn::default());
        let write = || {
            let is_late = Cell::default();
            let turn = turn.clone();
            Rc::new(Waiting { turn, is_late })
        };
        let (ran, forgotten, at_once) = (write(), write(), write());
        at_once.done();
        for write in [&ran, &forgotten, &at_once] {
            write.count();
        }
        assert_eq!(turn.waiting.get(), 2);
        ran.done();
        assert!(turn.end());
        drop(forgotten);
        assert!(!turn.end());
        drop((ran, at_once));
        assert!(!turn.end());
    }
}

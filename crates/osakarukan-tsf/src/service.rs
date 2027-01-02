//! テキストサービスの本体。アプリの1つのスレッドに1つ作られる。

use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::rc::Rc;

use osakarukan_ipc::pipe::keyboard_class;
use osakarukan_ipc::{Again, KEYBOARD_TITLE, Reply, Request};
use windows::Win32::Foundation::{E_UNEXPECTED, LPARAM, RECT, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, IEnumTfDisplayAttributeInfo, ITfCategoryMgr,
    ITfCompartment, ITfCompartmentEventSink, ITfCompartmentEventSink_Impl, ITfCompartmentMgr,
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
    ITfDisplayAttributeInfo, ITfDisplayAttributeProvider, ITfDisplayAttributeProvider_Impl,
    ITfDocumentMgr, ITfEditRecord, ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr,
    ITfSource, ITfTextEditSink, ITfTextEditSink_Impl, ITfTextInputProcessor,
    ITfTextInputProcessor_Impl, ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl,
    ITfThreadMgr, ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl, TS_SS_NOHIDDENTEXT,
    TS_SS_TRANSITORY,
};
use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, IsWindowVisible};
use windows::core::{
    BOOL, GUID, HSTRING, IUnknown, IUnknownImpl, Interface, Ref, Result, implement,
};

use crate::connection::{Connection, Later};
use crate::edit::{self, Composition, Field, Marks, Turn};
use crate::late::Late;
use crate::local::Local;
use crate::offer::Offer;
use crate::window::Window;
use crate::{Alive, attribute, guard, keys};

/// 後で届く候補を確かめる間隔（ミリ秒）。Windowsのタイマーで最も短い。
const LOOK_EVERY: u32 = 10;
/// 文字の位置を調べ直す間隔（ミリ秒）と回数。
const PLACE_EVERY: u32 = 30;
const PLACE_TRIES: u32 = 33;
/// 位置が分からないまま、これだけ調べ直したら（約0.3秒）、代わりの位置に候補を出す。
const PLACE_WAITS: u32 = 10;
/// 変換プロセスにつなぎ直す間隔（ミリ秒）と回数。
const TRY_EVERY: u32 = 600;
const TRIES: u32 = 20;

/// アプリとのつながり。`Activate`から`Deactivate`まで持つ。
#[derive(Clone)]
struct Active {
    manager: ITfThreadMgr,
    client: u32,
    /// フォーカスの通知の登録番号。
    cookie: Option<u32>,
    marks: Marks,
}

#[implement(
    ITfTextInputProcessorEx,
    ITfTextInputProcessor,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfDisplayAttributeProvider,
    ITfThreadMgrEventSink,
    ITfTextEditSink,
    ITfCompartmentEventSink,
    Agile = false
)]
pub struct TextService(Local<State>);

impl Deref for TextService {
    type Target = State;

    fn deref(&self) -> &State {
        &self.0
    }
}

/// 文章が変わったとの知らせを受けている欄。
struct Watched {
    context: ITfContext,
    source: ITfSource,
    cookie: u32,
}

/// アプリに渡さないキー。
#[derive(Clone, Copy)]
struct Stopped {
    key: usize,
    /// 押したことが、もう届いたか。その後は、押し続けている間の繰り返しだけを止める。
    is_pressed: bool,
}

/// TSFを呼ぶと、その中から別のメソッドが呼ばれることがある。
/// `RefCell`を借りたままTSFを呼ばないこと。
pub struct State {
    active: RefCell<Option<Active>>,
    connection: RefCell<Connection>,
    composition: Composition,
    turn: Rc<Turn>,
    window: Rc<Window>,
    /// アプリに渡している候補。
    offer: Offer,
    late: Late,
    /// 変換プロセスにつながらないときの、つなぎ直し。
    again: Late,
    /// 日本語入力がオンか。変換プロセスの状態の写し。
    on: Cell<bool>,
    /// 外から切り替えられたが、変換プロセスにまだ伝わっていない状態。次のキーで伝える。
    wanted: Cell<Option<bool>>,
    /// 日本語入力のオン/オフが、外から切り替えられた知らせの登録。
    switch: RefCell<Option<(ITfSource, u32)>>,
    /// 返事がなく、文字を残して入力を終えたときのキー。アプリに渡すと、`Enter`なら
    /// 書きかけのまま送信されうるので、IMEで止める。入力を終えたキーの繰り返しも止める。
    stopped: Cell<Option<Stopped>>,
    /// 最後に確定した文字。カーソルがその直後を離れたら空にする。
    last: RefCell<String>,
    watched: RefCell<Option<Watched>>,
    /// 今の未確定の文字を出した欄と、その内容。ほかのアプリから戻ったときに、候補を出し直す。
    latest: RefCell<Option<(ITfContext, Rc<Reply>)>>,
    _alive: Alive,
}

impl TextService {
    pub fn new() -> Self {
        let window = Rc::new(Window::new());
        Self(Local::new(State {
            active: RefCell::default(),
            connection: RefCell::default(),
            composition: Composition::default(),
            turn: Rc::default(),
            offer: Offer::new(window.clone()),
            window,
            late: Late::default(),
            again: Late::default(),
            on: Cell::new(false),
            wanted: Cell::default(),
            switch: RefCell::default(),
            stopped: Cell::default(),
            last: RefCell::default(),
            watched: RefCell::default(),
            latest: RefCell::default(),
            _alive: Alive::new(),
        }))
    }
}

impl State {
    fn active(&self) -> Result<Active> {
        self.active.borrow().clone().ok_or(E_UNEXPECTED.into())
    }

    /// 候補をしまう。
    fn hide(&self) {
        self.window.hide();
        self.offer.end();
    }

    fn ask(&self, request: &Request) -> Option<Reply> {
        self.connection.borrow_mut().request(request)
    }

    /// このアプリの、この位置で日本語を入力してよいか。記録してよいかも、ここで調べる。
    fn is_allowed(&self, context: &ITfContext, client: u32) -> bool {
        if self.composition.borrow().is_some() {
            return true;
        }
        if is_disabled(context) {
            return false;
        }
        // 調べられなければ、前に分かったことを変えない
        let field = edit::field(context, client);
        if let Some(field) = field {
            let is_private = field != Field::Plain;
            self.connection.borrow_mut().set_private(is_private);
        }
        field != Some(Field::Password)
    }

    fn is_stopped(&self, key: WPARAM, flags: LPARAM) -> bool {
        const IS_REPEATED: isize = 1 << 30;
        self.stopped.get().is_some_and(|stopped| {
            stopped.key == key.0 && (!stopped.is_pressed || flags.0 & IS_REPEATED != 0)
        })
    }

    fn stop(&self, key: WPARAM, is_pressed: bool) {
        let key = key.0;
        self.stopped.set(Some(Stopped { key, is_pressed }));
    }

    fn test(&self, context: &ITfContext, key: WPARAM, flags: LPARAM) -> Result<BOOL> {
        let Some(name) = keys::name(key.0) else {
            return Ok(false.into());
        };
        if self.is_stopped(key, flags) {
            return Ok(true.into());
        }
        self.stopped.take();
        if let Some(on) = self.wanted.take() {
            self.tell_switch(on);
        }
        // オフの間の普通の文字は、変換プロセスに尋ねるまでもなくアプリに渡す
        // 画面キーボードが出ていれば、英単語の続きを出すことがある
        let is_plain = !self.on.get() && name.chars().count() == 1;
        if is_plain && self.composition.borrow().is_none() && !is_keyboard_shown() {
            return Ok(false.into());
        }
        if !self.is_allowed(context, self.active()?.client) {
            return Ok(false.into());
        }
        let Some(reply) = self.ask(&Request::Test(name)) else {
            return Ok(self.lost(key).into());
        };
        if self.connection.borrow_mut().take_renewed() {
            // 未確定の文字を知らない相手に続きを頼むと、見えている文字が消えるので、残して終える
            if self.end_composition() {
                self.stop(key, false);
            }
        }
        // 変換プロセスが始め直されていれば、状態がずれている
        let _ = self.show_state(&self.active()?, reply.screen.on);
        if self.stopped.get().is_some() {
            return Ok(true.into());
        }
        if !reply.consumed {
            // アプリに渡るキーのことは、変換プロセスも知っている
            self.last.take();
        }
        Ok(reply.consumed.into())
    }

    fn unwatch(&self) {
        self.last.take();
        let watched = self.watched.borrow_mut().take();
        if let Some(watched) = watched {
            let _ = unsafe { watched.source.UnadviseSink(watched.cookie) };
        }
    }

    /// アプリの文字を調べて、再変換を頼む。
    fn reconvert(&self, context: &ITfContext) -> Option<Reply> {
        let (selected, before) = edit::surroundings(context, self.active().ok()?.client)?;
        let reply = self.ask(&Request::Reconvert { selected, before })?;
        reply.consumed.then_some(reply)
    }

    /// 変換プロセスを使えなくなった。見えている文字はアプリに残し、普通の入力に戻す。
    ///
    /// 残す文字があったときは、押したキーをアプリに渡さないように、`true`を返す。
    fn lost(&self, key: WPARAM) -> bool {
        self.wanted.take();
        let had_text = self.end_composition();
        if had_text {
            self.stop(key, false);
        }
        if let Ok(active) = self.active() {
            let _ = self.show_state(&active, false);
        }
        had_text
    }

    /// 未確定の文字を、見えているまま確定する。変換プロセスも持っていなければ`false`。
    fn end_composition(&self) -> bool {
        self.late.stop();
        self.hide();
        self.latest.take();
        let was_waiting = self.turn.end();
        let composition = self.composition.borrow_mut().take();
        let (Some(composition), Ok(active)) = (composition, self.active()) else {
            return was_waiting;
        };
        let _ = edit::finish(active.client, composition);
        true
    }

    /// 日本語入力のオン/オフをWindowsに伝える。
    fn show_state(&self, active: &Active, on: bool) -> Result<()> {
        if self.on.replace(on) == on {
            return Ok(());
        }
        self.tell_state(active, on)
    }

    fn tell_state(&self, active: &Active, on: bool) -> Result<()> {
        unsafe { switch_of(active)?.SetValue(active.client, &edit::number(on.into())) }
    }

    /// アプリやWindowsが、日本語入力のオン/オフを切り替えた。自分で伝えたときにも呼ばれる。
    ///
    /// この中では値を書き換えられない。変換プロセスに伝わらなければ、次のキーで合わせる。
    fn switched(&self, on: bool) {
        if self.on.replace(on) == on {
            return;
        }
        // 打ちかけの文字は、見えているまま残す
        if self.end_composition() {
            self.ask(&Request::Discard);
        }
        // 伝わったら、前に伝わらなかった切り替えは忘れる
        let is_told = self.tell_switch(on);
        self.wanted.set((!is_told).then_some(on));
    }

    fn tell_switch(&self, on: bool) -> bool {
        let key = if on { "ImeOn" } else { "ImeOff" };
        self.ask(&Request::Press(key.into())).is_some()
    }
}

/// 入力を終えるキーか。
fn is_final(name: &str) -> bool {
    let key = name.rsplit('+').next().unwrap_or_default();
    matches!(key, "Enter" | "Escape" | "Tab")
}

/// 日本語入力のオン/オフを置く場所。Windowsとアプリも読み書きする。
fn switch_of(active: &Active) -> Result<ITfCompartment> {
    let compartments: ITfCompartmentMgr = active.manager.cast()?;
    unsafe { compartments.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE) }
}

/// osakarukanの画面キーボードが出ているか。
fn is_keyboard_shown() -> bool {
    let (class, title) = (
        HSTRING::from(keyboard_class()),
        HSTRING::from(KEYBOARD_TITLE),
    );
    unsafe { FindWindowW(&class, &title).is_ok_and(|window| IsWindowVisible(window).as_bool()) }
}

/// 古い仕組みのアプリの欄か。未確定の文字のほかは、文章を調べられない。
fn is_old(context: &ITfContext) -> bool {
    // Chromiumの欄も「一時的」とするが、隠れた文字がないことも示す
    let mask = TS_SS_TRANSITORY | TS_SS_NOHIDDENTEXT;
    let status = unsafe { context.GetStatus() };
    status.is_ok_and(|status| status.dwStaticFlags & mask == TS_SS_TRANSITORY)
}

/// アプリが、ここでは文字を入れられないとしているか。
fn is_disabled(context: &ITfContext) -> bool {
    let is_set = |id| -> Result<bool> {
        let compartments: ITfCompartmentMgr = context.cast()?;
        let value = unsafe { compartments.GetCompartment(id)?.GetValue()? };
        Ok(edit::number_of(&value) != 0)
    };
    [
        &GUID_COMPARTMENT_KEYBOARD_DISABLED,
        &GUID_COMPARTMENT_EMPTYCONTEXT,
    ]
    .into_iter()
    .any(|id| is_set(id).unwrap_or(false))
}

impl TextService_Impl {
    /// 文字を入れる欄にいるかと、その種類を、画面キーボードのために知らせる。
    ///
    /// 古い仕組みのアプリでは、ボタンなどでも欄があるように見えるので、欄にいないとする。
    /// その欄は、画面キーボードがカーソルの有無で見分ける。
    fn tell_focus(&self, document: Option<&ITfDocumentMgr>) {
        let context = document.and_then(|document| unsafe { document.GetTop() }.ok());
        let field = context.filter(|context| !is_old(context) && !is_disabled(context));
        self.again.stop();
        let is_told = self.connection.borrow_mut().tell_focus(field.is_some());
        if !is_told {
            // 変換プロセスが始まるのを待つ。打鍵を待つと、画面キーボードが出ない
            let (service, left) = (self.to_object(), Cell::new(TRIES));
            self.again.start(TRY_EVERY, move || {
                left.set(left.get() - 1);
                !service.connection.borrow_mut().connect() && left.get() > 0
            });
        }
        if let (Some(context), Ok(active)) = (field, self.active()) {
            let service = self.to_object();
            edit::describe(&context, active.client, move |field| {
                service.connection.borrow_mut().tell_field(field);
            });
        }
    }

    fn press(&self, context: &ITfContext, key: WPARAM, flags: LPARAM) -> Result<BOOL> {
        // 確認をせずに送ってくるアプリもあるので、ここでも確かめる
        if !self.test(context, key, flags)?.as_bool() {
            return Ok(false.into());
        }
        if self.stopped.get().is_some() {
            self.stop(key, true);
            return Ok(true.into());
        }
        let name = keys::name(key.0).unwrap_or_default();
        let is_final = is_final(&name);
        let Some(reply) = self.ask(&Request::Press(name)) else {
            let had_text = self.lost(key);
            if had_text {
                self.stop(key, true);
            }
            return Ok(had_text.into());
        };
        let reply = if reply.again == Some(Again::Ask) {
            // 選んだ文字がないなど、再変換できなければ、キーをアプリに渡す
            let Some(reply) = self.reconvert(context) else {
                return Ok(false.into());
            };
            reply
        } else {
            reply
        };
        let active = self.active()?;
        // 状態を伝えられなくても、入力は続ける
        let _ = self.show_state(&active, reply.screen.on);
        self.show(context, &active, Rc::new(reply.clone()))?;
        if is_final && reply.consumed && self.composition.borrow().is_none() {
            // 確定に使ったEnterなどを離すのが遅れても、アプリに送信や改行をさせない
            self.stop(key, true);
        }
        Ok(reply.consumed.into())
    }

    fn show(&self, context: &ITfContext, active: &Active, reply: Rc<Reply>) -> Result<()> {
        self.late.stop();
        self.window.renew();
        if self.composition.borrow().is_none() {
            self.window.start_over();
        }
        let sink: ITfCompositionSink = self.to_interface();
        let shown = edit::update(
            context,
            active.client,
            &self.composition,
            &self.turn,
            &sink,
            active.marks,
            &reply,
        );
        if shown.is_err() && (!reply.commit.is_empty() || !reply.screen.is_typing()) {
            // 終わったはずの文字が未確定のまま残ると、次のキーで消えるので、見えているまま終える
            self.end_composition();
        }
        if !matches!(shown, Ok(true)) && self.composition.borrow().is_none() {
            // アプリに出せなかった文字を、変換プロセスだけが持ち続けないようにする
            self.hide();
            self.ask(&Request::Discard);
            return shown.map(drop);
        }
        if !reply.commit.is_empty() {
            self.watch(context, &reply.commit);
        }
        let latest = self.composition.borrow().is_some();
        let latest = latest.then(|| (context.clone(), reply.clone()));
        self.latest.replace(latest);
        self.offer_candidates(context, active, &reply);
        shown.map(drop)
    }

    /// `reply`の候補を出す。入力の途中なら、変換を加えたものが届いてから出す。
    fn offer_candidates(&self, context: &ITfContext, active: &Active, reply: &Rc<Reply>) {
        if reply.screen.is_typing() && self.connection.borrow_mut().ask_later(&Request::Suggest) {
            if !self.late.works() {
                // 届いても出せないアプリでは、予測だけでも出す
                let _ = self.show_candidates(context, active, reply);
            }
            // 予測だけを先に出すと、変換を加えたときに並びがずれる。届くまでは前の候補を残す
            let service = self.to_object();
            let (context, active) = (context.clone(), active.clone());
            self.late
                .start(LOOK_EVERY, move || service.show_later(&context, &active));
        } else {
            // 候補を出せなくても、キーは処理したので、アプリには渡さない
            let _ = self.show_candidates(context, active, reply);
        }
    }

    /// ほかのアプリから戻ったとき、未確定の文字が残っていれば、候補を出し直す。
    fn show_again(&self) {
        let latest = self.latest.borrow().clone();
        if let (Some((context, reply)), true, Ok(active)) =
            (latest, self.composition.borrow().is_some(), self.active())
        {
            self.offer_candidates(&context, &active, &reply);
        }
    }

    /// 確定した文字の直後からカーソルが離れたら、前後の語をつなげないように、知らせを受ける。
    fn watch(&self, context: &ITfContext, commit: &str) {
        let is_same = {
            let watched = self.watched.borrow();
            watched.as_ref().is_some_and(|w| w.context == *context)
        };
        if !is_same {
            self.unwatch();
            if is_old(context) {
                return;
            }
            let sink: ITfTextEditSink = self.to_interface();
            let watched = context.cast::<ITfSource>().and_then(|source| {
                let cookie = unsafe { source.AdviseSink(&ITfTextEditSink::IID, &sink)? };
                Ok(Watched {
                    context: context.clone(),
                    source,
                    cookie,
                })
            });
            *self.watched.borrow_mut() = watched.ok();
        }
        self.last.replace(commit.into());
    }

    fn show_candidates(
        &self,
        context: &ITfContext,
        active: &Active,
        reply: &Rc<Reply>,
    ) -> Result<()> {
        if reply.screen.candidates.is_empty() {
            self.hide();
            return Ok(());
        }
        let (window, shown) = (self.window.clone(), reply.clone());
        let number = window.renew();
        let is_own = self.offer.give(&active.manager, context, &reply.screen);
        if window.number() != number {
            // 渡している間に、アプリが入力を終えた
            self.offer.end();
            return Ok(());
        }
        if !is_own {
            return Ok(());
        }
        // まだ出していなければ`None`、文字の位置に出せたら`Some(true)`
        let is_placed = Rc::new(Cell::new(None));
        // 調べ直せないアプリでは、待たずに代わりの位置に出す
        let has_waited = Rc::new(Cell::new(!self.late.works()));
        let (placed, waited) = (is_placed.clone(), has_waited.clone());
        let show = move |place: Option<RECT>| {
            // 答えを待つ間に、確定したり、別の候補に替わったりしていることがある
            if window.number() != number || (place.is_none() && placed.get().is_some()) {
                return;
            }
            // 分からない間は、違う場所に一瞬出さないように待つ。すでに出ていれば、そこで中身だけを替える
            let fallback = || {
                let last = window.last_place();
                last.or_else(|| waited.get().then(edit::pointer))
            };
            if let Some(found) = place.or_else(fallback) {
                placed.set(Some(place.is_some()));
                window.show(&shown.screen, found);
            }
        };
        let (client, composition) = (active.client, self.composition.clone());
        let (context, reply) = (context.clone(), reply.clone());
        let locate = move || edit::locate(&context, client, &composition, &reply, show.clone());
        let located = locate();
        if is_placed.get() != Some(true) {
            // 文字の配置がまだ決まっていないアプリでは、少し待って調べ直す
            let tried = Cell::new(0);
            self.late.start(PLACE_EVERY, move || {
                if is_placed.get() == Some(true) {
                    return false;
                }
                tried.set(tried.get() + 1);
                if tried.get() >= PLACE_WAITS {
                    has_waited.set(true);
                }
                let _ = locate();
                tried.get() < PLACE_TRIES
            });
        }
        located
    }

    /// 変換を加えた候補が届いていれば出す。まだなら`true`。
    fn show_later(&self, context: &ITfContext, active: &Active) -> bool {
        let later = self.connection.borrow_mut().take_later();
        match later {
            Later::Waiting => return true,
            Later::Ready(reply) if self.composition.borrow().is_some() => {
                let _ = self.show_candidates(context, active, &Rc::new(reply));
            }
            _ => self.hide(),
        }
        false
    }

    fn activate(&self, manager: &ITfThreadMgr, client: u32) -> Result<()> {
        let marks = unsafe {
            let categories: ITfCategoryMgr =
                CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER)?;
            Marks {
                plain: categories.RegisterGUID(&attribute::PLAIN)?,
                focused: categories.RegisterGUID(&attribute::FOCUSED)?,
            }
        };
        let mut active = Active {
            manager: manager.clone(),
            client,
            cookie: None,
            marks,
        };
        *self.active.borrow_mut() = Some(active.clone());
        unsafe {
            let keys: ITfKeyEventSink = self.to_interface();
            manager
                .cast::<ITfKeystrokeMgr>()?
                .AdviseKeyEventSink(client, &keys, true)?;
            let focus: ITfThreadMgrEventSink = self.to_interface();
            active.cookie = Some(
                manager
                    .cast::<ITfSource>()?
                    .AdviseSink(&ITfThreadMgrEventSink::IID, &focus)?,
            );
        }
        // 前に使っていたIMEの状態が残っていると、オフなのにオンと表示される
        let _ = self.tell_state(&active, false);
        // 受け取れなくても、キーでの切り替えは使える
        let sink: ITfCompartmentEventSink = self.to_interface();
        let switch = switch_of(&active)
            .and_then(|switch| switch.cast::<ITfSource>())
            .and_then(|source| {
                let cookie = unsafe { source.AdviseSink(&ITfCompartmentEventSink::IID, &sink)? };
                Ok((source, cookie))
            });
        *self.switch.borrow_mut() = switch.ok();
        *self.active.borrow_mut() = Some(active);
        // 最初の打鍵で待たせないように、先に始めておく
        self.connection.borrow_mut().connect();
        Ok(())
    }

    fn deactivate(&self) {
        self.end_composition();
        self.again.stop();
        self.unwatch();
        self.window.close();
        let switch = self.switch.borrow_mut().take();
        if let Some((source, cookie)) = switch {
            let _ = unsafe { source.UnadviseSink(cookie) };
        }
        self.wanted.take();
        self.on.set(false);
        *self.connection.borrow_mut() = Connection::default();
        let Some(active) = self.active.borrow_mut().take() else {
            return;
        };
        unsafe {
            if let Ok(keys) = active.manager.cast::<ITfKeystrokeMgr>() {
                let _ = keys.UnadviseKeyEventSink(active.client);
            }
            if let (Ok(source), Some(cookie)) = (active.manager.cast::<ITfSource>(), active.cookie)
            {
                let _ = source.UnadviseSink(cookie);
            }
        }
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, manager: Ref<ITfThreadMgr>, client: u32) -> Result<()> {
        self.ActivateEx(manager, client, 0)
    }

    fn Deactivate(&self) -> Result<()> {
        guard(|| {
            self.deactivate();
            Ok(())
        })
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, manager: Ref<ITfThreadMgr>, client: u32, _: u32) -> Result<()> {
        guard(|| {
            let manager = manager.ok()?;
            self.activate(manager, client)
                .inspect_err(|_| self.deactivate())?;
            // 動き出す前から欄にいたときは、移った知らせが来ない
            if unsafe { manager.IsThreadFocus() }.is_ok_and(|is| is.as_bool()) {
                self.tell_focus(unsafe { manager.GetFocus() }.ok().as_ref());
            }
            Ok(())
        })
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        guard(|| {
            let document = if foreground.as_bool() {
                self.active()
                    .and_then(|active| unsafe { active.manager.GetFocus() })
                    .ok()
            } else {
                self.late.stop();
                self.hide();
                None
            };
            self.tell_focus(document.as_ref());
            if foreground.as_bool() {
                self.show_again();
            }
            Ok(())
        })
    }

    fn OnTestKeyDown(&self, context: Ref<ITfContext>, key: WPARAM, flags: LPARAM) -> Result<BOOL> {
        guard(|| self.test(context.ok()?, key, flags))
    }

    fn OnTestKeyUp(&self, _: Ref<ITfContext>, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Ok(false.into())
    }

    fn OnKeyDown(&self, context: Ref<ITfContext>, key: WPARAM, flags: LPARAM) -> Result<BOOL> {
        guard(|| self.press(context.ok()?, key, flags))
    }

    fn OnKeyUp(&self, _: Ref<ITfContext>, _: WPARAM, _: LPARAM) -> Result<BOOL> {
        Ok(false.into())
    }

    fn OnPreservedKey(&self, _: Ref<ITfContext>, _: *const GUID) -> Result<BOOL> {
        Ok(false.into())
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    /// アプリの側から未確定の状態を終えられた。文字はアプリに残るので、こちらの状態だけを消す。
    fn OnCompositionTerminated(&self, _: u32, ended: Ref<ITfComposition>) -> Result<()> {
        guard(|| {
            let current = self.composition.borrow().clone();
            // 前の欄に残した文字のことなら、今の入力を終えない
            let is_current = match (&current, ended.as_ref()) {
                (Some(current), Some(ended)) => {
                    current.cast::<IUnknown>()? == ended.cast::<IUnknown>()?
                }
                (current, _) => current.is_some(),
            };
            if is_current {
                self.composition.take();
                self.latest.take();
                self.late.stop();
                self.hide();
                self.turn.end();
                self.ask(&Request::Discard);
            }
            Ok(())
        })
    }
}

impl ITfTextEditSink_Impl for TextService_Impl {
    /// 文章かカーソルの位置が変わった。
    fn OnEndEdit(
        &self,
        context: Ref<ITfContext>,
        cookie: u32,
        _: Ref<ITfEditRecord>,
    ) -> Result<()> {
        guard(|| {
            let last = self.last.borrow().clone();
            if last.is_empty() || self.composition.borrow().is_some() {
                return Ok(());
            }
            let (context, client) = (context.ok()?, self.active()?.client);
            // 自分で入れた文字の知らせ
            if unsafe { context.InWriteSession(client) }.is_ok_and(|is| is.as_bool()) {
                return Ok(());
            }
            if edit::is_after(context, cookie, &last) == Some(false) {
                self.last.take();
                self.ask(&Request::Discard);
            }
            Ok(())
        })
    }
}

impl ITfCompartmentEventSink_Impl for TextService_Impl {
    fn OnChange(&self, id: *const GUID) -> Result<()> {
        guard(|| {
            if unsafe { id.as_ref() } == Some(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE) {
                let value = unsafe { switch_of(&self.active()?)?.GetValue()? };
                self.switched(edit::number_of(&value) != 0);
            }
            Ok(())
        })
    }
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(attribute::all())
    }

    fn GetDisplayAttributeInfo(&self, id: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        attribute::find(unsafe { id.as_ref() }.copied().unwrap_or_default())
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _: Ref<ITfDocumentMgr>) -> Result<()> {
        Ok(())
    }

    fn OnSetFocus(&self, next: Ref<ITfDocumentMgr>, _: Ref<ITfDocumentMgr>) -> Result<()> {
        guard(|| {
            // 移った先の欄に、前の欄の未確定の文字を持ち込まない
            let had_last = !self.last.borrow().is_empty();
            if self.end_composition() || had_last {
                self.ask(&Request::Discard);
            }
            self.unwatch();
            self.tell_focus(next.as_ref());
            Ok(())
        })
    }

    fn OnPushContext(&self, _: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }
}

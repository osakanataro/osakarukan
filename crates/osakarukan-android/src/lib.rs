//! Androidのアプリ（Kotlin）と変換エンジンの間。
//!
//! 依頼と返事は、Windowsのプロセス間の通信と同じ形のJSONで渡す。
//! 入力した文字は、ログに書かず、エラーの説明にも含めない。

mod session;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use jni::JNIEnv;
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring};

pub use session::{Session, Started};

/// アプリのプロセスに1つだけ置く。
static SESSION: Mutex<Option<Session>> = Mutex::new(None);

fn session() -> MutexGuard<'static, Option<Session>> {
    SESSION.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 読み込んだ変換エンジンを使う。途中で異常が起きたら、状態が壊れているので捨てる。
///
/// `None`のとき、アプリはキーをそのまま通し、エンジンを読み込み直す。
fn with_session<T>(work: impl FnOnce(&mut Session) -> T) -> Option<T> {
    let mut slot = session();
    let current = slot.as_mut()?;
    let result = catch_unwind(AssertUnwindSafe(|| work(current))).ok();
    if result.is_none() {
        *slot = None;
    }
    result
}

/// モデル、辞書、設定と学習を置くフォルダー。すでに読み込んでいれば何もしない。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_open(
    mut env: JNIEnv,
    _: JClass,
    model: JString,
    dictionary: JString,
    folder: JString,
    threads: jint,
) -> jboolean {
    let mut text = |value: &JString| env.get_string(value).map(String::from).ok();
    let (Some(model), Some(dictionary), Some(folder)) =
        (text(&model), text(&dictionary), text(&folder))
    else {
        return 0;
    };
    let mut slot = session();
    if slot.is_none() {
        let threads = threads.max(1).unsigned_abs();
        let open = || {
            Session::open(
                Path::new(&model),
                Path::new(&dictionary),
                folder.into(),
                threads,
            )
        };
        *slot = catch_unwind(open).ok().and_then(Result::ok);
    }
    slot.is_some().into()
}

fn answer(request: &str) -> Option<String> {
    match with_session(|session| session.request(request))?.ok()? {
        Started::Reply(reply) => Some(reply),
        Started::Job(job) => {
            // モデルを読み込む間も、ほかのスレッドがキーを処理できるように、エンジンを放しておく
            let done = job.run();
            with_session(|session| session.finish(done))?.ok()
        }
    }
}

/// 依頼を処理して返事を返す。処理できなければ`null`。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_request(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    let reply = env
        .get_string(&request)
        .map(String::from)
        .ok()
        .and_then(|request| answer(&request))
        .and_then(|reply| env.new_string(reply).ok());
    reply.map_or(std::ptr::null_mut(), |reply| reply.into_raw())
}

/// 入力欄が学習を望まないとき、記録しないようにする。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_setPrivate(_: JNIEnv, _: JClass, private: jboolean) {
    with_session(|session| session.set_private(private != 0));
}

/// 画面がロックされている間、利用者が覚えさせた語を候補に出さないようにする。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_setLocked(_: JNIEnv, _: JClass, locked: jboolean) {
    with_session(|session| session.set_locked(locked != 0));
}

/// キーの合間に、次の変換を少し進める。続きがあれば`false`。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_prepare(
    _: JNIEnv,
    _: JClass,
    suggests: jboolean,
) -> jboolean {
    with_session(|session| session.prepare(suggests != 0))
        .unwrap_or(true)
        .into()
}

/// 変換した後に手が空いたら、候補を求めておく。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_prepareCandidates(_: JNIEnv, _: JClass) {
    with_session(Session::prepare_candidates);
}

/// 学習を保存する。
#[unsafe(no_mangle)]
extern "system" fn Java_osakarukan_ime_Engine_save(_: JNIEnv, _: JClass) {
    with_session(Session::save);
}

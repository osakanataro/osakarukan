//! キーと設定の依頼を、変換エンジンで処理する。WindowsとAndroidで共通に使う。

mod manage;
mod models;

pub use manage::Store;
pub use models::{Done, Job};

use osakarukan_core::Source;
use osakarukan_core::engine::Engine;
use osakarukan_core::input::{Input, PAGE};
use osakarukan_core::keymap::Press;
use osakarukan_ipc::{Again, Item, Part, Reply, Request, Screen};

/// 1つの入力先からの依頼を処理する。設定の依頼は`Store::answer`で扱う。
///
/// `marks`なら、候補のうち学習した語に印を付ける。
pub fn answer(engine: &mut Engine, input: &mut Input, request: &Request, marks: bool) -> Reply {
    let mut reply = Reply::default();
    match request {
        Request::Test(key) | Request::TestTouch(key) => {
            if let Ok(press) = Press::parse(key) {
                reply.consumed = match request {
                    Request::TestTouch(_) => input.consumes_touch(engine, press),
                    _ => input.consumes(engine, press),
                };
                if !reply.consumed {
                    // アプリに渡るキーは`Press`では来ないので、ここで伝える
                    let _ = input.press(engine, press);
                }
            }
        }
        Request::Press(key) | Request::Touch { key, .. } => {
            if let Ok(press) = Press::parse(key) {
                let result = match request {
                    Request::Touch { near, .. } => input.touch(engine, press, near.clone()),
                    _ => input.press(engine, press),
                };
                match result {
                    Ok(response) => {
                        reply.consumed = response.consumed;
                        reply.commit = response.commit;
                        reply.again = response.reconvert.then_some(Again::Ask);
                    }
                    // 変換できなくても、打った文字は未確定のまま残す
                    Err(_) => reply.consumed = true,
                }
            }
        }
        Request::Suggest => input.suggest(engine),
        Request::Follow(index) => {
            if let Ok(response) = input.follow(engine, *index) {
                reply.consumed = response.consumed;
                reply.commit = response.commit;
            }
        }
        Request::Place(position) => {
            reply.consumed = input.place(engine, *position).is_ok();
        }
        Request::Discard => input.discard(),
        Request::Private(private) => input.set_private(*private),
        Request::Reconvert { selected, before } => {
            if let Ok(Some(target)) = input.reconvert(engine, selected, before) {
                reply.consumed = true;
                reply.again = Some(Again::Replace {
                    text: target.text,
                    before: target.before,
                });
            }
        }
        // 変換プロセスと`Store::answer`で扱う
        Request::Manage(_)
        | Request::Focus(_)
        | Request::Field(_)
        | Request::Near { .. }
        | Request::Watch => {}
    }
    reply.screen = screen(input, marks);
    reply
}

/// 画面に出すもの。
pub fn screen(input: &Input, marks: bool) -> Screen {
    let view = input.view();
    let page = view.selected.unwrap_or(0) / PAGE;
    Screen {
        on: input.is_on(),
        parts: view
            .parts
            .into_iter()
            .map(|part| Part {
                text: part.text,
                focused: part.focused,
            })
            .collect(),
        cursor: view.cursor,
        page: (page, view.candidates.len().div_ceil(PAGE)),
        following: view.following,
        selected: view.selected.map(|index| index % PAGE),
        candidates: view
            .candidates
            .into_iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(|item| Item {
                learned: marks && item.source == Source::Learned,
                text: item.surface,
            })
            .collect(),
    }
}

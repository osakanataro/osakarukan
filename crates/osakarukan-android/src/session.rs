use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use osakarukan_core::engine::Engine;
use osakarukan_core::input::Input;
use osakarukan_host::{Done, Job, Store, answer};
use osakarukan_ipc::{Answer, Request};

/// Androidでは同時に入力できる場所が1つなので、入力の状態も1つ。
const INPUT: u64 = 0;

pub struct Session {
    engine: Engine,
    store: Store,
    inputs: HashMap<u64, Input>,
    /// 今の入力欄が、学習を望んでいない。
    private: bool,
}

/// 依頼の結果。
pub enum Started {
    /// 返事のJSON。
    Reply(String),
    /// 時間のかかる仕事。結果を`Session::finish`に渡すと、返事になる。
    Job(Job),
}

impl Session {
    pub fn open(model: &Path, dictionary: &Path, folder: PathBuf, threads: u32) -> Result<Self> {
        let (store, engine) = Store::open(model, dictionary, folder, threads)?;
        let inputs = HashMap::from([(INPUT, Input::new(store.style())?)]);
        Ok(Self {
            engine,
            store,
            inputs,
            private: false,
        })
    }

    /// `Request`のJSONを受け取り、`Reply`か、設定の依頼なら`Answer`のJSONを返す。
    pub fn request(&mut self, request: &str) -> Result<Started> {
        let reply = match serde_json::from_str(request)? {
            Request::Manage(request) => {
                match self.store.job(&request) {
                    Some(Ok(job)) => return Ok(Started::Job(job)),
                    Some(Err(error)) => {
                        let answer = Answer::Err(error);
                        return Ok(Started::Reply(serde_json::to_string(&answer)?));
                    }
                    None => {}
                }
                let answer = self
                    .store
                    .answer(&mut self.engine, &mut self.inputs, request);
                serde_json::to_string(&answer)
            }
            request => {
                let marks = self.store.marks();
                let input = self
                    .inputs
                    .get_mut(&INPUT)
                    .context("入力の状態がありません")?;
                serde_json::to_string(&answer(&mut self.engine, input, &request, marks))
            }
        };
        Ok(Started::Reply(reply?))
    }

    /// 済んだ仕事の結果を受け取り、`Answer`のJSONを返す。
    pub fn finish(&mut self, done: Done) -> Result<String> {
        let answer = self.store.finish(&mut self.engine, &mut self.inputs, done);
        Ok(serde_json::to_string(&answer)?)
    }

    pub fn set_private(&mut self, private: bool) {
        // 利用者がキーで切り替えた状態は、入力欄の望みが変わったときだけ上書きする
        if self.private != private {
            self.private = private;
            self.inputs
                .values_mut()
                .for_each(|input| input.set_private(private));
        }
    }

    /// `suggests`なら、入力の途中で候補に出す変換も済ませる。
    pub fn prepare(&mut self, suggests: bool) {
        for input in self.inputs.values_mut() {
            // 進めておけなくても、変換キーを押したときに変換する
            let _ = if suggests {
                input.prepare_suggestion(&self.engine)
            } else {
                input.prepare(&self.engine)
            };
        }
    }

    /// 変換した後に手が空いたら、候補を求めておく。
    pub fn prepare_candidates(&mut self) {
        for input in self.inputs.values_mut() {
            // 求められなくても、一覧を開いたときに求める
            let _ = input.prepare_candidates(&self.engine);
        }
    }

    pub fn save(&mut self) {
        self.store.retry(&mut self.engine);
        if let Some(learning) = &mut self.engine.learning {
            // 保存できなくても入力は続けられる。次の機会にもう一度試す
            let _ = learning.save();
        }
    }
}

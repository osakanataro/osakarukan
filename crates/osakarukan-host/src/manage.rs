//! 設定画面からの依頼。

use std::collections::HashMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use osakarukan_core::dictionary::Dictionary;
use osakarukan_core::engine::Engine;
use osakarukan_core::file;
use osakarukan_core::input::Input;
use osakarukan_core::keymap::Style;
use osakarukan_core::learning::{self, Clause, Learning};
use osakarukan_core::protect::default_protector;
use osakarukan_core::records;
use osakarukan_core::revision::Kind;
use osakarukan_core::settings::Settings;
use osakarukan_core::tuning::Tuning;
use osakarukan_core::user_dictionary::{self, UserDictionary};
use osakarukan_ipc::{
    Answer, Learned, Manage, Page, Preferences, Report, Revision, Revisions, Status, Word,
};

use crate::models::{BUNDLED, Done, Job, Models, Work};

/// 一覧で一度に送る件数。残りは検索で絞り込む。
const MAX_ITEMS: usize = 1000;

/// 英単語の辞書。変換の辞書と同じフォルダーに置く。
const ENGLISH: &str = "english.dict";

/// 読み込んだ調整ファイルを置く名前。
const TUNING: &str = "tuning.txt";

/// 設定と、学習やユーザー辞書を置くフォルダー。
pub struct Store {
    folder: PathBuf,
    settings: Settings,
    tuning: Option<Tuning>,
    models: Models,
    /// 書き出している途中の行。何回かに分けて送る間に確定しても、ずれないように取っておく。
    export: Vec<String>,
    /// 読めなかったファイルを、手が空いたときに開き直す残りの回数。
    retries: u32,
}

impl Store {
    /// 変換エンジンを始め、保存してある設定と、学習とユーザー辞書を読み込む。
    ///
    /// `model`は同梱のモデル。学習やユーザー辞書を読めなくても、変換はできるようにする。ファイルには触れない。
    pub fn open(
        model: &Path,
        dictionary: &Path,
        folder: PathBuf,
        threads: u32,
    ) -> Result<(Self, Engine)> {
        let (models, converter) = Models::open(model, dictionary, &folder, threads)?;
        let mut engine = Engine::new(converter);
        // なくても、変換はできる
        engine.english = Dictionary::open(&dictionary.with_file_name(ENGLISH)).ok();
        let settings = Settings::load(&folder.join("settings.txt"));
        let text = std::fs::read_to_string(folder.join(TUNING)).ok();
        let tuning = text.and_then(|text| Tuning::parse(&text).ok());
        let store = Self {
            folder,
            settings,
            tuning,
            models,
            export: Vec::new(),
            retries: 30,
        };
        store.read(&mut engine);
        Ok((store, engine))
    }

    /// まだ読めていない学習とユーザー辞書を読む。
    fn read(&self, engine: &mut Engine) {
        if engine.learning.is_none() {
            let (path, limit) = (self.learning(), learning::DEFAULT_LIMIT);
            engine.learning = Learning::open(&path, default_protector(), limit).ok();
        }
        if engine.user.is_none() {
            engine.user = UserDictionary::open(&self.folder.join("user.tsv")).ok();
        }
        self.apply(engine);
    }

    /// 始めたときに読めなかった学習とユーザー辞書を、手が空いたときに開き直す。
    ///
    /// ほかのプログラムが使っていただけなら、設定画面を開かなくても使えるようになる。
    pub fn retry(&mut self, engine: &mut Engine) {
        if self.retries > 0 && (engine.learning.is_none() || engine.user.is_none()) {
            self.retries -= 1;
            self.read(engine);
        }
    }

    pub fn style(&self) -> Style {
        self.settings.style
    }

    /// タッチしたときに画面キーボードを出すか。
    pub fn keyboard(&self) -> bool {
        self.settings.keyboard
    }

    /// 確定した後に、次に来そうな語を出すか。
    pub fn following(&self) -> bool {
        self.settings.following
    }

    /// 候補のうち、学習した語に印を付けるか。
    pub fn marks(&self) -> bool {
        self.settings.marks
    }

    fn learning(&self) -> PathBuf {
        self.folder.join("learning.dat")
    }

    fn apply(&self, engine: &mut Engine) {
        engine.set_prediction_enabled(self.settings.prediction);
        engine.set_english_by_touch_enabled(self.settings.english);
        engine.set_correction_enabled(self.settings.correction);
        engine.set_following_enabled(self.settings.following);
        if let Some(learning) = &mut engine.learning {
            learning.set_enabled(self.settings.learning);
        }
        engine.set_tuning(self.tuning.as_ref().unwrap_or(&Tuning::default()));
    }

    /// 変換モデルを替える依頼なら、別のスレッドで行う仕事を返す。結果は`finish`に渡す。
    ///
    /// ほかの依頼なら`None`。`answer`で扱う。
    pub fn job(&mut self, request: &Manage) -> Option<Result<Job, String>> {
        let work = match request.clone() {
            Manage::AddModel {
                name,
                model,
                tokenizer,
                moves,
            } => Work::Add {
                name,
                model: model.into(),
                tokenizer: tokenizer.map(PathBuf::from),
                moves,
            },
            Manage::UseModel { name } => Work::Use(name),
            Manage::RemoveModel { name } => Work::Remove(name),
            _ => return None,
        };
        Some(self.models.plan(work).map_err(|error| error.to_string()))
    }

    /// `job`の結果を受け取り、モデルを替える。
    pub fn finish(
        &mut self,
        engine: &mut Engine,
        inputs: &mut HashMap<u64, Input>,
        done: Done,
    ) -> Answer {
        for input in inputs.values_mut() {
            input.drop_candidates_ahead();
        }
        self.models
            .finish(engine, done)
            .map(|()| Report::State(self.status(engine)))
            .map_err(|error| error.to_string())
    }

    pub fn answer(
        &mut self,
        engine: &mut Engine,
        inputs: &mut HashMap<u64, Input>,
        request: Manage,
    ) -> Answer {
        // 学習や設定が変わると、候補も変わる
        for input in inputs.values_mut() {
            input.drop_candidates_ahead();
        }
        if engine.learning.is_none() || engine.user.is_none() {
            // 始めたときに、ほかのプログラムが使っていて読めなかっただけのことがある
            self.read(engine);
        }
        // 画面に出すので、原因の説明は付けず、何ができなかったかだけを返す
        self.run(engine, inputs, request)
            .map_err(|error| error.to_string())
    }

    fn run(
        &mut self,
        engine: &mut Engine,
        inputs: &mut HashMap<u64, Input>,
        request: Manage,
    ) -> Result<Report> {
        const NO_LEARNING: &str = "学習データを読めません";
        const NO_WORDS: &str = "ユーザー辞書を読めません";
        Ok(match request {
            Manage::State => Report::State(self.status(engine)),
            Manage::Set(preferences) => {
                let settings = Settings {
                    style: Style::from_name(&preferences.style)
                        .context("不明なキー割り当てです")?,
                    learning: preferences.learning,
                    prediction: preferences.prediction,
                    english: preferences.english,
                    correction: preferences.correction,
                    keyboard: preferences.keyboard,
                    marks: preferences.marks,
                    following: preferences.following,
                };
                settings.save(&self.folder.join("settings.txt"))?;
                for input in inputs.values_mut() {
                    input.set_style(settings.style)?;
                }
                self.settings = settings;
                self.apply(engine);
                Report::State(self.status(engine))
            }
            Manage::Learned { query } => {
                let learning = engine.learning.as_ref().context(NO_LEARNING)?;
                Report::Learned(page(learning.list(&query)?.into_iter().map(|entry| {
                    Learned {
                        reading: entry.reading,
                        surface: entry.surface,
                        count: entry.count,
                        last_used: entry.last_used,
                        disabled: entry.disabled,
                    }
                })))
            }
            Manage::SetDisabled {
                reading,
                surface,
                disabled,
            } => {
                let learning = engine.learning.as_mut().context(NO_LEARNING)?;
                let changed = learning.set_disabled(&Clause::new(reading, surface), disabled)?;
                learning.save().context("学習データを保存できません")?;
                Report::Changed(changed)
            }
            Manage::ClearLearning => {
                match &mut engine.learning {
                    Some(learning) => learning.clear(),
                    None => Learning::reset(
                        &self.learning(),
                        default_protector(),
                        learning::DEFAULT_LIMIT,
                    )
                    .map(|learning| engine.learning = Some(learning)),
                }
                .context("学習データを削除できません")?;
                // 再変換のために覚えた読みも残さない
                for input in inputs.values_mut() {
                    input.forget();
                }
                self.export.clear();
                self.apply(engine);
                Report::Changed(true)
            }
            Manage::Tune { text } => {
                let path = self.folder.join(TUNING);
                self.tuning = if text.is_empty() {
                    match std::fs::remove_file(&path) {
                        Err(error) if error.kind() != ErrorKind::NotFound => {
                            return Err(error).context("調整ファイルを外せません");
                        }
                        _ => None,
                    }
                } else {
                    // 使えない内容なら、前の調整ファイルを残す
                    let tuning = Tuning::parse(&text)?;
                    file::replace(&path, &[text.as_bytes()])
                        .context("調整ファイルを保存できません")?;
                    Some(tuning)
                };
                self.apply(engine);
                Report::State(self.status(engine))
            }
            Manage::AddModel { .. } | Manage::UseModel { .. } | Manage::RemoveModel { .. } => {
                bail!("変換モデルの依頼は`job`で扱う")
            }
            Manage::Export { skip } => {
                let learning = engine.learning.as_ref().context(NO_LEARNING)?;
                if skip == 0 || self.export.is_empty() {
                    self.export = records::export(learning)?;
                }
                let lines = self.export.iter().skip(skip).take(MAX_ITEMS);
                let page = Page {
                    total: self.export.len(),
                    items: lines.cloned().collect(),
                };
                if skip + page.items.len() >= page.total {
                    self.export.clear();
                }
                Report::Export(page)
            }
            Manage::Revisions { query } => {
                let learning = engine.learning.as_ref().context(NO_LEARNING)?;
                Report::Revisions(revisions(learning, &query)?)
            }
            Manage::Words { query } => {
                let words = engine.user.as_ref().context(NO_WORDS)?;
                Report::Words(page(words.list(&query).into_iter().map(|word| Word {
                    reading: word.reading.clone(),
                    surface: word.surface.clone(),
                    note: word.note.clone(),
                })))
            }
            Manage::AddWord(word) => {
                let word = user_dictionary::Word::new(&word.reading, &word.surface, &word.note)?;
                Report::Changed(engine.user.as_mut().context(NO_WORDS)?.add(word)?)
            }
            Manage::RemoveWord { reading, surface } => {
                let words = engine.user.as_mut().context(NO_WORDS)?;
                Report::Changed(words.remove(&reading, &surface)?)
            }
        })
    }

    fn status(&self, engine: &Engine) -> Status {
        Status {
            preferences: Preferences {
                style: self.settings.style.name().to_string(),
                learning: self.settings.learning,
                prediction: self.settings.prediction,
                english: self.settings.english,
                correction: self.settings.correction,
                keyboard: self.settings.keyboard,
                marks: self.settings.marks,
                following: self.settings.following,
            },
            learning_works: engine.learning.is_some(),
            words_work: engine.user.is_some(),
            tuning: self.tuning.as_ref().map(|t| (t.words.len(), t.slips.len())),
            bundled: BUNDLED.to_string(),
            models: self.models.list(),
            model: self.models.current().map(String::from),
            model_failed: self.models.has_failed(),
        }
    }
}

fn name_of(kind: Kind) -> &'static str {
    match kind {
        Kind::Beside => "隣のキー",
        Kind::Far => "離れたキー",
        Kind::Extra => "余分なキー",
        Kind::Missing => "打ち忘れ",
        Kind::Swapped => "順番の逆",
    }
}

fn revisions(learning: &Learning, query: &str) -> Result<Revisions> {
    let list = learning.revisions()?;
    let count = |kind: Kind| {
        let same = list.iter().filter(|item| item.slip.kind() == kind);
        (name_of(kind).to_string(), same.map(|item| item.count).sum())
    };
    let mut kinds: Vec<(String, u32)> = Kind::ALL.into_iter().map(count).collect();
    kinds.retain(|(_, count)| *count > 0);
    kinds.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    let query = query.trim().to_lowercase();
    let items: Vec<Revision> = list
        .iter()
        .map(|item| Revision {
            typed: format!("{}{}", item.slip.previous, item.slip.typed),
            meant: format!("{}{}", item.slip.previous, item.slip.meant),
            kind: name_of(item.slip.kind()).to_string(),
            count: item.count,
            last_used: item.last_used,
            is_likely: item.is_likely,
        })
        .filter(|item| item.typed.contains(&query) || item.meant.contains(&query))
        .collect();
    Ok(Revisions {
        kinds,
        page: page(items.into_iter()),
    })
}

fn page<T>(items: impl ExactSizeIterator<Item = T>) -> Page<T> {
    Page {
        total: items.len(),
        items: items.take(MAX_ITEMS).collect(),
    }
}

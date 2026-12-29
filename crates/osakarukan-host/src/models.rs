//! 変換に使うモデルの切り替え。
//!
//! 同梱のモデルのほかに、利用者が選んだファイルを写して使う。ダウンロードはしない。

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use osakarukan_core::engine::Engine;
use osakarukan_core::{Converter, Model, file};

const MODEL: &str = "model.gguf";
const TOKENIZER: &str = "tokenizer.json";
/// 画面に出す、同梱のモデルの名前。`tools/prepare-models.ps1`で用意するものと合わせる。
pub const BUNDLED: &str = "jinen-v2-xsmall-Q5_K_M";
/// 追加している途中のフォルダー。名前の一覧には出さない。
const ADDING: &str = ".adding";
/// 名前の長さの上限。
const MAX_NAME: usize = 60;

pub struct Models {
    /// 同梱のモデル。
    bundled: PathBuf,
    /// 追加したモデルを、名前ごとのフォルダーに置く。
    folder: PathBuf,
    /// 選んだモデルの名前を書くファイル。同梱のモデルなら、ない。
    choice: PathBuf,
    threads: u32,
    /// 今使っているモデルの名前。同梱のモデルなら`None`。
    current: Option<String>,
    /// 選んであるのに読めず、同梱のモデルで代わりをしているモデルの名前。
    failed: Option<String>,
    /// `Job`の結果を待っている。
    is_busy: bool,
}

impl Models {
    /// 選んであるモデルを読む。読めなければ、同梱のモデルで変換できるようにする。
    pub fn open(
        bundled: &Path,
        dictionary: &Path,
        data: &Path,
        threads: u32,
    ) -> Result<(Self, Converter)> {
        let mut models = Self {
            bundled: bundled.to_path_buf(),
            folder: data.join("models"),
            choice: data.join("model.txt"),
            threads,
            current: None,
            failed: None,
            is_busy: false,
        };
        let _ = fs::remove_dir_all(models.folder.join(ADDING));
        let chosen = fs::read_to_string(&models.choice).ok();
        let chosen = chosen.map(|name| name.trim().to_string());
        let mut converter = None;
        if let Some(name) = chosen.filter(|name| !name.is_empty()) {
            if is_name(&name) {
                converter = Converter::load(&models.path(&name), Some(dictionary)).ok();
            }
            match converter {
                Some(_) => models.current = Some(name),
                None => models.failed = Some(name),
            }
        }
        let mut converter = match converter {
            Some(converter) => converter,
            None => Converter::load(bundled, Some(dictionary))?,
        };
        converter.set_threads(threads);
        Ok((models, converter))
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn has_failed(&self) -> bool {
        self.failed.is_some()
    }

    /// 追加したモデルの名前。
    pub fn list(&self) -> Vec<String> {
        let folders = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut names: Vec<String> = folders
            .filter_map(|folder| folder.file_name().into_string().ok())
            .filter(|name| is_name(name) && self.path(name).is_file())
            .collect();
        names.sort();
        names
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name).join(MODEL)
    }

    /// モデルを替える依頼を受け付ける。`Job::run`の結果を`finish`に渡すまで、次の依頼は断る。
    pub fn plan(&mut self, mut work: Work) -> Result<Job> {
        ensure!(
            !self.is_busy,
            "ほかの変換モデルを読み込んでいます。終わってから、もう一度行ってください"
        );
        let usable = "モデルの名前が使えません";
        let load = match &mut work {
            Work::Add { name, .. } => {
                *name = clean(name);
                ensure!(is_name(name), usable);
                ensure!(
                    !self.folder.join(&*name).exists(),
                    "同じ名前のモデルが、すでにあります"
                );
                Some(self.path(name))
            }
            Work::Use(Some(name)) => {
                ensure!(is_name(name), usable);
                (self.current() != Some(name)).then(|| self.path(name))
            }
            Work::Use(None) => self.current.as_ref().map(|_| self.bundled.clone()),
            Work::Remove(name) => {
                ensure!(is_name(name), usable);
                // 使っていれば、同梱のモデルに戻す
                (self.current() == Some(name)).then(|| self.bundled.clone())
            }
        };
        self.is_busy = true;
        Ok(Job {
            work,
            load,
            bundled: self.bundled.clone(),
            folder: self.folder.clone(),
            threads: self.threads,
        })
    }

    /// 読み込んだモデルを使い始める。読めていなければ、今のモデルを使い続ける。
    pub fn finish(&mut self, engine: &mut Engine, done: Done) -> Result<()> {
        self.is_busy = false;
        let model = done.model?;
        match done.work {
            Work::Add { name, .. } => self.choose(engine, Some(name), model),
            Work::Use(name) => self.choose(engine, name, model),
            Work::Remove(name) => {
                // 読めずに代わりをしているときも、選んだ記録を消す
                if self.current() == Some(&name) || self.failed.as_ref() == Some(&name) {
                    self.choose(engine, None, model)?;
                }
                fs::remove_dir_all(self.folder.join(name)).context("モデルを削除できません")
            }
        }
    }

    fn choose(
        &mut self,
        engine: &mut Engine,
        name: Option<String>,
        model: Option<Model>,
    ) -> Result<()> {
        if let Some(model) = model {
            engine.set_model(model);
            self.current = name.clone();
        }
        self.failed = None;
        match name {
            Some(name) => file::replace(&self.choice, &[name.as_bytes()]),
            None => match fs::remove_file(&self.choice) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
                _ => Ok(()),
            },
        }
        .context("選んだモデルを保存できません")
    }
}

/// モデルを替える依頼の中身。
pub enum Work {
    /// ファイルを写し、変換できることを確かめてから、使い始める。
    Add {
        name: String,
        model: PathBuf,
        /// なければ、モデルと同じフォルダーのもの、それもなければ同梱のものを使う。
        tokenizer: Option<PathBuf>,
        /// 写さずに移す。
        moves: bool,
    },
    /// 使うモデルを替える。`None`は同梱のモデル。
    Use(Option<String>),
    /// 追加したモデルを消す。使っていれば、同梱のモデルに戻す。
    Remove(String),
}

/// モデルを替えるときの、時間のかかる部分。
///
/// キーを処理するスレッドで行うと、その間、すべてのアプリの入力が止まる。
pub struct Job {
    work: Work,
    /// 読み込むモデル。替えなくてよければ`None`。
    load: Option<PathBuf>,
    bundled: PathBuf,
    folder: PathBuf,
    threads: u32,
}

/// `Job`の結果。`Store::finish`に渡す。
pub struct Done {
    work: Work,
    model: Result<Option<Model>>,
}

impl Job {
    pub fn run(self) -> Done {
        // 異常が起きても結果を返さないと、次の依頼を受けられなくなる
        let model = catch_unwind(AssertUnwindSafe(|| self.load()));
        Done {
            work: self.work,
            model: model.unwrap_or_else(|_| bail!("モデルを読み込めません")),
        }
    }

    fn load(&self) -> Result<Option<Model>> {
        if let Work::Add {
            name,
            model,
            tokenizer,
            moves,
        } = &self.work
        {
            self.add(name, model, tokenizer.as_deref(), *moves)?;
        }
        let load = |path| Model::load(path, self.threads).context("モデルを読み込めません");
        self.load.as_deref().map(load).transpose()
    }

    fn add(&self, name: &str, model: &Path, tokenizer: Option<&Path>, moves: bool) -> Result<()> {
        let mut head = [0; 4];
        let mut file = File::open(model).context("モデルのファイルを読めません")?;
        let is_gguf = file.read_exact(&mut head).is_ok() && head == *b"GGUF";
        ensure!(is_gguf, "変換モデル（GGUF形式）のファイルではありません");
        drop(file);

        let beside = model.with_file_name(TOKENIZER);
        let tokenizer = match tokenizer {
            Some(path) => path.to_path_buf(),
            None if beside.is_file() => beside,
            None => self.bundled.with_file_name(TOKENIZER),
        };
        // 途中で止まったものを使わないように、別名で写し、確かめてから名前を変える
        let adding = self.folder.join(ADDING);
        let _ = fs::remove_dir_all(&adding);
        let result = put(model, &tokenizer, &adding, moves)
            .and_then(|()| check(&adding.join(MODEL)))
            .and_then(|()| {
                fs::rename(&adding, self.folder.join(name)).context("モデルを保存できません")
            });
        if result.is_err() {
            let _ = fs::remove_dir_all(&adding);
        }
        result
    }
}

fn put(model: &Path, tokenizer: &Path, folder: &Path, moves: bool) -> Result<()> {
    let run = || -> std::io::Result<()> {
        fs::create_dir_all(folder)?;
        if moves {
            fs::rename(model, folder.join(MODEL))?;
        } else {
            fs::copy(model, folder.join(MODEL))?;
        }
        fs::copy(tokenizer, folder.join(TOKENIZER))?;
        Ok(())
    };
    run().context("モデルを保存できません。空き容量を確かめてください")
}

/// かな漢字変換のモデルか。ほかの用途のモデルや、組の違う`tokenizer.json`では、正しく変換できない。
fn check(model: &Path) -> Result<()> {
    const WRONG: &str =
        "このモデルでは変換できません。jinenのモデルと、組になるtokenizer.jsonが必要です";
    let converter = Converter::load(model, None).context(WRONG)?;
    for (reading, surface) in [("にほんご", "日本語"), ("がっこう", "学校")] {
        let found = converter.best(reading, "", None).context(WRONG)?;
        ensure!(found.as_deref() == Some(surface), WRONG);
    }
    Ok(())
}

/// フォルダーの名前に使えない文字を除く。
fn clean(name: &str) -> String {
    let usable = |c: &char| !c.is_control() && !"\\/:*?\"<>|".contains(*c);
    let name: String = name.chars().filter(usable).take(MAX_NAME).collect();
    name.trim_matches([' ', '.']).to_string()
}

fn is_name(name: &str) -> bool {
    !name.is_empty() && clean(name) == name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_cannot_leave_the_folder() {
        assert_eq!(clean("jinen-v2-small-Q5_K_M"), "jinen-v2-small-Q5_K_M");
        assert_eq!(clean("..\\..\\a/b:c "), "abc");
        for name in ["", "..", ".adding", "a/b", "C:", "a.", &"あ".repeat(61)] {
            assert!(!is_name(name), "{name}");
        }
        assert!(is_name("v1.1 小"));
    }

    #[test]
    fn a_failed_copy_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        let (none, to) = (folder.path().join("none"), folder.path().join("to"));
        assert!(put(&none, &none, &to, false).is_err());
    }

    /// 切り替え、断るファイル、読めないときの代わりを、本物のモデルで確かめる。
    #[test]
    #[ignore = "本物のモデルが必要"]
    fn models_can_be_switched() {
        let variable = |name: &str| PathBuf::from(std::env::var_os(name).unwrap());
        let (bundled, dictionary) = (variable("OSAKARUKAN_MODEL"), variable("OSAKARUKAN_DICT"));
        let data = tempfile::tempdir().unwrap();
        let open = || {
            let (models, converter) = Models::open(&bundled, &dictionary, data.path(), 2).unwrap();
            (models, Engine::new(converter))
        };
        let (mut models, mut engine) = open();
        assert_eq!((models.current(), models.has_failed()), (None, false));

        let run = |models: &mut Models, engine: &mut Engine, work| -> Result<()> {
            let done = models.plan(work)?.run();
            models.finish(engine, done)
        };
        let add = |name: &str, model: &Path, moves| Work::Add {
            name: name.into(),
            model: model.into(),
            tokenizer: None,
            moves,
        };
        let switch = |name: Option<&str>| Work::Use(name.map(String::from));
        let remove = |name: &str| Work::Remove(name.into());

        let wrong = data.path().join("wrong.gguf");
        for text in ["GGUF himitsu", "text"] {
            fs::write(&wrong, text).unwrap();
            assert!(run(&mut models, &mut engine, add("wrong", &wrong, false)).is_err());
        }
        assert!(models.list().is_empty() && !models.folder.join(ADDING).exists());

        // 組のファイルが隣になければ、同梱のものを使う
        let mine = data.path().join("mine.gguf");
        fs::copy(&bundled, &mine).unwrap();
        run(&mut models, &mut engine, add("mine", &mine, true)).unwrap();
        assert!(!mine.exists());
        assert_eq!(models.current(), Some("mine"));
        assert_eq!(engine.convert("がっこう", "").unwrap()[0].surface, "学校");
        assert!(run(&mut models, &mut engine, add("mine", &bundled, false)).is_err());
        run(&mut models, &mut engine, switch(None)).unwrap();
        assert!(run(&mut models, &mut engine, switch(Some("none"))).is_err());
        assert_eq!(models.current(), None);
        // 読み込んでいる間も今のモデルで変換でき、次の依頼は断る
        let job = models.plan(switch(Some("mine"))).unwrap();
        assert!(models.plan(switch(None)).is_err());
        assert_eq!(engine.convert("がっこう", "").unwrap()[0].surface, "学校");
        assert_eq!(models.current(), None);
        models.finish(&mut engine, job.run()).unwrap();
        assert_eq!(models.current(), Some("mine"));
        drop((models, engine));

        let (models, engine) = open();
        assert_eq!(models.current(), Some("mine"));
        drop((models, engine));
        fs::write(data.path().join("models/mine/model.gguf"), "GGUF").unwrap();
        let (mut models, mut engine) = open();
        assert_eq!((models.current(), models.has_failed()), (None, true));
        assert_eq!(engine.convert("がっこう", "").unwrap()[0].surface, "学校");
        run(&mut models, &mut engine, remove("mine")).unwrap();
        assert!(models.list().is_empty() && !models.has_failed());

        // 使っている最中のモデルも消せる
        run(&mut models, &mut engine, add("mine", &bundled, false)).unwrap();
        run(&mut models, &mut engine, remove("mine")).unwrap();
        assert_eq!((models.current(), models.list().len()), (None, 0));
        assert!(!models.folder.join("mine").exists());
    }
}

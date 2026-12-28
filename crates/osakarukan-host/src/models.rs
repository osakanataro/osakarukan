//! 変換に使うモデルの切り替え。
//!
//! 同梱のモデルのほかに、利用者が選んだファイルを写して使う。ダウンロードはしない。

use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use osakarukan_core::Converter;
use osakarukan_core::engine::Engine;
use osakarukan_core::file;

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

    /// ファイルを写し、変換できることを確かめてから、使い始める。
    ///
    /// `tokenizer`がなければ、モデルと同じフォルダーのもの、それもなければ同梱のものを使う。
    /// `moves`なら、写さずに移す。
    pub fn add(
        &mut self,
        engine: &mut Engine,
        name: &str,
        model: &Path,
        tokenizer: Option<&Path>,
        moves: bool,
    ) -> Result<()> {
        let name = clean(name);
        ensure!(is_name(&name), "モデルの名前が使えません");
        ensure!(
            !self.folder.join(&name).exists(),
            "同じ名前のモデルが、すでにあります"
        );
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
                fs::rename(&adding, self.folder.join(&name)).context("モデルを保存できません")
            });
        if result.is_err() {
            let _ = fs::remove_dir_all(&adding);
        }
        result?;
        self.select(engine, Some(&name))
    }

    /// 使うモデルを替える。`None`は同梱のモデル。読めなければ、今のモデルを使い続ける。
    pub fn select(&mut self, engine: &mut Engine, name: Option<&str>) -> Result<()> {
        if self.current() != name {
            let path = match name {
                Some(name) if is_name(name) => self.path(name),
                Some(_) => bail!("モデルの名前が使えません"),
                None => self.bundled.clone(),
            };
            engine
                .set_model(&path, self.threads)
                .context("モデルを読み込めません")?;
            self.current = name.map(String::from);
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

    /// 追加したモデルを消す。使っていれば、先に同梱のモデルに戻す。
    pub fn remove(&mut self, engine: &mut Engine, name: &str) -> Result<()> {
        ensure!(is_name(name), "モデルの名前が使えません");
        // 読めずに代わりをしているときも、選んだ記録を消す
        if self.current() == Some(name) || self.failed.as_deref() == Some(name) {
            self.select(engine, None)?;
        }
        fs::remove_dir_all(self.folder.join(name)).context("モデルを削除できません")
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

        let wrong = data.path().join("wrong.gguf");
        for text in ["GGUF himitsu", "text"] {
            fs::write(&wrong, text).unwrap();
            assert!(
                models
                    .add(&mut engine, "wrong", &wrong, None, false)
                    .is_err()
            );
        }
        assert!(models.list().is_empty() && !models.folder.join(ADDING).exists());

        // 組のファイルが隣になければ、同梱のものを使う
        let mine = data.path().join("mine.gguf");
        fs::copy(&bundled, &mine).unwrap();
        models.add(&mut engine, "mine", &mine, None, true).unwrap();
        assert!(!mine.exists());
        assert_eq!(models.current(), Some("mine"));
        assert_eq!(engine.convert("がっこう", "").unwrap()[0].surface, "学校");
        assert!(
            models
                .add(&mut engine, "mine", &bundled, None, false)
                .is_err()
        );
        models.select(&mut engine, None).unwrap();
        assert!(models.select(&mut engine, Some("none")).is_err());
        assert_eq!(models.current(), None);
        models.select(&mut engine, Some("mine")).unwrap();
        drop((models, engine));

        let (models, engine) = open();
        assert_eq!(models.current(), Some("mine"));
        drop((models, engine));
        fs::write(data.path().join("models/mine/model.gguf"), "GGUF").unwrap();
        let (mut models, mut engine) = open();
        assert_eq!((models.current(), models.has_failed()), (None, true));
        assert_eq!(engine.convert("がっこう", "").unwrap()[0].surface, "学校");
        models.remove(&mut engine, "mine").unwrap();
        assert!(models.list().is_empty() && !models.has_failed());

        // 使っている最中のモデルも消せる
        models
            .add(&mut engine, "mine", &bundled, None, false)
            .unwrap();
        models.remove(&mut engine, "mine").unwrap();
        assert_eq!((models.current(), models.list().len()), (None, 0));
        assert!(!models.folder.join("mine").exists());
    }
}

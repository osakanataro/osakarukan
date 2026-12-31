//! 利用者が選ぶ設定。`名前=値`を1行ずつ書いたテキストで保存する。

use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

use crate::file;
use crate::keymap::Style;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    pub style: Style,
    pub learning: bool,
    pub prediction: bool,
    /// 画面キーボードの「A」で打つ間も、英単語の候補を出す。
    pub english: bool,
    /// 物理キーボードでも、隣のキーの打ち間違いを補う。
    pub correction: bool,
    /// タッチしたときに画面キーボードを出す。Windows版だけで使う。
    pub keyboard: bool,
    /// 候補のうち、学習した語に印を付ける。
    pub marks: bool,
    /// 確定した後に、次に来そうな語を画面キーボードに出す。
    pub following: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            style: Style::default(),
            learning: true,
            prediction: true,
            english: true,
            correction: false,
            keyboard: false,
            marks: false,
            following: true,
        }
    }
}

impl Settings {
    /// 設定を読む。ファイルがなければ初期値。
    ///
    /// 読めないときは、オフにしたはずの学習が動かないように、学習をオフにする。
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => Self::parse(&text),
            Err(error) if error.kind() == ErrorKind::NotFound => Self::default(),
            Err(_) => Self {
                learning: false,
                ..Self::default()
            },
        }
    }

    fn parse(text: &str) -> Self {
        let find = |name: &str| {
            text.lines()
                .filter_map(|line| line.split_once('='))
                .find(|(key, _)| key.trim() == name)
                .map(|(_, value)| value.trim())
        };
        Self {
            style: find("style").and_then(Style::from_name).unwrap_or_default(),
            learning: find("learning") == Some("on"),
            prediction: find("prediction") != Some("off"),
            // 前の版の設定にはない。そのときは、前の版と同じように出す
            english: find("english") != Some("off"),
            correction: find("correction") == Some("on"),
            keyboard: find("keyboard") == Some("on"),
            marks: find("marks") == Some("on"),
            following: find("following") != Some("off"),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let switch = |on| if on { "on" } else { "off" };
        let text = format!(
            "style={}\nlearning={}\nprediction={}\nenglish={}\ncorrection={}\nkeyboard={}\nmarks={}\nfollowing={}\n",
            self.style.name(),
            switch(self.learning),
            switch(self.prediction),
            switch(self.english),
            switch(self.correction),
            switch(self.keyboard),
            switch(self.marks),
            switch(self.following),
        );
        file::replace(path, &[text.as_bytes()]).context("設定を保存できません")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("settings.txt");
        assert_eq!(Settings::load(&path), Settings::default());
        for style in Style::ALL {
            let settings = Settings {
                style,
                learning: false,
                prediction: false,
                english: false,
                correction: true,
                keyboard: true,
                marks: true,
                following: true,
            };
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path), settings);
        }
    }

    #[test]
    fn broken_settings_do_not_turn_learning_on() {
        for text in ["", "learning=", "style=atok\nlearning=o"] {
            assert!(!Settings::parse(text).learning);
        }
        let settings = Settings::parse("style=unknown\nlearning=on\n");
        assert!(settings.english);
        assert_eq!(settings, Settings::default());
    }
}

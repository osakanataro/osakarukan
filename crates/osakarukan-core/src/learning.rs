//! 学習：確定した読みと表記を覚え、次から候補の上に出す。
//!
//! - データベースはメモリー上に置き、保存するときに全体を暗号化して1つのファイルに書く。
//!   平文のファイルやWALは作らない。
//! - 1件ごとの操作は無効化だけで、データは消さない。消すのは全削除と、上限を超えた
//!   ときの整理だけ。
//! - 読みと表記は、ログにもエラーにも含めない。

use std::cmp::Ordering;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, Row, params};

use crate::file;
use crate::protect::Protector;
use crate::revision::Slip;

/// 覚えておく件数の上限。無効にした記録は数えない。
pub const DEFAULT_LIMIT: usize = 10_000;

/// 覚えておく打ち直しの種類の上限。
const MAX_SLIPS: usize = 1000;

/// 覚えておく、続けて確定した2つの文節の種類の上限。
const MAX_LINKS: usize = 10_000;

/// 同じつながりをこの回数使ったら、次の候補に出す。打ち間違いや、一度きりの文は出さない。
const MIN_LINKS: u32 = 2;

/// 同じ打ち直しがこの回数に達したら、直す候補とみなす。
const MIN_REPEATS: u32 = 2;

/// これより長い表記は文章とみなし、記録しない。
const MAX_SURFACE_CHARS: usize = 30;

/// 使わない語の優先度が半分になるまでの秒数（30日）。
const HALF_LIFE: f64 = 30.0 * 24.0 * 60.0 * 60.0;

/// ファイルの先頭に付ける印。末尾の数字は形式の版。
const MAGIC: &[u8] = b"OSKRLRN1";

/// 確定した文節。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    pub reading: String,
    pub surface: String,
}

impl Clause {
    pub fn new(reading: impl Into<String>, surface: impl Into<String>) -> Self {
        Self {
            reading: reading.into(),
            surface: surface.into(),
        }
    }
}

/// 1回の確定から学習する語。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Lesson {
    pub word: Clause,
    /// 利用者が選んだか。`false`なら、前に覚えた語が、選ばないまま確定された。
    pub chosen: bool,
}

/// 設定画面の一覧に出す1件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub reading: String,
    pub surface: String,
    pub count: u32,
    pub last_used: i64,
    pub disabled: bool,
}

/// 記録した打ち直しの1種類。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    pub slip: Slip,
    pub count: u32,
    pub last_used: i64,
    /// 直す候補になるか。同じ打ち方をくり返し直していて、その半分より多くがこの直し方。
    pub is_likely: bool,
}

pub struct Learning {
    db: Connection,
    path: PathBuf,
    protector: Box<dyn Protector>,
    limit: usize,
    enabled: bool,
    dirty: bool,
    last_commit: Vec<Clause>,
    /// 語を記録した確定の数。`last_commit`が、どの確定のものかを見分ける。
    commits: u64,
    /// 調整ファイルの語。自分の学習の後に出す。保存する学習データには入れない。
    tuned: Vec<Clause>,
}

impl Learning {
    /// 学習データを開く。ファイルがなければ空で始める。
    ///
    /// 読めないファイルはエラーにし、勝手に消したり上書きしたりしない。
    pub fn open(path: &Path, protector: Box<dyn Protector>, limit: usize) -> Result<Self> {
        let db = match fs::read(path) {
            Ok(file) => {
                let body = file
                    .strip_prefix(MAGIC)
                    .context("学習データの形式が違います")?;
                let plain = protector
                    .unprotect(body)
                    .context("学習データを復号できません")?;
                load(&plain).context("学習データが壊れています")?
            }
            Err(error) if error.kind() == ErrorKind::NotFound => empty()?,
            Err(error) => return Err(error).context("学習データを読めません"),
        };
        Ok(Self {
            db,
            path: path.to_path_buf(),
            protector,
            limit,
            enabled: true,
            dirty: false,
            last_commit: Vec::new(),
            commits: 0,
            tuned: Vec::new(),
        })
    }

    /// 読めなくなったファイルを消し、空で始める。利用者が全削除を選んだときだけ使う。
    pub fn reset(path: &Path, protector: Box<dyn Protector>, limit: usize) -> Result<Self> {
        erase(&file::temporary_path(path))?;
        erase(path)?;
        Self::open(path, protector, limit)
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// オフの間は記録も利用もしない。既存のデータは残す。
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.last_commit.clear();
        }
    }

    /// 調整ファイルの語を入れ替える。学習がオフの間も使う。
    pub fn set_tuned(&mut self, words: Vec<Clause>) {
        self.tuned = words;
    }

    /// 調整ファイルの語のうち、`wanted`に合い、利用者が無効にしていないもの。
    fn tuned(&self, wanted: impl Fn(&Clause) -> bool) -> Result<Vec<Clause>> {
        let mut statement = self.db.prepare_cached(
            "SELECT 1 FROM learning WHERE reading = ?1 AND surface = ?2 AND disabled = 1",
        )?;
        let mut found = Vec::new();
        for word in self.tuned.iter().filter(|word| wanted(word)) {
            if !statement.exists([&word.reading, &word.surface])? {
                found.push(word.clone());
            }
        }
        Ok(found)
    }

    /// 1回の確定で利用者が選んだ語を記録する。
    ///
    /// `private`はパスワード欄やシークレット入力のとき。何も記録しない。
    pub fn record(&mut self, clauses: &[Clause], private: bool) -> Result<()> {
        let lessons = clauses.iter().cloned();
        let lessons: Vec<Lesson> = lessons.map(|word| Lesson { word, chosen: true }).collect();
        self.record_lessons(&lessons, private)
    }

    /// 1回の確定を記録する。`private`は`record`と同じ。
    pub(crate) fn record_lessons(&mut self, lessons: &[Lesson], private: bool) -> Result<()> {
        self.record_at(lessons, private, now())
    }

    fn record_at(&mut self, lessons: &[Lesson], private: bool, now: i64) -> Result<()> {
        // 記録しない確定の後に「直前の確定」を無効化しても、その前の語に効かないようにする
        self.last_commit.clear();
        if !self.enabled || private {
            return Ok(());
        }
        let usable = lessons.iter().filter(|lesson| is_usable(&lesson.word));
        let usable: Vec<&Lesson> = usable.collect();
        if usable.is_empty() {
            return Ok(());
        }
        let transaction = self.db.transaction()?;
        let mut last: i64 =
            transaction.query_row("SELECT ifnull(max(chosen), 0) FROM learning", [], |row| {
                row.get(0)
            })?;
        for Lesson { word, chosen } in &usable {
            // 選ばずに確定しただけなら0にして、前の番号を残す
            let number = if *chosen {
                last += 1;
                last
            } else {
                0
            };
            // disabledには触れないので、無効の語は確定し直しても無効のまま
            transaction.execute(
                "INSERT INTO learning (reading, surface, last_used, chosen)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (reading, surface)
                 DO UPDATE SET count = count + 1, last_used = excluded.last_used,
                     chosen = max(chosen, excluded.chosen)",
                params![word.reading, word.surface, now, number],
            )?;
        }
        transaction.execute(
            "DELETE FROM learning WHERE rowid IN (
                 SELECT rowid FROM learning WHERE disabled = 0
                 ORDER BY last_used DESC, count DESC, rowid DESC LIMIT -1 OFFSET ?1)",
            [i64::try_from(self.limit)?],
        )?;
        transaction.commit()?;
        self.last_commit = usable.into_iter().map(|l| l.word.clone()).collect();
        self.commits += 1;
        self.dirty = true;
        Ok(())
    }

    /// 打ち直しを記録する。学習がオフの間と、`private`のときは何も記録しない。
    pub fn record_slips(&mut self, slips: &[Slip], private: bool) -> Result<()> {
        self.record_slips_at(slips, private, now())
    }

    fn record_slips_at(&mut self, slips: &[Slip], private: bool, now: i64) -> Result<()> {
        if !self.enabled || private || slips.is_empty() {
            return Ok(());
        }
        let transaction = self.db.transaction()?;
        for slip in slips {
            transaction.execute(
                "INSERT INTO revision (previous, typed, meant, last_used) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (previous, typed, meant)
                 DO UPDATE SET count = count + 1, last_used = excluded.last_used",
                params![slip.previous, slip.typed, slip.meant, now],
            )?;
        }
        transaction.execute(
            "DELETE FROM revision WHERE rowid IN (
                 SELECT rowid FROM revision
                 ORDER BY last_used DESC, count DESC, rowid DESC LIMIT -1 OFFSET ?1)",
            [i64::try_from(MAX_SLIPS)?],
        )?;
        transaction.commit()?;
        self.dirty = true;
        Ok(())
    }

    /// 続けて確定した文節のつながりを記録する。`previous`は、最初の文節の前に確定した表記。
    ///
    /// 学習がオフの間は、何も記録しない。
    pub fn record_links(&mut self, previous: Option<&str>, clauses: &[Clause]) -> Result<()> {
        self.record_links_at(previous, clauses, now())
    }

    fn record_links_at(
        &mut self,
        previous: Option<&str>,
        clauses: &[Clause],
        now: i64,
    ) -> Result<()> {
        if !self.enabled {
            return Ok(());
        }
        let surfaces = clauses.iter().map(|clause| Some(clause.surface.as_str()));
        let links: Vec<(&str, &Clause)> = std::iter::once(previous)
            .chain(surfaces)
            .zip(clauses)
            .filter_map(|(previous, next)| Some((previous?, next)))
            .filter(|(previous, next)| can_precede(previous) && can_follow(next))
            .collect();
        if links.is_empty() {
            return Ok(());
        }
        let transaction = self.db.transaction()?;
        for (previous, next) in links {
            transaction.execute(
                "INSERT INTO link (previous, reading, surface, last_used) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (previous, reading, surface)
                 DO UPDATE SET count = count + 1, last_used = excluded.last_used",
                params![previous, next.reading, next.surface, now],
            )?;
        }
        transaction.execute(
            "DELETE FROM link WHERE rowid IN (
                 SELECT rowid FROM link
                 ORDER BY last_used DESC, count DESC, rowid DESC LIMIT -1 OFFSET ?1)",
            [i64::try_from(MAX_LINKS)?],
        )?;
        transaction.commit()?;
        self.dirty = true;
        Ok(())
    }

    /// `previous`の次によく確定した文節。よく使う順、最近使った順。無効にした語は含まない。
    pub fn following(&self, previous: &str, limit: usize) -> Result<Vec<Clause>> {
        self.following_at(previous, limit, now())
    }

    fn following_at(&self, previous: &str, limit: usize, now: i64) -> Result<Vec<Clause>> {
        if !self.enabled {
            return Ok(Vec::new());
        }
        let mut statement = self.db.prepare_cached(
            "SELECT reading, surface, count, last_used FROM link
             WHERE previous = ?1 AND count >= ?2 AND NOT EXISTS (
                 SELECT 1 FROM learning WHERE disabled = 1
                 AND learning.reading = link.reading AND learning.surface = link.surface)",
        )?;
        let rows = statement.query_map(params![previous, MIN_LINKS], |row| {
            let score = score(row.get(2)?, row.get(3)?, now);
            let clause = Clause::new(row.get::<_, String>(0)?, row.get::<_, String>(1)?);
            Ok((clause, score))
        })?;
        let mut found = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        found.sort_by(|a, b| {
            b.1.total_cmp(&a.1)
                .then_with(|| a.0.surface.cmp(&b.0.surface))
        });
        let mut out: Vec<Clause> = Vec::new();
        for (clause, _) in found {
            if out.len() < limit && out.iter().all(|c| c.surface != clause.surface) {
                out.push(clause);
            }
        }
        Ok(out)
    }

    /// 打ち直しの一覧。多い順、新しい順。
    pub fn revisions(&self) -> Result<Vec<Revision>> {
        let mut statement = self.db.prepare_cached(
            "SELECT previous, typed, meant, count, last_used,
                 SUM(count) OVER (PARTITION BY previous, typed)
             FROM revision ORDER BY count DESC, last_used DESC, previous, typed, meant",
        )?;
        let rows = statement.query_map([], |row| {
            let (count, same): (u32, u32) = (row.get(3)?, row.get(5)?);
            Ok(Revision {
                slip: Slip {
                    previous: row.get(0)?,
                    typed: row.get(1)?,
                    meant: row.get(2)?,
                },
                count,
                last_used: row.get(4)?,
                is_likely: is_likely(count, same),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 読みが一致する表記を返す。最後に選んだ語が先。
    ///
    /// 選んだ順が分からない、前の版で覚えた語は、その後によく使う順、最近使った順に続く。
    pub fn lookup(&self, reading: &str) -> Result<Vec<String>> {
        self.lookup_at(reading, now())
    }

    fn lookup_at(&self, reading: &str, now: i64) -> Result<Vec<String>> {
        let mut found = if self.enabled {
            self.learned(reading, now)?
        } else {
            Vec::new()
        };
        for word in self.tuned(|word| word.reading == reading)? {
            if !found.contains(&word.surface) {
                found.push(word.surface);
            }
        }
        Ok(found)
    }

    fn learned(&self, reading: &str, now: i64) -> Result<Vec<String>> {
        let mut statement = self.db.prepare_cached(
            "SELECT reading, surface, count, last_used, chosen FROM learning
             WHERE reading = ?1 AND disabled = 0",
        )?;
        let rows = statement.query_map([reading], |row| Ranked::read(row, now))?;
        let mut found = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        found.sort_by(Ranked::cmp_same_reading);
        Ok(found.into_iter().map(|found| found.word.surface).collect())
    }

    /// 表記が一致する記録の読み。最近使ったもの。なければ、調整ファイルの語の読み。
    pub fn reading_of(&self, surface: &str) -> Result<Option<String>> {
        if !self.enabled {
            return self.tuned_reading_of(surface);
        }
        let mut statement = self.db.prepare_cached(
            "SELECT reading FROM learning WHERE surface = ?1 AND disabled = 0
             ORDER BY last_used DESC, count DESC LIMIT 1",
        )?;
        let mut rows = statement.query([surface])?;
        match rows.next()? {
            Some(row) => Ok(Some(row.get(0)?)),
            None => self.tuned_reading_of(surface),
        }
    }

    fn tuned_reading_of(&self, surface: &str) -> Result<Option<String>> {
        let words = self.tuned(|word| word.surface == surface)?;
        Ok(words.into_iter().next().map(|word| word.reading))
    }

    /// 読みが`prefixes`のどれかで始まる記録を、よく使う順、最近使った順に返す。
    ///
    /// 読みが同じ語の間では、最後に選んだ語が先。
    pub fn predict(&self, prefixes: &[String], limit: usize) -> Result<Vec<Clause>> {
        self.predict_at(prefixes, limit, now())
    }

    fn predict_at(&self, prefixes: &[String], limit: usize, now: i64) -> Result<Vec<Clause>> {
        let mut found = if self.enabled {
            self.learned_from(prefixes, limit, now)?
        } else {
            Vec::new()
        };
        let is_start = |reading: &str| {
            let mut prefixes = prefixes.iter().filter(|prefix| !prefix.is_empty());
            prefixes.any(|prefix| reading.starts_with(prefix.as_str()))
        };
        for word in self.tuned(|word| is_start(&word.reading))? {
            if !found.contains(&word) {
                found.push(word);
            }
        }
        found.truncate(limit);
        Ok(found)
    }

    fn learned_from(&self, prefixes: &[String], limit: usize, now: i64) -> Result<Vec<Clause>> {
        let mut statement = self.db.prepare_cached(
            "SELECT reading, surface, count, last_used, chosen FROM learning
             WHERE reading >= ?1 AND reading < ?2 AND disabled = 0",
        )?;
        // 「か」と「かい」のように範囲が重なるときは、短いほうだけを調べる
        let ranges = prefixes.iter().filter(|prefix| {
            !prefix.is_empty()
                && !prefixes.iter().any(|other| {
                    !other.is_empty() && other != *prefix && prefix.starts_with(other.as_str())
                })
        });
        let mut found = Vec::new();
        for prefix in ranges {
            let end = format!("{prefix}{}", char::MAX);
            let rows = statement.query_map([prefix, &end], |row| Ranked::read(row, now))?;
            for row in rows {
                found.push(row?);
            }
        }
        found.sort_by(|a, b| {
            let by_reading = a.word.reading.cmp(&b.word.reading);
            by_reading.then_with(|| a.cmp_same_reading(b))
        });
        // 読みが同じ語の間で、点数を選んだ順に付け直す。ほかの読みとの並びは、よく使う順のまま
        for same in found.chunk_by_mut(|a, b| a.word.reading == b.word.reading) {
            let mut scores: Vec<f64> = same.iter().map(|found| found.score).collect();
            scores.sort_by(|a, b| b.total_cmp(a));
            for (found, score) in same.iter_mut().zip(scores) {
                found.score = score;
            }
        }
        // 点数が同じなら、今の並びを保つ
        found.sort_by(|a, b| b.score.total_cmp(&a.score));
        found.truncate(limit);
        Ok(found.into_iter().map(|found| found.word).collect())
    }

    /// 一覧。`query`が読みか表記に含まれるものを、新しい順に返す。無効の記録も含む。
    pub fn list(&self, query: &str) -> Result<Vec<Entry>> {
        let mut statement = self.db.prepare_cached(
            "SELECT reading, surface, count, last_used, disabled FROM learning
             WHERE ?1 = '' OR instr(reading, ?1) > 0 OR instr(surface, ?1) > 0
             ORDER BY last_used DESC, reading, surface",
        )?;
        let rows = statement.query_map([query], |row| {
            Ok(Entry {
                reading: row.get(0)?,
                surface: row.get(1)?,
                count: row.get(2)?,
                last_used: row.get(3)?,
                disabled: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 1件を無効にする、または無効を解除する。対象があれば`true`。
    pub fn set_disabled(&mut self, clause: &Clause, disabled: bool) -> Result<bool> {
        let changed = self.db.execute(
            "UPDATE learning SET disabled = ?3 WHERE reading = ?1 AND surface = ?2",
            params![clause.reading, clause.surface, disabled],
        )?;
        if changed == 0 && disabled && self.tuned.contains(clause) {
            // まだ学習していない調整ファイルの語も、無効にしたことを覚える
            self.db.execute(
                "INSERT INTO learning (reading, surface, count, last_used, disabled)
                 VALUES (?1, ?2, 0, ?3, 1)",
                params![clause.reading, clause.surface, now()],
            )?;
            self.dirty = true;
            return Ok(true);
        }
        self.dirty |= changed > 0;
        Ok(changed > 0)
    }

    /// 直前の確定で語を記録していれば、その番号。
    pub(crate) fn last_commit(&self) -> Option<u64> {
        (!self.last_commit.is_empty()).then_some(self.commits)
    }

    /// 直前の確定で記録した語を無効にする。無効にした語を返す。
    pub fn disable_last(&mut self) -> Result<Vec<Clause>> {
        let clauses = std::mem::take(&mut self.last_commit);
        for clause in &clauses {
            self.set_disabled(clause, true)?;
        }
        Ok(clauses)
    }

    /// 無効フラグも含めてすべて消し、初期状態に戻す。ファイルもすぐに消す。
    pub fn clear(&mut self) -> Result<()> {
        self.db = empty()?;
        self.last_commit.clear();
        self.dirty = false;
        erase(&file::temporary_path(&self.path))?;
        erase(&self.path)
    }

    /// 変更があれば保存する。
    pub fn save(&mut self) -> Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let plain = self.db.serialize("main")?;
        let protected = self.protector.protect(&plain)?;
        drop(plain);
        file::replace(&self.path, &[MAGIC, &protected])?;
        self.dirty = false;
        Ok(())
    }
}

/// 直す候補になるか。`same`は、同じ打ち間違いをした回数の合計。
pub(crate) fn is_likely(count: u32, same: u32) -> bool {
    count >= MIN_REPEATS && count > same / 2
}

pub(crate) fn is_usable(clause: &Clause) -> bool {
    !clause.reading.is_empty()
        && !clause.surface.is_empty()
        && clause.surface.chars().count() <= MAX_SURFACE_CHARS
        && !clause
            .reading
            .chars()
            .chain(clause.surface.chars())
            .any(char::is_control)
}

/// 数字を含むか。番号や金額は、次に来る語の手がかりにも候補にもならない。
fn has_number(text: &str) -> bool {
    text.chars().any(char::is_numeric)
}

/// 次の語を考える手がかりになるか。「。」などで終わったら、文が切れている。
fn can_precede(surface: &str) -> bool {
    surface.ends_with(char::is_alphanumeric)
        && surface.chars().count() <= MAX_SURFACE_CHARS
        && !has_number(surface)
}

fn can_follow(clause: &Clause) -> bool {
    is_usable(clause)
        && clause.surface.contains(char::is_alphanumeric)
        && !has_number(&clause.surface)
}

/// 並べるために読んだ1件。
struct Ranked {
    word: Clause,
    score: f64,
    /// 何番目に選んだか。大きいほど新しい。分からなければ0。
    chosen: i64,
}

impl Ranked {
    /// `reading, surface, count, last_used, chosen`の行から作る。
    fn read(row: &Row, now: i64) -> rusqlite::Result<Self> {
        Ok(Self {
            word: Clause::new(row.get::<_, String>(0)?, row.get::<_, String>(1)?),
            score: score(row.get(2)?, row.get(3)?, now),
            chosen: row.get(4)?,
        })
    }

    fn cmp_same_reading(&self, other: &Self) -> Ordering {
        let by_choice = other.chosen.cmp(&self.chosen);
        by_choice
            .then_with(|| other.score.total_cmp(&self.score))
            .then_with(|| self.word.surface.cmp(&other.word.surface))
    }
}

/// 確定回数を、最後に使ってからの時間で割り引く。
fn score(count: u32, last_used: i64, now: i64) -> f64 {
    let age = now.saturating_sub(last_used).max(0) as f64;
    f64::from(count) * 0.5f64.powf(age / HALF_LIFE)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// 消した行の内容が、保存するデータに残らないようにする。
fn configure(db: &Connection) -> Result<()> {
    db.pragma_update(None, "secure_delete", true)?;
    Ok(())
}

fn empty() -> Result<Connection> {
    let db = Connection::open_in_memory()?;
    configure(&db)?;
    db.execute_batch(
        "CREATE TABLE learning (
             reading   TEXT NOT NULL,
             surface   TEXT NOT NULL,
             count     INTEGER NOT NULL DEFAULT 1,
             last_used INTEGER NOT NULL,
             disabled  INTEGER NOT NULL DEFAULT 0,
             PRIMARY KEY (reading, surface)
         );",
    )?;
    add_chosen(&db)?;
    add_revisions(&db)?;
    add_links(&db)?;
    Ok(db)
}

/// 何番目に選んだかの列を用意する。前の版が保存したファイルにはない。
///
/// 前の版は列の名前を挙げて読み書きするので、この列があっても使える。
fn add_chosen(db: &Connection) -> Result<()> {
    if db.prepare("SELECT chosen FROM learning").is_err() {
        db.execute_batch("ALTER TABLE learning ADD COLUMN chosen INTEGER NOT NULL DEFAULT 0")?;
    }
    Ok(())
}

/// 続けて確定した文節の表を用意する。前の版が保存したファイルにはない。
fn add_links(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS link (
             previous  TEXT NOT NULL,
             reading   TEXT NOT NULL,
             surface   TEXT NOT NULL,
             count     INTEGER NOT NULL DEFAULT 1,
             last_used INTEGER NOT NULL,
             PRIMARY KEY (previous, reading, surface)
         );",
    )?;
    Ok(())
}

/// 打ち直しの表を用意する。前の版が保存したファイルにはない。
fn add_revisions(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS revision (
             previous  TEXT NOT NULL,
             typed     TEXT NOT NULL,
             meant     TEXT NOT NULL,
             count     INTEGER NOT NULL DEFAULT 1,
             last_used INTEGER NOT NULL,
             PRIMARY KEY (previous, typed, meant)
         );",
    )?;
    Ok(())
}

fn load(plain: &[u8]) -> Result<Connection> {
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact("main", plain, plain.len(), false)?;
    configure(&db)?;
    let state: String = db.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
    if state != "ok" {
        bail!("整合性の確認に失敗しました");
    }
    db.prepare("SELECT reading, surface, count, last_used, disabled FROM learning")?;
    add_chosen(&db)?;
    add_revisions(&db)?;
    db.prepare("SELECT previous, typed, meant, count, last_used FROM revision")?;
    add_links(&db)?;
    db.prepare("SELECT previous, reading, surface, count, last_used FROM link")?;
    Ok(db)
}

/// 中身を0で上書きしてから消す。SSDでは古い内容が物理的に残りうるが、暗号化済み。
fn erase(path: &Path) -> Result<()> {
    let mut file = match OpenOptions::new().write(true).open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let length = usize::try_from(file.metadata()?.len())?;
    file.write_all(&vec![0; length])?;
    file.sync_all()?;
    drop(file);
    fs::remove_file(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protect::default_protector;
    use tempfile::TempDir;

    const DAY: i64 = 24 * 60 * 60;

    fn open(dir: &TempDir) -> Learning {
        open_with(dir, DEFAULT_LIMIT)
    }

    fn open_with(dir: &TempDir, limit: usize) -> Learning {
        Learning::open(&dir.path().join("learning.dat"), default_protector(), limit).unwrap()
    }

    fn kanji() -> Clause {
        Clause::new("かんじ", "漢字")
    }

    /// 選ばずに確定した語。
    fn used(word: Clause) -> [Lesson; 1] {
        [Lesson {
            word,
            chosen: false,
        }]
    }

    fn chosen(word: Clause) -> [Lesson; 1] {
        [Lesson { word, chosen: true }]
    }

    #[test]
    fn the_last_choice_comes_first() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let feeling = || Clause::new("かんじ", "感じ");
        learning.record_at(&chosen(kanji()), false, 0).unwrap();
        for _ in 0..5 {
            learning.record_at(&used(kanji()), false, 0).unwrap();
        }
        learning.record_at(&chosen(feeling()), false, 0).unwrap();
        assert_eq!(learning.lookup_at("かんじ", 0).unwrap(), ["感じ", "漢字"]);

        // 選ばずに確定しても、順は変わらない
        for _ in 0..9 {
            learning.record_at(&used(kanji()), false, 1).unwrap();
        }
        assert_eq!(learning.lookup_at("かんじ", 1).unwrap()[0], "感じ");

        // 予測でも同じ。ほかの読みとは、よく使う順
        let often = Clause::new("かんたん", "簡単");
        for _ in 0..3 {
            learning
                .record_at(&chosen(often.clone()), false, 1)
                .unwrap();
        }
        let found = learning.predict_at(&["かん".into()], 9, 1).unwrap();
        assert_eq!(found, [feeling(), often, kanji()]);

        // 保存しても残り、選び直せば戻る
        learning.save().unwrap();
        let mut learning = open(&dir);
        assert_eq!(learning.lookup_at("かんじ", 1).unwrap()[0], "感じ");
        learning.record_at(&chosen(kanji()), false, 1).unwrap();
        assert_eq!(learning.lookup_at("かんじ", 1).unwrap()[0], "漢字");
    }

    #[test]
    fn data_without_the_order_of_choices_is_kept() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        for (word, count) in [(kanji(), 3), (Clause::new("かんじ", "幹事"), 1)] {
            for _ in 0..count {
                learning.record_at(&chosen(word.clone()), false, 0).unwrap();
            }
        }
        learning
            .db
            .execute_batch("ALTER TABLE learning DROP COLUMN chosen")
            .unwrap();
        learning.save().unwrap();

        let mut learning = open(&dir);
        assert_eq!(learning.lookup_at("かんじ", 0).unwrap(), ["漢字", "幹事"]);
        let feeling = Clause::new("かんじ", "感じ");
        learning.record_at(&chosen(feeling), false, 0).unwrap();
        let found = learning.lookup_at("かんじ", 0).unwrap();
        assert_eq!(found, ["感じ", "漢字", "幹事"]);
    }

    fn contains(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn unreadable_data_can_be_reset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("learning.dat");
        fs::write(&path, b"broken").unwrap();
        assert!(Learning::open(&path, default_protector(), 10).is_err());
        assert!(path.exists());
        let learning = Learning::reset(&path, default_protector(), 10).unwrap();
        assert!(learning.list("").unwrap().is_empty());
        assert!(!path.exists());
    }

    #[test]
    fn learned_words_survive_reopening() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning.save().unwrap();
        assert_eq!(open(&dir).lookup("かんじ").unwrap(), ["漢字"]);
    }

    #[test]
    fn frequent_and_recent_words_come_first() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let other = Clause::new("かんじ", "幹事");
        for _ in 0..3 {
            learning.record_at(&used(kanji()), false, 0).unwrap();
        }
        learning.record_at(&used(other), false, 0).unwrap();
        assert_eq!(learning.lookup_at("かんじ", 0).unwrap(), ["漢字", "幹事"]);

        // 90日たつと3回分は約0.4回分になり、新しい1回に負ける
        let later = 90 * DAY;
        learning
            .record_at(&used(Clause::new("かんじ", "感じ")), false, later)
            .unwrap();
        assert_eq!(learning.lookup_at("かんじ", later).unwrap()[0], "感じ");
    }

    #[test]
    fn off_neither_records_nor_uses_but_keeps_data() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning.set_enabled(false);
        learning
            .record(&[Clause::new("かいぎ", "会議")], false)
            .unwrap();
        assert!(learning.lookup("かんじ").unwrap().is_empty());
        assert_eq!(learning.list("").unwrap().len(), 1);
        learning.set_enabled(true);
        assert_eq!(learning.lookup("かんじ").unwrap(), ["漢字"]);
    }

    #[test]
    fn disabling_keeps_data_and_survives_reuse_and_reopening() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        assert!(learning.set_disabled(&kanji(), true).unwrap());
        learning.record(&[kanji()], false).unwrap();
        learning.save().unwrap();

        let mut learning = open(&dir);
        assert!(learning.lookup("かんじ").unwrap().is_empty());
        let listed = learning.list("").unwrap();
        assert_eq!((listed.len(), listed[0].disabled), (1, true));

        assert!(learning.set_disabled(&kanji(), false).unwrap());
        assert_eq!(learning.lookup("かんじ").unwrap(), ["漢字"]);
    }

    #[test]
    fn links_survive_a_restart_and_are_cleared_with_the_rest() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let next = |text: &str| Clause::new(text, text);
        for _ in 0..3 {
            learning
                .record_links(Some("お世話に"), &[next("なって"), next("おります")])
                .unwrap();
        }
        for _ in 0..2 {
            learning
                .record_links(Some("お世話に"), &[next("なりました")])
                .unwrap();
        }
        // 1回だけのつながり、番号、文の切れ目の後は出さない
        learning
            .record_links(Some("お世話に"), &[next("なる")])
            .unwrap();
        for _ in 0..2 {
            learning
                .record_links(Some("番号"), &[next("0312")])
                .unwrap();
            learning
                .record_links(Some("です。"), &[next("では")])
                .unwrap();
        }
        learning.save().unwrap();

        let mut learning = open(&dir);
        let shown = |learning: &Learning, text: &str| -> Vec<String> {
            let found = learning.following(text, 6).unwrap();
            found.into_iter().map(|c| c.surface).collect()
        };
        assert_eq!(shown(&learning, "お世話に"), ["なって", "なりました"]);
        assert_eq!(shown(&learning, "なって"), ["おります"]);
        assert!(shown(&learning, "番号").is_empty());
        assert!(shown(&learning, "です。").is_empty());

        // 無効にした語は出さない。学習の一覧と書き出しには含めない
        assert!(learning.list("").unwrap().is_empty());
        let lines = crate::records::export(&learning).unwrap();
        assert!(lines.iter().all(|line| !line.contains("お世話に")));
        learning.record(&[next("なって")], false).unwrap();
        learning.set_disabled(&next("なって"), true).unwrap();
        assert_eq!(shown(&learning, "お世話に"), ["なりました"]);

        learning.clear().unwrap();
        assert!(shown(&learning, "お世話に").is_empty());
        assert!(shown(&open(&dir), "お世話に").is_empty());
    }

    #[test]
    fn prediction_matches_the_prefix_and_respects_off_and_disabled() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let meeting = Clause::new("かいぎ", "会議");
        learning.record(&[kanji(), meeting.clone()], false).unwrap();
        assert_eq!(
            learning.predict(&["かん".to_string()], 9).unwrap(),
            [kanji()]
        );
        assert_eq!(learning.predict(&["か".to_string()], 9).unwrap().len(), 2);
        let overlapping = ["か".to_string(), "かん".to_string()];
        assert_eq!(learning.predict(&overlapping, 9).unwrap().len(), 2);
        assert_eq!(learning.predict(&["か".to_string()], 1).unwrap().len(), 1);
        assert!(learning.predict(&["".to_string()], 9).unwrap().is_empty());

        learning.set_disabled(&kanji(), true).unwrap();
        assert_eq!(learning.predict(&["か".to_string()], 9).unwrap(), [meeting]);
        learning.set_enabled(false);
        assert!(learning.predict(&["か".to_string()], 9).unwrap().is_empty());
    }

    #[test]
    fn disabling_an_unknown_word_reports_nothing_changed() {
        let dir = TempDir::new().unwrap();
        assert!(!open(&dir).set_disabled(&kanji(), true).unwrap());
    }

    #[test]
    fn last_commit_can_be_disabled_once() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let meeting = Clause::new("かいぎ", "会議");
        learning.record(&[kanji()], false).unwrap();
        learning
            .record(std::slice::from_ref(&meeting), false)
            .unwrap();
        assert_eq!(learning.disable_last().unwrap(), [meeting]);
        assert!(learning.disable_last().unwrap().is_empty());
        assert_eq!(learning.lookup("かんじ").unwrap(), ["漢字"]);
    }

    #[test]
    fn private_input_is_not_recorded_or_mistaken_for_last_commit() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning
            .record(&[Clause::new("ひみつ", "秘密")], true)
            .unwrap();
        assert!(learning.list("ひみつ").unwrap().is_empty());
        assert!(learning.disable_last().unwrap().is_empty());
        assert_eq!(learning.lookup("かんじ").unwrap(), ["漢字"]);
    }

    #[test]
    fn long_text_and_control_characters_are_not_recorded() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let long = "長".repeat(MAX_SURFACE_CHARS + 1);
        learning
            .record(
                &[Clause::new("ながい", long), Clause::new("あ", "亜\n")],
                false,
            )
            .unwrap();
        assert!(learning.list("").unwrap().is_empty());
    }

    #[test]
    fn pruning_drops_old_words_but_never_disabled_ones() {
        let dir = TempDir::new().unwrap();
        let mut learning = open_with(&dir, 2);
        learning.record_at(&used(kanji()), false, 1).unwrap();
        learning.set_disabled(&kanji(), true).unwrap();
        for (time, reading) in [(2, "あ"), (3, "い"), (4, "う")] {
            learning
                .record_at(&used(Clause::new(reading, "字")), false, time)
                .unwrap();
        }
        let left: Vec<_> = learning
            .list("")
            .unwrap()
            .into_iter()
            .map(|e| e.reading)
            .collect();
        assert_eq!(left, ["う", "い", "かんじ"]);
    }

    #[test]
    fn list_searches_reading_and_surface_literally() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning
            .record(&[kanji(), Clause::new("かいぎ", "会議")], false)
            .unwrap();
        assert_eq!(learning.list("かん").unwrap().len(), 1);
        assert_eq!(learning.list("議").unwrap().len(), 1);
        assert!(learning.list("%").unwrap().is_empty());
    }

    #[test]
    fn clearing_removes_everything_including_flags_and_the_file() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning.set_disabled(&kanji(), true).unwrap();
        learning.save().unwrap();
        learning.clear().unwrap();
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        assert!(learning.disable_last().unwrap().is_empty());

        learning.record(&[kanji()], false).unwrap();
        assert_eq!(learning.lookup("かんじ").unwrap(), ["漢字"]);
        assert_eq!(learning.list("").unwrap()[0].count, 1);
    }

    #[test]
    fn pruned_words_leave_no_trace_in_the_database() {
        let dir = TempDir::new().unwrap();
        let mut learning = open_with(&dir, 1);
        learning
            .record_at(&used(Clause::new("けす", "消去対象")), false, 1)
            .unwrap();
        learning.record_at(&used(kanji()), false, 2).unwrap();
        let plain = learning.db.serialize("main").unwrap();
        assert!(contains(&plain, "漢字"));
        assert!(!contains(&plain, "消去対象"));
    }

    #[cfg(windows)]
    #[test]
    fn saved_file_is_encrypted() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning.save().unwrap();
        let file = fs::read(dir.path().join("learning.dat")).unwrap();
        assert!(!contains(&file, "漢字") && !contains(&file, "かんじ"));
        assert!(!contains(&file, "SQLite"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn damaged_file_is_an_error_and_is_left_alone() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("learning.dat");
        for broken in [&b"broken"[..], b"OSKRLRN1broken"] {
            fs::write(&path, broken).unwrap();
            assert!(Learning::open(&path, default_protector(), 10).is_err());
            assert_eq!(fs::read(&path).unwrap(), broken);
        }
    }

    fn slip(previous: &str, typed: &str, meant: &str) -> Slip {
        Slip {
            previous: previous.into(),
            typed: typed.into(),
            meant: meant.into(),
        }
    }

    #[test]
    fn repeated_slips_become_likely_and_are_cleared_with_the_rest() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let (sa, su, t) = (slip("k", "s", "a"), slip("k", "s", "u"), slip("", "t", "r"));
        for (now, slip) in [(1, &sa), (2, &sa), (3, &t), (4, &su)] {
            learning
                .record_slips_at(std::slice::from_ref(slip), false, now)
                .unwrap();
        }
        // 記録しない入力と、オフの間
        learning
            .record_slips_at(std::slice::from_ref(&t), true, 5)
            .unwrap();
        learning.set_enabled(false);
        learning
            .record_slips_at(std::slice::from_ref(&t), false, 5)
            .unwrap();
        learning.set_enabled(true);
        learning.save().unwrap();
        let mut learning = open(&dir);
        let of = |learning: &Learning| -> Vec<(Slip, u32, bool)> {
            let list = learning.revisions().unwrap().into_iter();
            list.map(|r| (r.slip, r.count, r.is_likely)).collect()
        };
        let expected = vec![(sa.clone(), 2, true), (su.clone(), 1, false), (t, 1, false)];
        assert_eq!(of(&learning), expected);
        // 直し方が割れたら、候補にしない
        learning.record_slips_at(&[su], false, 6).unwrap();
        assert!(of(&learning).iter().all(|item| !item.2));
        assert!(learning.list("").unwrap().is_empty());
        learning.clear().unwrap();
        assert!(of(&learning).is_empty());
        assert!(!dir.path().join("learning.dat").exists());
    }

    #[test]
    fn data_from_before_revisions_can_be_opened() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        learning.record(&[kanji()], false).unwrap();
        learning.db.execute_batch("DROP TABLE revision").unwrap();
        learning.save().unwrap();
        let mut learning = open(&dir);
        assert_eq!(learning.list("").unwrap().len(), 1);
        assert!(learning.revisions().unwrap().is_empty());
        learning
            .record_slips(&[slip("k", "s", "a")], false)
            .unwrap();
        assert_eq!(learning.revisions().unwrap().len(), 1);
    }

    #[test]
    fn kinds_of_slips_are_limited() {
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let slips: Vec<Slip> = (0..MAX_SLIPS + 5)
            .map(|n| slip("", &n.to_string(), "a"))
            .collect();
        for (now, slip) in slips.iter().enumerate() {
            learning
                .record_slips_at(std::slice::from_ref(slip), false, now as i64)
                .unwrap();
        }
        let left = learning.revisions().unwrap();
        assert_eq!(left.len(), MAX_SLIPS);
        assert!(left.iter().all(|r| r.slip != slips[0]));
    }

    /// 上限まで入れたときの速さを見る。`cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore = "速度の測定用"]
    fn speed_at_the_limit() {
        use std::time::Instant;
        let dir = TempDir::new().unwrap();
        let mut learning = open(&dir);
        let words: Vec<_> = (0..DEFAULT_LIMIT)
            .map(|i| Clause::new(format!("よみ{i}"), format!("表記{i}")))
            .collect();
        learning.record(&words, false).unwrap();
        let time = |name: &str, run: &mut dyn FnMut()| {
            let started = Instant::now();
            run();
            println!("{name}: {:.2}ms", started.elapsed().as_secs_f64() * 1000.0);
        };
        time("記録", &mut || {
            learning.record(&[kanji()], false).unwrap()
        });
        time("検索", &mut || drop(learning.lookup("かんじ").unwrap()));
        time("保存", &mut || learning.save().unwrap());
        time("読み込み", &mut || drop(open(&dir)));
        let size = fs::metadata(dir.path().join("learning.dat")).unwrap().len();
        println!("ファイル: {}KB", size / 1000);
    }

    #[test]
    fn tuned_words_follow_what_was_learned() {
        let dir = tempfile::tempdir().unwrap();
        let mut learning = open(&dir);
        let feeling = Clause::new("かんじ", "感じ");
        learning.set_tuned(vec![feeling.clone(), kanji()]);
        let lookup = |learning: &Learning| learning.lookup("かんじ").unwrap();
        assert_eq!(lookup(&learning), ["感じ", "漢字"]);
        learning.record(&[kanji()], false).unwrap();
        assert_eq!(lookup(&learning), ["漢字", "感じ"]);
        let predicted = learning.predict(&["かん".into()], 5).unwrap();
        assert_eq!(predicted, [kanji(), feeling.clone()]);
        assert_eq!(
            learning.reading_of("感じ").unwrap().as_deref(),
            Some("かんじ")
        );
        // 学習した語の一覧には出さない。無効にはできる
        assert_eq!(learning.list("").unwrap().len(), 1);
        assert!(learning.set_disabled(&feeling, true).unwrap());
        assert_eq!(lookup(&learning), ["漢字"]);
        assert_eq!(learning.reading_of("感じ").unwrap(), None);
        assert!(learning.set_disabled(&feeling, false).unwrap());
        learning.set_enabled(false);
        assert_eq!(lookup(&learning), ["感じ", "漢字"]);
        learning.set_tuned(Vec::new());
        assert!(lookup(&learning).is_empty());
    }
}

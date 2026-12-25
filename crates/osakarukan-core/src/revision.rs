//! 打ち直し。バックスペースなどで消してから打ち直したキーを、確定したときのキーと比べ、
//! どのキーをどう打ち間違えたかを調べる。
//!
//! 記録して設定画面で見せるだけで、変換や予測には使わない。

use std::collections::HashSet;

use crate::touch;

/// 1か所の打ち間違い。打った語は残さず、前後のキーだけを持つ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Slip {
    /// 直前のキー。先頭なら空。
    pub previous: String,
    /// 打ってしまったキー。打ち忘れなら空。
    pub typed: String,
    /// 打ち直したキー。余分なキーを消したなら空。
    pub meant: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 隣のキーとの取り違え。
    Beside,
    /// 離れたキーとの取り違え。
    Far,
    Extra,
    Missing,
    Swapped,
}

impl Kind {
    pub const ALL: [Self; 5] = [
        Self::Beside,
        Self::Far,
        Self::Extra,
        Self::Missing,
        Self::Swapped,
    ];
}

impl Slip {
    pub fn kind(&self) -> Kind {
        match (self.typed.len(), self.meant.len()) {
            (_, 0) => Kind::Extra,
            (0, _) => Kind::Missing,
            (1, 1) => {
                let mut keys = self.typed.chars().zip(self.meant.chars());
                if keys.all(|(typed, meant)| is_beside(typed, meant)) {
                    Kind::Beside
                } else {
                    Kind::Far
                }
            }
            _ => Kind::Swapped,
        }
    }
}

/// 覚えておく、消す前のキーの数。
const MAX_DRAFTS: usize = 16;

/// 変わっていないキーがこれより少なければ、別の語に変えたのか区別できないので記録しない。
const MIN_SAME: usize = 2;

/// 1回の入力で、消し始めたときのキー。
#[derive(Debug, Default, Clone)]
pub(crate) struct Drafts(Vec<String>);

impl Drafts {
    pub fn add(&mut self, keys: String) {
        // 続けて消している間は、最初の形だけを残す
        let is_erasing = self.0.last().is_some_and(|last| last.starts_with(&keys));
        if !is_erasing && self.0.len() < MAX_DRAFTS {
            self.0.push(keys);
        }
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    /// 確定したキーと比べて、打ち間違いを取り出す。同じ間違いは1回と数える。
    pub fn slips(&mut self, committed: &str) -> Vec<Slip> {
        let mut seen = HashSet::new();
        std::mem::take(&mut self.0)
            .iter()
            .filter_map(|draft| slip(draft, committed))
            .filter(|found| seen.insert(found.clone()))
            .map(|(_, slip)| slip)
            .collect()
    }
}

fn is_beside(a: char, b: char) -> bool {
    touch::beside(a).iter().any(|(key, _)| *key == b)
}

/// 打ち直しの前後の違いが1か所なら、その位置と打ち間違い。`draft`は途中で消し始めたので、
/// `committed`の初めの部分と比べる。
fn slip(draft: &str, committed: &str) -> Option<(usize, Slip)> {
    let is_romaji = |text: &str| text.chars().all(|c| c.is_ascii_lowercase() || c == '-');
    if !is_romaji(draft) || !is_romaji(committed) {
        return None;
    }
    let same = draft
        .bytes()
        .zip(committed.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&draft[same..], &committed[same..]);
    let first = old.chars().next()?;
    let next = new.chars().next();
    // `typed`文字を`meant`文字に直したと考えると、残りが合うか
    let fits = |typed: usize, meant: usize| {
        let rest = (old.get(typed..), new.get(meant..));
        matches!(rest, (Some(old), Some(new)) if new.starts_with(old))
    };
    let is_swapped =
        old.len() > 1 && new.len() > 1 && fits(2, 2) && old[..2].bytes().eq(new[..2].bytes().rev());
    let is_doubled = draft[..same].ends_with(first);
    let (typed, meant) = if is_swapped {
        (2, 2)
    } else if is_doubled && fits(1, 0) {
        (1, 0)
    } else if fits(1, 1) && next.is_some_and(|next| is_beside(first, next)) {
        (1, 1)
    } else if fits(0, 1) {
        (0, 1)
    } else if fits(1, 1) {
        (1, 1)
    } else if fits(1, 0) {
        (1, 0)
    } else {
        return None;
    };
    if same + old.len() - typed < MIN_SAME {
        return None;
    }
    let slip = Slip {
        previous: draft[same.saturating_sub(1)..same].to_string(),
        typed: old[..typed].to_string(),
        meant: new[..meant].to_string(),
    };
    Some((same, slip))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(draft: &str, committed: &str) -> Option<(String, String, String, Kind)> {
        slip(draft, committed).map(|(_, s)| {
            let kind = s.kind();
            (s.previous, s.typed, s.meant, kind)
        })
    }

    fn is(
        previous: &str,
        typed: &str,
        meant: &str,
        kind: Kind,
    ) -> Option<(String, String, String, Kind)> {
        Some((previous.into(), typed.into(), meant.into(), kind))
    }

    #[test]
    fn each_kind_of_slip_is_told_apart() {
        // 最後まで打ってから直したとき
        assert_eq!(found("ryouksi", "ryoukai"), is("k", "s", "a", Kind::Beside));
        assert_eq!(found("tyoukai", "ryoukai"), is("", "t", "r", Kind::Beside));
        assert_eq!(found("ryoukei", "ryoukai"), is("k", "e", "a", Kind::Far));
        assert_eq!(found("ryoukkai", "ryoukai"), is("k", "k", "", Kind::Extra));
        assert_eq!(found("ryouksai", "ryoukai"), is("k", "s", "", Kind::Extra));
        assert_eq!(found("ryukai", "ryoukai"), is("y", "", "o", Kind::Missing));
        assert_eq!(
            found("ryokuai", "ryoukai"),
            is("o", "ku", "uk", Kind::Swapped)
        );
        // すぐ気付いて直したとき
        assert_eq!(found("ryouks", "ryoukai"), is("k", "s", "a", Kind::Beside));
        assert_eq!(found("ryoukk", "ryoukai"), is("k", "k", "", Kind::Extra));
        assert_eq!(found("ryu", "ryoukai"), is("y", "", "o", Kind::Missing));
        // 余分なキーを消して、そのまま確定した
        assert_eq!(found("ryoukaik", "ryoukai"), is("i", "k", "", Kind::Extra));
    }

    #[test]
    fn rewording_is_ignored() {
        // 同じように打ち直した、続きを書き足した
        assert_eq!(found("ryoukai", "ryoukai"), None);
        assert_eq!(found("ryou", "ryoukai"), None);
        // 2か所以上違う
        assert_eq!(found("kaigi", "kaisya"), None);
        assert_eq!(found("ryoukaini", "ryoukai"), None);
        // 手掛かりが少ない
        assert_eq!(found("s", "ka"), None);
        assert_eq!(found("ks", "ka"), None);
        // ローマ字ではないもの
        assert_eq!(found("ki\u{3087}", "kiya"), None);
        assert_eq!(found("rei1", "rei2"), None);
        assert_eq!(found("", "ka"), None);
    }

    #[test]
    fn one_mistake_is_counted_once() {
        let mut drafts = Drafts::default();
        // 後ろから順に消した
        for keys in ["tyouk", "tyou"] {
            drafts.add(keys.into());
        }
        assert_eq!(drafts.0.len(), 1);
        // 打ち進めてから、先頭の間違いに気付いた
        drafts.add("tyoukai".into());
        assert_eq!(drafts.slips("ryoukai").len(), 1);
        assert!(drafts.slips("ryoukai").is_empty());
        // 同じ場所を2回間違えたら、それぞれ数える
        drafts.add("ryouks".into());
        drafts.add("ryoukq".into());
        assert_eq!(drafts.slips("ryoukai").len(), 2);
    }
}

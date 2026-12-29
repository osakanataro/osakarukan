//! キーの配置と、指の動きの判断。Android版の`SoftKeyboard.kt`と同じ動きにする。
//!
//! 指を離したときに打つ。離す前に次のキーに触れたら、前のキーを先に打つ。
//! ほかの文字も打てるキーは、長押しで選ぶものを出し、指を横に動かして選ぶ。

use std::time::{Duration, Instant};

use crate::keys::{LETTERS, Look, MODE, MORE, SHIFT, SYMBOLS, Shift, SoftKey, rows};

pub const REPEAT_AFTER: Duration = Duration::from_millis(400);
const REPEAT: Duration = Duration::from_millis(50);
const DOUBLE: Duration = Duration::from_millis(400);

const KEYS_IN_ROW: f32 = 10.0;
/// 押し間違いの費用。変換エンジンの辞書と同じ尺度。ばらつきは、キーの幅の0.35倍とみなす。
const PER_DISTANCE: f32 = 2040.0;
const MAX_COST: f32 = 3000.0;
/// 端で、触れた位置を外側へずらす幅。キーの幅に対する割合。中央に近いほど小さくする。
const OUTWARD: f32 = 0.2;
/// 左右の空白で、端のキーに触れたとみなす幅。キーの幅に対する割合。
const MARGIN: f32 = 0.25;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn center(&self) -> (f32, f32) {
        (
            (self.left + self.right) / 2.0,
            (self.top + self.bottom) / 2.0,
        )
    }
}

/// 大きさ。長さはすべて画素。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Size {
    pub left: f32,
    /// キーの上の、候補を出す帯の高さ。
    pub strip: f32,
    pub width: f32,
    pub row: f32,
    pub gap: f32,
    /// 長押しで選ぶ文字の幅の下限。
    pub min_choice: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub key: SoftKey,
    pub row: usize,
    pub area: Area,
    /// キーの間も含めた、触れる範囲の右端。
    end: f32,
}

/// 打つキーと、触れた場所の近くにあったほかのキー。
#[derive(Debug, Clone, PartialEq)]
pub struct Typed {
    pub name: String,
    pub near: Vec<(char, u32)>,
}

#[derive(Debug, Clone, Copy)]
struct Active {
    cell: usize,
    pointer: u32,
    has_repeated: bool,
    /// 次に繰り返すか、選ぶものを出す時刻。
    due: Option<Instant>,
}

#[derive(Default)]
pub struct Board {
    look: Look,
    size: Size,
    cells: Vec<Cell>,
    active: Option<Active>,
    choices: Vec<(SoftKey, Area)>,
    chosen: Option<usize>,
    /// 最後に触れた位置。
    at: (f32, f32),
    shifted: Option<Instant>,
}

impl Board {
    pub fn look(&self) -> &Look {
        &self.look
    }

    pub fn cells(&self) -> &[Cell] {
        &self.cells
    }

    /// 押しているキーの位置。
    pub fn pressed(&self) -> Option<usize> {
        self.active.map(|active| active.cell)
    }

    /// 長押しで出した文字と、選んでいるか。
    pub fn choices(&self) -> impl Iterator<Item = (&SoftKey, Area, bool)> {
        let items = self.choices.iter().enumerate();
        items.map(|(index, (key, area))| (key, *area, self.chosen == Some(index)))
    }

    /// 次に`tick`を呼ぶ時刻。
    pub fn due(&self) -> Option<Instant> {
        self.active.and_then(|active| active.due)
    }

    /// 並びが変わっても、押している途中の指は見失わない。
    pub fn set_look(&mut self, mut look: Look) {
        look.is_resizing &= look.is_converting;
        if self.look != look {
            if self.look.page != look.page {
                // 同じ場所が別のキーになるので、押している途中のキーは打たない
                self.release();
            }
            self.look = look;
            self.arrange();
        }
    }

    pub fn resize(&mut self, size: Size) {
        // 置き直しただけなら、押している途中のキーを取り消さない
        if self.size == size {
            return;
        }
        self.release();
        self.size = size;
        self.arrange();
    }

    fn arrange(&mut self) {
        let count = self.cells.len();
        self.cells.clear();
        let Size {
            left,
            strip,
            width,
            row: height,
            gap,
            ..
        } = self.size;
        for (row, keys) in rows(&self.look).into_iter().enumerate() {
            let unit = width / keys.iter().map(|key| key.width).sum::<f32>();
            let mut x = left;
            for key in keys {
                let end = x + unit * key.width;
                let top = strip + row as f32 * height;
                let area = Area {
                    left: x + gap,
                    top: top + gap,
                    right: end - gap,
                    bottom: top + height - gap,
                };
                self.cells.push(Cell {
                    key,
                    row,
                    area,
                    end,
                });
                x = end;
            }
        }
        if self.cells.len() != count {
            self.release();
        }
    }

    /// 触れた場所のキー。文字のキーどうしの境目だけは、`aimed_x`で決める。
    fn touched(&self, at: (f32, f32)) -> Option<usize> {
        let is_letter = |cell: &usize| self.cells[*cell].key.correctable().is_some();
        let touched = self.find(at)?;
        if !is_letter(&touched) {
            return Some(touched);
        }
        let aimed = self.find((self.aimed_x(at.0), at.1));
        aimed.filter(is_letter).or(Some(touched))
    }

    /// 押すつもりだった横の位置。指は端まで届ききらず、中央寄りに触れやすいので、外側へずらす。
    fn aimed_x(&self, x: f32) -> f32 {
        let width = self.size.width;
        let from_center = (x - self.size.left) * 2.0 / width - 1.0;
        x + from_center * OUTWARD * width / KEYS_IN_ROW
    }

    fn find(&self, (x, y): (f32, f32)) -> Option<usize> {
        let Size { left, width, .. } = self.size;
        let margin = MARGIN * width / KEYS_IN_ROW;
        if !(left - margin..=left + width + margin).contains(&x) {
            return None;
        }
        let last = self.cells.last()?.row;
        let row = ((y - self.size.strip) / self.size.row).max(0.0) as usize;
        let row = row.min(last);
        let in_row = |cell: &Cell| cell.row == row;
        let hit = |cell: &Cell| in_row(cell) && x < cell.end;
        let found = self.cells.iter().position(hit);
        found.or_else(|| self.cells.iter().rposition(in_row))
    }

    pub fn down(&mut self, at: (f32, f32), pointer: u32, now: Instant) -> Option<Typed> {
        let typed = self.finish(now);
        self.at = at;
        self.begin(self.touched(at), pointer, now);
        typed
    }

    /// 日本語を入力できない欄では、入力の切り替えだけ押せない。
    pub fn is_enabled(&self, key: &SoftKey) -> bool {
        self.look.is_allowed || key.name != MODE
    }

    fn begin(&mut self, cell: Option<usize>, pointer: u32, now: Instant) {
        let cell = cell.filter(|cell| self.is_enabled(&self.cells[*cell].key));
        self.active = cell.map(|cell| {
            let key = &self.cells[cell].key;
            let has_timer = key.repeats() || !key.choices.is_empty();
            Active {
                cell,
                pointer,
                has_repeated: false,
                due: has_timer.then(|| now + REPEAT_AFTER),
            }
        });
    }

    /// 指が隣のキーに動いたら、そのキーに移る。
    pub fn moved(&mut self, at: (f32, f32), pointer: u32, now: Instant) {
        let Some(active) = self.active.filter(|active| active.pointer == pointer) else {
            return;
        };
        self.at = at;
        if !self.choices.is_empty() {
            self.choose();
            return;
        }
        let next = self.touched(at);
        let can_move = next.is_some_and(|next| self.is_enabled(&self.cells[next].key));
        if next != Some(active.cell) && can_move && !active.has_repeated {
            self.release();
            self.begin(next, pointer, now);
        }
    }

    pub fn up(&mut self, at: (f32, f32), pointer: u32, now: Instant) -> Option<Typed> {
        self.moved(at, pointer, now);
        self.active.filter(|active| active.pointer == pointer)?;
        self.finish(now)
    }

    /// 時間が来たら、繰り返すか、選ぶものを出す。
    pub fn tick(&mut self, now: Instant) -> Option<Typed> {
        let active = self.active.as_mut()?;
        if active.due.is_none_or(|due| now < due) {
            return None;
        }
        let key = &self.cells[active.cell].key;
        if key.repeats() {
            active.has_repeated = true;
            active.due = Some(now + REPEAT);
            return Some(Typed {
                name: key.name.clone(),
                near: Vec::new(),
            });
        }
        active.due = None;
        let cell = active.cell;
        self.open(cell);
        None
    }

    /// 1つ上に、選べる文字を並べる。真ん中のものを指の上に置き、端からはみ出さないようにする。
    fn open(&mut self, cell: usize) {
        let Cell { key, area, .. } = self.cells[cell].clone();
        let size = area.width().max(self.size.min_choice);
        let count = key.choices.len();
        let first = count / 2;
        let from = self.size.left;
        let most = from + (self.size.width - size * count as f32).max(0.0);
        let left = area.center().0 - size / 2.0 - first as f32 * size;
        let left = left.clamp(from, most);
        let bottom = area.top - self.size.gap;
        let top = (bottom - (area.bottom - area.top)).max(0.0);
        let place = |(index, key): (usize, SoftKey)| {
            let left = left + index as f32 * size;
            let area = Area {
                left,
                top,
                right: left + size,
                bottom,
            };
            (key, area)
        };
        self.choices = key.choices.into_iter().enumerate().map(place).collect();
        self.chosen = Some(first);
    }

    /// 指の横の位置にある文字を選ぶ。左右に大きく外れたら、何も選ばない。
    fn choose(&mut self) {
        let first = self.choices[0].1;
        let index = ((self.at.0 - first.left) / first.width()).floor() as i32;
        let count = self.choices.len() as i32;
        let is_near = (-1..=count).contains(&index);
        self.chosen = is_near.then(|| index.clamp(0, count - 1) as usize);
    }

    /// 触れた場所の近くにある、別の文字のキー。
    ///
    /// 指の位置は、押すつもりのキーの中心の周りにばらつくと考え、中心までの距離から費用を求める。
    fn near(&self, pressed: usize) -> Vec<(char, u32)> {
        if self.cells[pressed].key.correctable().is_none() {
            return Vec::new();
        }
        let aimed = self.aimed_x(self.at.0);
        let distance = |cell: &Cell| {
            let (x, y) = cell.area.center();
            let x = (aimed - x) / (self.size.width / KEYS_IN_ROW);
            let y = (self.at.1 - y) / self.size.row;
            x * x + y * y
        };
        let here = distance(&self.cells[pressed]);
        let others = self.cells.iter().enumerate();
        others
            .filter(|(index, _)| *index != pressed)
            .filter_map(|(_, cell)| {
                let cost = PER_DISTANCE * (distance(cell) - here).max(0.0);
                let key = cell.key.correctable()?;
                (cost <= MAX_COST).then_some((key, cost as u32))
            })
            .collect()
    }

    fn finish(&mut self, now: Instant) -> Option<Typed> {
        let active = self.active?;
        let (key, near) = if self.choices.is_empty() {
            let key = self.cells[active.cell].key.clone();
            (
                (!active.has_repeated).then_some(key),
                self.near(active.cell),
            )
        } else {
            let chosen = self.chosen.map(|index| self.choices[index].0.clone());
            (chosen, Vec::new())
        };
        self.release();
        self.typed(key?, near, now)
    }

    /// 指`pointer`が押しているキーを、打たずに離したことにする。
    pub fn cancel(&mut self, pointer: u32) {
        if self.active.is_some_and(|active| active.pointer == pointer) {
            self.release();
        }
    }

    /// 打たずに、指を離したことにする。
    pub fn release(&mut self) {
        self.active = None;
        self.choices.clear();
        self.chosen = None;
    }

    fn typed(&mut self, key: SoftKey, near: Vec<(char, u32)>, now: Instant) -> Option<Typed> {
        let mut look = self.look.clone();
        let page = [LETTERS, SYMBOLS, MORE]
            .into_iter()
            .find(|page| *page == key.name);
        if key.name == SHIFT && look.is_converting {
            look.is_resizing = !look.is_resizing;
        } else if key.name == SHIFT {
            // 1回で次の1文字だけ、続けて2回で押し続けた状態にする
            let is_double = self.shifted.is_some_and(|last| now - last < DOUBLE);
            look.shift = match look.shift {
                Shift::Off => Shift::Once,
                Shift::Once if is_double => Shift::Locked,
                _ => Shift::Off,
            };
            self.shifted = Some(now);
        } else if let Some(page) = page {
            (look.page, look.shift) = (page, Shift::Off);
        } else {
            if key.character().is_some() && look.shift == Shift::Once {
                look.shift = Shift::Off;
            }
            self.set_look(look);
            return Some(Typed {
                name: key.name,
                near,
            });
        }
        self.set_look(look);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Hand {
        board: Board,
        now: Instant,
    }

    impl Hand {
        fn new(is_on: bool) -> Self {
            let mut board = Board::default();
            board.resize(Size {
                left: 100.0,
                strip: 40.0,
                width: 1000.0,
                row: 60.0,
                gap: 3.0,
                min_choice: 48.0,
            });
            board.set_look(Look {
                is_on,
                ..Look::default()
            });
            Self {
                board,
                now: Instant::now(),
            }
        }

        fn center(&self, label: &str) -> (f32, f32) {
            let mut cells = self.board.cells().iter();
            let cell = cells.find(|cell| cell.key.label == label);
            cell.unwrap_or_else(|| panic!("{label}がない"))
                .area
                .center()
        }

        fn pass(&mut self, time: Duration) -> Option<Typed> {
            self.now += time;
            self.board.tick(self.now)
        }

        fn down(&mut self, label: &str, pointer: u32) -> Option<String> {
            let typed = self.board.down(self.center(label), pointer, self.now);
            typed.map(|typed| typed.name)
        }

        fn tap(&mut self, label: &str) -> String {
            let at = self.center(label);
            assert_eq!(self.board.down(at, 1, self.now), None);
            let typed = self.board.up(at, 1, self.now);
            self.now += Duration::from_secs(1);
            typed.map(|typed| typed.name).unwrap_or_default()
        }

        /// 長押ししてから、指を横に動かして離す。
        fn hold(&mut self, label: &str, step: f32) -> String {
            let (x, y) = self.center(label);
            self.board.down((x, y), 1, self.now);
            assert_eq!(self.pass(REPEAT_AFTER), None);
            let at = (x + step, y);
            self.board.moved(at, 1, self.now);
            let typed = self.board.up(at, 1, self.now);
            typed.map(|typed| typed.name).unwrap_or_default()
        }
    }

    #[test]
    fn keys_are_typed_when_released() {
        let mut hand = Hand::new(true);
        for label in ["q", "p", "a", "m"] {
            assert_eq!(hand.tap(label), label);
        }
        for (label, name) in [
            ("ー", "-"),
            ("空白", "Space"),
            ("改行", "Enter"),
            ("、", ","),
        ] {
            assert_eq!(hand.tap(label), name);
        }
    }

    #[test]
    fn every_key_fits_without_overlapping() {
        let mut hand = Hand::new(true);
        for page in [LETTERS, SYMBOLS, MORE] {
            hand.board.set_look(Look {
                page,
                ..Look::default()
            });
            let cells = hand.board.cells();
            for pair in cells.windows(2).filter(|pair| pair[0].row == pair[1].row) {
                assert!(pair[0].area.right <= pair[1].area.left);
            }
            assert!(cells.iter().all(|cell| cell.area.width() > 40.0));
            assert!(cells.iter().all(|cell| cell.area.right <= 1100.0));
        }
    }

    #[test]
    fn a_second_finger_types_the_first_key() {
        let mut hand = Hand::new(true);
        assert_eq!(hand.down("k", 1), None);
        assert_eq!(hand.down("a", 2).as_deref(), Some("k"));
        // 先の指を離しても、もう一度は打たない
        let k = hand.center("k");
        assert_eq!(hand.board.up(k, 1, hand.now), None);
        let a = hand.center("a");
        assert_eq!(hand.board.up(a, 2, hand.now).unwrap().name, "a");
    }

    #[test]
    fn a_finger_can_move_to_the_next_key() {
        let mut hand = Hand::new(true);
        hand.down("k", 1);
        let l = hand.center("l");
        hand.board.moved(l, 1, hand.now);
        assert_eq!(hand.board.up(l, 1, hand.now).unwrap().name, "l");
    }

    #[test]
    fn placing_again_does_not_cancel_a_key() {
        let mut hand = Hand::new(true);
        hand.down("k", 1);
        hand.board.resize(hand.board.size);
        let k = hand.center("k");
        assert_eq!(hand.board.up(k, 1, hand.now).unwrap().name, "k");
    }

    #[test]
    fn backspace_repeats_while_held() {
        let mut hand = Hand::new(true);
        hand.down("⌫", 1);
        assert_eq!(hand.pass(Duration::from_millis(300)), None);
        for _ in 0..3 {
            assert_eq!(hand.pass(REPEAT_AFTER).unwrap().name, "Backspace");
        }
        let at = hand.center("⌫");
        assert_eq!(hand.board.up(at, 1, hand.now), None);
        assert_eq!(hand.pass(REPEAT_AFTER), None);
    }

    #[test]
    fn holding_offers_other_characters() {
        let mut hand = Hand::new(true);
        assert_eq!(hand.hold("。", 0.0), ",");
        let step = hand.board.cells()[0].area.width();
        assert_eq!(hand.hold("。", -step), "!");
        assert_eq!(hand.hold("。", step), "?");
        assert_eq!(hand.hold("。", -5.0 * step), "");
        assert_eq!(hand.tap("。"), ".");
        for (label, digit) in "qwertyuiop".chars().zip("1234567890".chars()) {
            assert_eq!(hand.hold(&label.to_string(), 0.0), digit.to_string());
        }
        let mut hand = Hand::new(false);
        assert_eq!(hand.hold(".", 0.0), ".");
    }

    #[test]
    fn shift_lasts_for_one_letter_or_until_released() {
        let mut hand = Hand::new(true);
        hand.tap("⇧");
        assert_eq!((hand.tap("Q"), hand.tap("q")), ("Q".into(), "q".into()));
        let at = hand.center("⇧");
        for _ in 0..2 {
            hand.board.down(at, 1, hand.now);
            hand.board.up(at, 1, hand.now);
        }
        assert_eq!((hand.tap("Q"), hand.tap("W")), ("Q".into(), "W".into()));
        hand.tap("⇪");
        assert_eq!(hand.tap("q"), "q");
    }

    #[test]
    fn clauses_can_be_resized_while_converting() {
        let mut hand = Hand::new(true);
        let look = |is_converting| Look {
            is_on: true,
            is_composing: is_converting,
            is_converting,
            ..Look::default()
        };
        hand.board.set_look(look(true));
        assert_eq!(hand.tap("◀"), "Left");
        assert_eq!(hand.tap("区切"), "");
        for _ in 0..2 {
            assert_eq!(hand.tap("短"), "Shift+Left");
        }
        assert_eq!(hand.tap("長"), "Shift+Right");
        // 続けて打つ文字は、大文字にならない
        assert_eq!(hand.tap("q"), "q");
        hand.tap("区切");
        assert_eq!(hand.tap("▶"), "Right");
        // 確定すると、元のキーに戻る
        hand.tap("区切");
        let is_resizing = hand.board.look().is_resizing;
        hand.board.set_look(Look {
            is_resizing,
            ..look(false)
        });
        assert_eq!(hand.tap("◀"), "Left");
        hand.tap("⇧");
        assert_eq!(hand.tap("Q"), "Q");
    }

    #[test]
    fn neighbors_are_reported_only_near_the_edge() {
        let mut hand = Hand::new(true);
        let mut near = |x: f32| {
            let (center, y) = hand.center("t");
            let at = (center + x, y);
            hand.board.down(at, 1, hand.now);
            let typed = hand.board.up(at, 1, hand.now).unwrap();
            assert_eq!(typed.name, "t");
            typed.near.into_iter().collect::<Vec<_>>()
        };
        let cost = |near: &[(char, u32)], key| near.iter().find(|n| n.0 == key).map(|n| n.1);
        let left = near(-45.0);
        assert!(cost(&left, 'r').unwrap() < 300, "{left:?}");
        assert!(cost(&left, 'y').is_none_or(|cost| cost > 2500), "{left:?}");
        let middle = near(0.0);
        assert!(cost(&middle, 'r').unwrap() > 1500, "{middle:?}");
    }

    #[test]
    fn a_password_field_does_not_switch_to_japanese() {
        let mut hand = Hand::new(false);
        assert_eq!(hand.tap("A"), MODE);
        hand.board.set_look(Look {
            is_allowed: false,
            enter: "検索",
            ..Look::default()
        });
        assert_eq!((hand.tap("A"), hand.tap("q")), ("".into(), "q".into()));
        assert_eq!(hand.tap("検索"), "Enter");
    }

    #[test]
    fn letters_near_the_edge_reach_toward_the_center() {
        let mut hand = Hand::new(true);
        // 左の端は100、キーの幅は100
        let mut tap = |x: f32, row: f32| {
            let at = (x, 40.0 + 60.0 * row + 30.0);
            hand.board.down(at, 1, hand.now);
            let typed = hand.board.up(at, 1, hand.now);
            hand.now += Duration::from_secs(1);
            typed.map(|typed| typed.name).unwrap_or_default()
        };
        // 「s」の側に少し入っても「a」、「o」の側に少し入っても「p」
        assert_eq!((tap(210.0, 1.0), tap(220.0, 1.0)), ("a".into(), "s".into()));
        assert_eq!((tap(990.0, 0.0), tap(980.0, 0.0)), ("p".into(), "o".into()));
        // 真ん中では変わらない
        assert_eq!((tap(598.0, 0.0), tap(602.0, 0.0)), ("t".into(), "y".into()));
        // 文字でないキーの範囲は、狭くも広くもならない
        assert_eq!((tap(248.0, 2.0), tap(252.0, 2.0)), ("".into(), "Z".into()));
        assert_eq!(tap(948.0, 2.0), "m");
        assert_eq!(tap(952.0, 2.0), "Backspace");
    }

    #[test]
    fn the_space_beside_the_keys_types_nothing() {
        let mut hand = Hand::new(true);
        // キーは100から1100まで
        for (x, row, name) in [
            (60.0, 0.0, None),
            (60.0, 3.0, None),
            (1140.0, 2.0, None),
            (1140.0, 3.0, None),
            (90.0, 0.0, Some("q")),
            (1110.0, 0.0, Some("p")),
            (1110.0, 3.0, Some("Enter")),
        ] {
            let at = (x, 40.0 + 60.0 * row + 30.0);
            hand.board.down(at, 1, hand.now);
            let typed = hand.board.up(at, 1, hand.now).map(|typed| typed.name);
            assert_eq!(typed.as_deref(), name, "{x} {row}");
        }
    }

    #[test]
    fn a_key_is_not_typed_after_the_page_has_changed() {
        let mut hand = Hand::new(true);
        let at = hand.board.cells()[0].area.center();
        hand.board.down(at, 1, hand.now);
        let look = |page| Look {
            page,
            ..Look::default()
        };
        hand.board.set_look(look(SYMBOLS));
        assert_eq!(hand.board.up(at, 1, hand.now), None);
        // 切り替わりを伴わない変化では、打てる
        hand.board.down(at, 1, hand.now);
        hand.board.set_look(Look {
            is_composing: true,
            ..look(SYMBOLS)
        });
        assert!(hand.board.up(at, 1, hand.now).is_some());
    }

    #[test]
    fn only_the_cancelled_finger_is_dropped() {
        let mut hand = Hand::new(true);
        let at = hand.board.cells()[0].area.center();
        hand.board.down(at, 1, hand.now);
        hand.board.cancel(2);
        assert!(hand.board.up(at, 1, hand.now).is_some());
        hand.board.down(at, 1, hand.now);
        hand.board.cancel(1);
        assert_eq!(hand.board.up(at, 1, hand.now), None);
    }

    #[test]
    fn pages_can_be_switched() {
        let mut hand = Hand::new(true);
        hand.tap("123");
        assert_eq!(hand.tap("@"), "@");
        hand.tap("他");
        assert_eq!(hand.tap("「"), "「");
        hand.tap("ABC");
        assert_eq!(hand.tap("q"), "q");
    }
}

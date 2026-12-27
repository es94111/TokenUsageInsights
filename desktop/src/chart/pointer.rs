//! 滑鼠指到的項目，以及它帶動的變色與提示框動畫。時間和 Chart.js 的預設相同。

use super::{Tween, ease_out_quart};
use gpui_kit::{App, Point, Window, point};
use std::{cell::Cell, rc::Rc};

pub struct Pointer<T> {
    now: Option<T>,
    before: Option<T>,
    tint: Tween,
    fade: Tween,
    fade_from: f32,
    fade_now: Cell<f32>,
    travel_from: Option<Point<f32>>,
    /// 提示框目前畫在哪裡，下一次從這裡移過去。
    pub shown: Rc<Cell<Option<Point<f32>>>>,
}

/// 這一格畫面要用的數值。
#[derive(Clone)]
pub struct Pose<T> {
    now: Option<T>,
    before: Option<T>,
    tint: f32,
    pub fade: f32,
    travel: f32,
    from: Option<Point<f32>>,
    shown: Rc<Cell<Option<Point<f32>>>>,
}

impl<T: Copy + PartialEq> Pointer<T> {
    pub fn new(cx: &App) -> Self {
        Self {
            now: None,
            before: None,
            tint: Tween::new(0, cx),
            fade: Tween::new(0, cx),
            fade_from: 0.0,
            fade_now: Cell::new(0.0),
            travel_from: None,
            shown: Rc::default(),
        }
    }

    pub fn now(&self) -> Option<T> {
        self.now
    }

    /// 有改變時回傳 `true`。
    pub fn set(&mut self, next: Option<T>, cx: &App) -> bool {
        if self.now == next {
            return false;
        }
        if self.now.is_some() {
            self.before = self.now;
        }
        if self.now.is_some() != next.is_some() {
            self.fade_from = self.fade_now.get();
            self.fade = Tween::new(200, cx);
        }
        // 完全看不到時直接出現在新位置，不從很遠的地方飛過來。
        self.travel_from = self.shown.get().filter(|_| self.fade_now.get() > 0.0);
        self.tint = Tween::new(400, cx);
        self.now = next;
        true
    }

    pub fn pose(&self, window: &Window, cx: &App) -> Pose<T> {
        let goal = if self.now.is_some() { 1.0 } else { 0.0 };
        let fade = self.fade_from + (goal - self.fade_from) * self.fade.at(window, cx);
        self.fade_now.set(fade);
        let t = ease_out_quart(self.tint.at(window, cx));
        Pose {
            now: self.now,
            before: self.before,
            tint: t,
            fade,
            travel: 1.0 - t,
            from: self.travel_from,
            shown: self.shown.clone(),
        }
    }
}

impl<T: Copy + PartialEq> Pose<T> {
    /// 某個項目變色的程度，0 到 1。
    pub fn tint(&self, item: T) -> f32 {
        if self.now == Some(item) {
            self.tint
        } else if self.before == Some(item) {
            1.0 - self.tint
        } else {
            0.0
        }
    }

    /// 提示框要顯示的項目；淡出時仍是上一個。
    pub fn item(&self) -> Option<T> {
        self.now.or(self.before.filter(|_| self.fade > 0.0))
    }

    /// 提示框離目的地還有多遠。
    pub fn shift(&self, goal: Point<f32>) -> Point<f32> {
        let from = self.from.unwrap_or(goal);
        let shift = point(
            (from.x - goal.x) * self.travel,
            (from.y - goal.y) * self.travel,
        );
        self.shown.set(Some(goal + shift));
        shift
    }
}

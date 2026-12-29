//! 趨勢圖的費用文字放在哪裡，才不會蓋住圓點或彼此重疊。規則和原版的
//! `layoutSessionTrendCostLabels` 相同。

/// 每個會話佔的寬度小於這個值時，文字轉成直的。
pub const TURN_BELOW: f32 = 26.0;
/// 文字和文字、文字和圓點之間的距離。
const GAP: f32 = 3.0;
const DOT: f32 = 10.0;
const INSET: f32 = 2.0;

pub struct Item {
    pub x: f32,
    /// 較高的那個長條的頂端。
    pub top: f32,
    /// 折線的圓點，隱藏時沒有。
    pub dot: Option<f32>,
    pub width: f32,
}

#[derive(Clone, Copy)]
struct Block {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Block {
    fn hits(&self, other: &Block, gap: f32) -> bool {
        self.left - gap < other.left + other.width
            && self.left + self.width + gap > other.left
            && self.top - gap < other.top + other.height
            && self.top + self.height + gap > other.top
    }
}

pub struct Area {
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
}

/// 每個文字的中心；沒有位置的是 `None`。
pub fn place(items: &[Item], area: &Area, turned: bool, line: f32) -> Vec<Option<(f32, f32)>> {
    let dots: Vec<Block> = items
        .iter()
        .filter_map(|item| {
            Some(Block {
                left: item.x - DOT,
                top: item.dot? - DOT,
                width: DOT * 2.0,
                height: DOT * 2.0,
            })
        })
        .collect();
    let mut placed: Vec<Block> = Vec::new();
    let mut find = |item: &Item| {
        let long = (item.width + INSET * 2.0).ceil().max(14.0);
        let (width, height) = if turned { (line, long) } else { (long, line) };
        let (first, last) = (area.left + INSET, area.right - width - INSET);
        let (highest, lowest) = (area.top + INSET, area.bottom - height - INSET);
        if last < first || lowest < highest {
            return None;
        }
        let left = (item.x - width / 2.0).max(first).min(last);
        // 先往上找，再往下找；每次都移到剛好避開擋住的東西。
        let search = |start: f32, up: bool| {
            let mut top = start;
            while (highest..=lowest).contains(&top) {
                let here = Block {
                    left,
                    top,
                    width,
                    height,
                };
                let dot = dots.iter().find(|dot| here.hits(dot, 0.0));
                let Some(other) = dot.or_else(|| placed.iter().find(|other| here.hits(other, GAP)))
                else {
                    return Some(here);
                };
                let gap = if dot.is_some() { 2.0 } else { GAP };
                let next = if up {
                    other.top - height - gap
                } else {
                    other.top + other.height + gap
                };
                if up != (next < top) || next == top {
                    break;
                }
                top = next;
            }
            None
        };
        let found = search(lowest.min(item.top - 5.0 - height), true)
            .or_else(|| search(highest.max(item.top + 6.0), false))
            .or_else(|| search(highest, false))?;
        placed.push(found);
        Some((
            found.left + found.width / 2.0,
            found.top + found.height / 2.0,
        ))
    };
    items.iter().map(&mut find).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 期望值是執行原版 `layoutSessionTrendCostLabels` 的結果。
    #[test]
    fn labels_match_the_page() {
        let items: Vec<_> = [
            (50.0, 100.0, 100.0),
            (90.0, 150.0, 140.0),
            (130.0, 40.0, 60.0),
            (170.0, 30.0, 30.0),
            (210.0, 190.0, 185.0),
            (222.0, 190.0, 185.0),
            (234.0, 190.0, 185.0),
        ]
        .map(|(x, top, dot)| Item {
            x,
            top,
            dot: Some(dot),
            width: 30.0,
        })
        .into();
        let area = Area {
            left: 20.0,
            right: 260.0,
            top: 20.0,
            bottom: 200.0,
        };
        let heights = |turned| {
            let placed = place(&items, &area, turned, 12.0);
            let each = placed.iter().zip(&items).map(|(place, item)| {
                let (x, y) = place.unwrap();
                assert_eq!(x, item.x);
                y
            });
            each.collect::<Vec<_>>()
        };
        assert_eq!(
            heights(false),
            [82.0, 122.0, 29.0, 48.0, 167.0, 152.0, 137.0]
        );
        assert_eq!(
            heights(true),
            [71.0, 111.0, 89.0, 59.0, 156.0, 119.0, 156.0]
        );
    }
}

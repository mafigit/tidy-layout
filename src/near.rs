// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Ours, not TALA's: the cards by the squares of a grid, for questions about a place that only
//! the cards around it can answer. Who asks gets those and maybe some more, never fewer.

use std::collections::HashMap;
use std::ops::Range;

use crate::graph::{Node, Point};

/// A card that reaches into more squares than this is asked everywhere.
const MANY_SQUARES: f64 = 4096.0;

#[derive(Clone, Debug, Default)]
pub struct Near {
    /// How wide a square is.
    step: f64,
    squares: HashMap<(i64, i64), Vec<usize>>,
    everywhere: Vec<usize>,
    /// The cards that are filed.
    cards: Range<usize>,
}

impl Near {
    /// The cards from `first` on, each with so much more around it as `reach` says for it.
    pub(crate) fn new(nodes: &[Node], first: usize, reach: impl Fn(usize) -> f64) -> Self {
        let (tl, br) = bounding_box(nodes);
        // About a card and its gap, and never more than some four squares each way for every card
        // of a row of a square diagram: a card as wide as the world is filed in a few hundred.
        let step = ((br.x - tl.x).max(br.y - tl.y) / (4.0 * (nodes.len() as f64).sqrt())).max(256.0);
        let mut near = Near { step, cards: first..nodes.len(), ..Near::default() };
        for (card, node) in nodes.iter().enumerate().skip(first) {
            let reach = reach(card);
            let from = near.square(Point { x: node.top_left.x - reach, y: node.top_left.y - reach });
            let to = near.square(Point { x: node.right() + reach, y: node.bottom() + reach });
            if squares_between(from, to) > MANY_SQUARES {
                near.everywhere.push(card);
                continue;
            }
            for x in from.0..=to.0 {
                for y in from.1..=to.1 {
                    near.squares.entry((x, y)).or_default().push(card);
                }
            }
        }
        near
    }

    fn square(&self, point: Point) -> (i64, i64) {
        ((point.x / self.step).floor() as i64, (point.y / self.step).floor() as i64)
    }

    fn in_square(&self, square: (i64, i64)) -> impl Iterator<Item = usize> {
        self.squares.get(&square).map_or(&[][..], Vec::as_slice).iter().copied()
    }

    /// The cards a point may be within reach of.
    pub(crate) fn at(&self, point: Point) -> impl Iterator<Item = usize> {
        self.everywhere.iter().copied().chain(self.in_square(self.square(point)))
    }

    /// Whether `asked` says yes to one of the cards that may be within reach of the box between
    /// two corners. One may be asked twice.
    pub(crate) fn any_over(&self, from: Point, to: Point, mut asked: impl FnMut(usize) -> bool) -> bool {
        let (from, to) = (self.square(from), self.square(to));
        if squares_between(from, to) > self.cards.len() as f64 {
            return self.cards.clone().any(asked);
        }
        self.everywhere.iter().any(|card| asked(*card))
            || (from.0..=to.0).any(|x| (from.1..=to.1).any(|y| self.in_square((x, y)).any(&mut asked)))
    }
}

/// How many squares there are from one to another, both counted.
fn squares_between(from: (i64, i64), to: (i64, i64)) -> f64 {
    (to.0 as f64 - from.0 as f64 + 1.0) * (to.1 as f64 - from.1 as f64 + 1.0)
}

/// TALA `tightBoundingBox`.
pub(crate) fn bounding_box(nodes: &[Node]) -> (Point, Point) {
    let mut tl = Point { x: f64::INFINITY, y: f64::INFINITY };
    let mut br = Point { x: f64::NEG_INFINITY, y: f64::NEG_INFINITY };
    for node in nodes {
        tl.x = tl.x.min(node.top_left.x);
        tl.y = tl.y.min(node.top_left.y);
        br.x = br.x.max(node.right());
        br.y = br.y.max(node.bottom());
    }
    (tl, br)
}

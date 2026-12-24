// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of how a card finds its connections while a diagram is arranged: what that costs.

use crate::gorand::GoRand;
use crate::graph::{Edge, Graph, LINES_GIVEN, LOOKED_AT, Node, Point};
use crate::pipeline::{Drawing, layout};

fn below(random: &mut GoRand, end: usize) -> usize {
    ((random.float64() * end as f64) as usize).min(end - 1)
}

/// How the cards of a diagram are connected.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Sort {
    /// Any card to any other.
    AnyToAny,
    /// Rows of cards, each connected to some of the next row, all arrows one way.
    Tiers,
    /// Groups that are connected within, and here and there to another.
    Teams,
    /// Cards that hang on others in trees, some of them on a ring.
    Trees,
    /// Cards with the same neighbours: the engine makes clusters of them.
    Clusters,
    /// Groups with nothing between them, and cards with no connection at all.
    Apart,
    /// Several connections between two cards, both ways round.
    Doubles,
}

pub(crate) const SORTS: [Sort; 7] = [Sort::AnyToAny, Sort::Tiers, Sort::Teams, Sort::Trees, Sort::Clusters, Sort::Apart, Sort::Doubles];

/// A diagram of `count` cards of that sort. Every third connection has a label, and in every
/// second diagram some cards are as large as a frame around others.
pub(crate) fn diagram(sort: Sort, count: usize, seed: i64) -> Graph {
    let random = &mut GoRand::new(seed);
    let framed = below(random, 2) == 0;
    let nodes = (0..count)
        .map(|card| {
            let (mut width, mut height) = (100.0 + 20.0 * below(random, 7) as f64, 60.0 + 20.0 * below(random, 4) as f64);
            if framed && below(random, 5) == 0 {
                (width, height) = (width * 3.0, height * 4.0);
            }
            Node { top_left: Point { x: (card % 5) as f64 * 300.0, y: (card / 5) as f64 * 200.0 }, width, height }
        })
        .collect();
    let mut ends: Vec<(usize, usize)> = Vec::new();
    match sort {
        Sort::AnyToAny => ends.extend((0..count * 3 / 2).map(|_| (below(random, count), below(random, count)))),
        Sort::Tiers => {
            let row = 3 + below(random, 3);
            for card in row..count {
                let above = (card / row - 1) * row;
                ends.extend((0..1 + below(random, 2)).map(|_| (above + below(random, row), card)));
            }
        }
        Sort::Teams => {
            for card in 0..count {
                let team = card / 5 * 5;
                ends.push((card, team + below(random, (count - team).min(5))));
                if below(random, 4) == 0 {
                    ends.push((card, below(random, count)));
                }
            }
        }
        Sort::Trees => {
            let ring = below(random, 2) * (3 + below(random, 3));
            ends.extend((0..ring).map(|card| (card, (card + 1) % ring)));
            ends.extend((ring.max(1)..count).map(|card| (below(random, card), card)));
        }
        Sort::Clusters => {
            let hubs = 2 + below(random, 2);
            for card in hubs..count {
                let first = if card < hubs + (count - hubs) / 2 { 0 } else { 1 };
                ends.extend([(first, card), (card, (first + 1) % hubs)]);
            }
        }
        Sort::Apart => {
            for card in 0..count {
                let group = card % 3;
                if card > 3 && card + 2 < count {
                    ends.push((card, below(random, card / 3) * 3 + group));
                    ends.push((below(random, card / 3) * 3 + group, card));
                }
            }
        }
        Sort::Doubles => {
            for _ in 0..count {
                let pair = (below(random, count), below(random, count));
                ends.extend([pair, (pair.1, pair.0), pair].into_iter().take(1 + below(random, 3)));
            }
            // Not one after the other.
            random.shuffle(&mut ends);
        }
    }
    ends.retain(|(from, to)| from != to);
    let edges = ends
        .into_iter()
        .enumerate()
        .map(|(index, (from, to))| match index % 3 {
            0 => Edge { from, to, min_width: 30.0 + 10.0 * below(random, 12) as f64, min_height: 18.0 },
            _ => Edge::plain(from, to),
        })
        .collect();
    Graph::new(nodes, edges)
}

/// What the diagrams had for the engine to work on.
#[derive(Debug, Default)]
pub(crate) struct Seen {
    pub drawings: usize,
    pub clusters: usize,
    pub trees: usize,
    pub hierarchies: usize,
}

impl Seen {
    pub(crate) fn note(&mut self, drawing: &Drawing) {
        self.drawings += 1;
        self.clusters += usize::from(!drawing.graph.clusters.is_empty());
        self.trees += usize::from(drawing.graph.tree_links.iter().any(Option::is_some));
        self.hierarchies += usize::from(drawing.graph.levels.iter().any(Option::is_some));
    }
}

/// How many connections are looked at while such diagrams are arranged, for each one that a card
/// was given as its own.
fn looked_at_for_each(sort: Sort, count: usize) -> f64 {
    let before = (LOOKED_AT.get(), LINES_GIVEN.get());
    let mut seen = Seen::default();
    for seed in 1..=3 {
        if let Ok(drawing) = layout(&diagram(sort, count, seed), seed) {
            seen.note(&drawing);
        }
    }
    let (looked_at, given) = (LOOKED_AT.get() - before.0, LINES_GIVEN.get() - before.1);
    assert!(seen.drawings > 0 && given > 1000, "{sort:?}, {count} cards: {given} given, {seen:?}: the test says nothing");
    looked_at as f64 / given as f64
}

#[test]
fn a_card_that_asks_for_its_connections_goes_through_its_own_and_not_through_all() {
    for sort in SORTS {
        let (small, large) = (looked_at_for_each(sort, 10), looked_at_for_each(sort, 20));
        // A connection has two ends, and a few steps ask for one of them alone.
        assert!(small < 1.5 && large < 1.5, "{sort:?}: {small} looked at for each that was the card's own, and {large} among twice as many cards");
    }
}

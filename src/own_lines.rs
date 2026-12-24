// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of how a card finds its connections while a diagram is arranged: what that costs, and
//! that a diagram is arranged as it was when each question went through all connections, to the
//! last bit.

use crate::api::{ArrangeRequest, Card, Connection, LabelSize, arrange};
use crate::counted::{Work, so_far};
use crate::gorand::GoRand;
use crate::graph::{Edge, Graph, LINES_GIVEN, LOOKED_AT, Lines, NOTHING_FILED, Node, Point};
use crate::pipeline::{Drawing, layout};

pub(crate) fn below(random: &mut GoRand, end: usize) -> usize {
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
            let ring = below(random, 2) * (3 + below(random, 3)).min(count);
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

#[test]
fn the_gap_between_two_cards_far_apart_is_not_worked_out() {
    for sort in SORTS {
        let counted = || (so_far(Work::GapsWorkedOut), so_far(Work::PlacesTried));
        let before = counted();
        let arranged = (1..=3).filter(|seed| layout(&diagram(sort, 20, *seed), *seed).is_ok()).count();
        let (gaps, held) = (counted().0 - before.0, counted().1 - before.1);
        assert!(arranged > 0 && held > 10_000, "{sort:?}: {held} held: the test says nothing");
        assert!(gaps < held / 3, "{sort:?}: a card was held against another {held} times, and the gap worked out {gaps} times");
    }
}

/// The answer of `ask` as it was before the lists: each question goes through all connections.
fn through_all<T>(ask: impl FnOnce() -> T) -> T {
    NOTHING_FILED.set(true);
    let answer = ask();
    NOTHING_FILED.set(false);
    answer
}

/// Whatever a drawing consists of, numbers by their bits, or the words of the refusal.
fn told(drawing: &Result<Drawing, crate::pipeline::LayoutError>) -> String {
    let drawing = match drawing {
        Ok(drawing) => drawing,
        Err(error) => return format!("{error:?}"),
    };
    let bits = |points: &[Point]| points.iter().map(|point| (point.x.to_bits(), point.y.to_bits())).collect::<Vec<_>>();
    let cards: Vec<_> = drawing.graph.nodes.iter().map(|card| (bits(&[card.top_left]), card.width.to_bits(), card.height.to_bits())).collect();
    let routes: Vec<_> = drawing.routes.iter().map(|route| bits(route)).collect();
    // A number written with {:?} reads back as the same number.
    format!("{:?} {cards:?} {:?} {routes:?} {:?} {:?} {:?}", drawing.graph.ids, drawing.graph.edges, drawing.labels, drawing.graph.levels, drawing.graph.clusters)
}

#[test]
fn a_diagram_is_drawn_as_it_was_when_every_question_went_through_all_connections() {
    let mut seen = Seen::default();
    for sort in SORTS {
        for seed in 1..=24 {
            let given = diagram(sort, 4 + seed as usize % 11, seed);
            let old = through_all(|| layout(&diagram(sort, 4 + seed as usize % 11, seed), seed));
            let new = layout(&given, seed);
            assert_eq!(told(&new), told(&old), "{sort:?}, seed {seed}");
            if let Ok(drawing) = new {
                seen.note(&drawing);
            }
        }
    }
    assert!(seen.drawings > 150 && seen.clusters > 20 && seen.trees > 20 && seen.hierarchies > 20, "{seen:?}");
}

#[test]
fn so_is_the_drawing_picked_also_with_short_paths_and_connections_from_a_card_to_itself() {
    for sort in SORTS {
        for seed in 1..=4 {
            let given = diagram(sort, 5 + 2 * seed as usize, seed);
            let id = |card: usize| format!("c{card}");
            let cards = given.nodes.iter().enumerate().map(|(card, node)| Card { id: id(card), x: node.top_left.x, y: node.top_left.y, width: node.width, height: node.height });
            let mut connections: Vec<Connection> = given
                .edges
                .iter()
                .map(|edge| Connection { from: id(edge.from), to: id(edge.to), label: edge.has_label().then_some(LabelSize { width: edge.min_width, height: edge.min_height }) })
                .collect();
            connections.insert(connections.len() / 2, Connection { from: id(1), to: id(1), label: None });
            let request = ArrangeRequest { cards: cards.collect(), connections, short_paths: seed % 2 == 0 };
            let (old, new) = (through_all(|| arrange(&request)), arrange(&request));
            assert_eq!(format!("{new:?}"), format!("{old:?}"), "{sort:?}, seed {seed}");
        }
    }
}

#[test]
fn a_card_is_given_its_connections_in_their_order_whether_they_are_filed_or_not() {
    let random = &mut GoRand::new(5);
    let mut asked = 0;
    for round in 0..300 {
        let mut graph = diagram(SORTS[round % SORTS.len()], 3 + below(random, 12), round as i64);
        let count = graph.nodes.len();
        // Connections from a card to itself, some of them filed with the others.
        for _ in 0..below(random, 4) {
            let card = below(random, count);
            graph.edges.insert(below(random, graph.edges.len() + 1), Edge::plain(card, card));
        }
        // The last card is one that the lists do not know, in some.
        graph.lines = Lines::of(count - usize::from(round % 5 == 0), &graph.edges);
        // Some that joined the graph since, and a card with them.
        if round % 3 == 0 {
            graph.nodes.push(graph.nodes[0].clone());
            graph.edges.extend([Edge::plain(count, below(random, count)), Edge::plain(below(random, count), below(random, count))]);
        }
        if round % 4 == 0 {
            graph.hidden = (0..graph.edges.len()).filter(|_| below(random, 3) == 0).collect();
        }
        for card in 0..graph.nodes.len() {
            let all: Vec<usize> = (0..graph.edges.len()).filter(|index| graph.edges[*index].from == card || graph.edges[*index].to == card).collect();
            assert_eq!(graph.all_edges_of(card).map(|(index, _)| index).collect::<Vec<_>>(), all);
            let in_sight = |list: &[usize]| list.iter().copied().filter(|index| !graph.hidden.contains(index)).collect::<Vec<_>>();
            assert_eq!(graph.indexed_edges_of(card).map(|(index, _)| index).collect::<Vec<_>>(), in_sight(&all));
            for other in 0..graph.nodes.len() {
                let connected = graph.edges.iter().any(|edge| (edge.from == card && edge.to == other) || (edge.from == other && edge.to == card));
                assert_eq!(graph.are_connected(card, other), connected);
            }
            asked += all.len();
        }
        // A card's own list goes first, in its own order; who asks for all gets them as before.
        let mut own: Vec<Vec<usize>> = (0..graph.nodes.len()).map(|card| graph.all_edges_of(card).map(|(index, _)| index).collect()).collect();
        let filed = own.clone();
        own.iter_mut().for_each(|list| list.reverse());
        graph.own_edges = own.clone();
        for card in 0..graph.nodes.len() {
            let in_sight: Vec<usize> = own[card].iter().copied().filter(|index| !graph.hidden.contains(index)).collect();
            assert_eq!(graph.indexed_edges_of(card).map(|(index, _)| index).collect::<Vec<_>>(), in_sight);
            assert_eq!(graph.all_edges_of(card).map(|(index, _)| index).collect::<Vec<_>>(), filed[card]);
        }
    }
    assert!(asked > 5000, "{asked}");
}

#[test]
fn a_card_comes_too_close_where_the_gap_between_the_two_says_so_and_nowhere_else() {
    let random = &mut GoRand::new(11);
    let (mut close, mut clear) = (0, 0);
    for round in 0..600 {
        let mut graph = diagram(SORTS[round % SORTS.len()], 3 + below(random, 8), round as i64);
        for edge in &mut graph.edges {
            // Labels wider than high and higher than wide, some with less room than the plain gap.
            (edge.min_width, edge.min_height) = [(0.0, 0.0), (180.0, 18.0), (30.0, 260.0), (12.0, 9.0)][below(random, 4)];
        }
        graph.lines = Lines::of(graph.nodes.len(), &graph.edges);
        if round % 3 == 0 {
            let (from, to) = (below(random, graph.nodes.len() - 1), graph.nodes.len() - 1);
            graph.edges.push(Edge { from, to, min_width: 400.0, min_height: 300.0 });
        }
        for moving in 0..graph.nodes.len() {
            for other in (0..graph.nodes.len()).filter(|other| *other != moving) {
                let (card, second) = (graph.nodes[moving].clone(), graph.nodes[other].clone());
                // Around the other card, near the edge of what the widest gap allows, to the pixel.
                let gap = [0.0, 19.0, 20.0, 21.0, 59.0, 60.0, 61.0, 180.0, 259.0, 260.0, 299.0][below(random, 11)];
                let x = [second.top_left.x - card.width - gap, second.right() + gap, second.top_left.x][below(random, 3)];
                let y = [second.top_left.y - card.height - gap, second.bottom() + gap, second.top_left.y][below(random, 3)];
                let delta = graph.gap_between(moving, other, Point { x, y });
                let expected = x < second.right() + delta && x + card.width + delta > second.top_left.x && y < second.bottom() + delta && y + card.height + delta > second.top_left.y;
                assert_eq!(graph.comes_too_close(moving, other, Point { x, y }), expected, "round {round}, {moving} and {other} at {x}, {y}");
                *if expected { &mut close } else { &mut clear } += 1;
            }
        }
    }
    assert!(close > 5000 && clear > 5000, "{close} close, {clear} clear");
}

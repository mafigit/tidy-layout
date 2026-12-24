// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of the stage in which two cards swap places: what a try costs, and that its
//! price is that of the whole diagram, to the last bit.

use crate::counted::{Work, so_far};
use crate::gorand::GoRand;
use crate::graph::Graph;
use crate::optimizer::Allowed;
use crate::own_lines::{SORTS, Sort, below, diagram};
use crate::place::{Shapes, place_shaped};
use crate::routing::router::Costs;
use crate::swap::{Parts, crossings, in_order, length, smart_swap_positions, swap, swap_positions};
use crate::trees::find_trees;

/// What one try of two cards to swap places takes in diagrams of that many cards: cards priced,
/// pairs of connections asked whether they cross, pairs of cards held against each other.
fn for_each_try(sort: Sort, count: usize) -> [f64; 3] {
    let kinds = [Work::SwapsTried, Work::CardsPriced, Work::LinesCrossed, Work::PairsAsked];
    let mut sums = [0; 4];
    for seed in 1..=4 {
        let mut whole = diagram(sort, count, seed);
        let found = find_trees(&whole);
        // In no hierarchy: its cards do not swap.
        let Ok(mut placed) = place_shaped(&mut whole, &found, seed, Shapes { hierarchies: false, clusters: true }) else { continue };
        let before = kinds.map(so_far);
        swap(&mut placed);
        for (sum, (kind, before)) in sums.iter_mut().zip(kinds.into_iter().zip(before)) {
            *sum += so_far(kind) - before;
        }
    }
    assert!(sums[0] > 200, "{sort:?}, {count} cards: {sums:?}: the test says nothing");
    [1, 2, 3].map(|kind| sums[kind] as f64 / sums[0] as f64)
}

#[test]
fn two_cards_that_try_to_swap_ask_what_that_changes_and_not_the_whole_diagram() {
    for sort in [Sort::AnyToAny, Sort::Tiers, Sort::Teams, Sort::Doubles] {
        let (small, large) = (for_each_try(sort, 12), for_each_try(sort, 36));
        // Three times the cards have nine times the pairs, and three times those with one of the
        // two. Of connections it is more: in a small diagram many share a card and are not asked.
        for (kind, (what, most)) in [("cards priced", 1.6), ("pairs of connections", 7.0), ("pairs of cards", 4.5)].into_iter().enumerate() {
            let (small, large) = (small[kind], large[kind]);
            assert!(large < small * most, "{sort:?}, {what}: {small:.1} for each try, and {large:.1} in a diagram three times as large");
        }
    }
}

/// What the tries of a test met.
#[derive(Debug, Default)]
struct Met {
    tries: usize,
    refused: usize,
    /// In a diagram with a cluster, and one of its vessel with a card.
    with_clusters: usize,
    of_vessels: usize,
}

/// Every two cards of the diagram swap places in both ways: is the price that follows from the
/// parts, and whether they may stand so, what the whole diagram says?
fn try_all(graph: &mut Graph, met: &mut Met) {
    in_order(graph);
    let costs = Costs::of(graph);
    let (parts, allowed) = (Parts::of(graph, &costs), Allowed::from(graph));
    for a in 0..graph.nodes.len() {
        for b in (0..graph.nodes.len()).filter(|b| *b != a) {
            for swapped in [swap_positions, smart_swap_positions] {
                let before = (graph.nodes[a].clone(), graph.nodes[b].clone());
                swapped(graph, a, b);
                // Nothing of what was worked out for other places.
                graph.length_cache = Default::default();
                let (price, crossed) = parts.with_moved(graph, &costs, [a, b], [&before.0, &before.1]);
                graph.length_cache = Default::default();
                assert_eq!((price.to_bits(), crossed), (length(graph, &costs).to_bits(), crossings(graph)), "{a} and {b}: {price}");
                let may = allowed.now(graph);
                assert_eq!(allowed.now_for(graph, &[a, b]), may, "{a} and {b}");
                (graph.nodes[a], graph.nodes[b]) = before;
                met.tries += 1;
                met.refused += usize::from(!may);
                met.with_clusters += usize::from(!graph.vessels.is_empty());
                met.of_vessels += usize::from(graph.vessel_at(a).is_some() || graph.vessel_at(b).is_some());
            }
        }
    }
}

#[test]
fn the_price_of_a_swap_from_its_parts_is_that_of_the_whole_diagram_to_the_last_bit() {
    let mut met = Met::default();
    for sort in SORTS {
        for seed in 1..=8 {
            let mut whole = diagram(sort, 6 + 2 * seed as usize, seed);
            let found = find_trees(&whole);
            if let Ok(mut placed) = place_shaped(&mut whole, &found, seed, Shapes { hierarchies: seed % 2 == 0, clusters: true }) {
                try_all(&mut placed.graph, &mut met);
                // And from places no stage would leave them at, some on each other.
                let random = &mut GoRand::new(seed);
                for card in &mut placed.graph.nodes {
                    card.top_left.x = (random.float64() * 1200.0).round();
                    card.top_left.y = below(random, 12) as f64 * 70.0;
                }
                try_all(&mut placed.graph, &mut met);
            }
        }
    }
    assert!(met.tries > 20_000 && met.refused > 2_000 && met.refused < met.tries - 2_000 && met.with_clusters > 2_000 && met.of_vessels > 500, "{met:?}");
}

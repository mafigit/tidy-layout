// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tests of the stage in which two cards swap places: what a try costs.

use crate::counted::{Work, so_far};
use crate::own_lines::{Sort, diagram};
use crate::place::{Shapes, place_shaped};
use crate::swap::swap;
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

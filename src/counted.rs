// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Work counted, not timed: for the tests that say how the work of laying lines grows with the
//! diagram. Outside of tests counting is nothing at all.

/// What is counted.
#[derive(Clone, Copy)]
pub(crate) enum Work {
    /// What a search for a route notes about a point: written before it, or wiped after it.
    Notes,
    /// A card asked whether it is near a point, or in the way of a line to the edge of the diagram.
    CardsAsked,
    /// Something that keeps its place, a side of a card or a piece of a line, held against a piece
    /// that is still to be moved to the middle of its room.
    WallsAsked,
    /// The route of another connection held against a straight line that could replace a route.
    RoutesAsked,
    /// A card or a route held against a place a label could get.
    LabelNeighbours,
    /// A label looked at for whether something lies on it, to make room for it.
    LabelsLookedAt,
    /// A card held against a place another card could get.
    PlacesTried,
    /// The gap a card must keep to another worked out from the connections between the two.
    GapsWorkedOut,
    /// Two cards that swap places to see whether the diagram gets shorter.
    SwapsTried,
    /// What a card costs where it is worked out, by the stages that ask for the whole diagram.
    CardsPriced,
    /// Two connections asked whether they cross.
    LinesCrossed,
    /// Two cards held against each other for whether they may stand so after a move.
    PairsAsked,
}

#[cfg(test)]
thread_local! {
    /// One count for each kind of work.
    static COUNTS: std::cell::RefCell<[usize; 12]> = std::cell::RefCell::default();
}

#[inline(always)]
pub(crate) fn count(_work: Work, _amount: usize) {
    #[cfg(test)]
    COUNTS.with_borrow_mut(|counts| counts[_work as usize] += _amount);
}

/// How much of it was counted so far in this test.
#[cfg(test)]
pub(crate) fn so_far(work: Work) -> usize {
    COUNTS.with_borrow(|counts| counts[work as usize])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Card, Connection, LabelSize, Position, RouteRequest, SnapRequest, route, snap};

    /// Cards in rows and columns, each connected to the one to its right, every third to the one
    /// below it, and every fourth connection with a label.
    fn grid(columns: usize, rows: usize) -> RouteRequest {
        let id = |column: usize, row: usize| format!("{column}-{row}");
        let mut request = RouteRequest { cards: Vec::new(), connections: Vec::new() };
        for (row, column) in (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column))) {
            request.cards.push(Card { id: id(column, row), x: column as f64 * 320.0, y: row as f64 * 240.0, width: 200.0, height: 110.0 });
            let below = (row * columns + column).is_multiple_of(3);
            for (column_to, row_to) in [(column + 1, row), (column, row + 1)] {
                if column_to == columns || row_to == rows || (row_to > row && !below) {
                    continue;
                }
                let label = request.connections.len().is_multiple_of(4).then_some(LabelSize { width: 50.0, height: 18.0 });
                request.connections.push(Connection { from: id(column, row), to: id(column_to, row_to), label });
            }
        }
        request
    }

    /// How much of it laying the lines of such a grid takes, for each connection.
    fn for_each_line(work: Work, columns: usize, rows: usize) -> f64 {
        COUNTS.replace([0; 12]);
        let request = grid(columns, rows);
        route(&request).unwrap();
        let counted = COUNTS.with_borrow(|counts| counts[work as usize]);
        assert!(counted > 0, "nothing was counted: the test says nothing");
        counted as f64 / request.connections.len() as f64
    }

    /// How much of it takes a card of the middle of such a grid held over another, two columns and
    /// two rows on: there is room for it nowhere but where it came from.
    fn for_a_card_held(work: Work, columns: usize, rows: usize) -> usize {
        COUNTS.replace([0; 12]);
        let RouteRequest { cards, connections } = grid(columns, rows);
        let middle = &cards[rows / 2 * columns + columns / 2];
        let (moving, wanted) = (middle.id.clone(), Position { x: middle.x + 640.0, y: middle.y + 480.0 });
        let place = snap(&SnapRequest { cards, connections, moving, wanted, cell_size: Some(20.0) }).unwrap();
        assert!(place.ring > 40, "{place:?}");
        let counted = COUNTS.with_borrow(|counts| counts[work as usize]);
        assert!(counted > 0, "nothing was counted: the test says nothing");
        counted
    }

    #[test]
    fn a_place_a_card_could_get_is_held_against_the_cards_around_it_not_against_all() {
        let (small, large) = (for_a_card_held(Work::PlacesTried, 12, 12), for_a_card_held(Work::PlacesTried, 24, 24));
        assert!((large as f64) < small as f64 * 1.5, "{small} cards asked, and {large} in a diagram four times as large");
    }

    #[test]
    fn a_search_notes_something_about_the_points_it_reaches_not_about_every_point_of_the_diagram() {
        let (small, large) = (for_each_line(Work::Notes, 8, 8), for_each_line(Work::Notes, 16, 16));
        assert!(large < small * 1.5, "{small} for each line, and {large} in a diagram four times as large");
    }

    #[test]
    fn a_point_beside_the_cards_is_held_against_those_around_it_or_in_line_with_it_not_against_all() {
        // Of a line to the edge of the diagram a row or a column of cards may be in the way, and
        // those are twice as long here.
        let (small, large) = (for_each_line(Work::CardsAsked, 8, 8), for_each_line(Work::CardsAsked, 16, 16));
        assert!(large < small * 2.5, "{small} for each line, and {large} in a diagram four times as large");
    }

    #[test]
    fn the_room_of_a_piece_is_held_against_every_wall_once_not_again_for_each_piece_that_got_its_place() {
        let (small, large) = (for_each_line(Work::WallsAsked, 8, 8), for_each_line(Work::WallsAsked, 16, 16));
        assert!(large < small * 5.0, "{small} for each line, and {large} in a diagram four times as large");
    }

    #[test]
    fn a_straight_line_instead_of_a_route_is_held_against_the_routes_around_it_not_against_all() {
        let (small, large) = (for_each_line(Work::RoutesAsked, 8, 8), for_each_line(Work::RoutesAsked, 16, 16));
        assert!(large < small * 1.5, "{small} for each line, and {large} in a diagram four times as large");
    }

    #[test]
    fn a_place_for_a_label_is_held_against_what_lies_around_its_line_not_against_the_whole_diagram() {
        let (small, large) = (for_each_line(Work::LabelNeighbours, 8, 8), for_each_line(Work::LabelNeighbours, 16, 16));
        assert!(large < small * 1.5, "{small} for each line, and {large} in a diagram four times as large");
    }

    #[test]
    fn which_labels_lie_in_the_way_is_asked_again_only_once_a_line_moved_for_one() {
        let (small, large) = (for_each_line(Work::LabelsLookedAt, 8, 8), for_each_line(Work::LabelsLookedAt, 16, 16));
        assert!(large < small * 1.5, "{small} for each line, and {large} in a diagram four times as large");
    }
}

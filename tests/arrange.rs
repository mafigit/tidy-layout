// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the editor relies on when it asks the engine to arrange a diagram.

use tidy_layout::api::{ArrangeRequest, ArrangeResponse, ArrangedCard, CARD_GAP, RouteRequest, arrange, arrange_json, pick_seed, route};
use tidy_layout::graph::{Edge, Graph, Node, Point};
use tidy_layout::pipeline::{SEEDS, layout_best};
use tidy_layout::score::Score;
use serde_json::{Value, json};

fn request(value: Value) -> ArrangeRequest {
    serde_json::from_value(value).unwrap()
}

fn card(id: &str, x: f64, y: f64) -> Value {
    json!({ "id": id, "x": x, "y": y, "width": 220, "height": 120 })
}

/// A small landscape: `a` with three connections to `b`, a chain, a label, a card alone, and
/// cards that start on each other.
fn landscape() -> Value {
    json!({
        "cards": [
            card("a", 100.0, 40.0), card("b", 100.0, 40.0), card("c", 500.0, 300.0),
            card("d", 900.0, 60.0), card("e", 120.0, 700.0), card("alone", 300.0, 300.0),
        ],
        "connections": [
            { "from": "a", "to": "b" }, { "from": "a", "to": "b" }, { "from": "b", "to": "a" },
            { "from": "a", "to": "c", "label": { "width": 90, "height": 22 } },
            { "from": "c", "to": "d" }, { "from": "c", "to": "e" },
        ],
    })
}

fn arranged(value: Value) -> ArrangeResponse {
    arrange(&request(value)).unwrap()
}

fn gap(a: &ArrangedCard, b: &ArrangedCard) -> f64 {
    let beside = (b.x - (a.x + a.width)).max(a.x - (b.x + b.width));
    let above = (b.y - (a.y + a.height)).max(a.y - (b.y + b.height));
    beside.max(above)
}

#[test]
fn the_answer_keeps_the_order_and_the_ids_of_the_request() {
    let answer = arranged(landscape());
    let ids: Vec<&str> = answer.cards.iter().map(|card| card.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e", "alone"]);
}

#[test]
fn only_a_card_with_many_connections_grows() {
    let answer = arranged(landscape());
    let size = |id: &str| {
        let card = answer.cards.iter().find(|card| card.id == id).unwrap();
        (card.width, card.height)
    };
    // Three connections to one card: one side needs room for three, 4 times 40.
    assert_eq!(size("a"), (220.0, 160.0));
    assert_eq!(size("b"), (220.0, 160.0));
    for id in ["c", "d", "e", "alone"] {
        assert_eq!(size(id), (220.0, 120.0), "{id}");
    }
}

/// TALA puts cards that are alike in a row and gives them all the size of the largest; here
/// every card keeps its own.
#[test]
fn cards_of_a_cluster_keep_their_own_sizes() {
    // `big` and `small` are each connected to all four others: TALA stacks them as a cluster
    // and draws `small` 220 by 120 too.
    let mut cards = vec![card("big", 0.0, 0.0), json!({ "id": "small", "x": 0, "y": 200, "width": 180, "height": 80 })];
    let mut connections = Vec::new();
    for i in 0..4 {
        let id = format!("other{i}");
        cards.push(card(&id, 300.0 * i as f64, 400.0));
        connections.push(json!({ "from": "big", "to": id }));
        connections.push(json!({ "from": "small", "to": id }));
    }
    let answer = arranged(json!({ "cards": cards, "connections": connections }));
    let sizes: Vec<(f64, f64)> = answer.cards.iter().map(|card| (card.width, card.height)).collect();
    assert_eq!(sizes, [(220.0, 120.0), (180.0, 80.0), (220.0, 120.0), (220.0, 120.0), (220.0, 120.0), (220.0, 120.0)]);
}

#[test]
fn no_two_cards_come_closer_than_the_editor_s_gap() {
    for value in [landscape(), json!({ "cards": (0..9).map(|i| card(&format!("c{i}"), 0.0, 0.0)).collect::<Vec<_>>(), "connections": [] })] {
        let answer = arranged(value);
        for (i, first) in answer.cards.iter().enumerate() {
            for second in &answer.cards[i + 1..] {
                assert!(gap(first, second) >= CARD_GAP, "{} and {} are {} apart", first.id, second.id, gap(first, second));
            }
        }
    }
}

#[test]
fn the_top_left_corner_of_the_diagram_stays_where_it_was() {
    let answer = arranged(landscape());
    let left = answer.cards.iter().map(|card| card.x).fold(f64::INFINITY, f64::min);
    let top = answer.cards.iter().map(|card| card.y).fold(f64::INFINITY, f64::min);
    assert_eq!((left, top), (100.0, 40.0));
}

/// The landscape as the pipeline is given it: the cards in the order of the request.
fn landscape_graph() -> Graph {
    let nodes = (0..6).map(|_| Node { top_left: Point { x: 0.0, y: 0.0 }, width: 220.0, height: 120.0 }).collect();
    let plain = |from, to| Edge { from, to, min_width: 0.0, min_height: 0.0 };
    let edges = vec![plain(0, 1), plain(0, 1), plain(1, 0), Edge { from: 0, to: 2, min_width: 90.0, min_height: 22.0 }, plain(2, 3), plain(2, 4)];
    Graph::new(nodes, edges)
}

#[test]
fn the_seed_is_tala_s_pick_where_that_keeps_the_gap() {
    let answer = arranged(landscape());
    let best = layout_best(&landscape_graph(), &SEEDS).unwrap();
    assert_eq!(answer.seed, best.seed);
    // The places are TALA's, with empty columns and rows narrowed: the cards stand in TALA's
    // order, left to right and top to bottom.
    let drawing = &best.drawing.graph;
    let at = |id: usize| drawing.nodes[(0..drawing.nodes.len()).find(|node| drawing.id(*node) == id as i64).unwrap()].top_left;
    for (i, first) in answer.cards.iter().enumerate() {
        for (j, second) in answer.cards.iter().enumerate().skip(i + 1) {
            assert_eq!(first.x.total_cmp(&second.x), at(i).x.total_cmp(&at(j).x), "{} and {}", first.id, second.id);
            assert_eq!(first.y.total_cmp(&second.y), at(i).y.total_cmp(&at(j).y), "{} and {}", first.id, second.id);
        }
    }
}

fn score(penalty: f64, area: f64) -> Score {
    Score { penalty, area }
}

#[test]
fn of_the_seeds_that_keep_the_gap_the_best_by_tala_s_score_is_picked() {
    // All keep it: TALA's pick, the lowest penalty.
    assert_eq!(pick_seed(&[(score(3.0, 10.0), 40.0), (score(1.0, 10.0), 20.0), (score(2.0, 10.0), 60.0)]), Some(1));
    // TALA's best leaves two cards 19 apart: the next best.
    assert_eq!(pick_seed(&[(score(3.0, 10.0), 40.0), (score(1.0, 10.0), 19.0), (score(2.0, 10.0), 60.0)]), Some(2));
    // Equal penalties: the smaller area; equal scores: the later seed.
    assert_eq!(pick_seed(&[(score(1.0, 9.0), 40.0), (score(1.0, 10.0), 40.0), (score(5.0, 1.0), 40.0)]), Some(0));
    assert_eq!(pick_seed(&[(score(1.0, 9.0), 40.0), (score(1.0, 9.0), 40.0), (score(1.0, 9.0), -5.0)]), Some(1));
    // None keeps it.
    assert_eq!(pick_seed(&[(score(1.0, 9.0), 0.0), (score(1.0, 9.0), 19.9), (score(1.0, 9.0), -100.0)]), None);
    assert_eq!(pick_seed(&[]), None);
}

#[test]
fn a_connection_from_a_card_to_itself_has_no_say() {
    let mut with_loop = landscape();
    with_loop["connections"].as_array_mut().unwrap().insert(1, json!({ "from": "c", "to": "c" }));
    assert_eq!(arranged(with_loop), arranged(landscape()));
}

#[test]
fn a_card_alone_and_an_empty_diagram() {
    let one = arranged(json!({ "cards": [card("a", 37.0, -12.0)], "connections": [] }));
    assert_eq!(one.cards, [ArrangedCard { id: "a".into(), x: 37.0, y: -12.0, width: 220.0, height: 120.0 }]);
    assert!(arranged(json!({ "cards": [], "connections": [] })).cards.is_empty());
}

#[test]
fn unknown_cards_and_bad_sizes_are_refused() {
    let error = arrange(&request(json!({ "cards": [card("a", 0.0, 0.0)], "connections": [{ "from": "a", "to": "nope" }] })));
    assert_eq!(error.unwrap_err(), "unknown card: nope");
    let error = arrange(&request(json!({ "cards": [{ "id": "a", "x": 0, "y": 0, "width": 0, "height": 120 }], "connections": [] })));
    assert_eq!(error.unwrap_err(), "card a needs a finite position and a positive size");
}

#[test]
fn json_in_and_out() {
    let answer: Value = serde_json::from_str(&arrange_json(&json!({ "cards": [card("a", 0.0, 0.0)], "connections": [] }).to_string())).unwrap();
    assert_eq!(answer, json!({ "cards": [{ "id": "a", "x": 0.0, "y": 0.0, "width": 220.0, "height": 120.0 }], "seed": answer["seed"] }));
    let failure: Value = serde_json::from_str(&arrange_json("{}")).unwrap();
    assert!(failure["error"].as_str().unwrap().starts_with("not an arrange request"), "{failure}");
}

/// The room between two cards along the axis that separates them.
fn apart(a: &ArrangedCard, b: &ArrangedCard) -> (f64, f64) {
    ((b.x - (a.x + a.width)).max(a.x - (b.x + b.width)), (b.y - (a.y + a.height)).max(a.y - (b.y + b.height)))
}

fn labelled(from: &str, to: &str, width: f64) -> Value {
    json!({ "from": from, "to": to, "label": { "width": width, "height": 22 } })
}

/// TALA leaves 440 between two cards with four labelled connections, and 280 between two large
/// ones with one: an empty column or row is no wider than what crosses it needs.
#[test]
fn an_empty_column_or_row_is_as_wide_as_the_widest_label_across_it() {
    let four = [labelled("a", "b", 145.0), labelled("a", "b", 201.0), labelled("a", "b", 117.0), labelled("a", "b", 222.0)];
    let answer = arranged(json!({ "cards": [card("a", 0.0, 0.0), card("b", 600.0, 0.0)], "connections": four }));
    let (beside, above) = apart(&answer.cards[0], &answer.cards[1]);
    assert_eq!(beside.max(above), 222.0, "{:?}", answer.cards);

    let large = |id: &str, width: f64, height: f64| json!({ "id": id, "x": 0, "y": 0, "width": width, "height": height });
    let answer = arranged(json!({
        "cards": [large("a", 792.0, 520.0), large("b", 800.0, 632.0)],
        "connections": [labelled("a", "b", 145.0), labelled("a", "b", 201.0)],
    }));
    let (beside, above) = apart(&answer.cards[0], &answer.cards[1]);
    // One above the other: a label lies beside a line that runs down, 22 high, so the gap is
    // that of two connected cards.
    let wanted = if above > beside { 60.0 } else { 201.0 };
    assert_eq!(beside.max(above), wanted, "{:?}", answer.cards);
}


/// xorshift64.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % limit
    }
}

/// Whatever the diagram: no two cards closer than the editor's gap, the routes can be laid, and
/// no empty column or row is wider than the widest label across it, or 60.
#[test]
fn on_random_diagrams_no_empty_column_or_row_is_wider_than_it_needs() {
    let mut random = Random(20261129);
    for diagram in 0..150 {
        let count = 2 + random.below(8) as usize;
        let cards: Vec<Value> = (0..count)
            .map(|i| {
                let (width, height) = (120 + 20 * random.below(30), 80 + 20 * random.below(20));
                json!({ "id": format!("c{i}"), "x": 20 * random.below(70), "y": 20 * random.below(45), "width": width, "height": height })
            })
            .collect();
        let mut connections = Vec::new();
        for _ in 0..random.below(3 * count as u64) {
            let (from, to) = (random.below(count as u64), random.below(count as u64));
            let label = (random.below(2) == 0).then(|| json!({ "width": 40 + random.below(200), "height": 22 }));
            connections.push(json!({ "from": format!("c{from}"), "to": format!("c{to}"), "label": label }));
        }
        let value = json!({ "cards": cards, "connections": connections });
        let answer = arranged(value.clone());
        for (i, first) in answer.cards.iter().enumerate() {
            for second in &answer.cards[i + 1..] {
                assert!(gap(first, second) >= CARD_GAP, "diagram {diagram}: {} and {} are {} apart", first.id, second.id, gap(first, second));
            }
        }
        let placed: Vec<Value> = answer.cards.iter().map(|c| json!({ "id": c.id, "x": c.x, "y": c.y, "width": c.width, "height": c.height })).collect();
        let request: RouteRequest = serde_json::from_value(json!({ "cards": placed, "connections": value["connections"] })).unwrap();
        route(&request).unwrap_or_else(|error| panic!("diagram {diagram}: {error}"));

        let at = |id: &str| answer.cards.iter().find(|c| c.id == id).unwrap();
        for rows in [false, true] {
            let span = |c: &ArrangedCard| if rows { (c.y, c.y + c.height) } else { (c.x, c.x + c.width) };
            let mut spans: Vec<(f64, f64)> = answer.cards.iter().map(span).collect();
            spans.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut reach = spans[0].1;
            for (start, end) in spans {
                if start > reach {
                    let needed = value["connections"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|c| {
                            let (from, to) = (span(at(c["from"].as_str().unwrap())), span(at(c["to"].as_str().unwrap())));
                            (from.1 <= reach && to.0 >= start) || (to.1 <= reach && from.0 >= start)
                        })
                        .filter_map(|c| c["label"][if rows { "height" } else { "width" }].as_f64())
                        .fold(60.0, f64::max);
                    assert!(start - reach <= needed, "diagram {diagram}: an empty {} {} wide, {needed} needed", if rows { "row" } else { "column" }, start - reach);
                }
                reach = reach.max(end);
            }
        }
    }
}

/// Five frames as blocks: `a` with four labelled connections to `b`, and to `c` and `d`; `e`
/// alone. TALA packs `e` between `a` and `b`, where it held `b` 340 away from `a`, though 222
/// is the widest label: a piece with no connection to the rest goes out of their way.
#[test]
fn a_card_with_no_connection_to_the_rest_does_not_hold_them_apart() {
    let block = |id: &str, x: f64, y: f64, width: f64, height: f64| json!({ "id": id, "x": x, "y": y, "width": width, "height": height });
    let mut cards = vec![
        block("a", 840.0, 253.0, 792.0, 520.0), block("b", 2529.0, 197.0, 800.0, 540.0),
        block("c", 974.0, 923.0, 260.0, 360.0), block("d", 1260.0, 923.0, 260.0, 180.0),
        block("e", 1695.0, 773.0, 260.0, 180.0),
    ];
    let connections = [
        labelled("a", "b", 145.0), labelled("a", "b", 201.0), labelled("a", "b", 117.0), labelled("a", "b", 222.0),
        labelled("a", "c", 117.0), labelled("a", "d", 117.0),
    ];
    // Also when `e` comes first in the request.
    for _ in 0..2 {
        let answer = arranged(json!({ "cards": cards, "connections": connections }));
        let at = |id: &str| answer.cards.iter().find(|card| card.id == id).unwrap();
        let (beside, above) = apart(at("a"), at("b"));
        assert_eq!(beside.max(above), 222.0, "{:?}", answer.cards);
        // It keeps the gap of two connected cards: closer, it would hold the cards beside it.
        for other in ["a", "b", "c", "d"] {
            assert!(gap(at("e"), at(other)) >= 60.0, "e and {other}: {:?}", answer.cards);
        }
        cards.rotate_right(1);
    }
}

/// The length of all routes `route` lays for an answer.
fn routed_length(answer: &ArrangeResponse, value: &Value) -> f64 {
    let placed: Vec<Value> = answer.cards.iter().map(|c| json!({ "id": c.id, "x": c.x, "y": c.y, "width": c.width, "height": c.height })).collect();
    let request: RouteRequest = serde_json::from_value(json!({ "cards": placed, "connections": value["connections"] })).unwrap();
    let routes = route(&request).unwrap().routes;
    routes.iter().flat_map(|points| points.windows(2).map(|w| (w[1].x - w[0].x).abs() + (w[1].y - w[0].y).abs())).sum()
}

/// A hub with six leaves under a short hierarchy: TALA lays it out in levels, the leaves in one
/// row under the hub, with long lines out to the ends of the row.
fn hub_under_levels() -> Value {
    let mut connections = vec![json!({ "from": "0", "to": "1" }), json!({ "from": "0", "to": "2" }), json!({ "from": "1", "to": "3" }), json!({ "from": "2", "to": "3" })];
    connections.extend((4..10).map(|leaf| json!({ "from": "3", "to": leaf.to_string() })));
    json!({ "cards": (0..10).map(|i| card(&i.to_string(), 0.0, 0.0)).collect::<Vec<_>>(), "connections": connections })
}

fn with_short_paths(mut value: Value) -> Value {
    value["shortPaths"] = json!(true);
    value
}

/// Short paths put the leaves around the hub: TALA's pick alone was 2,640 long. Since a
/// finished drawing moves card by card ([`a_card_moves_closer_to_the_cards_it_is_connected_to`]),
/// TALA's pick does so too, and short paths are no longer.
#[test]
fn the_leaves_end_up_around_the_hub_not_in_a_row() {
    let tala = routed_length(&arranged(hub_under_levels()), &hub_under_levels());
    let short = routed_length(&arranged(with_short_paths(hub_under_levels())), &hub_under_levels());
    assert!(tala <= 0.75 * 2640.0, "{tala} against TALA's 2640");
    assert!(short <= tala, "{short} against {tala}");
}

/// 60 random diagrams: a tree, half its connections with a label, and some more connections.
fn random_trees() -> Vec<Value> {
    let mut random = Random(20261209);
    let mut diagrams = Vec::new();
    for _ in 0..60 {
        let count = 3 + random.below(10) as usize;
        let cards: Vec<Value> = (0..count).map(|i| card(&format!("c{i}"), 300.0 * (i % 4) as f64, 200.0 * (i / 4) as f64)).collect();
        let mut connections = Vec::new();
        for card in 1..count {
            let parent = random.below(card as u64);
            let label = (random.below(2) == 0).then(|| json!({ "width": 40 + random.below(150), "height": 22 }));
            connections.push(json!({ "from": format!("c{parent}"), "to": format!("c{card}"), "label": label }));
        }
        for _ in 0..random.below(count as u64) {
            let (from, to) = (random.below(count as u64), random.below(count as u64));
            connections.push(json!({ "from": format!("c{from}"), "to": format!("c{to}") }));
        }
        diagrams.push(json!({ "cards": cards, "connections": connections }));
    }
    diagrams
}

/// With short paths the routes are never longer than TALA's own pick: its drawings are among
/// those the shortest is taken from. Every two cards still keep the gap.
#[test]
fn on_random_diagrams_short_paths_are_never_longer_than_tala_s() {
    let (mut tala_total, mut short_total) = (0.0, 0.0);
    for (diagram, value) in random_trees().into_iter().enumerate() {
        let tala = routed_length(&arranged(value.clone()), &value);
        let answer = arranged(with_short_paths(value.clone()));
        let short = routed_length(&answer, &value);
        assert!(short <= tala, "diagram {diagram}: {short} against TALA's {tala}");
        for (i, first) in answer.cards.iter().enumerate() {
            for second in &answer.cards[i + 1..] {
                assert!(gap(first, second) >= CARD_GAP, "diagram {diagram}: {} and {} are {} apart", first.id, second.id, gap(first, second));
            }
        }
        (tala_total, short_total) = (tala_total + tala, short_total + short);
    }
    // 85,098 against 99,751 on 2026-12-09; both finished card by card, 80,927 against 88,220 on
    // 2026-12-11: TALA's pick gained more.
    assert!(short_total <= 0.95 * tala_total, "{short_total} against TALA's {tala_total}");
}

/// A landscape of 22 cards and 27 connections, five of them people: a shop's context diagram
/// as the editor sends it (`tests/fixtures/shop.json`).
fn shop() -> Value {
    serde_json::from_str(include_str!("fixtures/shop.json")).unwrap()
}

/// TALA's drawing is finished one card at a time: a card moves to a free place where its own
/// connections are shorter, straighter or more symmetric. TALA's pick alone, pushed together,
/// was 6,858 long on 2026-12-11.
#[test]
fn a_card_moves_closer_to_the_cards_it_is_connected_to() {
    let length = routed_length(&arranged(shop()), &shop());
    assert!(length <= 0.95 * 6858.0, "{length} against TALA's 6858");
}

/// So on the random diagrams the routes are shorter than those of TALA's pick were (99,751 on
/// 2026-12-09), and no two cards come closer than the gap.
#[test]
fn on_random_diagrams_the_routes_are_shorter_than_tala_s_pick() {
    let mut total = 0.0;
    for (diagram, value) in random_trees().into_iter().enumerate() {
        let answer = arranged(value.clone());
        for (i, first) in answer.cards.iter().enumerate() {
            for second in &answer.cards[i + 1..] {
                assert!(gap(first, second) >= CARD_GAP, "diagram {diagram}: {} and {} are {} apart", first.id, second.id, gap(first, second));
            }
        }
        total += routed_length(&answer, &value);
    }
    assert!(total <= 0.97 * 99_751.0, "{total} against TALA's 99,751");
}

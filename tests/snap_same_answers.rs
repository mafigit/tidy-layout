// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `snap` answers as it did when every place it tried went over all cards and all connections of
//! the diagram. [`slow_snap`] is that `snap`, word for word: cards not filed by where they are, no
//! list of each card's own connections, and an id looked for from the first card on. The two are
//! asked the same questions, step by step as a card is drawn over a diagram, and their whole
//! answers must be the same: the place bit for bit, the ring, or the words of the refusal.

use serde_json::{Value, json};
use tidy_layout::api::{SnapRequest, SnapResponse, snap, snap_json};
use tidy_layout::gorand::GoRand;
use tidy_layout::graph::{Edge, Graph, Lines, Node, Point, compute_cell_size};
use tidy_layout::placement::{closest_unoccupied, does_overlap, fill_placement_points, move_node_to_best, round_to_cell};
use tidy_layout::placementcost::edge_length::SIDE_EDGE_SPACING;
use tidy_layout::policy::LABEL_PADDING;
use tidy_layout::routing::router::Costs;

fn slow_snap(request: &SnapRequest) -> Result<SnapResponse, String> {
    let index = |id: &str| {
        request.cards.iter().position(|c| c.id == id).ok_or_else(|| format!("unknown card: {id}"))
    };
    for card in &request.cards {
        let positive = card.width > 0.0 && card.height > 0.0;
        if ![card.x, card.y, card.width, card.height].into_iter().all(f64::is_finite) || !positive {
            return Err(format!("card {} needs a finite position and a positive size", card.id));
        }
    }
    if !request.wanted.x.is_finite() || !request.wanted.y.is_finite() {
        return Err("the wanted place must be finite".into());
    }
    let moving = index(&request.moving)?;
    let nodes: Vec<Node> = request
        .cards
        .iter()
        .map(|c| Node { top_left: Point { x: c.x, y: c.y }, width: c.width, height: c.height })
        .collect();
    let mut edges = Vec::with_capacity(request.connections.len());
    for connection in &request.connections {
        let room = |size: f64| if size.is_finite() && size > 0.0 { size.ceil() + 2.0 * LABEL_PADDING } else { 0.0 };
        let (min_width, min_height) =
            connection.label.map_or((0.0, 0.0), |label| (room(label.width), room(label.height)));
        let (from, to) = (index(&connection.from)?, index(&connection.to)?);
        if from != to {
            edges.push(Edge { from, to, min_width, min_height });
        }
    }
    let cell_size = match request.cell_size {
        Some(cell) if cell.is_finite() && cell >= 1.0 => cell,
        Some(_) => return Err("the cell size must be 1 or more".into()),
        None => compute_cell_size(&nodes),
    };
    let graph = Graph { cell_size, lines: Lines::default(), ..Graph::new(nodes, edges) };

    let wanted = Point { x: request.wanted.x, y: request.wanted.y };
    let on_grid = Point { x: round_to_cell(wanted.x, cell_size), y: round_to_cell(wanted.y, cell_size) };
    if !does_overlap(&graph, moving, on_grid) {
        return Ok(SnapResponse { x: on_grid.x, y: on_grid.y, ring: 0 });
    }
    let nearest = closest_unoccupied(&graph, moving, wanted).ok_or("no free place near the wanted one")?;
    let mut place = nearest.top_left;
    if graph.edges_of(moving).next().is_some() {
        let further = (SIDE_EDGE_SPACING / cell_size).ceil() as u32;
        let mut points = fill_placement_points(&graph, moving, wanted, nearest.ring + further - 1, false);
        points.retain(|point| !does_overlap(&graph, moving, *point));
        let mut priced = Graph { cell_size: compute_cell_size(&graph.nodes), ..graph };
        let turn = Costs::of(&priced).turn;
        place = move_node_to_best(&mut priced, moving, &points, false, turn).unwrap_or(place);
    }
    let rings = ((place.x - on_grid.x).abs() + (place.y - on_grid.y).abs()) / cell_size;
    Ok(SnapResponse { x: place.x, y: place.y, ring: rings.round() as u32 })
}

/// An answer in full, with the bits of its numbers.
fn whole(answer: &Result<SnapResponse, String>) -> Result<(u64, u64, u32), &str> {
    answer.as_ref().map(|place| (place.x.to_bits(), place.y.to_bits(), place.ring)).map_err(String::as_str)
}

/// What the steps of a run came to, so that a test can say it saw what it is about.
#[derive(Default, Debug)]
struct Seen {
    steps: usize,
    pushed_away: usize,
}

/// Asks both for the same step.
fn same(request: &SnapRequest, seen: &mut Seen, about: &str) -> Result<SnapResponse, String> {
    let (answer, slow) = (snap(request), slow_snap(request));
    assert_eq!(whole(&answer), whole(&slow), "{about}, wanted at {:?}", request.wanted);
    seen.steps += 1;
    seen.pushed_away += usize::from(answer.as_ref().is_ok_and(|place| place.ring > 0));
    answer
}

fn below(random: &mut GoRand, end: usize) -> usize {
    ((random.float64() * end as f64) as usize).min(end - 1)
}

/// What a diagram has besides cards and connections between two of them.
#[derive(Clone, Copy, PartialEq)]
enum Oddity {
    None,
    /// Connections from a card to itself, on the moving card too.
    Loops,
    /// More than one connection between the same two cards, both ways round, with other labels.
    Doubles,
    /// Cards given twice under one id, at two places and of two sizes.
    Twice,
}

fn diagram(random: &mut GoRand, oddity: Oddity) -> Value {
    let count = 2 + below(random, 28);
    let columns = 1 + below(random, 7);
    let mut cards: Vec<Value> = (0..count)
        .map(|index| {
            // Some further apart than the gap asks for, some closer, some on each other.
            let step = 180.0 + random.float64() * 200.0;
            let (x, y) = ((index % columns) as f64 * step, (index / columns) as f64 * step * 0.7);
            let (width, height) = (60.0 + (random.float64() * 240.0).round(), 40.0 + random.float64() * 160.0);
            json!({ "id": format!("c{index}"), "x": x, "y": y, "width": width, "height": height })
        })
        .collect();
    let label = |random: &mut GoRand| match below(random, 3) {
        0 => Value::Null,
        _ => json!({ "width": random.float64() * 260.0, "height": random.float64() * 90.0 }),
    };
    let mut connections = Vec::new();
    for _ in 0..below(random, count * 2) {
        let (from, to) = (below(random, count), below(random, count));
        let label = label(random);
        connections.push(json!({ "from": format!("c{from}"), "to": format!("c{to}"), "label": label }));
    }
    match oddity {
        Oddity::None => connections.retain(|connection| connection["from"] != connection["to"]),
        Oddity::Loops => {
            for card in 0..count {
                let label = label(random);
                let at = below(random, connections.len() + 1);
                connections.insert(at, json!({ "from": format!("c{card}"), "to": format!("c{card}"), "label": label }));
            }
        }
        Oddity::Doubles => {
            for connection in connections.clone() {
                let turned = below(random, 2) == 0;
                let (from, to) = if turned { ("to", "from") } else { ("from", "to") };
                let label = label(random);
                let at = below(random, connections.len() + 1);
                connections.insert(at, json!({ "from": connection[from], "to": connection[to], "label": label }));
            }
        }
        Oddity::Twice => {
            for _ in 0..1 + count / 3 {
                let mut again = cards[below(random, cards.len())].clone();
                again["x"] = json!(random.float64() * 1500.0);
                again["y"] = json!(random.float64() * 1000.0);
                again["width"] = json!(60.0 + random.float64() * 240.0);
                let at = below(random, cards.len() + 1);
                cards.insert(at, again);
            }
        }
    }
    let moving = cards[below(random, cards.len())]["id"].clone();
    // The step of an editor's grid, a fine one, one that divides nothing, and TALA's own.
    let cell = [json!(20), json!(5), json!(33.5), Value::Null][below(random, 4)].clone();
    json!({ "cards": cards, "connections": connections, "moving": moving, "wanted": { "x": 0, "y": 0 }, "cellSize": cell })
}

/// Draws a card over each of the diagrams in small steps, and lets it lie where `snap` says every
/// few of them, as an editor does that asks again from where the card now is.
fn draw_over(diagrams: i64, oddity: Oddity) -> Seen {
    let mut seen = Seen::default();
    for seed in 0..diagrams {
        let mut random = GoRand::new(seed * 4 + oddity as i64);
        let mut request: SnapRequest = serde_json::from_value(diagram(&mut random, oddity)).unwrap();
        let moving = request.cards.iter().position(|card| card.id == request.moving).unwrap();
        (request.wanted.x, request.wanted.y) = (request.cards[moving].x, request.cards[moving].y);
        for step in 0..40 {
            if step % 10 == 0 {
                // Off to over another card.
                let goal = below(&mut random, request.cards.len());
                (request.wanted.x, request.wanted.y) = (request.cards[goal].x - 40.0, request.cards[goal].y - 30.0);
            }
            request.wanted.x += random.float64() * 30.0 - 5.0;
            request.wanted.y += random.float64() * 20.0 - 5.0;
            let place = same(&request, &mut seen, &format!("diagram {seed}, step {step}"));
            if step % 7 == 6
                && let Ok(place) = place
            {
                (request.cards[moving].x, request.cards[moving].y) = (place.x, place.y);
            }
        }
    }
    seen
}

#[test]
fn a_card_drawn_over_a_diagram_lands_where_it_did_at_every_step() {
    let seen = draw_over(300, Oddity::None);
    assert!(seen.steps == 12_000 && seen.pushed_away > 10_000, "{seen:?}");
}

#[test]
fn so_it_does_with_connections_from_a_card_to_itself() {
    let seen = draw_over(150, Oddity::Loops);
    assert!(seen.steps == 6_000 && seen.pushed_away > 5_000, "{seen:?}");
}

#[test]
fn so_it_does_with_several_connections_between_two_cards() {
    let seen = draw_over(150, Oddity::Doubles);
    assert!(seen.steps == 6_000 && seen.pushed_away > 5_000, "{seen:?}");
}

#[test]
fn so_it_does_with_cards_given_twice() {
    let seen = draw_over(150, Oddity::Twice);
    assert!(seen.steps == 6_000 && seen.pushed_away > 5_000, "{seen:?}");
}

/// As many rows of cards as columns, with less room between them than a card needs, each connected to the
/// next: one taken up finds room only where it came from, however far off it is held.
fn dense(side: usize, (width, height): (u32, u32), change: impl Fn(&mut Value)) -> SnapRequest {
    let id = |at: usize| format!("c{at}");
    let count = side * side;
    let place = |at: usize| ((at % side) as u32 * (width + 100), (at / side) as u32 * (height + 100));
    let cards: Vec<Value> =
        (0..count).map(|at| json!({ "id": id(at), "x": place(at).0, "y": place(at).1, "width": width, "height": height })).collect();
    let connections: Vec<Value> = (1..count).map(|at| json!({ "from": id(at - 1), "to": id(at), "label": { "width": at % 7 * 20, "height": 18 } })).collect();
    let moving = id(count / 2);
    let mut request = json!({ "cards": cards, "connections": connections, "moving": moving, "wanted": { "x": 0, "y": 0 }, "cellSize": 20 });
    change(&mut request);
    serde_json::from_value(request).unwrap()
}

/// Holds the card at places all around where it came from, further and further off; how far the
/// furthest of the places it gets is, in rings, and how often there is none.
fn held_around(mut request: SnapRequest, about: &str) -> (u32, usize) {
    let mut random = GoRand::new(7);
    let home = request.cards.iter().find(|card| card.id == request.moving).map(|card| (card.x, card.y)).unwrap();
    let (mut furthest, mut none) = (0, 0);
    for step in 0..24 {
        let off = 150.0 * f64::from(step);
        request.wanted.x = home.0 + off * (random.float64() * 2.0 - 1.0);
        request.wanted.y = home.1 + off * (random.float64() * 2.0 - 1.0);
        match same(&request, &mut Seen::default(), &format!("{about}, step {step}")) {
            Ok(place) => furthest = furthest.max(place.ring),
            Err(_) => none += 1,
        }
    }
    (furthest, none)
}

#[test]
fn so_it_does_far_from_the_only_room_there_is_and_where_there_is_none() {
    let (furthest, none) = held_around(dense(7, (900, 700), |_| ()), "dense");
    assert!(furthest > 60 && none > 0, "{furthest} rings at most, {none} times none");
}

#[test]
fn so_it_does_with_a_label_or_a_card_as_wide_as_the_diagram_and_with_cards_far_off() {
    let label = |r: &mut Value| r["connections"][60]["label"] = json!({ "width": 1e7, "height": 30 });
    held_around(dense(11, (220, 120), label), "a label");
    let wide = |r: &mut Value| (r["cards"][3]["width"], r["cards"][3]["y"]) = (json!(1e9), json!(-900));
    held_around(dense(11, (220, 120), wide), "a card");
    let moving = |r: &mut Value| (r["cards"][60]["width"], r["cards"][60]["height"]) = (json!(1e6), json!(1e6));
    held_around(dense(11, (220, 120), moving), "the card that is held");
    let far = |r: &mut Value| (r["cards"][5]["x"], r["cards"][9]["y"]) = (json!(1e300), json!(-1e18));
    held_around(dense(11, (220, 120), far), "cards far off");
}

fn card(id: &str, x: f64, y: f64) -> Value {
    json!({ "id": id, "x": x, "y": y, "width": 220, "height": 120 })
}

fn drop_b(cards: Value, connections: Value, x: f64, y: f64) -> SnapResponse {
    let request = json!({ "cards": cards, "connections": connections, "moving": "b", "wanted": { "x": x, "y": y }, "cellSize": 20 });
    same(&serde_json::from_value(request).unwrap(), &mut Seen::default(), "by hand").unwrap()
}

#[test]
fn a_connection_from_the_moving_card_to_itself_changes_nothing() {
    let cards = json!([card("a", 0.0, 0.0), card("b", 600.0, 0.0)]);
    let own = json!({ "from": "b", "to": "b", "label": { "width": 300, "height": 200 } });
    let link = json!({ "from": "a", "to": "b" });
    for x in (-300..400).step_by(20) {
        let (x, y) = (f64::from(x), 40.0);
        assert_eq!(drop_b(cards.clone(), json!([own]), x, y), drop_b(cards.clone(), json!([]), x, y));
        assert_eq!(drop_b(cards.clone(), json!([own, link, own]), x, y), drop_b(cards.clone(), json!([link]), x, y));
    }
}

#[test]
fn of_two_connections_between_the_same_cards_the_wider_label_makes_the_gap() {
    let cards = json!([card("a", 0.0, 0.0), card("b", 900.0, 0.0)]);
    let narrow = json!({ "from": "a", "to": "b", "label": { "width": 90, "height": 20 } });
    let wide = json!({ "from": "b", "to": "a", "label": { "width": 190, "height": 20 } });
    // Dropped 140 to the right of a: room for the narrow label, not for the wide one.
    let place = |connections: Value| drop_b(cards.clone(), connections, 360.0, 0.0);
    assert_eq!(place(json!([narrow])), SnapResponse { x: 360.0, y: 0.0, ring: 0 });
    let one = place(json!([wide]));
    assert!(one.ring > 0, "{one:?}");
    assert_eq!(place(json!([narrow, wide])), one);
    assert_eq!(place(json!([wide, narrow])), one);
}

#[test]
fn of_a_card_given_twice_the_first_counts() {
    let near = json!({ "id": "b", "x": 600, "y": 0, "width": 100, "height": 120 });
    let far = json!({ "id": "b", "x": 5000, "y": 5000, "width": 400, "height": 120 });
    let link = json!([{ "from": "a", "to": "b" }]);
    // 100 wide it fits to the left of a with the gap of 60; 400 wide it does not.
    let place = |cards: Value| drop_b(cards, link.clone(), -160.0, 0.0);
    assert_eq!(place(json!([card("a", 0.0, 0.0), near, far])), SnapResponse { x: -160.0, y: 0.0, ring: 0 });
    assert!(place(json!([card("a", 0.0, 0.0), far, near])).ring > 0);
    // The other end of a connection too: 40 to the right of a is too close for the a that b is
    // connected to, and room enough beside any other card.
    let place = |cards: Value| drop_b(cards, link.clone(), 260.0, 0.0);
    assert!(place(json!([card("a", 0.0, 0.0), card("b", 600.0, 0.0), card("a", 5000.0, 0.0)])).ring > 0);
    let turned = place(json!([card("a", 5000.0, 0.0), card("b", 600.0, 0.0), card("a", 0.0, 0.0)]));
    assert_eq!(turned, SnapResponse { x: 260.0, y: 0.0, ring: 0 });
}

#[test]
fn what_cannot_be_asked_is_refused_in_the_same_words() {
    let good = json!({
        "cards": [card("a", 0.0, 0.0), card("b", 600.0, 0.0)],
        "connections": [{ "from": "a", "to": "b" }],
        "moving": "b", "wanted": { "x": 0, "y": 0 }, "cellSize": 20,
    });
    let broken = |change: &dyn Fn(&mut Value)| {
        let mut request = good.clone();
        change(&mut request);
        request
    };
    let cases = [
        (broken(&|r| r["moving"] = json!("z")), "unknown card: z"),
        (broken(&|r| r["moving"] = json!("")), "unknown card: "),
        (broken(&|r| r["connections"][0]["from"] = json!("y")), "unknown card: y"),
        (broken(&|r| r["connections"][0]["to"] = json!("x")), "unknown card: x"),
        // Both ends unknown: the first is named. The moving card comes before the connections.
        (broken(&|r| r["connections"] = json!([{ "from": "y", "to": "x" }])), "unknown card: y"),
        (broken(&|r| (r["moving"], r["connections"][0]["to"]) = (json!("z"), json!("x"))), "unknown card: z"),
        // A connection from an unknown card to itself is no connection of a card to itself.
        (broken(&|r| r["connections"] = json!([{ "from": "y", "to": "y" }])), "unknown card: y"),
        (broken(&|r| r["cards"] = json!([])), "unknown card: b"),
        // An unknown card before a step of the grid that cannot be, a card without a size before both.
        (broken(&|r| (r["moving"], r["cellSize"]) = (json!("z"), json!(0))), "unknown card: z"),
        (broken(&|r| (r["moving"], r["cards"][0]["width"]) = (json!("z"), json!(0))), "card a needs a finite position and a positive size"),
        (broken(&|r| r["cellSize"] = json!(0.5)), "the cell size must be 1 or more"),
    ];
    for (request, words) in cases {
        let text = request.to_string();
        let answer = same(&serde_json::from_value(request).unwrap(), &mut Seen::default(), words);
        assert_eq!(answer, Err(words.to_string()));
        assert_eq!(serde_json::from_str::<Value>(&snap_json(&text)).unwrap(), json!({ "error": words }));
    }
}

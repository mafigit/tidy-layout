// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `route` and `arrange` answer to the last bit as they did before the lines of a large diagram
//! were laid faster (2026-12-23): every shortcut since then leaves out only what has no say.
//! What they answered then is recorded as a hash of the whole answer, one per diagram: of seeded
//! diagrams of up to 300 cards, on a grid and off it, near each other and far apart, with labels,
//! loops, several connections between two cards, and of odd ones made by hand.
//!
//! `SAME_ROUTES=record cargo test --release --test same_routes` writes the answers down anew.
//! Only a change that is meant to move lines is a reason to.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use tidy_layout::api::{arrange_json, route_json};
use tidy_layout::gorand::GoRand;

const RECORDED: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/same_routes.json");

/// FNV-1a: the same on every machine.
fn hash(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
    format!("{hash:016x}")
}

fn below(random: &mut GoRand, end: usize) -> usize {
    ((random.float64() * end as f64) as usize).min(end - 1)
}

/// Cards in rows and columns, with connections mostly to a card nearby.
fn diagram(random: &mut GoRand, most: usize) -> Value {
    let count = 2 + below(random, most - 1);
    let columns = 1 + below(random, (count as f64).sqrt() as usize * 2);
    // On a grid the lines run on each other; off it none does.
    let jitter = [0.0, 0.0, 10.0, 60.0][below(random, 4)];
    let (across, down) = ([260.0, 320.0, 420.0][below(random, 3)], [170.0, 240.0, 330.0][below(random, 3)]);
    let one_size = below(random, 3) > 0;
    let cards: Vec<Value> = (0..count)
        .map(|index| {
            let mut off = || (random.float64() * jitter * 10.0).round() / 10.0;
            let (x, y) = ((index % columns) as f64 * across + off(), (index / columns) as f64 * down + off());
            let (width, height) = if one_size { (180.0, 100.0) } else { (100.0 + (random.float64() * 90.0).round(), 40.0 + (random.float64() * 65.0).round()) };
            json!({ "id": format!("c{index}"), "x": x - 1000.0, "y": y - 500.0, "width": width, "height": height })
        })
        .collect();
    let labelled = [0.0, 0.1, 0.5, 1.0][below(random, 4)];
    let many = [0.5, 1.0, 1.0, 1.5][below(random, 4)];
    let mut connections = Vec::new();
    for _ in 0..(count as f64 * many) as usize {
        let from = below(random, count);
        let to = match below(random, 20) {
            0 => below(random, count),
            1 => from,
            2..=9 => (from + columns).min(count - 1),
            10..=12 => (from + columns + 1).min(count - 1),
            _ => (from + 1).min(count - 1),
        };
        if from == to && below(random, 3) > 0 {
            continue;
        }
        let mut connection = json!({ "from": format!("c{from}"), "to": format!("c{to}") });
        if random.float64() < labelled {
            connection["label"] = json!({ "width": 20.0 + (random.float64() * 120.0).round(), "height": 18 });
        }
        connections.push(connection);
    }
    json!({ "cards": cards, "connections": connections })
}

/// What no seed makes: cards and labels of sizes far apart, very far out, a label with no size.
fn odd() -> Vec<(&'static str, Value)> {
    let card = |id: &str, x: f64, y: f64, width: f64, height: f64| json!({ "id": id, "x": x, "y": y, "width": width, "height": height });
    let line = |from: &str, to: &str, width: f64, height: f64| json!({ "from": from, "to": to, "label": { "width": width, "height": height } });
    let around = |scale: f64, out: f64| {
        let at = |x: f64, y: f64| (out + x * scale, out + y * scale);
        let places = [("a", at(0.0, 0.0)), ("b", at(500.0, 0.0)), ("c", at(1000.0, 30.0)), ("d", at(0.0, 400.0)), ("e", at(520.0, 400.0))];
        let cards: Vec<Value> = places.iter().map(|(id, (x, y))| card(id, *x, *y, 200.0 * scale, 100.0 * scale)).collect();
        json!({ "cards": cards, "connections": [line("a", "c", 90.0, 20.0), line("b", "e", 60.0, 20.0), line("d", "c", 120.0, 20.0), line("a", "e", 40.0, 20.0), line("d", "e", 0.0, 0.0)] })
    };
    vec![
        ("as usual", around(1.0, 0.0)),
        ("a thousandth", around(0.05, 0.0)),
        ("a thousand times as large", around(1000.0, 0.0)),
        ("a thousand million times as large", around(1e9, 0.0)),
        ("ten million out", around(1.0, 1e7)),
        ("ten million out the other way", around(1.0, -1e7)),
        ("a thousand million out", around(1.0, 1e9)),
        ("a card as wide as the world", json!({
            "cards": [card("wide", -1e8, 0.0, 2e8, 100.0), card("a", 0.0, 300.0, 200.0, 100.0), card("b", 500.0, 300.0, 200.0, 100.0), card("above", 100.0, -300.0, 200.0, 100.0)],
            "connections": [line("a", "above", 60.0, 20.0), line("a", "b", 60.0, 20.0), line("wide", "b", 60.0, 20.0)],
        })),
        ("labels larger than the diagram", json!({
            "cards": [card("a", 0.0, 0.0, 200.0, 100.0), card("b", 400.0, 0.0, 200.0, 100.0), card("c", 400.0, 300.0, 200.0, 100.0)],
            "connections": [line("a", "b", 3000.0, 900.0), line("b", "c", 1.0, 5000.0), line("a", "c", 5000.0, 1.0)],
        })),
    ]
}

#[test]
fn every_diagram_gets_the_answer_it_got() {
    let mut answers: BTreeMap<String, String> = BTreeMap::new();
    let mut lines = 0;
    let mut keep = |name: String, answer: String| {
        assert!(!answer.contains("\"error\""), "{name}: {answer}");
        lines += answer.matches("[{").count();
        assert!(answers.insert(name.clone(), hash(&answer)).is_none(), "{name} twice");
    };
    for seed in 0..400 {
        let random = &mut GoRand::new(seed);
        let most = match seed {
            0..200 => 30,
            200..370 => 90,
            _ => 300,
        };
        let request = diagram(random, most);
        keep(format!("route {seed:03}"), route_json(&request.to_string()));
        if seed < 60 {
            // Arranged first: clusters, trees and hierarchies have lines of their own.
            keep(format!("arrange {seed:03}"), arrange_json(&request.to_string()));
        }
    }
    for (name, request) in odd() {
        keep(format!("odd: {name}"), route_json(&request.to_string()));
    }
    assert!(lines > 10_000, "{lines} lines");

    if std::env::var("SAME_ROUTES").is_ok_and(|say| say == "record") {
        std::fs::write(RECORDED, serde_json::to_string_pretty(&answers).unwrap() + "\n").unwrap();
    }
    let recorded: BTreeMap<String, String> = serde_json::from_str(&std::fs::read_to_string(RECORDED).unwrap()).unwrap();
    let other: Vec<&String> = answers.iter().filter(|(name, hash)| recorded.get(*name) != Some(hash)).map(|(name, _)| name).collect();
    assert!(other.is_empty() && answers.len() == recorded.len(), "{} of {} answers are others: {other:?}", other.len(), answers.len());
}

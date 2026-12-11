// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Measures how an arranged diagram reads: the length of its routes, how far they go out of
//! their way, how often they cross and bend, and how many run straight.
//!
//!   detours <request.json> [short|as-is] [svg-file]
//!
//! The file is an arrange request (`{cards, connections}`, as `arrange_json` takes it). The
//! cards are arranged (with `short`: short paths; with `as-is` not at all), routed by `route`,
//! measured and, with an svg file, drawn into it. With `DETAIL` set, every route that is more
//! than 150 longer than the shortest way between its cards is listed.
//! `detours random <count> [short]` measures that many random diagrams instead and prints the
//! sums.

use serde_json::{Value, json};
use tidy_layout::api::{ArrangeRequest, ArrangeResponse, ArrangedCard, Position, RouteRequest, arrange, route};

#[derive(Default, Debug, Clone, Copy)]
struct Measure {
    length: f64,
    /// Length beyond the shortest way between the two cards' borders, summed.
    detour: f64,
    /// The largest route length divided by its shortest way (at least 60).
    worst: f64,
    crossings: usize,
    bends: usize,
    straight: usize,
}

fn measure(answer: &ArrangeResponse, request: &Value) -> (Measure, Vec<Vec<Position>>, Vec<Option<Position>>) {
    let placed: Vec<Value> = answer.cards.iter().map(|c| json!({ "id": c.id, "x": c.x, "y": c.y, "width": c.width, "height": c.height })).collect();
    let routed = route(&serde_json::from_value::<RouteRequest>(json!({ "cards": placed, "connections": request["connections"] })).unwrap()).unwrap();
    let card = |id: &str| answer.cards.iter().find(|c| c.id == id).unwrap();
    let mut m = Measure::default();
    for (route, connection) in routed.routes.iter().zip(request["connections"].as_array().unwrap()) {
        let (a, b) = (card(connection["from"].as_str().unwrap()), card(connection["to"].as_str().unwrap()));
        if a.id == b.id {
            continue;
        }
        let length: f64 = route.windows(2).map(|w| (w[1].x - w[0].x).abs() + (w[1].y - w[0].y).abs()).sum();
        let dx = (b.x - (a.x + a.width)).max(a.x - (b.x + b.width)).max(0.0);
        let dy = (b.y - (a.y + a.height)).max(a.y - (b.y + b.height)).max(0.0);
        let shortest = dx + dy;
        m.length += length;
        m.detour += (length - shortest).max(0.0);
        m.worst = m.worst.max(length / shortest.max(60.0));
        if std::env::var("DETAIL").is_ok() && length - shortest > 150.0 {
            eprintln!("{} -> {}: length {length}, shortest {shortest}, points {}", a.id, b.id, route.len());
        }
        m.bends += route.len().saturating_sub(2);
        m.straight += usize::from(route.len() == 2);
    }
    for (i, first) in routed.routes.iter().enumerate() {
        for second in &routed.routes[i + 1..] {
            for p in first.windows(2) {
                for q in second.windows(2) {
                    m.crossings += usize::from(cross(p, q));
                }
            }
        }
    }
    (m, routed.routes, routed.labels)
}

/// Whether two pieces, one upright and one level, cross inside both.
fn cross(p: &[Position], q: &[Position]) -> bool {
    let upright = |s: &[Position]| (s[0].x - s[1].x).abs() < 0.5;
    let (v, h) = match (upright(p), upright(q)) {
        (true, false) => (p, q),
        (false, true) => (q, p),
        _ => return false,
    };
    let (x, y) = (v[0].x, h[0].y);
    let inside = |a: f64, b: f64, at: f64| at > a.min(b) + 0.5 && at < a.max(b) - 0.5;
    inside(h[0].x, h[1].x, x) && inside(v[0].y, v[1].y, y)
}

fn svg(answer: &ArrangeResponse, routes: &[Vec<Position>], labels: &[Option<Position>]) -> String {
    let right = answer.cards.iter().map(|c| c.x + c.width).fold(0.0, f64::max) + 200.0;
    let bottom = answer.cards.iter().map(|c| c.y + c.height).fold(0.0, f64::max) + 200.0;
    let left = answer.cards.iter().map(|c| c.x).fold(f64::INFINITY, f64::min) - 200.0;
    let top = answer.cards.iter().map(|c| c.y).fold(f64::INFINITY, f64::min) - 200.0;
    let mut out = format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{left} {top} {} {}" width="{}" height="{}" style="background:#1b1b26;font:13px sans-serif">"##, right - left, bottom - top, (right - left) / 2.0, (bottom - top) / 2.0);
    for c in &answer.cards {
        out += &format!(r##"<rect x="{}" y="{}" width="{}" height="{}" rx="8" fill="#2c2c3a" stroke="#8a8ab0"/><text x="{}" y="{}" fill="#ddd" text-anchor="middle">{}</text>"##, c.x, c.y, c.width, c.height, c.x + c.width / 2.0, c.y + c.height / 2.0, c.id);
    }
    for (route, label) in routes.iter().zip(labels) {
        let points: Vec<String> = route.iter().map(|p| format!("{},{}", p.x, p.y)).collect();
        out += &format!(r##"<polyline points="{}" fill="none" stroke="#cfcfe0" stroke-width="2"/>"##, points.join(" "));
        if let Some(last) = route.last() {
            out += &format!(r##"<circle cx="{}" cy="{}" r="4" fill="#cfcfe0"/>"##, last.x, last.y);
        }
        if let Some(at) = label {
            out += &format!(r##"<rect x="{}" y="{}" width="60" height="16" fill="#3a3a55" opacity="0.6"/>"##, at.x, at.y);
        }
    }
    out + "</svg>"
}

fn arranged(request: &Value, short: bool) -> ArrangeResponse {
    let mut value = request.clone();
    value["shortPaths"] = json!(short);
    arrange(&serde_json::from_value::<ArrangeRequest>(value).unwrap()).unwrap()
}

/// The random diagrams of the arrange tests: a tree with labels on half its connections, and
/// some more connections.
fn random_diagram(seed: &mut u64) -> Value {
    let mut below = |n: u64| {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *seed % n
    };
    let count = 3 + below(14) as usize;
    let cards: Vec<Value> = (0..count).map(|i| json!({ "id": format!("c{i}"), "x": 300 * (i % 4), "y": 200 * (i / 4), "width": 220, "height": 120 })).collect();
    let mut connections = Vec::new();
    for card in 1..count {
        let parent = below(card as u64);
        let label = (below(2) == 0).then(|| json!({ "width": 40 + below(150), "height": 22 }));
        connections.push(json!({ "from": format!("c{parent}"), "to": format!("c{card}"), "label": label }));
    }
    for _ in 0..below(count as u64 + 4) {
        let (from, to) = (below(count as u64), below(count as u64));
        if from != to {
            connections.push(json!({ "from": format!("c{from}"), "to": format!("c{to}") }));
        }
    }
    json!({ "cards": cards, "connections": connections })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args[0] == "random" {
        let count: usize = args[1].parse().unwrap();
        let short = args.get(2).is_some_and(|a| a == "short");
        let mut seed = 20261211u64;
        let mut sum = Measure::default();
        let mut worst_over_3 = 0;
        for _ in 0..count {
            let request = random_diagram(&mut seed);
            let (m, _, _) = measure(&arranged(&request, short), &request);
            sum.length += m.length;
            sum.detour += m.detour;
            sum.worst = sum.worst.max(m.worst);
            sum.crossings += m.crossings;
            sum.bends += m.bends;
            sum.straight += m.straight;
            worst_over_3 += usize::from(m.worst > 3.0);
        }
        println!("{count} diagrams: {sum:?}, diagrams with a route over 3 times its way: {worst_over_3}");
        return;
    }
    let request: Value = serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap();
    let short = args.get(1).is_some_and(|a| a == "short");
    let answer = if args.get(1).is_some_and(|a| a == "as-is") {
        let cards = request["cards"].as_array().unwrap().iter().map(|c| ArrangedCard { id: c["id"].as_str().unwrap().into(), x: c["x"].as_f64().unwrap(), y: c["y"].as_f64().unwrap(), width: c["width"].as_f64().unwrap(), height: c["height"].as_f64().unwrap() }).collect();
        ArrangeResponse { cards, seed: 0 }
    } else {
        let start = std::time::Instant::now();
        let answer = arranged(&request, short);
        eprintln!("arranged in {:?}", start.elapsed());
        answer
    };
    let (m, routes, labels) = measure(&answer, &request);
    println!("{m:?}");
    if let Some(file) = args.iter().skip(1).find(|a| a.ends_with(".svg")) {
        std::fs::write(file, svg(&answer, &routes, &labels)).unwrap();
    }
}

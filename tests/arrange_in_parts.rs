// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `draw` for each drawing and then `pick` answer what `arrange` answers in one go: as text, as
//! who asks on several processors gets it, to the last digit; and refuse in its words.

use serde_json::{Value, json};
use tidy_layout::api::{arrange_json, draw_json, pick_json};
use tidy_layout::gorand::GoRand;

fn below(random: &mut GoRand, end: usize) -> usize {
    ((random.float64() * end as f64) as usize).min(end - 1)
}

/// Cards at places and of sizes between two pixels, connected any to any, some with a label, a
/// connection from a card to itself among them.
fn diagram(random: &mut GoRand, most: usize) -> Value {
    let count = 1 + below(random, most);
    let cards: Vec<Value> = (0..count)
        .map(|card| {
            json!({
                "id": format!("c{card}"),
                "x": random.float64() * 1500.0 - 300.0,
                "y": random.float64() * 1000.0 - 300.0,
                "width": 80.0 + random.float64() * 200.0,
                "height": 50.0 + random.float64() * 100.0,
            })
        })
        .collect();
    let connections: Vec<Value> = (0..below(random, count * 2))
        .map(|_| {
            let label = if below(random, 3) == 0 { json!({ "width": 20.0 + random.float64() * 150.0, "height": 18.4 }) } else { Value::Null };
            json!({ "from": format!("c{}", below(random, count)), "to": format!("c{}", below(random, count)), "label": label })
        })
        .collect();
    json!({ "cards": cards, "connections": connections, "shortPaths": below(random, 3) == 0 })
}

fn asked(answer: String) -> Value {
    serde_json::from_str(&answer).unwrap()
}

/// All drawings of a diagram, the last first.
fn drawings(diagram: &Value) -> Vec<Value> {
    let count = if diagram["shortPaths"] == json!(true) { 8 } else { 3 };
    let mut drawings: Vec<Value> = (0..count).rev().map(|which| asked(draw_json(&json!({ "diagram": diagram, "which": which }).to_string()))["drawing"].clone()).collect();
    drawings.reverse();
    drawings
}

#[test]
fn a_diagram_drawn_in_parts_is_arranged_as_in_one_go() {
    let random = &mut GoRand::new(3);
    // Which drawing was picked, by its seed.
    let mut picked = [0; 6];
    for round in 0..90 {
        let diagram = diagram(random, 11);
        let whole = arrange_json(&diagram.to_string());
        assert_eq!(pick_json(&json!({ "diagram": diagram, "drawings": drawings(&diagram) }).to_string()), whole, "diagram {round}");
        // Cards of any size can be refused: two that should be 20 apart are a last digit nearer.
        picked[asked(whole)["seed"].as_u64().unwrap_or(0) as usize] += 1;
    }
    assert!(picked[1..4].iter().all(|times| *times > 5) && picked[4] + picked[5] > 0, "{picked:?}");
}

#[test]
fn of_drawings_that_are_as_good_the_last_is_picked_and_one_that_is_better_wherever_it_comes() {
    let diagram = json!({ "cards": [{ "id": "a", "x": 0, "y": 0, "width": 100, "height": 60 }, { "id": "b", "x": 5, "y": 7, "width": 100, "height": 60 }], "connections": [{ "from": "a", "to": "b" }] });
    let one = drawings(&diagram)[0].as_str().unwrap().to_string();
    let scored = |penalty: f64| format!("{:x} {}", penalty.to_bits(), one.split_once(' ').unwrap().1);
    let seed = |drawings: [String; 3]| asked(pick_json(&json!({ "diagram": diagram, "drawings": drawings }).to_string()))["seed"].clone();
    assert_eq!(seed([scored(1.0), scored(1.0), scored(1.0)]), 3);
    assert_eq!(seed([scored(1.0), scored(1.0), scored(1.0 + f64::EPSILON)]), 2);
    assert_eq!(seed([scored(0.5), scored(1.0), scored(1.0)]), 1);
    // One the pipeline gave none for is passed over.
    assert_eq!(seed([scored(1.0), scored(0.5), "!Place(NotArranged)".to_string()]), 2);
    let refused = json!({ "diagram": diagram, "drawings": ["!Place(NotArranged)", "!two", "!three"] });
    assert_eq!(asked(pick_json(&refused.to_string())), json!({ "error": "no drawing found: Place(NotArranged)" }));
}

#[test]
fn it_refuses_as_in_one_go_and_what_is_no_drawing_of_the_diagram() {
    let card = json!({ "id": "a", "x": 0, "y": 0, "width": 100, "height": 60 });
    let draw = |diagram: &Value, which: usize| asked(draw_json(&json!({ "diagram": diagram, "which": which }).to_string()));
    let pick = |diagram: &Value, drawings: &[&str]| asked(pick_json(&json!({ "diagram": diagram, "drawings": drawings }).to_string()));
    let mut flat = card.clone();
    flat["height"] = json!(0);
    for diagram in [json!({ "cards": [card], "connections": [{ "from": "a", "to": "z" }] }), json!({ "cards": [flat], "connections": [] })] {
        let whole = asked(arrange_json(&diagram.to_string()));
        assert!(whole["error"].is_string());
        assert_eq!((draw(&diagram, 0), pick(&diagram, &["", "", ""])), (whole.clone(), whole));
    }
    // Without a card there is nothing to do, whatever else is asked.
    let empty = json!({ "cards": [], "connections": [{ "from": "a", "to": "z" }] });
    let nothing = draw(&empty, 2)["drawing"].as_str().unwrap().to_string();
    assert_eq!(pick(&empty, &[nothing.as_str(); 3]), asked(arrange_json(&empty.to_string())));

    let one = json!({ "cards": [card], "connections": [] });
    assert_eq!(draw(&one, 3), json!({ "error": "there is no drawing 3 of 3" }));
    let good = draw(&one, 0)["drawing"].as_str().unwrap().to_string();
    assert_eq!(pick(&one, &[&good, &good]), json!({ "error": "3 drawings are needed to pick from, there are 2" }));
    for bad in ["", "7", "0 0 0", "0 0 0 0 0 x", &format!("{good} 0"), &nothing] {
        assert_eq!(pick(&one, &[&good, bad, &good]), json!({ "error": "drawing 1 is none of this diagram" }), "{bad:?}");
    }
    assert!(draw_json("{}").starts_with(r#"{"error":"not a draw request: "#) && pick_json("[").starts_with(r#"{"error":"not a pick request: "#));
}

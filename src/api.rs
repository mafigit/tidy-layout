// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the editor asks the engine, as JSON. This file is ours, not a port: it decides how the
//! ported pieces are used.

use crate::counted::{Work, count};
use crate::gorand::GoRand;
use crate::graph::{Edge, Graph, Node, Point, compute_cell_size};
use crate::optimizer::median_point;
use crate::pipeline::{Drawing, SEEDS, layout_shaped};
use crate::place::{Shapes, prescale};
use crate::placement::{closest_unoccupied, closest_unoccupied_ring, does_overlap, fill_placement_points, move_node_to_best, round_to_cell};
use crate::placementcost::edge_length::SIDE_EDGE_SPACING;
use crate::policy::{CONNECTED_NODE_GAP, LABEL_PADDING};
use crate::routing::coordinator::route_edges_with_labels;
use crate::routing::labels;
use crate::routing::router::Costs;
use crate::routing::tuning::AXIS_ALIGNMENT_TOLERANCE;
use crate::score::{Score, best_seed, evaluate};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Deserialize)]
pub struct Card {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Deserialize)]
pub struct Connection {
    pub from: String,
    pub to: String,
    /// The size of the label drawn on the connection, if it has one.
    pub label: Option<LabelSize>,
}

#[derive(Deserialize, Clone, Copy)]
pub struct LabelSize {
    pub width: f64,
    pub height: f64,
}

#[derive(Deserialize, Serialize, Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

/// "Where does this card go if it is dropped here?"
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapRequest {
    /// Every card on the diagram, the moving one included, where it is now.
    pub cards: Vec<Card>,
    pub connections: Vec<Connection>,
    /// Id of the card being moved.
    pub moving: String,
    /// Where its top-left corner is wanted.
    pub wanted: Position,
    /// Step of the grid places lie on. Without it, TALA's own: about the size of a card.
    pub cell_size: Option<f64>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct SnapResponse {
    /// The top-left corner the card gets: on the grid, and keeping its gap to every other card.
    pub x: f64,
    pub y: f64,
    /// How many grid rings away from the wanted place that is; 0 is the wanted place itself.
    pub ring: u32,
}

/// A place for the card where it keeps its gap to all others: 20 to cards it is not connected
/// to, 60 to connected ones, and more where a label between two cards needs the room: its width
/// when they sit side by side, its height when one is above the other.
///
/// The wanted place itself is taken when the card fits there, also when it is the card's own
/// place. (TALA's search counts a card's own exact position as taken; for a drop that would
/// push a card away from where it already is.)
///
/// Otherwise a card without connections gets the nearest free place. A card with connections
/// makes one move of TALA's optimizer around the wanted place: of the free places near it, it
/// takes the one where its connections are shortest and straightest ([`move_node_to_best`]).
/// TALA looks one ring of its grid further than the nearest free place. On a finer grid the
/// card looks 40 further: up to there TALA calls two sides in line (`SideEdgeSpacing`), so a
/// card dropped a little out of line lands in line, and never far from where it was dropped.
///
/// A connection from a card to itself has no say in any of this.
pub fn snap(request: &SnapRequest) -> Result<SnapResponse, String> {
    check_cards(&request.cards)?;
    // Of a card given twice the first counts, so it is put in last.
    let places: HashMap<&str, usize> =
        request.cards.iter().enumerate().rev().map(|(index, card)| (card.id.as_str(), index)).collect();
    let index = |id: &str| places.get(id).copied().ok_or_else(|| format!("unknown card: {id}"));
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
        // TALA's adapter: the label's box with padding on both sides, in whole pixels.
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
    let mut graph = Graph { cell_size, ..Graph::new(nodes, edges) };

    let wanted = Point { x: request.wanted.x, y: request.wanted.y };
    let on_grid = Point { x: round_to_cell(wanted.x, cell_size), y: round_to_cell(wanted.y, cell_size) };
    if !does_overlap(&graph, moving, on_grid) {
        return Ok(SnapResponse { x: on_grid.x, y: on_grid.y, ring: 0 });
    }
    // Far from any room thousands of places are tried.
    graph.file_by_place(moving);
    let nearest = closest_unoccupied(&graph, moving, wanted).ok_or("no free place near the wanted one")?;
    let mut place = nearest.top_left;
    if graph.edges_of(moving).next().is_some() {
        let further = (SIDE_EDGE_SPACING / cell_size).ceil() as u32;
        let mut points = fill_placement_points(&graph, moving, wanted, nearest.ring + further - 1, false);
        // TALA lets a card stay where it is, also where it lies too close to another card.
        points.retain(|point| !does_overlap(&graph, moving, *point));
        // TALA's prices are tuned to its own cell, about the size of a card.
        let mut priced = Graph { cell_size: compute_cell_size(&graph.nodes), ..graph };
        let turn = Costs::of(&priced).turn;
        place = move_node_to_best(&mut priced, moving, &points, false, turn).unwrap_or(place);
    }
    let rings = ((place.x - on_grid.x).abs() + (place.y - on_grid.y).abs()) / cell_size;
    Ok(SnapResponse { x: place.x, y: place.y, ring: rings.round() as u32 })
}

/// A box with its sides level and upright: a card or a label.
#[derive(Clone, Copy)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Area {
    fn of_card(card: &Node) -> Area {
        Area { left: card.top_left.x, top: card.top_left.y, right: card.top_left.x + card.width, bottom: card.top_left.y + card.height }
    }

    fn of_label(place: Point, size: labels::LabelSize) -> Area {
        Area { left: place.x, top: place.y, right: place.x + size.width, bottom: place.y + size.height }
    }

    /// Whether the two share more than `slack` in both directions.
    fn overlaps(&self, other: &Area, slack: f64) -> bool {
        self.left < other.right - slack && other.left < self.right - slack && self.top < other.bottom - slack && other.top < self.bottom - slack
    }

    /// Whether the piece of a route from `a` to `b` (level or upright) passes through the box,
    /// more than `slack` inside it.
    fn crossed_by(&self, a: Point, b: Point, slack: f64) -> bool {
        let line = Area { left: a.x.min(b.x), top: a.y.min(b.y), right: a.x.max(b.x), bottom: a.y.max(b.y) };
        line.left < self.right - slack && line.right > self.left + slack && line.top < self.bottom - slack && line.bottom > self.top + slack
    }
}

/// How far a label's box keeps from its line: half the line's thickness and the padding, as
/// the ported placement keeps it (`routing::labels`).
const LABEL_OFF_LINE: f64 = 1.5 + LABEL_PADDING;
/// A label counts as under a line, or on a card or label, when they share more than this.
const CROSSED_SLACK: f64 = 1.0;
/// How far apart the places are that a label is tried at along its line.
const LABEL_STEP: f64 = 4.0;

/// Ours, not TALA's: no label stays under the line of a connection, on a card or on another
/// label where it need not. TALA's placement takes the place that covers the least, and where
/// every place it tries covers something it leaves the label there; and a line that
/// `separate_lines` moved can come to lie under a label. Such a label moves to the nearest
/// place beside its own line, on either side of any of its pieces, that lies on no card, on no
/// other label and under no line. Where there is none it stays. The routes do not change.
fn clear_labels(cards: &[Node], routes: &[Vec<Point>], sizes: &[Option<labels::LabelSize>], places: &mut [Option<Point>]) {
    let card_areas: Vec<Area> = cards
        .iter()
        .map(|card| Area { left: card.top_left.x, top: card.top_left.y, right: card.top_left.x + card.width, bottom: card.top_left.y + card.height })
        .collect();
    let under_a_line =
        |area: &Area, slack: f64| routes.iter().any(|route| route.windows(2).any(|piece| area.crossed_by(piece[0], piece[1], slack)));
    for label in 0..places.len() {
        let (Some(place), Some(size)) = (places[label], sizes[label]) else { continue };
        let others: Vec<Area> = (0..places.len())
            .filter(|other| *other != label)
            .filter_map(|other| Some(Area::of_label(places[other]?, sizes[other]?)))
            .collect();
        let here = Area::of_label(place, size);
        let in_the_way = under_a_line(&here, CROSSED_SLACK)
            || card_areas.iter().any(|card| here.overlaps(card, CROSSED_SLACK))
            || others.iter().any(|other| here.overlaps(other, CROSSED_SLACK));
        if !in_the_way {
            continue;
        }
        let free = |at: Point| {
            let area = Area::of_label(at, size);
            !under_a_line(&area, 0.0)
                && card_areas.iter().all(|card| !area.overlaps(card, 0.0))
                && others.iter().all(|other| !area.overlaps(other, 0.0))
        };
        let mut best: Option<(f64, Point)> = None;
        for piece in routes[label].windows(2) {
            let (a, b) = (piece[0], piece[1]);
            let level = a.y == b.y;
            // Along the piece: the label may reach past either end by half its length, so that
            // its middle is still beside the piece. That also gives a short piece its places.
            let (from, to, length) = if level { (a.x.min(b.x), a.x.max(b.x), size.width) } else { (a.y.min(b.y), a.y.max(b.y), size.height) };
            let mut along = Vec::new();
            let mut at = from - length / 2.0;
            while at <= to - length / 2.0 {
                along.push(at);
                at += LABEL_STEP;
            }
            for at in along {
                let sides = if level {
                    [Point { x: at, y: a.y - LABEL_OFF_LINE - size.height }, Point { x: at, y: a.y + LABEL_OFF_LINE }]
                } else {
                    [Point { x: a.x - LABEL_OFF_LINE - size.width, y: at }, Point { x: a.x + LABEL_OFF_LINE, y: at }]
                };
                for corner in sides {
                    // Whole numbers, as the ported places are.
                    let corner = Point { x: corner.x.round(), y: corner.y.round() };
                    let moved = (corner.x - place.x).hypot(corner.y - place.y);
                    // The first of equally near places stays: the answer never depends on chance.
                    if best.is_none_or(|(least, _)| moved < least) && free(corner) {
                        best = Some((moved, corner));
                    }
                }
            }
        }
        if let Some((_, corner)) = best {
            places[label] = Some(corner);
        }
    }
}

/// How far apart two lines are put that lay on each other; less only where a card's side has
/// no room for that.
const LINE_GAPS: [f64; 4] = [16.0, 12.0, 8.0, 6.0];
/// How far a line's end stays from the corner of its card.
const END_FROM_CORNER: f64 = 8.0;
/// Pulling lines apart can lay one on a third: so many rounds at most.
const SEPARATE_ROUNDS: usize = 8;

fn across(point: Point, upright: bool) -> f64 {
    if upright { point.x } else { point.y }
}

fn along(point: Point, upright: bool) -> f64 {
    if upright { point.y } else { point.x }
}

/// Drop points that repeat and points in the middle of a straight run.
fn tidy(route: &mut Vec<Point>) {
    route.dedup();
    let mut at = 1;
    while at + 1 < route.len() {
        let (a, b, c) = (route[at - 1], route[at], route[at + 1]);
        if (a.x == b.x && b.x == c.x) || (a.y == b.y && b.y == c.y) {
            route.remove(at);
        } else {
            at += 1;
        }
    }
}

/// Whether the piece from `a` to `b` (level or upright) passes through the inside of the card.
fn through(card: &Node, a: Point, b: Point) -> bool {
    let area = Area { left: card.top_left.x, top: card.top_left.y, right: card.top_left.x + card.width, bottom: card.top_left.y + card.height };
    area.crossed_by(a, b, 0.5)
}

/// Between which values the end of a line may lie on its card's side, when the line stands
/// `upright` and ends at `end`: along the top or bottom for an upright line, along the left or
/// right for a level one, clear of the corners. Just where it is when it ends elsewhere.
fn room_on_side(card: &Node, end: Point, upright: bool) -> (f64, f64) {
    let (left, top) = (card.top_left.x, card.top_left.y);
    let on_side = if upright { end.y == top || end.y == top + card.height } else { end.x == left || end.x == left + card.width };
    let (from, length) = if upright { (left, card.width) } else { (top, card.height) };
    let (least, most) = (from + END_FROM_CORNER, from + length - END_FROM_CORNER);
    let now = across(end, upright);
    if on_side && least <= now && now <= most { (least, most) } else { (now, now) }
}

/// Ours, not TALA's: no two connections lie on one line. TALA lets connections of one card
/// share an end and the line from it, to where they part. Here each gets its own line: the
/// lines that share a stretch move apart, sideways, by `LINE_GAPS`, around where they lay;
/// the one that turns off first goes to the side it turns to, so they do not cross. An end
/// moves along its card's side with its line. A route keeps its shape: only upright and level
/// pieces, from side to side of its cards, through no card. A move that would break that is
/// not made: then the lines come closer together, and where nothing fits they stay on each
/// other.
fn separate_lines(cards: &[Node], edges: &[Edge], routes: &mut [Vec<Point>]) {
    for _ in 0..SEPARATE_ROUNDS {
        routes.iter_mut().for_each(tidy);
        let before = routes.to_vec();
        // Every piece: its route and the index of its first point.
        let pieces: Vec<(usize, usize)> = before
            .iter()
            .enumerate()
            .flat_map(|(route, points)| (0..points.len().saturating_sub(1)).map(move |at| (route, at)))
            .filter(|(route, at)| {
                let (a, b) = (before[*route][*at], before[*route][*at + 1]);
                (a.x == b.x) != (a.y == b.y)
            })
            .collect();
        let ends = |piece: (usize, usize)| (before[piece.0][piece.1], before[piece.0][piece.1 + 1]);
        let stands = |piece: (usize, usize)| ends(piece).0.x == ends(piece).1.x;
        // Pieces of different routes on one line that share more than a pixel of it belong
        // together, and so do all that a chain of such pairs joins.
        let mut group: Vec<usize> = (0..pieces.len()).collect();
        fn root(group: &mut [usize], mut of: usize) -> usize {
            while group[of] != of {
                group[of] = group[group[of]];
                of = group[of];
            }
            of
        }
        for first in 0..pieces.len() {
            for second in first + 1..pieces.len() {
                let (p, q) = (pieces[first], pieces[second]);
                if p.0 == q.0 || stands(p) != stands(q) {
                    continue;
                }
                let upright = stands(p);
                let ((a, b), (c, d)) = (ends(p), ends(q));
                if (across(a, upright) - across(c, upright)).abs() >= 0.5 {
                    continue;
                }
                let shared = along(a, upright).max(along(b, upright)).min(along(c, upright).max(along(d, upright)))
                    - along(a, upright).min(along(b, upright)).max(along(c, upright).min(along(d, upright)));
                if shared > 1.0 {
                    let (one, other) = (root(&mut group, first), root(&mut group, second));
                    group[one.max(other)] = one.min(other);
                }
            }
        }
        for leader in 0..pieces.len() {
            // One piece per route, in the order of the pieces.
            let mut members: Vec<(usize, usize)> = Vec::new();
            for piece in 0..pieces.len() {
                if root(&mut group, piece) == leader && members.iter().all(|member| member.0 != pieces[piece].0) {
                    members.push(pieces[piece]);
                }
            }
            if members.len() < 2 {
                continue;
            }
            let upright = stands(members[0]);
            let line = across(ends(members[0]).0, upright);
            // Which side a piece goes to: the side its route turns to at the ends of the piece,
            // and the more so the shorter the piece is. So the route that turns off first lies
            // on the side it turns to, and the others pass behind it.
            let leaning = |piece: (usize, usize)| {
                let points = &before[piece.0];
                let (a, b) = ends(piece);
                let weight = 1.0 / (1.0 + (along(a, upright) - along(b, upright)).abs());
                let mut leaning = 0.0;
                if piece.1 > 0 {
                    leaning += (across(points[piece.1 - 1], upright) - line).signum() * weight;
                }
                if piece.1 + 2 < points.len() {
                    leaning += (across(points[piece.1 + 2], upright) - line).signum() * weight;
                }
                leaning
            };
            members.sort_by(|p, q| leaning(*p).total_cmp(&leaning(*q)).then(p.cmp(q)));
            // Where each may lie: an end on a card stays on that side of the card.
            let room: Vec<(f64, f64)> = members
                .iter()
                .map(|piece| {
                    let points = &before[piece.0];
                    let (mut least, mut most) = (f64::NEG_INFINITY, f64::INFINITY);
                    if piece.1 == 0 {
                        let (low, high) = room_on_side(&cards[edges[piece.0].from], points[0], upright);
                        (least, most) = (least.max(low), most.min(high));
                    }
                    if piece.1 + 2 == points.len() {
                        let (low, high) = room_on_side(&cards[edges[piece.0].to], points[points.len() - 1], upright);
                        (least, most) = (least.max(low), most.min(high));
                    }
                    (least, most)
                })
                .collect();
            // The widest gap that fits, spread around the old line; where that takes a route
            // through a card, the next gap. Each try is pushed into the room the ends have on
            // their cards.
            let count = members.len();
            for gap in LINE_GAPS {
                let mut lines: Vec<f64> = (0..count).map(|n| line + (n as f64 - (count - 1) as f64 / 2.0) * gap).collect();
                for n in 0..count {
                    lines[n] = lines[n].max(room[n].0);
                    if n > 0 {
                        lines[n] = lines[n].max(lines[n - 1] + gap);
                    }
                }
                for n in (0..count).rev() {
                    lines[n] = lines[n].min(room[n].1);
                    if n + 1 < count {
                        lines[n] = lines[n].min(lines[n + 1] - gap);
                    }
                }
                if (0..count).any(|n| lines[n] < room[n].0) {
                    continue;
                }
                let held: Vec<Vec<Point>> = members.iter().map(|piece| routes[piece.0].clone()).collect();
                for (piece, to) in members.iter().zip(&lines) {
                    for point in [piece.1, piece.1 + 1] {
                        let moved = &mut routes[piece.0][point];
                        if upright { moved.x = *to } else { moved.y = *to }
                    }
                }
                // No route may run through a card, or nothing of this try is kept.
                let spoilt = members
                    .iter()
                    .any(|piece| routes[piece.0].windows(2).any(|part| cards.iter().any(|card| through(card, part[0], part[1]))));
                if !spoilt {
                    break;
                }
                for (piece, was) in members.iter().zip(held) {
                    routes[piece.0] = was;
                }
            }
        }
        let changed = routes.iter().zip(&before).any(|(now, was)| now != was);
        if !changed {
            break;
        }
    }
    routes.iter_mut().for_each(tidy);
}

/// Ours, not TALA's: the ends of the lines on one side of a card are spread evenly over it.
/// TALA lets them leave close together, and `separate_lines` keeps them only `LINE_GAPS` apart,
/// so a card with many connections has them bunched in the middle of a side. Here the ends on
/// one side split it into equal parts, in the order they had, so no two lines cross for it. A
/// line straight from card to card stays where it is (it would move on the other card too), and
/// the ends beside it share the room up to it. An end moves with the first piece of its line,
/// sideways, and its label with it. A move that takes its line through a card, onto another line,
/// under another label or back past its next bend is not made: that end then stays too, and the
/// others are spread around it. A side too short to keep them `END_FROM_CORNER` from its
/// corners keeps its ends where they are.
fn spread_ends(cards: &[Node], edges: &[Edge], routes: &mut [Vec<Point>], sizes: &[Option<labels::LabelSize>], places: &[Option<Point>]) {
    let labels: Vec<(usize, Area)> = (0..places.len()).filter_map(|label| Some((label, Area::of_label(places[label]?, sizes[label]?)))).collect();
    routes.iter_mut().for_each(tidy);
    // An end: its route and whether it is the route's start.
    type End = (usize, bool);
    let point_of = |routes: &[Vec<Point>], (route, start): End| if start { routes[route][0] } else { routes[route][routes[route].len() - 1] };
    for (index, card) in cards.iter().enumerate() {
        let (left, top) = (card.top_left.x, card.top_left.y);
        // Each side: where it lies across, whether lines leave it upright, where it starts and
        // how long it is.
        let sides = [
            (top, true, left, card.width),
            (top + card.height, true, left, card.width),
            (left, false, top, card.height),
            (left + card.width, false, top, card.height),
        ];
        for (line, upright, from, length) in sides {
            let mut ends: Vec<End> = Vec::new();
            for (route, points) in routes.iter().enumerate() {
                if points.len() < 2 {
                    continue;
                }
                for start in [true, false] {
                    let owner = if start { edges[route].from } else { edges[route].to };
                    if owner != index {
                        continue;
                    }
                    let (end, next) = if start { (points[0], points[1]) } else { (points[points.len() - 1], points[points.len() - 2]) };
                    let leaves = across(end, upright) == across(next, upright) && along(end, upright) != along(next, upright);
                    let at = across(end, upright);
                    if along(end, upright) == line && leaves && from < at && at < from + length {
                        ends.push((route, start));
                    }
                }
            }
            // A side too short to keep the ends `END_FROM_CORNER` from its corners (a small card,
            // such as the part of a port a line is routed to) has no room to spread them on.
            if ends.len() < 2 || length < 2.0 * END_FROM_CORNER {
                continue;
            }
            ends.sort_by(|p, q| across(point_of(routes, *p), upright).total_cmp(&across(point_of(routes, *q), upright)).then(p.cmp(q)));
            // A straight line from card to card stays; so does an end whose move went wrong.
            let mut stays: Vec<bool> = ends.iter().map(|(route, _)| routes[*route].len() == 2).collect();
            let held: Vec<Vec<Point>> = routes.to_vec();
            loop {
                for (route, _) in &ends {
                    routes[*route] = held[*route].clone();
                }
                // The places: between the corners and the ends that stay, evenly.
                let mut targets: Vec<f64> = ends.iter().map(|end| across(point_of(&held, *end), upright)).collect();
                let mut low = (from, None::<usize>);
                for n in 0..=ends.len() {
                    if n < ends.len() && !stays[n] {
                        continue;
                    }
                    let high = if n < ends.len() { targets[n] } else { from + length };
                    let first = low.1.map_or(0, |at| at + 1);
                    let count = n - first;
                    for k in 0..count {
                        let place = low.0 + (k + 1) as f64 * (high - low.0) / (count + 1) as f64;
                        targets[first + k] = place.round().clamp(from + END_FROM_CORNER, from + length - END_FROM_CORNER);
                    }
                    low = (high, Some(n));
                }
                for ((route, start), to) in ends.iter().zip(&targets) {
                    let last = routes[*route].len() - 1;
                    for point in if *start { [0, 1] } else { [last, last - 1] } {
                        let moved = &mut routes[*route][point];
                        if upright { moved.x = *to } else { moved.y = *to }
                    }
                }
                // Which moved routes went wrong.
                let wrong: Vec<usize> = (0..ends.len())
                    .filter(|n| !stays[*n])
                    .filter(|n| {
                        let (route, start) = ends[*n];
                        let (now, was) = (&routes[route], &held[route]);
                        let last = now.len() - 1;
                        // The bend after the moved piece: the next piece keeps its way, or vanishes.
                        let (bend, beyond) = if start { (1, 2) } else { (last - 1, last - 2) };
                        let turned_back = beyond <= last
                            && (across(now[beyond], upright) - across(now[bend], upright)).signum() * (across(was[beyond], upright) - across(was[bend], upright)).signum() < 0.0;
                        let through_a_card = now.windows(2).any(|part| cards.iter().any(|card| through(card, part[0], part[1])));
                        let on_another = (0..routes.len()).any(|other| other != route && on_one_line(now, &routes[other]) && !on_one_line(was, &held[other]));
                        let under = |points: &[Point]| labels.iter().filter(|(label, area)| *label != route && points.windows(2).any(|part| area.crossed_by(part[0], part[1], CROSSED_SLACK))).count();
                        turned_back || through_a_card || on_another || under(now) > under(was)
                    })
                    .collect();
                if wrong.is_empty() {
                    break;
                }
                for n in wrong {
                    stays[n] = true;
                }
            }
        }
    }
    routes.iter_mut().for_each(tidy);
}

/// A label goes with its line: where `separate_lines` moved the piece a label lay beside, the
/// label moves by as much, and stays beside what is left of the piece.
fn follow_lines(was: &[Vec<Point>], now: &[Vec<Point>], sizes: &[Option<labels::LabelSize>], places: &mut [Option<Point>]) {
    for label in 0..places.len() {
        let (Some(place), Some(size)) = (places[label], sizes[label]) else { continue };
        if was[label] == now[label] {
            continue;
        }
        let middle = Point { x: place.x + size.width / 2.0, y: place.y + size.height / 2.0 };
        // How far a point is from a piece.
        let distance = |piece: &[Point]| {
            let nearest = Point {
                x: middle.x.clamp(piece[0].x.min(piece[1].x), piece[0].x.max(piece[1].x)),
                y: middle.y.clamp(piece[0].y.min(piece[1].y), piece[0].y.max(piece[1].y)),
            };
            (middle.x - nearest.x).hypot(middle.y - nearest.y)
        };
        let Some(beside) = was[label].windows(2).min_by(|p, q| distance(p).total_cmp(&distance(q))) else { continue };
        let upright = beside[0].x == beside[1].x;
        // The piece it is now: the one standing the same way, nearest to where the old one lay.
        let from_old = |piece: &[Point]| {
            let sideways = (across(piece[0], upright) - across(beside[0], upright)).abs();
            let old_middle = (along(beside[0], upright) + along(beside[1], upright)) / 2.0;
            let lengthways = (old_middle.clamp(along(piece[0], upright).min(along(piece[1], upright)), along(piece[0], upright).max(along(piece[1], upright))) - old_middle).abs();
            sideways + lengthways
        };
        let same_way = now[label].windows(2).filter(|piece| (piece[0].x == piece[1].x) == upright);
        let Some(piece) = same_way.min_by(|p, q| from_old(p).total_cmp(&from_old(q))) else { continue };
        let sideways = across(piece[0], upright) - across(beside[0], upright);
        places[label] = Some(if upright { Point { x: place.x + sideways, y: place.y } } else { Point { x: place.x, y: place.y + sideways } });
    }
}

/// Whether two routes have pieces on one line that share more than a pixel of it.
fn on_one_line(first: &[Point], second: &[Point]) -> bool {
    first.windows(2).any(|p| {
        second.windows(2).any(|q| {
            let upright = p[0].x == p[1].x;
            let same_way = (q[0].x == q[1].x) == upright && (p[0].y == p[1].y) == (q[0].y == q[1].y) && p[0] != p[1] && q[0] != q[1];
            same_way
                && (across(p[0], upright) - across(q[0], upright)).abs() < 0.5
                && along(p[0], upright).max(along(p[1], upright)).min(along(q[0], upright).max(along(q[1], upright)))
                    - along(p[0], upright).min(along(p[1], upright)).max(along(q[0], upright).min(along(q[1], upright)))
                    > 1.0
        })
    })
}

/// Which labels lie under a line, on a card or on another label.
fn labels_in_the_way(cards: &[Node], routes: &[Vec<Point>], sizes: &[Option<labels::LabelSize>], places: &[Option<Point>]) -> Vec<bool> {
    count(Work::LabelsLookedAt, places.len());
    let areas: Vec<Option<Area>> = (0..places.len()).map(|label| Some(Area::of_label(places[label]?, sizes[label]?))).collect();
    areas
        .iter()
        .enumerate()
        .map(|(label, area)| {
            let Some(area) = area else { return false };
            routes.iter().any(|route| route.windows(2).any(|piece| area.crossed_by(piece[0], piece[1], CROSSED_SLACK)))
                || cards.iter().any(|card| area.overlaps(&Area::of_card(card), CROSSED_SLACK))
                || areas.iter().enumerate().any(|(other, there)| other != label && there.is_some_and(|there| area.overlaps(&there, CROSSED_SLACK)))
        })
        .collect()
}

/// How many of the cheapest ways to make room are tried for one label.
const ROOM_TRIES: usize = 24;

/// Ours, not TALA's: where a label still lies in the way after `clear_labels`, lines that run
/// beside its own line make room for it. A place beside the label's line counts where only
/// lines of other connections running the same way cross it: those move sideways, away from
/// the label's line, to just past the label, the next 16 further. The move is kept only if
/// every moved route still ends on the sides of its cards, runs through no card and lies on
/// no other line, and if no label that was clear comes to lie in the way. Of the places that
/// work, the one that moves the lines least is taken; where none works, nothing changes.
fn make_room(cards: &[Node], edges: &[Edge], routes: &mut Vec<Vec<Point>>, sizes: &[Option<labels::LabelSize>], places: &mut [Option<Point>]) {
    let mut was_in_the_way = labels_in_the_way(cards, routes, sizes, places);
    for label in 0..places.len() {
        let (Some(_), Some(size)) = (places[label], sizes[label]) else { continue };
        if !was_in_the_way[label] {
            continue;
        }
        let others: Vec<Area> = (0..places.len())
            .filter(|other| *other != label)
            .filter_map(|other| Some(Area::of_label(places[other]?, sizes[other]?)))
            .collect();
        // Every place beside the label's line, with the pieces that would have to move and
        // where to: (how far they move in all, the corner, the moves).
        let mut ways: Vec<(f64, Point, Vec<(usize, usize, f64)>)> = Vec::new();
        for piece in routes[label].windows(2) {
            let (a, b) = (piece[0], piece[1]);
            if a == b {
                continue;
            }
            let upright = a.x == b.x;
            let length = if upright { size.height } else { size.width };
            let thick = if upright { size.width } else { size.height };
            let (from, to) = (along(a, upright).min(along(b, upright)), along(a, upright).max(along(b, upright)));
            let mut at = from - length / 2.0;
            while at <= to - length / 2.0 {
                for side in [-1.0, 1.0] {
                    let near = across(a, upright) + side * LABEL_OFF_LINE;
                    let start = if side < 0.0 { near - thick } else { near };
                    let corner = if upright { Point { x: start.round(), y: at.round() } } else { Point { x: at.round(), y: start.round() } };
                    let area = Area::of_label(corner, size);
                    if cards.iter().any(|card| area.overlaps(&Area::of_card(card), 0.0)) || others.iter().any(|other| area.overlaps(other, 0.0)) {
                        continue;
                    }
                    // What crosses the place: lines the same way can move, anything else rules
                    // the place out.
                    let mut in_the_way: Vec<(usize, usize)> = Vec::new();
                    let mut hopeless = false;
                    for (route, points) in routes.iter().enumerate() {
                        for (index, part) in points.windows(2).enumerate() {
                            if !area.crossed_by(part[0], part[1], 0.0) {
                                continue;
                            }
                            if route == label || (part[0].x == part[1].x) != upright {
                                hopeless = true;
                            } else {
                                in_the_way.push((route, index));
                            }
                        }
                    }
                    if hopeless || in_the_way.is_empty() {
                        continue;
                    }
                    // The nearest to the label's line goes just past the label, the others
                    // behind it in their order.
                    in_the_way.sort_by(|p, q| {
                        let far = |piece: &(usize, usize)| side * across(routes[piece.0][piece.1], upright);
                        far(p).total_cmp(&far(q)).then(p.cmp(q))
                    });
                    let past = if side < 0.0 { across(corner, upright) - LABEL_OFF_LINE } else { across(corner, upright) + thick + LABEL_OFF_LINE };
                    let mut moves = Vec::new();
                    let mut cost = 0.0;
                    let mut fits = true;
                    for (n, (route, index)) in in_the_way.iter().enumerate() {
                        let line = (past + side * n as f64 * LINE_GAPS[0]).round();
                        let points = &routes[*route];
                        let (mut least, mut most) = (f64::NEG_INFINITY, f64::INFINITY);
                        if *index == 0 {
                            let (low, high) = room_on_side(&cards[edges[*route].from], points[0], upright);
                            (least, most) = (least.max(low), most.min(high));
                        }
                        if index + 2 == points.len() {
                            let (low, high) = room_on_side(&cards[edges[*route].to], points[points.len() - 1], upright);
                            (least, most) = (least.max(low), most.min(high));
                        }
                        fits &= least <= line && line <= most;
                        cost += (line - across(points[*index], upright)).abs();
                        moves.push((*route, *index, line));
                    }
                    if fits {
                        ways.push((cost, corner, moves));
                    }
                }
                at += LABEL_STEP;
            }
        }
        // The cheapest first; of equal ones the first found, so the answer is always the same.
        ways.sort_by(|p, q| p.0.total_cmp(&q.0));
        for (_, corner, moves) in ways.into_iter().take(ROOM_TRIES) {
            let (held_routes, held_places) = (routes.clone(), places.to_vec());
            for (route, index, line) in &moves {
                let upright = held_routes[*route][*index].x == held_routes[*route][*index + 1].x;
                for point in [*index, *index + 1] {
                    let moved = &mut routes[*route][point];
                    if upright { moved.x = *line } else { moved.y = *line }
                }
            }
            follow_lines(&held_routes, routes, sizes, places);
            places[label] = Some(corner);
            let moved: Vec<usize> = moves.iter().map(|change| change.0).collect();
            let sound = moved.iter().all(|route| {
                !routes[*route].windows(2).any(|part| cards.iter().any(|card| through(card, part[0], part[1])))
                    && (0..routes.len()).all(|other| other == *route || !on_one_line(&routes[*route], &routes[other]))
            });
            let now_in_the_way = labels_in_the_way(cards, routes, sizes, places);
            let no_worse = !now_in_the_way[label] && (0..places.len()).all(|other| was_in_the_way[other] || !now_in_the_way[other]);
            if sound && no_worse {
                was_in_the_way = now_in_the_way;
                break;
            }
            *routes = held_routes;
            places.copy_from_slice(&held_places);
        }
    }
    routes.iter_mut().for_each(tidy);
}

/// How far the first loop from a card to itself reaches out of the card, and how much further
/// each next loop out of the same corner reaches, so that it lies around the ones before it.
const LOOP_REACH: f64 = 24.0;
const LOOP_STEP: f64 = 16.0;
/// How far from its corner the first loop leaves and enters its card; the next ones further.
const LOOP_FOOT: f64 = 20.0;
/// The corners a loop is tried at, in this order, as the side they lie to: right or left, above
/// or below.
const LOOP_CORNERS: [(f64, f64); 4] = [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)];

/// Whether two level or upright pieces cross or lie on one line for more than a pixel.
fn pieces_meet(a: (Point, Point), b: (Point, Point)) -> bool {
    let span = |p: (Point, Point)| Area { left: p.0.x.min(p.1.x), top: p.0.y.min(p.1.y), right: p.0.x.max(p.1.x), bottom: p.0.y.max(p.1.y) };
    let (first, second) = (span(a), span(b));
    let level = |area: &Area| area.top == area.bottom;
    if level(&first) == level(&second) {
        // Along one line: they meet where they overlap on it.
        let same_line = if level(&first) { first.top == second.top } else { first.left == second.left };
        let shared = if level(&first) { first.right.min(second.right) - first.left.max(second.left) } else { first.bottom.min(second.bottom) - first.top.max(second.top) };
        return same_line && shared > 1.0;
    }
    let (flat, upright) = if level(&first) { (first, second) } else { (second, first) };
    flat.left < upright.left && upright.left < flat.right && upright.top < flat.top && flat.top < upright.bottom
}

/// Ours, not TALA's, which routes no connection from a card to itself (a UML state's
/// self-transition): a loop out of one corner of the card and back into it. It leaves the
/// card's side at the corner's height, runs out, around the corner and comes back onto the
/// card's top or bottom; its label lies beside the piece furthest out, or beside the one at the
/// side. The corners are tried bottom right, top right, bottom left, top left (new cards fill a
/// diagram from the top, so below a card is more often free and in sight), and the loop takes the
/// one where it covers least: a card it would run through counts most, then a card or a label
/// its label would lie on, then each line it crosses or lies on, then a line over its label. A
/// loop out of a corner that has one already lies around it, further out. The routes laid before
/// do not change.
fn self_loops(
    cards: &[Node],
    loops: &[(usize, Option<labels::LabelSize>)],
    routes: &[Vec<Point>],
    places: &[Option<Point>],
    sizes: &[Option<labels::LabelSize>],
) -> Vec<(Vec<Point>, Option<Point>)> {
    let pieces: Vec<(Point, Point)> = routes.iter().flat_map(|route| route.windows(2).map(|p| (p[0], p[1]))).collect();
    let mut labels_placed: Vec<Area> = places.iter().zip(sizes).filter_map(|(place, size)| Some(Area::of_label((*place)?, (*size)?))).collect();
    let mut drawn_pieces: Vec<(Point, Point)> = Vec::new();
    let mut at_corner: Vec<(usize, usize)> = Vec::new();
    let mut answer = Vec::with_capacity(loops.len());
    for (card, size) in loops {
        let node = &cards[*card];
        let mut best: Option<(f64, usize, Vec<Point>, Option<Point>)> = None;
        for (corner, (sx, sy)) in LOOP_CORNERS.iter().enumerate() {
            let k = at_corner.iter().filter(|taken| **taken == (*card, corner)).count() as f64;
            let reach = LOOP_REACH + k * LOOP_STEP;
            let foot_up = (LOOP_FOOT + k * LOOP_STEP).min(node.height / 2.0);
            let foot_across = (LOOP_FOOT + k * LOOP_STEP).min(node.width / 2.0);
            let cx = if *sx > 0.0 { node.top_left.x + node.width } else { node.top_left.x };
            let cy = if *sy > 0.0 { node.top_left.y + node.height } else { node.top_left.y };
            let route = vec![
                Point { x: cx, y: cy - sy * foot_up },
                Point { x: cx + sx * reach, y: cy - sy * foot_up },
                Point { x: cx + sx * reach, y: cy + sy * reach },
                Point { x: cx - sx * foot_across, y: cy + sy * reach },
                Point { x: cx - sx * foot_across, y: cy },
            ];
            let own: Vec<(Point, Point)> = route.windows(2).map(|p| (p[0], p[1])).collect();
            let mut cost = 0.0;
            cost += 1000.0 * own.iter().filter(|(a, b)| cards.iter().any(|other| through(other, *a, *b))).count() as f64;
            cost += 10.0 * own.iter().map(|mine| pieces.iter().chain(&drawn_pieces).filter(|other| pieces_meet(*mine, **other)).count()).sum::<usize>() as f64;
            // Its label: beside the piece furthest out, else beside the one at the side.
            let mut place = None;
            if let Some(size) = size {
                let out = route[2];
                let outer_mid = (route[2].x + route[3].x) / 2.0;
                let beside_top = Point { x: outer_mid - size.width / 2.0, y: if *sy < 0.0 { out.y - LABEL_OFF_LINE - size.height } else { out.y + LABEL_OFF_LINE } };
                let side_mid = (route[1].y + route[2].y) / 2.0;
                let beside_side = Point { x: if *sx > 0.0 { out.x + LABEL_OFF_LINE } else { out.x - LABEL_OFF_LINE - size.width }, y: side_mid - size.height / 2.0 };
                let price = |at: Point| {
                    let area = Area::of_label(at, *size);
                    100.0 * cards.iter().filter(|other| area.overlaps(&Area::of_card(other), CROSSED_SLACK)).count() as f64
                        + 100.0 * labels_placed.iter().filter(|other| area.overlaps(other, CROSSED_SLACK)).count() as f64
                        + pieces.iter().chain(&drawn_pieces).filter(|(a, b)| area.crossed_by(*a, *b, CROSSED_SLACK)).count() as f64
                };
                let (first, second) = (price(beside_top), price(beside_side));
                let (at, price) = if second < first { (beside_side, second) } else { (beside_top, first) };
                cost += price;
                place = Some(at);
            }
            if best.as_ref().is_none_or(|(least, ..)| cost < *least) {
                best = Some((cost, corner, route, place));
            }
        }
        let (_, corner, route, place) = best.expect("four corners are tried");
        at_corner.push((*card, corner));
        drawn_pieces.extend(route.windows(2).map(|p| (p[0], p[1])));
        if let (Some(at), Some(size)) = (place, size) {
            labels_placed.push(Area::of_label(at, *size));
        }
        answer.push((route, place));
    }
    answer
}

/// "How do the connectors run?"
#[derive(Deserialize)]
pub struct RouteRequest {
    /// Every card on the diagram, where it is.
    pub cards: Vec<Card>,
    pub connections: Vec<Connection>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct RouteResponse {
    /// Per connection, in the order of the request: the points its connector runs through, from
    /// the border of its first card to the border of its second. A connection from a card to itself
    /// loops out of a corner of the card and back into it.
    pub routes: Vec<Vec<Position>>,
    /// Per connection: the top-left corner of its label's box, for a connection with a label.
    pub labels: Vec<Option<Position>>,
}

fn check_cards(cards: &[Card]) -> Result<(), String> {
    for card in cards {
        let positive = card.width > 0.0 && card.height > 0.0;
        if ![card.x, card.y, card.width, card.height].into_iter().all(f64::is_finite) || !positive {
            return Err(format!("card {} needs a finite position and a positive size", card.id));
        }
    }
    Ok(())
}

/// The connectors of a diagram, as TALA's router lays them: around all cards, each from the
/// border of its first card to the border of its second, with as few turns and crossings as it
/// finds, and spread over the room between the cards. Every piece is upright or level: the
/// slanted line TALA draws where the way around is several times as long is turned off.
///
/// A connection with a label also gets the place for it: beside the connector where there is
/// room, where it covers the least otherwise, and clear of the labels placed before it.
///
/// The router expects what the editor guarantees: cards that neither overlap nor touch. Such a
/// request is refused instead of answered with routes nobody checked.
pub fn route(request: &RouteRequest) -> Result<RouteResponse, String> {
    check_cards(&request.cards)?;
    let index = |id: &str| {
        request.cards.iter().position(|c| c.id == id).ok_or_else(|| format!("unknown card: {id}"))
    };
    let nodes: Vec<Node> = request
        .cards
        .iter()
        .map(|c| Node { top_left: Point { x: c.x, y: c.y }, width: c.width, height: c.height })
        .collect();
    for (a, first) in nodes.iter().enumerate() {
        for (b, second) in nodes.iter().enumerate().skip(a + 1) {
            if first.distance_to(second) <= 0.0 {
                return Err(format!("cards {} and {} overlap or touch", request.cards[a].id, request.cards[b].id));
            }
        }
    }
    // The router gets the connections between two different cards, the loops from a card to
    // itself are laid after them; the answer keeps the order and the number of the request.
    let mut edges = Vec::new();
    let mut sizes = Vec::new();
    let mut loops = Vec::new();
    let mut edge_of: Vec<Result<usize, usize>> = Vec::with_capacity(request.connections.len());
    for connection in &request.connections {
        let (from, to) = (index(&connection.from)?, index(&connection.to)?);
        let size = connection.label.and_then(|label| {
            let usable = label.width.is_finite() && label.height.is_finite() && label.width > 0.0 && label.height > 0.0;
            usable.then_some(labels::LabelSize { width: label.width, height: label.height })
        });
        if from == to {
            edge_of.push(Err(loops.len()));
            loops.push((from, size));
        } else {
            edge_of.push(Ok(edges.len()));
            edges.push(Edge::plain(from, to));
            sizes.push(size);
        }
    }
    let graph = Graph { slanted_lines: false, ..Graph::new(nodes, edges) };
    let routing = route_edges_with_labels(&graph, &sizes).map_err(|error| format!("no route found: {error:?}"))?;
    let mut kept = routing.routes;
    let mut places: Vec<Option<Point>> = routing.labels.iter().map(|place| place.map(|place| place.top_left)).collect();
    let ported = kept.clone();
    separate_lines(&graph.nodes, &graph.edges, &mut kept);
    follow_lines(&ported, &kept, &sizes, &mut places);
    let separated = kept.clone();
    spread_ends(&graph.nodes, &graph.edges, &mut kept, &sizes, &places);
    follow_lines(&separated, &kept, &sizes, &mut places);
    clear_labels(&graph.nodes, &kept, &sizes, &mut places);
    make_room(&graph.nodes, &graph.edges, &mut kept, &sizes, &mut places);
    let looped = self_loops(&graph.nodes, &loops, &kept, &places, &sizes);
    let position = |p: &Point| Position { x: p.x, y: p.y };
    let routes = edge_of
        .iter()
        .map(|edge| match edge {
            Ok(edge) => kept[*edge].iter().map(position).collect(),
            Err(at) => looped[*at].0.iter().map(position).collect(),
        })
        .collect();
    let labels = edge_of
        .iter()
        .map(|edge| match edge {
            Ok(edge) => places[*edge].as_ref().map(position),
            Err(at) => looped[*at].1.as_ref().map(position),
        })
        .collect();
    Ok(RouteResponse { routes, labels })
}

/// "Arrange the diagram."
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeRequest {
    /// Every card on the diagram, where it is now. Cards may overlap: they are being moved.
    pub cards: Vec<Card>,
    pub connections: Vec<Connection>,
    /// Short connections before anything else ([`arrange`]). Off: TALA's pick.
    #[serde(default)]
    pub short_paths: bool,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArrangedCard {
    pub id: String,
    /// The top-left corner the card gets.
    pub x: f64,
    pub y: f64,
    /// The size the card gets: its own, larger for a card with many connections.
    pub width: f64,
    pub height: f64,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ArrangeResponse {
    /// Every card, in the order of the request.
    pub cards: Vec<ArrangedCard>,
    /// The seed of TALA's pipeline the places come from: 1, 2 or 3; with short paths up to
    /// [`SHORT_PATH_SEEDS`].
    pub seed: i64,
}

/// "One of the drawings you would pick from": which, counted from 0. For who arranges on several
/// processors: [`draw`] for each, then [`pick`].
#[derive(Deserialize)]
pub struct DrawRequest {
    pub diagram: ArrangeRequest,
    pub which: usize,
}

/// A drawing as [`pick`] takes it. What is in it is nobody else's: numbers bit for bit, as another
/// last digit could make the pick another one.
#[derive(Serialize, Debug, PartialEq)]
pub struct DrawResponse {
    pub drawing: String,
}

/// "Pick the best of these": every drawing [`draw`] gives for the same diagram, in their order.
#[derive(Deserialize)]
pub struct PickRequest {
    pub diagram: ArrangeRequest,
    pub drawings: Vec<String>,
}

/// The gap the editor keeps between two cards.
pub const CARD_GAP: f64 = 20.0;

/// The gap between two boxes as the editor measures it: the larger of the gap beside and the
/// gap above or below. Negative where they overlap.
fn gap_between(a: &Node, b: &Node) -> f64 {
    let beside = (b.top_left.x - a.right()).max(a.top_left.x - b.right());
    let above = (b.top_left.y - a.bottom()).max(a.top_left.y - b.bottom());
    beside.max(above)
}

/// The smallest gap between any two of the cards; infinite for fewer than two.
fn smallest_gap(cards: &[Node]) -> f64 {
    let mut smallest = f64::INFINITY;
    for (a, first) in cards.iter().enumerate() {
        for second in &cards[a + 1..] {
            smallest = smallest.min(gap_between(first, second));
        }
    }
    smallest
}

/// Of the drawings of several seeds, each with its score and the smallest gap between two of
/// its cards: TALA's best (`score::best_seed`) among those that keep [`CARD_GAP`]. `None` if
/// none keeps it.
pub fn pick_seed(drawings: &[(Score, f64)]) -> Option<usize> {
    let keeping: Vec<usize> = (0..drawings.len()).filter(|seed| drawings[*seed].1 >= CARD_GAP).collect();
    let scores: Vec<Score> = keeping.iter().map(|seed| drawings[*seed].0).collect();
    best_seed(&scores).map(|best| keeping[best])
}

/// TALA's placement can leave wide room between cards: 440 between two cards with four
/// labelled connections, though the widest label is 222. So the drawing is pushed together
/// ([`squeeze`]): each piece of connected cards alone, in the order of the request; the
/// first stays, every other stays or goes to the nearest place that keeps the gap of two
/// connected cards to the pieces before it (closer, it would hold the last squeeze). So a
/// piece with no connection to the rest, which TALA packs into the room between two cards,
/// does not hold them apart. Last, all cards together.
fn push_together(boxes: &mut [Node], edges: &[Edge]) {
    let mut placed: Vec<usize> = Vec::new();
    for piece in pieces(boxes.len(), edges) {
        squeeze(boxes, edges, &piece);
        let by = nearest_free(|by| {
            piece.iter().all(|&card| {
                let moved = Node { top_left: Point { x: boxes[card].top_left.x + by.x, y: boxes[card].top_left.y + by.y }, ..boxes[card].clone() };
                placed.iter().all(|&other| gap_between(&moved, &boxes[other]) >= CONNECTED_NODE_GAP)
            })
        });
        for &card in &piece {
            boxes[card].top_left.x += by.x;
            boxes[card].top_left.y += by.y;
        }
        placed.extend(piece);
    }
    squeeze(boxes, edges, &placed);
}

/// The pieces of cards that connections hold together, in the order of their first cards.
fn pieces(count: usize, edges: &[Edge]) -> Vec<Vec<usize>> {
    let mut piece_of: Vec<usize> = (0..count).collect();
    fn root(piece_of: &mut [usize], card: usize) -> usize {
        let mut at = card;
        while piece_of[at] != at {
            at = piece_of[at];
        }
        piece_of[card] = at;
        at
    }
    for edge in edges {
        let (from, to) = (root(&mut piece_of, edge.from), root(&mut piece_of, edge.to));
        piece_of[from.max(to)] = from.min(to);
    }
    let mut pieces: Vec<Vec<usize>> = Vec::new();
    let mut index: Vec<Option<usize>> = vec![None; count];
    for card in 0..count {
        let at = root(&mut piece_of, card);
        match index[at] {
            Some(piece) => pieces[piece].push(card),
            None => {
                index[at] = Some(pieces.len());
                pieces.push(vec![card]);
            }
        }
    }
    pieces
}

/// The shortest move that `fits`, on a grid of [`CARD_GAP`], ring by ring. Far enough out
/// every move fits.
fn nearest_free(fits: impl Fn(Point) -> bool) -> Point {
    for ring in 0_i64.. {
        let mut best: Option<(i64, Point)> = None;
        for dx in -ring..=ring {
            for dy in -ring..=ring {
                if dx.abs().max(dy.abs()) != ring {
                    continue;
                }
                let at = Point { x: dx as f64 * CARD_GAP, y: dy as f64 * CARD_GAP };
                let distance = dx * dx + dy * dy;
                if best.is_none_or(|(least, _)| distance < least) && fits(at) {
                    best = Some((distance, at));
                }
            }
        }
        if let Some((_, at)) = best {
            return at;
        }
    }
    unreachable!("the rings never end")
}

/// Pushes these cards together, first from the right, then from below: at the left side of
/// every card, from left to right, all of them that start there or further right move left
/// together, as far as the cards beside them let them ([`room_needed`]), or to the gap of two
/// connected cards from all others where none holds them. Cards that start in one line stay
/// in it, and no card passes another.
fn squeeze(boxes: &mut [Node], edges: &[Edge], cards: &[usize]) {
    for rows in [false, true] {
        let span = |card: &Node| if rows { (card.top_left.y, card.bottom()) } else { (card.top_left.x, card.right()) };
        let across = |card: &Node| if rows { (card.top_left.x, card.right()) } else { (card.top_left.y, card.bottom()) };
        let mut cuts: Vec<f64> = cards.iter().map(|&card| span(&boxes[card]).0).collect();
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        // Each cut is where the cards to move start, less what the cuts before took.
        let mut taken = 0.0;
        for cut in cuts {
            let cut = cut - taken;
            let mut by = f64::INFINITY;
            for &left in cards {
                let stays = &boxes[left];
                if span(stays).0 >= cut {
                    continue;
                }
                for &right in cards {
                    let moving = &boxes[right];
                    if span(moving).0 < cut || span(moving).0 < span(stays).1 {
                        continue;
                    }
                    let (a, b) = (across(stays), across(moving));
                    let beside = (b.0 - a.1).max(a.0 - b.1) < CONNECTED_NODE_GAP;
                    let label = edges
                        .iter()
                        .filter(|edge| (edge.from, edge.to) == (left, right) || (edge.from, edge.to) == (right, left))
                        .map(|edge| if rows { edge.min_height } else { edge.min_width })
                        .reduce(f64::max);
                    if let Some(room) = room_needed(beside, label) {
                        by = by.min(span(moving).0 - span(stays).1 - room);
                    }
                }
            }
            // Nothing beside them and nothing connected: they come as close as an empty
            // column or row lets them.
            if by.is_infinite() {
                let reach = cards.iter().map(|&card| span(&boxes[card])).filter(|(start, _)| *start < cut).map(|(_, end)| end).fold(f64::NEG_INFINITY, f64::max);
                by = cut - reach - CONNECTED_NODE_GAP;
            }
            if by.is_finite() && by > 0.0 {
                for &card in cards {
                    if span(&boxes[card]).0 >= cut {
                        if rows {
                            boxes[card].top_left.y -= by;
                        } else {
                            boxes[card].top_left.x -= by;
                        }
                    }
                }
                taken += by;
            }
        }
    }
}

/// The room a card that stays keeps before one that moves towards it: the gap of two connected
/// cards, or the widest label of their connections (its width when they move sideways, its
/// height when up). `beside`: they lie side by side, less than that gap from being off each
/// other's line. Cards neither beside each other nor connected can pass: `None`.
fn room_needed(beside: bool, label: Option<f64>) -> Option<f64> {
    match (beside, label) {
        (false, None) => None,
        (_, label) => Some(label.unwrap_or(0.0).max(CONNECTED_NODE_GAP)),
    }
}

/// Where each card of the request lies in a drawing, with the size it is given: in the order
/// of the request.
fn arranged_boxes(drawing: &Drawing, sizes: &[Node]) -> Result<Vec<Node>, String> {
    let mut boxes: Vec<Option<Node>> = vec![None; sizes.len()];
    for (node, card) in drawing.graph.nodes.iter().enumerate() {
        let id = usize::try_from(drawing.graph.id(node)).ok().filter(|id| *id < sizes.len());
        let id = id.ok_or("the drawing has a card the request has not")?;
        boxes[id] = Some(Node { top_left: card.top_left, ..sizes[id].clone() });
    }
    boxes.into_iter().map(|card| card.ok_or_else(|| "the drawing lost a card".to_string())).collect()
}

/// The diagram as TALA arranges it: TALA's pipeline for seeds 1, 2 and 3, and of the drawings
/// the best by TALA's score among those that keep every two cards 20 apart (TALA's best can
/// leave two cards closer). An error if no seed keeps that gap.
///
/// A card keeps its own size, except that a card with many connections grows as TALA makes it
/// grow. TALA gives all cards of a cluster the size of the largest; here each keeps its own,
/// at the top-left corner TALA gives it.
///
/// The arranged diagram starts where the request's started: the top-left corner of the box
/// around all cards stays where it was. A connection from a card to itself has no say.
///
/// With `short_paths` (ours): of TALA's three drawings and [`SHORT_PATH_SEEDS`] more, laid out
/// without hierarchies and clusters, the one whose routes are shortest, as [`route`] lays them
/// once the cards are pushed together; of equal ones the first, TALA's before the others.
/// TALA's layers and rows group cards at the price of long lines: a hub's leaves in one row
/// under it, with lines out to both ends. Never longer than TALA's pick, as that is among
/// them. On 304 diagrams the routes were 23% shorter, for three times the work; 10 seeds gave
/// 27% for six times, 20 gave 30% for twelve. Leaving out the reward for symmetry gave nothing.
///
/// The drawing picked is finished card by card (`finish`, ours): on 60 random trees that made
/// TALA's pick 12% shorter (2026-12-11). With short paths, TALA's pick, finished too, is kept
/// where its routes are then shorter.
pub fn arrange(request: &ArrangeRequest) -> Result<ArrangeResponse, String> {
    let given = given(request)?;
    let drawings = runs(request).into_iter().map(|run| draw_run(&given, run)).collect::<Result<Vec<_>, _>>()?;
    pick_of(request, &given, drawings)
}

/// One of the drawings [`arrange`] picks from: its score, and every card where it gets.
struct Drawn {
    score: Score,
    boxes: Vec<Node>,
}

/// A drawing, or in words why the pipeline gave none.
type Run = Result<Drawn, String>;

/// The drawings [`arrange`] picks from, in their order: TALA's seeds, then those of short paths.
fn runs(request: &ArrangeRequest) -> Vec<(i64, Shapes)> {
    let mut runs: Vec<(i64, Shapes)> = SEEDS.iter().map(|seed| (*seed, Shapes::TALA)).collect();
    if request.short_paths {
        runs.extend((1..=SHORT_PATH_SEEDS).map(|seed| (seed, Shapes::NONE)));
    }
    runs
}

/// The diagram of a request as the pipeline takes it, without the connections from a card to
/// itself.
fn given(request: &ArrangeRequest) -> Result<Graph, String> {
    check_cards(&request.cards)?;
    let index = |id: &str| {
        request.cards.iter().position(|c| c.id == id).ok_or_else(|| format!("unknown card: {id}"))
    };
    let nodes: Vec<Node> = request
        .cards
        .iter()
        .map(|c| Node { top_left: Point { x: c.x, y: c.y }, width: c.width, height: c.height })
        .collect();
    let mut edges = Vec::with_capacity(request.connections.len());
    // Without a card nothing is asked of the connections.
    for connection in request.connections.iter().filter(|_| !request.cards.is_empty()) {
        let (from, to) = (index(&connection.from)?, index(&connection.to)?);
        if from == to {
            continue;
        }
        // The pipeline reads a label from the connection's least room: the label's size.
        let (min_width, min_height) = connection
            .label
            .filter(|label| label.width.is_finite() && label.height.is_finite() && label.width > 0.0 && label.height > 0.0)
            .map_or((0.0, 0.0), |label| (label.width, label.height));
        edges.push(Edge { from, to, min_width, min_height });
    }
    Ok(Graph::new(nodes, edges))
}

/// One run of the pipeline.
fn draw_run(given: &Graph, (seed, shapes): (i64, Shapes)) -> Result<Run, String> {
    if given.nodes.is_empty() {
        return Ok(Ok(Drawn { score: Score { penalty: 0.0, area: 0.0 }, boxes: Vec::new() }));
    }
    let mut sizes = given.clone();
    prescale(&mut sizes);
    match layout_shaped(given, seed, shapes) {
        Ok(drawing) => {
            let score = evaluate(&drawing.graph, &drawing.routes, &drawing.labels);
            Ok(Ok(Drawn { score, boxes: arranged_boxes(&drawing, &sizes.nodes)? }))
        }
        Err(error) => Ok(Err(format!("{error:?}"))),
    }
}

/// The best of the drawings, one for each of [`runs`] and in that order, finished.
fn pick_of(request: &ArrangeRequest, given: &Graph, drawn: Vec<Run>) -> Result<ArrangeResponse, String> {
    if request.cards.is_empty() {
        return Ok(ArrangeResponse { cards: Vec::new(), seed: SEEDS[0] });
    }
    let mut drawings = Vec::new();
    let mut first_error = None;
    for ((seed, shapes), run) in runs(request).into_iter().zip(drawn) {
        match run {
            Ok(Drawn { score, boxes }) => drawings.push((seed, shapes, score, boxes)),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if drawings.is_empty() {
        return Err(format!("no drawing found: {}", first_error.expect("at least one seed")));
    }
    let pushed = |at: usize| {
        let mut boxes = drawings[at].3.clone();
        push_together(&mut boxes, &given.edges);
        boxes
    };
    let tala: Vec<usize> = (0..drawings.len()).filter(|at| drawings[*at].1 == Shapes::TALA).collect();
    let measured: Vec<(Score, f64)> = tala.iter().map(|at| (drawings[*at].2, smallest_gap(&drawings[*at].3))).collect();
    let tala_pick = pick_seed(&measured).map(|picked| tala[picked]);
    let mut best = tala_pick;
    if request.short_paths {
        let mut least = best.map_or(f64::INFINITY, |at| routed_length(request, &pushed(at)));
        for (at, (_, shapes, _, boxes)) in drawings.iter().enumerate() {
            if *shapes == Shapes::TALA || smallest_gap(boxes) < CARD_GAP {
                continue;
            }
            let length = routed_length(request, &pushed(at));
            if best.is_none() || length < least {
                (least, best) = (length, Some(at));
            }
        }
    }
    let best = best.ok_or(format!("no seed keeps every two cards {CARD_GAP} apart"))?;
    let mut seed = drawings[best].0;
    let mut boxes = finish(request, pushed(best), &given.edges);
    // Finished, TALA's pick can have the shorter routes after all: short paths keep it then.
    if let Some(tala_pick) = tala_pick.filter(|at| *at != best) {
        let finished = finish(request, pushed(tala_pick), &given.edges);
        if routed_length(request, &finished) <= routed_length(request, &boxes) {
            (seed, boxes) = (drawings[tala_pick].0, finished);
        }
    }

    let corner = |cards: &mut dyn Iterator<Item = Point>| {
        cards.fold(Point { x: f64::INFINITY, y: f64::INFINITY }, |low, p| Point { x: low.x.min(p.x), y: low.y.min(p.y) })
    };
    let was = corner(&mut request.cards.iter().map(|c| Point { x: c.x, y: c.y }));
    let now = corner(&mut boxes.iter().map(|card| card.top_left));
    let cards = request
        .cards
        .iter()
        .zip(boxes)
        .map(|(card, arranged)| ArrangedCard {
            id: card.id.clone(),
            x: arranged.top_left.x - now.x + was.x,
            y: arranged.top_left.y - now.y + was.y,
            width: arranged.width,
            height: arranged.height,
        })
        .collect();
    Ok(ArrangeResponse { cards, seed })
}

/// One of the drawings [`arrange`] picks from. [`arrange`] is all of them, and then [`pick`].
pub fn draw(request: &DrawRequest) -> Result<DrawResponse, String> {
    let runs = runs(&request.diagram);
    let run = runs.get(request.which).ok_or_else(|| format!("there is no drawing {} of {}", request.which, runs.len()))?;
    Ok(DrawResponse { drawing: written(&draw_run(&given(&request.diagram)?, *run)?) })
}

/// What [`arrange`] answers, from the drawings it would have made itself.
pub fn pick(request: &PickRequest) -> Result<ArrangeResponse, String> {
    let (wanted, are) = (runs(&request.diagram).len(), request.drawings.len());
    if wanted != are {
        return Err(format!("{wanted} drawings are needed to pick from, there are {are}"));
    }
    let given = given(&request.diagram)?;
    let drawings = request.drawings.iter().enumerate().map(|(which, text)| read(text, given.nodes.len()).ok_or(format!("drawing {which} is none of this diagram")));
    pick_of(&request.diagram, &given, drawings.collect::<Result<_, _>>()?)
}

/// What a drawing begins with that the pipeline gave none for; the reason follows.
const REFUSED: char = '!';

fn written(run: &Run) -> String {
    let Drawn { score, boxes } = match run {
        Ok(drawn) => drawn,
        Err(error) => return format!("{REFUSED}{error}"),
    };
    let cards = boxes.iter().flat_map(|card| [card.top_left.x, card.top_left.y, card.width, card.height]);
    let numbers: Vec<String> = [score.penalty, score.area].into_iter().chain(cards).map(|number| format!("{:x}", number.to_bits())).collect();
    numbers.join(" ")
}

fn read(text: &str, cards: usize) -> Option<Run> {
    if let Some(error) = text.strip_prefix(REFUSED) {
        return Some(Err(error.to_string()));
    }
    let numbers: Vec<f64> = text.split(' ').map(|number| u64::from_str_radix(number, 16).ok().map(f64::from_bits)).collect::<Option<_>>()?;
    let (score, boxes) = numbers.split_at_checked(2)?;
    if boxes.len() != 4 * cards {
        return None;
    }
    let boxes = boxes.chunks_exact(4).map(|card| Node { top_left: Point { x: card[0], y: card[1] }, width: card[2], height: card[3] }).collect();
    Some(Ok(Drawn { score: Score { penalty: score[0], area: score[1] }, boxes }))
}

/// The seeds of the drawings without hierarchies and clusters that short paths try.
pub const SHORT_PATH_SEEDS: i64 = 5;

/// The routes [`route`] lays for the cards at these places, the loops left out: per connection
/// its pieces, each from one bend to the next. None where it lays none.
fn routed_pieces(request: &ArrangeRequest, boxes: &[Node]) -> Option<Vec<Vec<(Position, Position)>>> {
    let cards = request
        .cards
        .iter()
        .zip(boxes)
        .map(|(card, at)| Card { id: card.id.clone(), x: at.top_left.x, y: at.top_left.y, width: at.width, height: at.height })
        .collect();
    let connections = request
        .connections
        .iter()
        .filter(|c| c.from != c.to)
        .map(|c| Connection { from: c.from.clone(), to: c.to.clone(), label: c.label })
        .collect();
    let routed = route(&RouteRequest { cards, connections }).ok()?;
    Some(routed.routes.iter().map(|points| points.windows(2).map(|w| (w[0], w[1])).collect()).collect())
}

fn piece_length(piece: &(Position, Position)) -> f64 {
    (piece.1.x - piece.0.x).abs() + (piece.1.y - piece.0.y).abs()
}

/// The length of all routes [`route`] lays for the cards at these places, the loops left out;
/// infinite where it lays none.
fn routed_length(request: &ArrangeRequest, boxes: &[Node]) -> f64 {
    routed_pieces(request, boxes).map_or(f64::INFINITY, |routes| routes.iter().flatten().map(piece_length).sum())
}

/// What a crossing of two routes counts for in [`routed_price`], as length.
const CROSSING_PRICE: f64 = 150.0;
/// What a bend counts for in [`routed_price`], as length.
const BEND_PRICE: f64 = 30.0;

/// How the routes [`route`] lays for the cards at these places read: their length, and
/// [`CROSSING_PRICE`] for every crossing and [`BEND_PRICE`] for every bend more. Infinite where
/// it lays none.
fn routed_price(request: &ArrangeRequest, boxes: &[Node]) -> f64 {
    let Some(routes) = routed_pieces(request, boxes) else {
        return f64::INFINITY;
    };
    let length: f64 = routes.iter().flatten().map(piece_length).sum();
    let bends: usize = routes.iter().map(|pieces| pieces.len().saturating_sub(1)).sum();
    let mut crossings = 0;
    for (at, first) in routes.iter().enumerate() {
        for second in &routes[at + 1..] {
            crossings += first.iter().map(|a| second.iter().filter(|b| cross(a, b)).count()).sum::<usize>();
        }
    }
    length + CROSSING_PRICE * crossings as f64 + BEND_PRICE * bends as f64
}

/// Whether two pieces of routes, one upright and one level, cross inside both.
fn cross(a: &(Position, Position), b: &(Position, Position)) -> bool {
    let upright = |p: &(Position, Position)| (p.0.x - p.1.x).abs() < AXIS_ALIGNMENT_TOLERANCE;
    let (down, along) = match (upright(a), upright(b)) {
        (true, false) => (a, b),
        (false, true) => (b, a),
        _ => return false,
    };
    let inside = |from: f64, to: f64, at: f64| at > from.min(to) + AXIS_ALIGNMENT_TOLERANCE && at < from.max(to) - AXIS_ALIGNMENT_TOLERANCE;
    inside(along.0.x, along.1.x, down.0.x) && inside(down.0.y, down.1.y, along.0.y)
}

/// Ours: TALA's drawing, finished one card at a time. TALA's later stages and
/// [`push_together`] move cards after its optimizer is done, and a card can end up far from
/// the cards it is connected to. So each card, those with the fewest connections first, makes
/// the move of TALA's optimizer once more ([`move_node_to_best`]): to the cheapest free place
/// around the middle of the cards it is connected to, by the length of its connections, less
/// TALA's reward for symmetry; only to a cheaper place than its own. Three rounds at most.
/// Then the cards are pushed together again. The finished drawing is kept only where its routes
/// read better by [`routed_price`]; otherwise TALA's stays.
fn finish(request: &ArrangeRequest, boxes: Vec<Node>, edges: &[Edge]) -> Vec<Node> {
    let mut graph = Graph::new(boxes.clone(), edges.to_vec());
    let turn = Costs::of(&graph).turn;
    // Without a temperature the median point draws no random number.
    let mut random = GoRand::new(1);
    let mut order: Vec<usize> = (0..boxes.len()).filter(|card| graph.edges_of(*card).next().is_some()).collect();
    order.sort_by_key(|card| graph.edges_of(*card).count());
    for _ in 0..FINISHING_ROUNDS {
        let mut moved = false;
        for &card in &order {
            let median = median_point(&graph, card, 0.0, &mut random);
            let Some(ring) = closest_unoccupied_ring(&graph, card, median, false, None) else {
                continue;
            };
            let points = fill_placement_points(&graph, card, median, ring + 1, false);
            let home = graph.nodes[card].top_left;
            move_node_to_best(&mut graph, card, &points, true, turn);
            moved |= graph.nodes[card].top_left != home;
        }
        if !moved {
            break;
        }
    }
    let mut finished = graph.nodes;
    push_together(&mut finished, edges);
    if smallest_gap(&finished) >= CARD_GAP && routed_price(request, &finished) < routed_price(request, &boxes) {
        finished
    } else {
        boxes
    }
}

/// How often [`finish`] goes over all cards at most.
const FINISHING_ROUNDS: usize = 3;

#[derive(Serialize)]
struct Failure {
    error: String,
}

/// [`route`] from and to JSON. A failure is `{"error": "..."}`.
pub fn route_json(input: &str) -> String {
    let answer = serde_json::from_str::<RouteRequest>(input)
        .map_err(|e| format!("not a route request: {e}"))
        .and_then(|request| route(&request));
    match answer {
        Ok(response) => serde_json::to_string(&response),
        Err(error) => serde_json::to_string(&Failure { error }),
    }
    .expect("the answer is plain data")
}

/// [`snap`] from and to JSON. A failure is `{"error": "..."}`.
pub fn snap_json(input: &str) -> String {
    let answer = serde_json::from_str::<SnapRequest>(input)
        .map_err(|e| format!("not a snap request: {e}"))
        .and_then(|request| snap(&request));
    match answer {
        Ok(response) => serde_json::to_string(&response),
        Err(error) => serde_json::to_string(&Failure { error }),
    }
    .expect("the answer is plain data")
}

/// [`arrange`] from and to JSON. A failure is `{"error": "..."}`.
pub fn arrange_json(input: &str) -> String {
    let answer = serde_json::from_str::<ArrangeRequest>(input)
        .map_err(|e| format!("not an arrange request: {e}"))
        .and_then(|request| arrange(&request));
    match answer {
        Ok(response) => serde_json::to_string(&response),
        Err(error) => serde_json::to_string(&Failure { error }),
    }
    .expect("the answer is plain data")
}

/// [`draw`] from and to JSON. A failure is `{"error": "..."}`.
pub fn draw_json(input: &str) -> String {
    let answer = serde_json::from_str::<DrawRequest>(input)
        .map_err(|e| format!("not a draw request: {e}"))
        .and_then(|request| draw(&request));
    match answer {
        Ok(response) => serde_json::to_string(&response),
        Err(error) => serde_json::to_string(&Failure { error }),
    }
    .expect("the answer is plain data")
}

/// [`pick`] from and to JSON. A failure is `{"error": "..."}`.
pub fn pick_json(input: &str) -> String {
    let answer = serde_json::from_str::<PickRequest>(input)
        .map_err(|e| format!("not a pick request: {e}"))
        .and_then(|request| pick(&request));
    match answer {
        Ok(response) => serde_json::to_string(&response),
        Err(error) => serde_json::to_string(&Failure { error }),
    }
    .expect("the answer is plain data")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::LOOKED_AT;

    /// Rows of 20 cards, each connected to the card to its right and to the one below it, and a
    /// card in the first ten rows dropped between four others.
    fn drop_in_rows(rows: usize) -> SnapRequest {
        let id = |row: usize, column: usize| format!("{row}-{column}");
        let mut cards = Vec::new();
        let mut connections = Vec::new();
        for (row, column) in (0..rows).flat_map(|row| (0..20).map(move |column| (row, column))) {
            cards.push(Card { id: id(row, column), x: column as f64 * 300.0, y: row as f64 * 200.0, width: 220.0, height: 120.0 });
            let ends = [(row, column + 1), (row + 1, column)].into_iter().filter(|end| end.0 < rows && end.1 < 20);
            connections.extend(ends.map(|end| Connection { from: id(row, column), to: id(end.0, end.1), label: None }));
        }
        SnapRequest { cards, connections, moving: id(5, 10), wanted: Position { x: 3140.0, y: 1110.0 }, cell_size: Some(20.0) }
    }

    #[test]
    fn the_work_of_a_drop_grows_along_with_the_diagram_and_not_with_its_square() {
        let counted = [10, 20, 40, 80, 160].map(|rows| {
            let request = drop_in_rows(rows);
            let before = LOOKED_AT.get();
            // Away from where it is wanted: places around it were tried and priced.
            assert!(snap(&request).unwrap().ring > 0);
            (request.connections.len() as f64, (LOOKED_AT.get() - before) as f64)
        });
        // What a connection more adds, far from the drop: a few looks, and in a large diagram no
        // more than in a small one.
        let added: Vec<f64> = counted.windows(2).map(|pair| (pair[1].1 - pair[0].1) / (pair[1].0 - pair[0].0)).collect();
        assert!(added.iter().all(|looks| *looks <= 50.0 && *looks <= added[0] * 1.1), "{counted:?}, a connection more: {added:?}");
        assert!(counted[0].1 > 0.0);
    }
}

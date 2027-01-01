// SPDX-License-Identifier: AGPL-3.0-or-later
//! Native biofilm illustration, cached separately from commands and UI text.
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use cytoville_core::Content;

const W: usize = 1024;
const H: usize = 900;
/// Side, in canvas pixels, of a painted district icon.
const DISTRICT_ICON: usize = 120;
type Rgba = [u8; 4];

/// A node position the layout file sets (percent of the map), if any.
fn placed(id: &str) -> Option<Vec2> {
    let layout = crate::art::layout();
    layout.nodes.get(id).map(|n| Vec2::new(n[0], n[1]))
}

fn default_position(id: &str, content: &Content) -> Vec2 {
    let (x, y) = match id {
        "home" => (38., 40.),
        "university" => (3., 28.),
        "solar" => (26., 12.),
        "checkpoint" => (49., 28.),
        "security" => (73., 12.),
        "detritus" => (3., 53.),
        "boutique" => (73., 53.),
        "rift" => (38., 62.),
        "gym" => (6., 75.),
        "diner" => (70., 75.),
        _ => content
            .locations
            .get(id)
            .map(|l| (l.x as f32, l.y as f32))
            .unwrap_or((38., 40.)),
    };
    Vec2::new(x, y)
}

fn default_destination(id: &str, content: &Content) -> Vec2 {
    // Keep the central cell illustration clear of the registry's two-line card.
    if id == "home" {
        return Vec2::new(44., 34.5);
    }
    default_position(id, content) + Vec2::new(11.5, -5.5)
}

pub fn position(id: &str, content: &Content) -> Vec2 {
    if let Some(node) = placed(id) {
        // the name plate keeps its usual place relative to the node
        let offset = if id == "home" {
            Vec2::new(6., -5.5)
        } else {
            Vec2::new(11.5, -5.5)
        };
        return node - offset;
    }
    default_position(id, content)
}

pub fn destination(id: &str, content: &Content) -> Vec2 {
    if let Some(node) = placed(id) {
        return node;
    }
    default_destination(id, content)
}

/// Width of a district name plate, in percent of the map (the UI node is this wide).
pub const PLATE_W: f32 = 23.;
/// Rough height of a two-line name plate, in percent of the map (it depends on the window; at
/// 1440 x 960 a plate is about 50 px of a map about 700 px tall).
const PLATE_H: f32 = 7.;
/// Space between a node's icon and a plate beside it, in percent of the map.
const PLATE_GAP: f32 = 1.;

/// Half the side (in map pixels) of what is drawn at a district node.
fn node_icon_half_from(has_building: bool, has_district: bool, layout: &crate::art::Layout) -> f32 {
    if has_building && has_district {
        layout.node_icon as f32 / 2.
    } else if has_district {
        DISTRICT_ICON as f32 / 2.
    } else {
        51.
    }
}

/// Top-left corners (in percent of the map) for every district's name plate, computed once per
/// screen rebuild. Without `plates_side` or any `plates` override, every entry is [`position`].
pub fn plates(content: &Content) -> std::collections::HashMap<String, Vec2> {
    let layout = crate::art::layout();
    if !layout.plates_side && layout.plates.is_empty() {
        return content
            .location_order
            .iter()
            .map(|id| (id.clone(), position(id, content)))
            .collect();
    }
    let ids: Vec<&String> = content.location_order.iter().collect();
    let sites: Vec<PlateSite> = ids
        .iter()
        .map(|id| {
            let has_building = crate::art::has(&crate::art::building(id));
            let has_district = crate::art::has(&crate::art::district(id));
            let icon = node_icon_half_from(has_building, has_district, &layout);
            PlateSite {
                node: destination(id, content),
                below: position(id, content),
                icon: Vec2::splat(icon) * 100. / Vec2::new(W as f32, H as f32),
                spec: layout.plates.get(id.as_str()).copied(),
            }
        })
        .collect();
    let placed = place_plates(&sites, layout.plates_side);
    ids.into_iter().cloned().zip(placed).collect()
}

/// Where a district's name plate goes: its top-left corner, in percent of the map.
/// Without `plates_side` or a `plates` entry in `layout.json` this is [`position`], unchanged.
#[cfg(test)]
pub fn plate(id: &str, content: &Content) -> Vec2 {
    let layout = crate::art::layout();
    if !layout.plates_side && !layout.plates.contains_key(id) {
        return position(id, content);
    }
    plates(content)
        .get(id)
        .copied()
        .unwrap_or_else(|| position(id, content))
}

/// One district for plate placement (percent of the map): its node, its default (below) plate
/// corner, half the size of its icon, and its `plates` entry.
struct PlateSite {
    node: Vec2,
    below: Vec2,
    icon: Vec2,
    spec: Option<crate::art::Plate>,
}

/// Do two boxes `(min, max)` overlap?
fn overlap(a: (Vec2, Vec2), b: (Vec2, Vec2)) -> bool {
    a.0.x < b.1.x && b.0.x < a.1.x && a.0.y < b.1.y && b.0.y < a.1.y
}

/// Top-left corners of every district's plate. Plates with a `plates` entry (or all of them,
/// without `plates_side`) go where [`plate_at`] puts them. The others, in location order, take the
/// first of these places that is inside the map and covers no node icon and no plate placed
/// before: beside the icon towards the nearer map edge, beside it on the other side, below it
/// (the old place), above it. When none is free, the nearer side, kept inside the map.
fn place_plates(sites: &[PlateSite], side: bool) -> Vec<Vec2> {
    let rect = |p: Vec2| (p, p + Vec2::new(PLATE_W, PLATE_H));
    let icons: Vec<_> = sites
        .iter()
        .map(|s| (s.node - s.icon, s.node + s.icon))
        .collect();
    let mut placed: Vec<Option<Vec2>> = sites
        .iter()
        .map(|s| {
            (!side || s.spec.is_some()).then(|| plate_at(s.node, s.below, s.icon.x, side, s.spec))
        })
        .collect();
    for (k, s) in sites.iter().enumerate() {
        if placed[k].is_some() {
            continue;
        }
        let reach = s.icon.x + PLATE_GAP;
        let middle = s.node.y - PLATE_H / 2.;
        let left = Vec2::new(s.node.x - reach - PLATE_W, middle);
        let right = Vec2::new(s.node.x + reach, middle);
        let (near, far) = if s.node.x < 50. {
            (left, right)
        } else {
            (right, left)
        };
        let above = Vec2::new(s.below.x, s.node.y - s.icon.y - PLATE_GAP - PLATE_H);
        let free = |p: Vec2| {
            let r = rect(p);
            let inside = r.0.x >= 0. && r.0.y >= 0. && r.1.x <= 100. && r.1.y <= 100.;
            inside
                && !icons.iter().any(|i| overlap(r, *i))
                && !placed.iter().flatten().any(|q| overlap(r, rect(*q)))
        };
        placed[k] = Some(
            [near, far, s.below, above]
                .into_iter()
                .find(|p| free(*p))
                .unwrap_or_else(|| plate_at(s.node, s.below, s.icon.x, true, None)),
        );
    }
    placed.into_iter().map(|p| p.unwrap_or_default()).collect()
}

/// The plate's top-left corner for a node at `node` whose plate would by default sit at `below`
/// (top-left), next to an icon `icon_half` wide on each side (all in percent of the map).
/// Beside: the plate is centred on the node's height, `PLATE_GAP` clear of the icon, on the side
/// of the nearer map edge, or the other side when it fits only there. A `plates` entry replaces
/// the anchor offset or the alignment. Plates that moved are kept inside the map.
fn plate_at(
    node: Vec2,
    below: Vec2,
    icon_half: f32,
    side: bool,
    spec: Option<crate::art::Plate>,
) -> Vec2 {
    use crate::art::Align;
    if !side && spec.is_none() {
        return below;
    }
    let (offset, align) = if side {
        let reach = icon_half + PLATE_GAP;
        let fits_left = node.x - reach - PLATE_W >= 0.;
        let fits_right = node.x + reach + PLATE_W <= 100.;
        let left = if node.x < 50. {
            fits_left || !fits_right
        } else {
            fits_left && !fits_right
        };
        if left {
            (Vec2::new(-reach, -PLATE_H / 2.), Align::Right)
        } else {
            (Vec2::new(reach, -PLATE_H / 2.), Align::Left)
        }
    } else {
        (below - node, Align::Left)
    };
    let spec = spec.unwrap_or_default();
    let anchor = node + Vec2::new(spec.dx.unwrap_or(offset.x), spec.dy.unwrap_or(offset.y));
    let x = match spec.align.unwrap_or(align) {
        Align::Left => anchor.x,
        Align::Right => anchor.x - PLATE_W,
        Align::Center => anchor.x - PLATE_W / 2.,
    };
    let clamped_x = x.clamp(0., 100. - PLATE_W);
    let clamped_y = anchor.y.clamp(0., 100. - PLATE_H);
    Vec2::new(clamped_x, clamped_y)
}

/// Points along a polyline, `step` pixels apart (the corners included).
fn resample(points: &[Vec2], step: f32) -> Vec<Vec2> {
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let length = pair[0].distance(pair[1]);
        let n = (length / step).ceil().max(1.) as usize;
        for k in 0..n {
            out.push(pair[0].lerp(pair[1], k as f32 / n as f32));
        }
    }
    if let Some(last) = points.last() {
        out.push(*last);
    }
    out
}

/// A cubic Bezier as a polyline.
fn curve_points(p: [Vec2; 4]) -> Vec<Vec2> {
    (0..=48)
        .map(|i| {
            let t = i as f32 / 48.;
            let u = 1. - t;
            p[0] * (u * u * u)
                + p[1] * (3. * u * u * t)
                + p[2] * (3. * u * t * t)
                + p[3] * (t * t * t)
        })
        .collect()
}

/// The two ground axes of the isometric projection, as unit screen directions (2:1 slopes), and
/// their opposites. Roads leave and arrive along these so they read as lying on the grid.
fn ground_axes() -> [Vec2; 4] {
    let u = Vec2::new(2., 1.).normalize();
    let v = Vec2::new(-2., 1.).normalize();
    [u, -u, v, -v]
}

/// A road between two points as a cubic Bezier whose end tangents are ground axes: the two axes
/// nearest the chord are used, one to leave and the other to arrive; the sign of `bend` picks which
/// way round, so neighbouring roads can swing opposite ways.
pub fn road_curve(from: Vec2, to: Vec2, bend: f32, handle: f32) -> [Vec2; 4] {
    let chord = to - from;
    let length = chord.length();
    if length == 0. {
        return [from; 4];
    }
    if length < 1. {
        return [from, from.lerp(to, 1. / 3.), from.lerp(to, 2. / 3.), to];
    }
    let dir = chord / length;
    let mut axes = ground_axes();
    axes.sort_by(|a, b| b.dot(dir).total_cmp(&a.dot(dir)));
    let (start, end) = if bend >= 0. {
        (axes[0], axes[1])
    } else {
        (axes[1], axes[0])
    };
    let h = length * handle;
    [from, from + start * h, to - end * h, to]
}

/// The roads between districts: `(a, b, bend)`. The sign of `bend` picks which way a road swings.
const ROADS: [(&str, &str, f32); 16] = [
    ("university", "home", 40.),
    ("home", "boutique", -40.),
    ("boutique", "diner", 50.),
    ("diner", "gym", -30.),
    ("gym", "detritus", -40.),
    ("detritus", "university", 30.),
    ("university", "solar", -25.),
    ("solar", "checkpoint", -20.),
    ("checkpoint", "security", -30.),
    ("security", "boutique", 20.),
    ("detritus", "home", -20.),
    ("checkpoint", "home", 10.),
    ("rift", "home", 0.),
    ("rift", "gym", 20.),
    ("rift", "diner", -20.),
    ("security", "solar", 30.),
];

/// The flat (non-grid) road between two points: the quadratic curve `Canvas::path` strokes.
fn flat_curve_points(from: Vec2, to: Vec2, bend: f32) -> Vec<Vec2> {
    let control = (from + to) * 0.5 + Vec2::new(bend, bend * 0.4);
    (0..=80)
        .map(|i| {
            let t = i as f32 / 80.;
            from * (1. - t).powi(2) + control * 2. * t * (1. - t) + to * t * t
        })
        .collect()
}

/// Orient a route polyline from `at_a` to `at_b` and connect any open ends to those nodes so
/// drawing and travel share the exact same path.
fn normalize_route(mut line: Vec<Vec2>, at_a: Vec2, at_b: Vec2) -> Vec<Vec2> {
    if let (Some(&first), Some(&last)) = (line.first(), line.last())
        && first.distance(at_b) + last.distance(at_a) < first.distance(at_a) + last.distance(at_b)
    {
        line.reverse();
    }
    if line.first().is_none_or(|p| p.distance(at_a) > 1e-3) {
        line.insert(0, at_a);
    } else if let Some(first) = line.first_mut() {
        *first = at_a;
    }
    if line.last().is_none_or(|p| p.distance(at_b) > 1e-3) {
        line.push(at_b);
    } else if let Some(last) = line.last_mut() {
        *last = at_b;
    }
    line
}

/// Every road of the current content as drawn on the map: `(a, b, polyline in map pixels)`,
/// running from `a` to `b`. With `roads.grid` a road is its `routes` entry or the ground curve;
/// otherwise the flat curve. The map drawing and the travelling cells both use this, so a cell
/// follows exactly the road that is painted.
fn road_lines(
    c: &Content,
    style: &crate::art::Roads,
    point: impl Fn(&str) -> Vec2,
) -> Vec<(&'static str, &'static str, Vec<Vec2>)> {
    ROADS
        .iter()
        .filter(|(a, b, _)| c.locations.contains_key(*a) && c.locations.contains_key(*b))
        .map(|&(a, b, bend)| {
            let (at_a, at_b) = (point(a), point(b));
            let line = if !style.grid {
                flat_curve_points(at_a, at_b, bend)
            } else {
                match style.routes.get(&format!("{a}|{b}")) {
                    Some(route) if route.len() >= 2 => {
                        let raw = route.iter().map(|p| Vec2::new(p[0], p[1])).collect();
                        normalize_route(raw, at_a, at_b)
                    }
                    _ => curve_points(road_curve(at_a, at_b, bend, style.handle)),
                }
            };
            (a, b, line)
        })
        .collect()
}

/// Map pixels per percent of the map, on each axis.
fn map_scale() -> Vec2 {
    Vec2::new(W as f32, H as f32) / 100.
}

/// Length of a polyline.
fn polyline_length(points: &[Vec2]) -> f32 {
    points.windows(2).map(|p| p[0].distance(p[1])).sum()
}

/// The road graph the travelling cells follow, in percent of the map (the markers' units).
pub struct RoadNetwork {
    /// Node id and position.
    nodes: Vec<(String, Vec2)>,
    /// `(from node, to node, polyline from the first to the second, length)`.
    edges: Vec<(usize, usize, Vec<Vec2>, f32)>,
}

impl RoadNetwork {
    /// The roads of the current content and layout, converted from map pixels to percent.
    pub fn of(c: &Content) -> Self {
        Self::from_layout(c, &crate::art::layout())
    }

    pub fn from_layout(c: &Content, layout: &crate::art::Layout) -> Self {
        let scale = map_scale();
        let node_at = |id: &str| {
            layout
                .nodes
                .get(id)
                .map(|n| Vec2::new(n[0], n[1]))
                .unwrap_or_else(|| default_destination(id, c))
        };
        let lines = road_lines(c, &layout.roads, |id| node_at(id) * scale);
        let mut ids: Vec<&str> = Vec::new();
        for (a, b, _) in &lines {
            for id in [*a, *b] {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        let nodes = ids.iter().map(|id| (id.to_string(), node_at(id))).collect();
        let roads = lines
            .into_iter()
            .map(|(a, b, line)| {
                (
                    a.to_string(),
                    b.to_string(),
                    line.into_iter().map(|p| p / scale).collect(),
                )
            })
            .collect();
        Self::from_parts(nodes, roads)
    }

    /// A network from node positions and roads (polylines from the first node to the second).
    /// A polyline that does not quite start or end on its nodes is joined to them.
    pub fn from_parts(nodes: Vec<(String, Vec2)>, roads: Vec<(String, String, Vec<Vec2>)>) -> Self {
        let index = |id: &str| nodes.iter().position(|(n, _)| n == id);
        let mut edges = Vec::new();
        for (a, b, line) in roads {
            let (Some(i), Some(j)) = (index(&a), index(&b)) else {
                continue;
            };
            let line = normalize_route(line, nodes[i].1, nodes[j].1);
            let length = polyline_length(&line);
            edges.push((i, j, line, length));
        }
        Self { nodes, edges }
    }

    /// The way from `from` (anywhere, usually on a road or a node) to the node `to` along the
    /// roads, shortest by length: first onto the nearest road, then road by road. It starts at
    /// `from` and ends exactly on the node. `None` when `to` is not a node or cannot be reached.
    pub fn route(&self, from: Vec2, to: &str) -> Option<Vec<Vec2>> {
        let goal = self.nodes.iter().position(|(id, _)| id == to)?;
        let goal_at = self.nodes[goal].1;
        // Where the trip joins the network: the nearest point on any road.
        let (edge, segment, t, _) = self
            .edges
            .iter()
            .enumerate()
            .flat_map(|(e, (_, _, line, _))| {
                line.windows(2).enumerate().map(move |(s, p)| {
                    let d = p[1] - p[0];
                    let t = if d.length_squared() > 0. {
                        ((from - p[0]).dot(d) / d.length_squared()).clamp(0., 1.)
                    } else {
                        0.
                    };
                    (e, s, t, from.distance(p[0] + d * t))
                })
            })
            .min_by(|x, y| x.3.total_cmp(&y.3))?;
        let (a, b, line, _) = &self.edges[edge];
        let entry = line[segment].lerp(line[segment + 1], t);
        // The two ways off the entry road: back to `a`, or on to `b`.
        let mut to_a: Vec<Vec2> = line[..=segment].iter().rev().copied().collect();
        to_a.insert(0, entry);
        let mut to_b: Vec<Vec2> = line[segment + 1..].to_vec();
        to_b.insert(0, entry);
        // Dijkstra over the nodes, starting from both ends of the entry road.
        let n = self.nodes.len();
        let mut dist = vec![f32::INFINITY; n];
        let mut via: Vec<Option<(usize, bool)>> = vec![None; n];
        let mut done = vec![false; n];
        dist[*a] = polyline_length(&to_a);
        dist[*b] = dist[*b].min(polyline_length(&to_b));
        while let Some(u) = (0..n)
            .filter(|&i| !done[i] && dist[i].is_finite())
            .min_by(|&x, &y| dist[x].total_cmp(&dist[y]))
        {
            done[u] = true;
            if u == goal {
                break;
            }
            for (e, (i, j, _, length)) in self.edges.iter().enumerate() {
                let (v, forward) = if *i == u {
                    (*j, true)
                } else if *j == u {
                    (*i, false)
                } else {
                    continue;
                };
                if dist[u] + length < dist[v] {
                    dist[v] = dist[u] + length;
                    via[v] = Some((e, forward));
                }
            }
        }
        if !dist[goal].is_finite() {
            return None;
        }
        // Walk back from the goal to whichever end of the entry road the trip left from.
        let mut legs = Vec::new();
        let mut at = goal;
        while let Some((e, forward)) = via[at] {
            legs.push((e, forward));
            let (i, j, _, _) = &self.edges[e];
            at = if forward { *i } else { *j };
        }
        let mut path = vec![from];
        path.extend(if at == *a { to_a } else { to_b });
        for (e, forward) in legs.into_iter().rev() {
            let line = &self.edges[e].2;
            if forward {
                path.extend(line.iter().skip(1));
            } else {
                path.extend(line.iter().rev().skip(1));
            }
        }
        path.dedup();
        *path.last_mut()? = goal_at;
        Some(path)
    }
}

/// `#rrggbb`, or `#rgb` as CSS reads it (`#abc` is `#aabbcc`); anything else is the default
/// colour, never a shifted or truncated value.
fn pigment(hex: &str) -> Rgba {
    const DEFAULT: Rgba = [0x73, 0xd5, 0xb4, 255];
    let digits: Option<Vec<u8>> = hex
        .strip_prefix('#')
        .unwrap_or(hex)
        .chars()
        .map(|c| c.to_digit(16).map(|d| d as u8))
        .collect();
    match digits.as_deref() {
        Some(&[r1, r0, g1, g0, b1, b0]) => [r1 * 16 + r0, g1 * 16 + g0, b1 * 16 + b0, 255],
        Some(&[r, g, b]) => [r * 17, g * 17, b * 17, 255],
        _ => DEFAULT,
    }
}

fn clip_segment(a: Vec2, b: Vec2, min: Vec2, max: Vec2) -> Option<(Vec2, Vec2)> {
    let d = b - a;
    let mut t0 = 0.0f32;
    let mut t1 = 1.0f32;
    for (p, q) in [
        (-d.x, a.x - min.x),
        (d.x, max.x - a.x),
        (-d.y, a.y - min.y),
        (d.y, max.y - a.y),
    ] {
        if p.abs() < 1e-9 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return None;
                }
                t1 = t1.min(r);
            }
        }
    }
    Some((a + d * t0, a + d * t1))
}

struct Canvas(Vec<u8>);
impl Canvas {
    fn pixel(&mut self, x: i32, y: i32, c: Rgba, coverage: f32) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
            return;
        }
        let k = (y as usize * W + x as usize) * 4;
        let a = coverage.clamp(0., 1.) * c[3] as f32 / 255.;
        for (i, channel) in c.iter().take(3).enumerate() {
            self.0[k + i] = (self.0[k + i] as f32 * (1. - a) + *channel as f32 * a) as u8;
        }
        self.0[k + 3] = 255;
    }
    fn ellipse(&mut self, at: Vec2, radius: Vec2, color: Rgba, ring: bool) {
        if radius.x <= 0. || radius.y <= 0. {
            return;
        }
        let y0 = (at.y - radius.y - 2.).floor().max(0.) as i32;
        let y1 = (at.y + radius.y + 2.).ceil().min(H as f32 - 1.) as i32;
        let x0 = (at.x - radius.x - 2.).floor().max(0.) as i32;
        let x1 = (at.x + radius.x + 2.).ceil().min(W as f32 - 1.) as i32;
        if x0 > x1 || y0 > y1 {
            return;
        }
        let edge = radius.min_element();
        // Fully opaque interiors have no blending dependency on previous stamps.
        // Leave a small margin at both boundaries for the exact antialiasing rule.
        let solid = !ring && color[3] == 255 && edge >= 3.;
        let inner = 1. - 0.51 / edge;
        let outer = 1. + 0.51 / edge;
        for y in y0..=y1 {
            let dy = (y as f32 - at.y) / radius.y;
            let mut left = x0;
            let mut right = x1;
            let mut start = x0;
            let mut end = x0;
            if solid {
                if dy.abs() >= outer {
                    continue;
                }
                let extent = (outer * outer - dy * dy).sqrt() * radius.x;
                left = left.max((at.x - extent).floor() as i32);
                right = right.min((at.x + extent).ceil() as i32);
                if left > right {
                    continue;
                }
                let span = (inner * inner - dy * dy).max(0.).sqrt() * radius.x;
                start = ((at.x - span).ceil() as i32).clamp(left, right + 1);
                end = ((at.x + span).floor() as i32).clamp(start, right + 1);
                if start < end {
                    let row = y as usize * W;
                    let strip = &mut self.0[(row + start as usize) * 4..(row + end as usize) * 4];
                    strip.as_chunks_mut::<4>().0.fill(color);
                }
            }
            for x in (left..start).chain(end..=right) {
                let dx = (x as f32 - at.x) / radius.x;
                let distance = (dx * dx + dy * dy).sqrt();
                let alpha = if ring {
                    (2. - (distance - 1.).abs() * edge).clamp(0., 1.)
                } else {
                    ((1. - distance) * edge + 0.5).clamp(0., 1.)
                };
                if alpha > 0. {
                    self.pixel(x, y, color, alpha);
                }
            }
        }
    }
    fn line(&mut self, from: Vec2, to: Vec2, width: f32, color: Rgba) {
        let Some((from, to)) = clip_segment(
            from,
            to,
            Vec2::splat(-width - 3.),
            Vec2::new(W as f32 + width + 3., H as f32 + width + 3.),
        ) else {
            return;
        };
        let length = from.distance(to).ceil().max(1.) as usize;
        for i in 0..=length {
            self.ellipse(
                from.lerp(to, i as f32 / length as f32),
                Vec2::splat(width),
                color,
                false,
            );
        }
    }
    fn path(&mut self, from: Vec2, to: Vec2, bend: f32, width: f32, color: Rgba) {
        let control = (from + to) * 0.5 + Vec2::new(bend, bend * 0.4);
        let mut last = from;
        for i in 1..=80 {
            let t = i as f32 / 80.;
            let point = from * (1. - t).powi(2) + control * 2. * t * (1. - t) + to * t * t;
            self.line(last, point, width, color);
            last = point;
        }
    }
    /// Roads lying on the isometric ground. A ground circle is a 2:1 ellipse on screen, so
    /// stamping one along each polyline gives a ribbon that foreshortens like a real road. Kerbs,
    /// then surface, then centre dashes, each for all roads at once so junctions merge cleanly.
    fn ground_roads(&mut self, roads: &[Vec<Vec2>], half: f32) {
        const MAX_PASS_PIXEL_OPS: f32 = 12_000_000.;
        const MAX_DASH_STAMPS: f32 = 16_000.;
        let half = half.clamp(0.0, 64.0);
        for (r, color) in [(half + 1.8, [64, 150, 140, 255]), (half, [20, 42, 50, 255])] {
            if r <= 0.0 {
                continue;
            }
            let min = Vec2::new(-r - 2., -r * 0.5 - 2.);
            let max = Vec2::new(W as f32 + r + 2., H as f32 + r * 0.5 + 2.);
            let mut clipped = Vec::new();
            let mut visible_len = 0.0f32;
            for road in roads {
                for pair in road.windows(2) {
                    if let Some((a, b)) = clip_segment(pair[0], pair[1], min, max)
                        && a.distance(b) >= 0.05
                    {
                        visible_len += a.distance(b);
                        clipped.push((a, b));
                    }
                }
            }
            let box_area = (2. * r + 5.) * (r + 5.);
            let max_stamps = (MAX_PASS_PIXEL_OPS / box_area).max(1.) as usize;
            let step = (r * 0.12)
                .max(1.2)
                .max(visible_len * box_area / MAX_PASS_PIXEL_OPS);
            let mut stamps = 0usize;
            'pass: for (a, b) in clipped {
                for p in resample(&[a, b], step) {
                    if stamps >= max_stamps {
                        break 'pass;
                    }
                    self.ellipse(p, Vec2::new(r, r * 0.5), color, false);
                    stamps += 1;
                }
            }
        }
        let dash_min = Vec2::splat(-4.);
        let dash_max = Vec2::new(W as f32 + 4., H as f32 + 4.);
        let dash_len: f32 = roads
            .iter()
            .flat_map(|road| road.windows(2))
            .filter_map(|pair| clip_segment(pair[0], pair[1], dash_min, dash_max))
            .map(|(a, b)| a.distance(b))
            .sum();
        let dash_step = (dash_len / MAX_DASH_STAMPS).max(1.2);
        let mut dash_stamps = 0usize;
        'dashes: for road in roads {
            let mut walked = 0.0f32;
            for pair in road.windows(2) {
                let seg_len = pair[0].distance(pair[1]);
                if let Some((a, b)) = clip_segment(pair[0], pair[1], dash_min, dash_max)
                    && seg_len >= 0.05
                {
                    let start_walked = walked + pair[0].distance(a);
                    let pts = resample(&[a, b], dash_step);
                    let mut seg_walked = start_walked;
                    let mut prev = a;
                    for q in pts.into_iter().skip(1) {
                        seg_walked += prev.distance(q);
                        prev = q;
                        if (seg_walked / 10.) as i32 % 2 == 0 {
                            if dash_stamps >= MAX_DASH_STAMPS as usize {
                                break 'dashes;
                            }
                            self.ellipse(q, Vec2::new(1.6, 0.8), [150, 205, 195, 210], false);
                            dash_stamps += 1;
                        }
                    }
                }
                walked += seg_len;
            }
        }
    }
    fn icon(&mut self, id: &str, at: Vec2, color: Rgba) {
        let dark = [color[0] / 4, color[1] / 4, color[2] / 4, 255];
        let bright = [
            color[0].saturating_add(30),
            color[1].saturating_add(30),
            color[2].saturating_add(30),
            255,
        ];
        let p = |x, y| at + Vec2::new(x, y);
        match id {
            "university" | "checkpoint" => {
                self.path(p(-35., -5.), p(35., -5.), -30., 2., color);
                for x in [-25., -12., 0., 12., 25.] {
                    self.line(p(x, -4.), p(x, 25.), 3., color);
                }
                self.line(p(-37., 27.), p(37., 27.), 3., bright);
                self.ellipse(p(0., -16.), Vec2::splat(5.), bright, false);
            }
            "solar" => {
                self.ellipse(p(0., -14.), Vec2::splat(13.), bright, false);
                for i in 0..8 {
                    let v = Vec2::from_angle(i as f32 * std::f32::consts::TAU / 8.);
                    self.line(p(0., -14.) + v * 18., p(0., -14.) + v * 25., 1.5, color);
                }
                for x in [-24., 0., 24.] {
                    self.line(p(x - 6., 15.), p(x + 6., 30.), 7., color);
                    self.line(p(x - 4., 15.), p(x + 7., 26.), 1., dark);
                }
            }
            "detritus" => {
                for (x, y) in [(-24., 8.), (0., -3.), (24., 13.)] {
                    self.line(p(x, y), p(x, 28.), 9., color);
                    self.ellipse(p(x, y), Vec2::new(9., 4.), bright, false);
                }
                for (x, y) in [(-16., -14.), (7., -25.), (24., -8.)] {
                    self.ellipse(p(x, y), Vec2::splat(3.), bright, true);
                }
            }
            "security" => {
                self.ellipse(at, Vec2::new(29., 33.), dark, false);
                self.path(p(-27., -24.), p(0., 33.), -18., 2., color);
                self.path(p(27., -24.), p(0., 33.), 18., 2., color);
                self.line(p(-27., -24.), p(0., -32.), 2., color);
                self.line(p(0., -32.), p(27., -24.), 2., color);
                self.line(p(-13., 0.), p(-2., 11.), 3., bright);
                self.line(p(-2., 11.), p(17., -13.), 3., bright);
            }
            "boutique" => {
                for i in 0..5 {
                    self.path(
                        p(-30., -20. + i as f32 * 10.),
                        p(30., -20. + i as f32 * 10.),
                        -13.,
                        3.,
                        color,
                    );
                }
                self.ellipse(p(30., -30.), Vec2::splat(4.), bright, false);
                self.ellipse(p(-29., -28.), Vec2::splat(3.), bright, false);
            }
            "diner" => {
                self.ellipse(p(0., 10.), Vec2::new(34., 19.), color, false);
                self.ellipse(p(0., 0.), Vec2::new(34., 9.), dark, false);
                for (x, y) in [(-16., -6.), (2., -11.), (17., -5.)] {
                    self.ellipse(p(x, y), Vec2::splat(6.), bright, false);
                }
                self.line(p(-24., 31.), p(24., 31.), 2., bright);
            }
            "gym" => {
                self.ellipse(at, Vec2::splat(29.), color, true);
                self.ellipse(at, Vec2::splat(21.), dark, true);
                self.line(p(-26., 0.), p(26., 0.), 3., bright);
                for x in [-24., 24.] {
                    self.line(p(x, -10.), p(x, 10.), 5., color);
                }
            }
            "rift" => {
                for i in 0..3 {
                    self.ellipse(
                        at,
                        Vec2::new(12. + i as f32 * 10., 29. - i as f32 * 4.),
                        [color[0], color[1], color[2], 170],
                        true,
                    );
                }
                self.line(p(0., -35.), p(0., 35.), 1., bright);
            }
            _ => {
                self.ellipse(at, Vec2::new(36., 28.), dark, false);
                self.ellipse(at, Vec2::new(36., 28.), color, true);
                self.ellipse(p(-4., 0.), Vec2::splat(12.), bright, false);
                self.ellipse(p(-4., 0.), Vec2::splat(6.), dark, false);
                for (x, y) in [(-23., -7.), (18., 11.), (17., -13.)] {
                    self.ellipse(p(x, y), Vec2::new(6., 3.), color, false);
                }
            }
        }
    }
}

#[derive(Resource, Default)]
pub struct Artwork {
    key: String,
    handle: Option<Handle<Image>>,
}
impl Artwork {
    pub fn get(&mut self, c: &Content, images: &mut Assets<Image>) -> Handle<Image> {
        // Includes custom UMS geometry and colours; save/load may replace content.
        let key = c
            .location_order
            .iter()
            .map(|id| {
                let l = &c.locations[id];
                format!("{id}:{}:{}:{};", l.x, l.y, l.color)
            })
            .collect::<String>()
            // Painted art added, changed or removed while the game runs.
            + &format!("art{}", crate::art::generation());
        if self.key == key
            && let Some(handle) = &self.handle
        {
            return handle.clone();
        }
        let mut canvas = Canvas(vec![0; W * H * 4]);
        // A painted backdrop (`assets/art/city/backdrop.png`) replaces the
        // code-drawn water; roads and district markers are still drawn on top,
        // so it should be empty ground with no buildings of its own.
        let backdrop = crate::art::get(crate::art::BACKDROP);
        if let Some(picture) = &backdrop {
            let fill = picture.cover(W, H);
            for (to, from) in canvas.0.chunks_exact_mut(4).zip(fill.rgba.chunks_exact(4)) {
                to.copy_from_slice(&[from[0], from[1], from[2], 255]);
            }
        }
        for y in 0..H {
            if backdrop.is_some() {
                break;
            }
            for x in 0..W {
                let wave = ((x as f32 * 0.013).sin() * (y as f32 * 0.008).cos() + 1.) * 2.;
                let glow = (1.
                    - ((x as f32 / W as f32 - 0.48).powi(2) + (y as f32 / H as f32 - 0.4).powi(2))
                        * 2.)
                    .max(0.);
                let k = (y * W + x) * 4;
                canvas.0[k..k + 4].copy_from_slice(&[
                    (7. + glow * 5.) as u8,
                    (20. + glow * 18. + wave) as u8,
                    (28. + glow * 18. + wave) as u8,
                    255,
                ]);
            }
        }
        // Fixed-seed particulate field; no random work per frame.
        for i in 0..130 {
            if backdrop.is_some() {
                break;
            }
            let p = Vec2::new(((i * 317 + 71) % W) as f32, ((i * 197 + 43) % H) as f32);
            canvas.ellipse(
                p,
                Vec2::splat(1. + (i % 4) as f32),
                [83, 173, 155, 35],
                i % 3 == 0,
            );
        }
        let point = |id: &str| destination(id, c) * Vec2::new(W as f32, H as f32) / 100.;
        // Scenery: painted buildings (`assets/art/buildings/<id>.png`) sit on the map BEHIND the
        // roads, each at its own size (`layout.json` or the built-in defaults), so the city has a
        // skyline while the graph on top stays one consistent size.
        let layout = crate::art::layout();
        let road_style = &layout.roads;
        let draw_roads = |canvas: &mut Canvas| {
            if road_style.grid {
                let lines: Vec<Vec<Vec2>> = road_lines(c, road_style, point)
                    .into_iter()
                    .map(|(_, _, line)| line)
                    .collect();
                canvas.ground_roads(&lines, road_style.width);
            } else {
                let links = ROADS.iter().filter(|(a, b, _)| {
                    c.locations.contains_key(*a) && c.locations.contains_key(*b)
                });
                for (a, b, bend) in links {
                    canvas.path(point(a), point(b), *bend, 5., [28, 68, 70, 255]);
                    canvas.path(point(a), point(b), *bend, 1.1, [57, 111, 106, 255]);
                }
            }
        };
        if road_style.under {
            draw_roads(&mut canvas);
        }
        let mut scenery = Vec::new();
        for (order, id) in c.location_order.iter().enumerate() {
            if crate::art::has(&crate::art::building(id)) {
                scenery.push((layout.building(id), order, id.as_str(), point(id)));
            }
        }
        // back to front: `z` first (an isometric city sorts by ground depth), then the location order
        scenery.sort_by_key(|(spec, order, _, _)| (spec.z, *order));
        let mut drawn_buildings = std::collections::HashSet::new();
        for (spec, _, id, node) in &scenery {
            let Some(picture) = crate::art::get(&crate::art::building(id)) else {
                continue;
            };
            drawn_buildings.insert(*id);
            let w = spec.w as usize;
            let at = match (spec.x, spec.y) {
                (Some(x), Some(y)) => Vec2::new(x, y),
                _ => *node + Vec2::new(spec.dx, spec.dy),
            };
            picture.blit_square(
                &mut canvas.0,
                W,
                H,
                w,
                (at.x - spec.ax * w as f32) as i32,
                (at.y - spec.ay * w as f32) as i32,
                1.0,
            );
        }
        if !road_style.under {
            draw_roads(&mut canvas);
        }
        for id in &c.location_order {
            let p = point(id);
            let color = pigment(&c.locations[id].color);
            canvas.ellipse(
                p,
                Vec2::new(68., 48.),
                [color[0], color[1], color[2], 15],
                false,
            );
            // A painted district (`assets/art/districts/<id>.png`). With a painted building behind
            // it, it is a small node icon on a dark plate; on its own it replaces the node as before.
            if let Some(picture) = crate::art::get(&crate::art::district(id)) {
                if drawn_buildings.contains(id.as_str()) {
                    let size = layout.node_icon as usize;
                    let half = (size / 2) as i32;
                    // A dark plate under the icon (painted node icons carry their own ring).
                    let r = Vec2::splat(size as f32 / 2. + 3.);
                    let alpha = (layout.plate_opacity.clamp(0., 1.) * 255.) as u8;
                    canvas.ellipse(p, r, [10, 24, 30, alpha], false);
                    picture.blit_square(
                        &mut canvas.0,
                        W,
                        H,
                        size,
                        p.x as i32 - half,
                        p.y as i32 - half,
                        layout.icon_opacity,
                    );
                } else {
                    let half = (DISTRICT_ICON / 2) as i32;
                    picture.blit_square(
                        &mut canvas.0,
                        W,
                        H,
                        DISTRICT_ICON,
                        p.x as i32 - half,
                        p.y as i32 - half - 6,
                        1.0,
                    );
                }
                continue;
            }
            canvas.ellipse(p, Vec2::new(50., 37.), [12, 32, 39, 255], false);
            canvas.ellipse(
                p,
                Vec2::new(51., 38.),
                [color[0], color[1], color[2], 80],
                true,
            );
            canvas.icon(id, p, color);
        }
        // Layout debugging (`layout.json` `debug.show`): each building's planned base and its node, drawn last.
        if layout.debug.show {
            const MAX_DEBUG_STAMPS: usize = 32_000;
            let mut debug_stamps = 0usize;
            'debug_shapes: for (shapes, color) in [
                (&layout.debug.model, [64, 220, 255, 255]),
                (&layout.debug.bases, [255, 64, 210, 255]),
            ] {
                for (id, corners) in shapes {
                    if !c.locations.contains_key(id) {
                        continue;
                    }
                    for k in 0..corners.len() {
                        if debug_stamps >= MAX_DEBUG_STAMPS {
                            break 'debug_shapes;
                        }
                        let (a, b) = (corners[k], corners[(k + 1) % corners.len()]);
                        let (pa, pb) = (Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1]));
                        debug_stamps += pa.distance(pb).ceil().max(1.) as usize;
                        canvas.line(pa, pb, 1.3, color);
                    }
                }
            }
            for id in layout.debug.bases.keys() {
                if !c.locations.contains_key(id) {
                    continue;
                }
                let p = point(id);
                let marker = [255, 230, 64, 255];
                canvas.line(p - Vec2::new(5., 0.), p + Vec2::new(5., 0.), 1.0, marker);
                canvas.line(p - Vec2::new(0., 5.), p + Vec2::new(0., 5.), 1.0, marker);
            }
        }
        let handle = images.add(Image::new(
            Extent3d {
                width: W as u32,
                height: H as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            canvas.0,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        ));
        self.key = key;
        self.handle = Some(handle.clone());
        handle
    }
}

#[derive(Component)]
pub struct CellMarker(pub usize);
#[derive(Component)]
pub struct Bubble(pub f32);
#[derive(Component)]
pub struct Landmark;

#[derive(Clone)]
struct Journey {
    current: Vec2,
    from: Vec2,
    to: Vec2,
    generation: u64,
    /// The way from `from` to `to` (both included); a straight line when there is no road.
    path: Vec<Vec2>,
    /// Distance along `path` at each of its points.
    walked: Vec<f32>,
    elapsed: f32,
    duration: f32,
}

impl Journey {
    #[cfg(test)]
    fn new(at: Vec2) -> Self {
        Self::new_at(at, 0)
    }

    fn new_at(at: Vec2, generation: u64) -> Self {
        Self {
            current: at,
            from: at,
            to: at,
            generation,
            path: vec![at, at],
            walked: vec![0., 0.],
            elapsed: 1.,
            duration: 1.,
        }
    }

    /// A straight journey (no road network).
    #[cfg(test)]
    fn advance(&mut self, target: Vec2, delta: f32) -> Vec2 {
        self.advance_by(target, delta, |_, _| None)
    }

    /// Moves the marker towards `target`. On a new target, `plan(from, target)` gives the way
    /// (it must start at `from`); `None` or a degenerate plan means a straight line.
    #[cfg(test)]
    fn advance_by(
        &mut self,
        target: Vec2,
        delta: f32,
        plan: impl FnOnce(Vec2, Vec2) -> Option<Vec<Vec2>>,
    ) -> Vec2 {
        self.advance_for(target, delta, self.generation, plan)
    }

    fn advance_for(
        &mut self,
        target: Vec2,
        delta: f32,
        generation: u64,
        plan: impl FnOnce(Vec2, Vec2) -> Option<Vec<Vec2>>,
    ) -> Vec2 {
        let art_changed_mid_trip = self.generation != generation && self.elapsed < self.duration;
        if self.to != target || art_changed_mid_trip {
            self.from = self.current;
            self.to = target;
            self.generation = generation;
            self.elapsed = 0.;
            let mut path = plan(self.from, target)
                .filter(|p| p.len() >= 2)
                .unwrap_or_else(|| vec![self.from, target]);
            // The journey starts where the marker is and ends exactly on the target.
            path[0] = self.from;
            *path.last_mut().expect("two points") = target;
            self.walked = path
                .iter()
                .scan((0., path[0]), |(sum, last), p| {
                    *sum += last.distance(*p);
                    *last = *p;
                    Some(*sum)
                })
                .collect();
            self.path = path;
            let length = *self.walked.last().expect("two points");
            // Longer ways take longer, up to a cap so a trip across town stays brisk.
            self.duration = (length / 76.).clamp(0.38, 1.35);
        } else {
            self.generation = generation;
        }
        // Presentation only. A stalled frame must not skip the whole journey;
        // authoritative travel and its ATP charge remain instantaneous.
        self.elapsed = (self.elapsed + delta.clamp(0., 0.1)).min(self.duration);
        let t = self.elapsed / self.duration;
        self.current = self.at(t * t * (3. - 2. * t));
        self.current
    }

    /// The point a fraction `s` (0..1) of the way along the path.
    fn at(&self, s: f32) -> Vec2 {
        let total = *self.walked.last().unwrap_or(&0.);
        if s >= 1. {
            return *self.path.last().unwrap_or(&self.to);
        }
        if total <= 0. {
            return self.from.lerp(self.to, s);
        }
        let goal = s * total;
        let part = self.walked.partition_point(|w| *w < goal);
        let k = part.clamp(1, self.path.len() - 1);
        let span = self.walked[k] - self.walked[k - 1];
        let f = if span > 0. {
            (goal - self.walked[k - 1]) / span
        } else {
            1.
        };
        self.path[k - 1].lerp(self.path[k], f)
    }
}

#[derive(Resource, Default)]
pub struct Motion([Option<Journey>; 2]);

pub fn animate(
    time: Res<Time>,
    s: Res<super::Session>,
    settings: Res<super::settings::Settings>,
    mut motion: ResMut<Motion>,
    mut markers: Query<(&CellMarker, &mut UiTransform), Without<Bubble>>,
    mut bubbles: Query<(&Bubble, &mut UiTransform), Without<CellMarker>>,
) {
    if s.menu {
        return;
    }
    let generation = crate::art::generation();
    for (marker, mut transform) in &mut markers {
        let location = &s.runtime.game.actors[marker.0].location;
        // Each cell keeps to its own side of the road.
        let lane_x = if marker.0 == 0 { -3.0 } else { 3.0 };
        let lane = Vec2::new(lane_x, 0.);
        let in_lane = |p: Vec2| {
            let mut p = p + lane;
            p.x = p.x.clamp(1.0, 99.0);
            p
        };
        let target = in_lane(destination(location, &s.runtime.content));
        let slot = &mut motion.0[marker.0];
        let journey = slot.get_or_insert_with(|| Journey::new_at(target, generation));
        if settings.preferences.reduced_motion
            && (journey.to != target || journey.elapsed < journey.duration)
        {
            *journey = Journey::new_at(target, generation);
        }
        // Along the drawn roads (built when the destination or road artwork changes).
        let current = journey.advance_for(target, time.delta_secs(), generation, |from, _| {
            RoadNetwork::of(&s.runtime.content)
                .route(from - lane, location)
                .map(|path| path.into_iter().map(in_lane).collect())
        });
        let position = bevy::ui::Val2::percent(current.x, current.y);
        if transform.translation != position {
            transform.translation = position;
        }
    }
    let t = if settings.preferences.reduced_motion {
        0.
    } else {
        time.elapsed_secs_wrapped()
    };
    for (bubble, mut transform) in &mut bubbles {
        transform.translation = bevy::ui::Val2::px(
            (t * 0.7 + bubble.0).sin() * 5.,
            -(t * 5. + bubble.0 * 13.).rem_euclid(95.),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roads_leave_and_arrive_along_the_ground_axes() {
        for (from, to, bend) in [
            (Vec2::new(100., 100.), Vec2::new(500., 110.), 20.),
            (Vec2::new(100., 100.), Vec2::new(500., 110.), -20.),
            (Vec2::new(300., 80.), Vec2::new(330., 600.), 5.),
        ] {
            let c = road_curve(from, to, bend, 0.36);
            assert_eq!((c[0], c[3]), (from, to));
            for tangent in [c[1] - c[0], c[3] - c[2]] {
                let slope = (tangent.y / tangent.x).abs();
                let on_grid = (slope - 0.5).abs() < 1e-3;
                assert!(on_grid, "tangent {tangent} is off the grid");
            }
        }
    }

    #[test]
    fn travel_survives_a_hitch_and_finishes_without_overshoot() {
        let start = Vec2::new(44., 34.5);
        let end = Vec2::new(14.5, 22.5);
        let mut journey = Journey::new(start);
        let first = journey.advance(end, 10.);
        assert!(first.distance(start) > 0.);
        assert!(
            first.distance(end) > 1.,
            "a stalled frame teleported the cell"
        );
        for _ in 0..120 {
            let at = journey.advance(end, 1. / 60.);
            assert!(at.x >= end.x && at.x <= start.x);
            assert!(at.y >= end.y && at.y <= start.y);
        }
        assert_eq!(journey.current, end);
    }

    #[test]
    fn new_destination_starts_at_current_visual_position() {
        let mut journey = Journey::new(Vec2::ZERO);
        let halfway = journey.advance(Vec2::splat(50.), 0.1);
        assert_eq!(journey.advance(Vec2::new(20., 80.), 0.), halfway);
        assert_eq!(journey.from, halfway);
    }

    /// Distance from `p` to the nearest point of a polyline.
    fn off_road(p: Vec2, line: &[Vec2]) -> f32 {
        line.windows(2)
            .map(|s| {
                let d = s[1] - s[0];
                let t = if d.length_squared() > 0. {
                    ((p - s[0]).dot(d) / d.length_squared()).clamp(0., 1.)
                } else {
                    0.
                };
                p.distance(s[0] + d * t)
            })
            .fold(f32::INFINITY, f32::min)
    }

    /// Three districts in an L, joined by two ground curves (map pixels converted to percent as
    /// the game does), and a far district with no road.
    fn town() -> (RoadNetwork, Vec<Vec<Vec2>>) {
        let scale = map_scale();
        let at = [
            ("a", Vec2::new(14., 20.)),
            ("b", Vec2::new(60., 24.)),
            ("c", Vec2::new(66., 70.)),
            ("lonely", Vec2::new(90., 90.)),
        ];
        let road = |x: Vec2, y: Vec2, bend| -> Vec<Vec2> {
            curve_points(road_curve(x * scale, y * scale, bend, 0.36))
                .into_iter()
                .map(|p| p / scale)
                .collect()
        };
        let roads = vec![road(at[0].1, at[1].1, 40.), road(at[1].1, at[2].1, -30.)];
        let network = RoadNetwork::from_parts(
            at.iter().map(|(id, p)| (id.to_string(), *p)).collect(),
            vec![
                ("a".into(), "b".into(), roads[0].clone()),
                ("b".into(), "c".into(), roads[1].clone()),
            ],
        );
        (network, roads)
    }

    #[test]
    fn the_cell_follows_the_roads_and_arrives_exactly() {
        let (network, roads) = town();
        let (a, c) = (Vec2::new(14., 20.), Vec2::new(66., 70.));
        // no direct road from a to c: over b, road by road
        let mut journey = Journey::new(a);
        let first_hop = journey.advance_by(c, 1. / 60., |from, _| network.route(from, "c"));
        let mut seen = vec![first_hop];
        assert_eq!(journey.path[0], a, "the journey starts where the cell was");
        assert!(seen[0].distance(a) < 1.);
        let unexpected = |_, _| panic!("planned once per destination");
        for _ in 0..400 {
            seen.push(journey.advance_by(c, 1. / 60., unexpected));
        }
        assert_eq!(*seen.last().unwrap(), c, "ends exactly on the destination");
        let mut longest_hop: f32 = 0.;
        for (k, p) in seen.iter().enumerate() {
            let corridor = roads
                .iter()
                .map(|r| off_road(*p, r))
                .fold(f32::INFINITY, f32::min);
            let on_road = corridor < 0.05;
            assert!(on_road, "frame {k}: {p} is {corridor} % off the road");
            if k > 0 {
                longest_hop = longest_hop.max(p.distance(seen[k - 1]));
            }
        }
        // the old straight line would cut the corner far from b
        let b = Vec2::new(60., 24.);
        let near_b = seen.iter().any(|p| p.distance(b) < 1.);
        assert!(near_b, "passes through b");
        assert!(longest_hop < 3., "no jumps: {longest_hop}");
        // a longer way takes longer than the straight line would have
        let straight = (a.distance(c) / 76.).clamp(0.38, 1.35);
        assert!(journey.duration > straight);
        assert!(journey.duration <= 1.35);
    }

    #[test]
    fn a_new_destination_leaves_from_where_the_cell_is_on_the_road() {
        let (network, roads) = town();
        let mut journey = Journey::new(Vec2::new(14., 20.));
        let to_c = Vec2::new(66., 70.);
        for _ in 0..20 {
            journey.advance_by(to_c, 1. / 60., |from, _| network.route(from, "c"));
        }
        let middle = journey.current;
        assert!(middle.distance(Vec2::new(14., 20.)) > 1., "under way");
        // turn back to a: start from the current visual position, stay on the roads, end on a
        let to_a = Vec2::new(14., 20.);
        let first = journey.advance_by(to_a, 0., |from, _| network.route(from, "a"));
        assert_eq!(first, middle);
        assert_eq!(journey.from, middle);
        assert_eq!(journey.path[0], middle);
        for _ in 0..400 {
            let p = journey.advance_by(Vec2::new(14., 20.), 1. / 60., |_, _| None);
            let dist = roads
                .iter()
                .map(|r| off_road(p, r))
                .fold(f32::INFINITY, f32::min);
            assert!(dist < 0.05);
        }
        assert_eq!(journey.current, Vec2::new(14., 20.));
    }

    #[test]
    fn routes_are_shortest_and_fall_back_to_a_straight_line() {
        let (network, _) = town();
        // unreachable or unknown: no route, and the journey goes straight
        assert!(network.route(Vec2::new(14., 20.), "lonely").is_none());
        assert!(network.route(Vec2::new(14., 20.), "nowhere").is_none());
        let mut journey = Journey::new(Vec2::new(14., 20.));
        let dest = Vec2::new(90., 90.);
        journey.advance_by(dest, 0.1, |from, _| network.route(from, "lonely"));
        let straight_path = vec![Vec2::new(14., 20.), Vec2::new(90., 90.)];
        assert_eq!(journey.path, straight_path);
        // with a short cut a-c added, a to c takes it instead of going round by b
        let straight = [Vec2::new(14., 20.), Vec2::new(66., 70.)];
        let shortcut = RoadNetwork::from_parts(
            network.nodes.clone(),
            network
                .edges
                .iter()
                .map(|(i, j, line, _)| {
                    (
                        network.nodes[*i].0.clone(),
                        network.nodes[*j].0.clone(),
                        line.clone(),
                    )
                })
                .chain([(
                    "c".to_string(),
                    "a".to_string(),
                    straight.iter().rev().copied().collect(),
                )])
                .collect(),
        );
        let path = shortcut.route(Vec2::new(14., 20.), "c").unwrap();
        assert!(
            (polyline_length(&path) - straight[0].distance(straight[1])).abs() < 1e-3,
            "{path:?}"
        );
        // a route that stops short of its nodes is joined to them
        let loose = RoadNetwork::from_parts(
            vec![("p".into(), Vec2::ZERO), ("q".into(), Vec2::new(10., 0.))],
            vec![(
                "p".into(),
                "q".into(),
                vec![Vec2::new(1., 0.), Vec2::new(9., 0.)],
            )],
        );
        assert_eq!(
            loose.route(Vec2::ZERO, "q").unwrap(),
            vec![
                Vec2::ZERO,
                Vec2::new(1., 0.),
                Vec2::new(9., 0.),
                Vec2::new(10., 0.),
            ]
        );
    }

    #[test]
    fn the_drawn_roads_and_the_travelled_roads_are_the_same_lines() {
        // grid style with a route for one pair: normalized endpoints connect it to its nodes,
        // and the rest are curves — using the same custom layout for both draw and travel.
        let content = Content::builtin();
        let mut layout = crate::art::Layout::default();
        layout.roads = crate::art::Roads {
            grid: true,
            routes: [(
                "university|home".to_string(),
                vec![[10., 10.], [50., 60.], [90., 10.]],
            )]
            .into(),
            ..Default::default()
        };
        let scale = map_scale();
        let node_point = |id: &str| destination(id, &content) * scale;
        let lines = road_lines(&content, &layout.roads, node_point);
        let (_, _, routed) = lines
            .iter()
            .find(|(a, b, _)| (*a, *b) == ("university", "home"))
            .unwrap();
        let at_u = destination("university", &content) * scale;
        let at_h = destination("home", &content) * scale;
        let expected = vec![
            at_u,
            Vec2::new(10., 10.),
            Vec2::new(50., 60.),
            Vec2::new(90., 10.),
            at_h,
        ];
        assert_eq!(routed, &expected);
        assert_eq!(lines.len(), ROADS.len());
        // every node of the content is reachable from home over the same layout's roads
        let network = RoadNetwork::from_layout(&content, &layout);
        let nodes = &network.nodes;
        let u_idx = nodes.iter().position(|(id, _)| id == "university").unwrap();
        let h_idx = nodes.iter().position(|(id, _)| id == "home").unwrap();
        let (_, _, edge, _) = network
            .edges
            .iter()
            .find(|(i, j, _, _)| (*i, *j) == (u_idx, h_idx))
            .unwrap();
        let edge_px: Vec<Vec2> = edge.iter().map(|p| *p * scale).collect();
        assert_eq!(edge_px.len(), routed.len());
        for (a, b) in edge_px.iter().zip(routed.iter()) {
            assert!(a.distance(*b) < 1e-3, "travelled {a} != drawn {b}");
        }
        for id in &content.location_order {
            let path = network.route(destination("home", &content), id).unwrap();
            assert_eq!(*path.last().unwrap(), destination(id, &content));
        }
    }

    #[test]
    fn fallback_node_footprint_uses_drawn_art_when_district_png_is_absent() {
        let mut layout = crate::art::Layout::default();
        layout.node_icon = 24;
        assert_eq!(node_icon_half_from(true, true, &layout), 12.);
        let district_half = node_icon_half_from(false, true, &layout);
        assert_eq!(district_half, DISTRICT_ICON as f32 / 2.);
        assert_eq!(node_icon_half_from(true, false, &layout), 51.);
        assert_eq!(node_icon_half_from(false, false, &layout), 51.);
    }

    #[test]
    fn active_journey_replans_when_road_artwork_changes() {
        let mut journey = Journey::new_at(Vec2::ZERO, 1);
        let goal = Vec2::new(10., 0.);
        let route = |from, _| Some(vec![from, Vec2::new(5., 4.), goal]);
        journey.advance_for(goal, 0.05, 1, route);
        assert!(journey.elapsed < journey.duration);
        let mid = journey.current;
        // Road artwork changes while still en route to the same destination.
        let mut replanned = false;
        let next = journey.advance_for(goal, 0.05, 2, |from, _| {
            replanned = true;
            assert_eq!(from, mid);
            Some(vec![from, Vec2::new(7., -3.), goal])
        });
        assert!(replanned, "active journey did not replan on art change");
        let moved_down = next.y < mid.y;
        assert!(moved_down, "journey stayed on old path: {mid} -> {next}");
    }

    #[test]
    fn scanline_ellipses_preserve_the_reference_pixels() {
        let mut reference = Canvas(vec![37; W * H * 4]);
        let mut fast = Canvas(reference.0.clone());
        for (at, radius, alpha, ring) in [
            (Vec2::new(70.3, 44.5), Vec2::new(65.8, 32.9), 255, false),
            (Vec2::new(-7.4, 10.), Vec2::new(19., 3.), 255, false),
            (Vec2::new(54.4, 18.), Vec2::new(4., 17.3), 255, false),
            (Vec2::new(10., 7.), Vec2::splat(5.), 255, true),
            (Vec2::new(22., 9.), Vec2::new(1.6, 0.8), 210, false),
        ] {
            let color = [64, 150, 140, alpha];
            fast.ellipse(at, radius, color, ring);
            for y in 0..84 {
                for x in 0..145 {
                    let distance = ((Vec2::new(x as f32, y as f32) - at) / radius).length();
                    let edge = radius.min_element();
                    let coverage = if ring {
                        2. - (distance - 1.).abs() * edge
                    } else {
                        (1. - distance) * edge + 0.5
                    };
                    if coverage > 0. {
                        reference.pixel(x, y, color, coverage);
                    }
                }
            }
            assert!(
                fast.0 == reference.0,
                "pixel mismatch at {at:?}, radii {radius:?}"
            );
        }
    }

    #[test]
    fn ground_roads_bounds_worst_case_work_for_wide_and_long_routes() {
        let mut canvas = Canvas(vec![0; W * H * 4]);
        let long_onscreen: Vec<Vec<Vec2>> = (0..16)
            .map(|i| {
                vec![
                    Vec2::new(0., i as f32 * 50.),
                    Vec2::new(4000., i as f32 * 50.),
                    Vec2::new(-3000., i as f32 * 50.),
                ]
            })
            .collect();
        let started = std::time::Instant::now();
        canvas.ground_roads(&long_onscreen, 64.0);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(canvas.0.chunks_exact(4).any(|p| p[3] == 255));
    }

    #[test]
    fn plates_matches_individual_plate_for_all_districts() {
        let content = Content::builtin();
        let all = plates(&content);
        assert_eq!(all.len(), content.location_order.len());
        for id in &content.location_order {
            assert_eq!(all[id], plate(id, &content));
        }
    }
    #[test]
    fn plates_stay_where_they_were_unless_the_layout_moves_them() {
        let content = Content::builtin();
        // no `plates_side`, no `plates` entry: exactly the old place, for every district
        for id in &content.location_order {
            assert_eq!(plate(id, &content), position(id, &content));
        }
        let (node, below) = (Vec2::new(40., 30.), Vec2::new(28.5, 35.5));
        assert_eq!(plate_at(node, below, 4., false, None), below);
        // an entry with only `dx` keeps the default height and alignment
        let spec = crate::art::Plate {
            dx: Some(-5.),
            ..Default::default()
        };
        assert_eq!(
            plate_at(node, below, 4., false, Some(spec)),
            Vec2::new(35., 35.5)
        );
        // `align: right` puts the plate's right edge on the anchor
        let spec = crate::art::Plate {
            dx: Some(-6.),
            dy: Some(-2.),
            align: Some(crate::art::Align::Right),
        };
        assert_eq!(
            plate_at(node, below, 4., false, Some(spec)),
            Vec2::new(40. - 6. - PLATE_W, 28.)
        );
        let spec = crate::art::Plate {
            align: Some(crate::art::Align::Center),
            dx: Some(0.),
            ..Default::default()
        };
        assert_eq!(
            plate_at(node, below, 4., false, Some(spec)).x,
            40. - PLATE_W / 2.
        );
    }

    #[test]
    fn side_plates_stand_beside_the_icon_inside_the_map() {
        let icon = 4.1; // an 84 px node icon on the 1024 px map
        // nearer the left edge, room on the left: left of the icon, centred on the node's height
        let p = plate_at(Vec2::new(40., 30.), Vec2::ZERO, icon, true, None);
        assert!(
            p.distance(Vec2::new(
                40. - icon - PLATE_GAP - PLATE_W,
                30. - PLATE_H / 2.
            )) < 1e-4,
            "{p}"
        );
        // nearer the right edge, room on the right
        let p = plate_at(Vec2::new(60., 30.), Vec2::ZERO, icon, true, None);
        assert!((p.x - (60. + icon + PLATE_GAP)).abs() < 1e-4);
        // no room on the nearer side: the other side
        let left_placed = plate_at(Vec2::new(12., 30.), Vec2::ZERO, icon, true, None);
        assert!(left_placed.x > 12. + icon);
        assert!(
            plate_at(Vec2::new(88., 30.), Vec2::ZERO, icon, true, None).x + PLATE_W < 88. - icon
        );
        // anywhere on the map: inside it, and clear of the icon whenever one side has room
        for x in (2..=98).step_by(4) {
            for y in (0..=100).step_by(5) {
                let node = Vec2::new(x as f32, y as f32);
                let p = plate_at(node, Vec2::ZERO, icon, true, None);
                assert!(
                    p.x >= 0. && p.x + PLATE_W <= 100. && p.y >= 0. && p.y + PLATE_H <= 100.,
                    "{node} -> {p}"
                );
                let room = node.x - icon - PLATE_GAP >= PLATE_W
                    || node.x + icon + PLATE_GAP + PLATE_W <= 100.;
                if room {
                    assert!(
                        p.x + PLATE_W <= node.x - icon || p.x >= node.x + icon,
                        "{node} -> {p} covers the icon"
                    );
                }
            }
        }
        // a per-node entry still wins over the side placement
        let spec = crate::art::Plate {
            dy: Some(6.),
            ..Default::default()
        };
        let custom = plate_at(Vec2::new(40., 30.), Vec2::ZERO, icon, true, Some(spec));
        assert_eq!(custom.y, 36.);
    }

    #[test]
    fn side_plates_keep_clear_of_other_icons_and_plates() {
        // the hand-placed isometric layout's nodes (percent of the map), 84 px icons
        let nodes = [
            ("home", 44.0, 34.5),
            ("university", 14.5, 22.5),
            ("solar", 37.5, 19.46),
            ("checkpoint", 60.5, 24.78),
            ("security", 84.5, 22.12),
            ("detritus", 14.5, 47.5),
            ("boutique", 84.5, 47.5),
            ("rift", 49.5, 56.5),
            ("gym", 17.5, 69.5),
            ("diner", 81.5, 69.5),
        ];
        let icon = Vec2::new(42. / 10.24, 42. / 9.);
        let site = |(id, x, y): (&str, f32, f32)| {
            let node = Vec2::new(x, y);
            let offset = if id == "home" {
                Vec2::new(6., -5.5)
            } else {
                Vec2::new(11.5, -5.5)
            };
            let below = node - offset;
            PlateSite {
                node,
                below,
                icon,
                spec: None,
            }
        };
        let sites: Vec<PlateSite> = nodes.into_iter().map(site).collect();
        let placed = place_plates(&sites, true);
        let rect = |p: Vec2| (p, p + Vec2::new(PLATE_W, PLATE_H));
        for (k, p) in placed.iter().enumerate() {
            let r = rect(*p);
            assert!(
                r.0.x >= 0. && r.0.y >= 0. && r.1.x <= 100. && r.1.y <= 100.,
                "{} outside",
                nodes[k].0
            );
            for (j, s) in sites.iter().enumerate() {
                assert!(
                    !overlap(r, (s.node - s.icon, s.node + s.icon)),
                    "{} covers {}",
                    nodes[k].0,
                    nodes[j].0
                );
                if j != k {
                    assert!(
                        !overlap(r, rect(placed[j])),
                        "{} and {} overlap",
                        nodes[k].0,
                        nodes[j].0
                    );
                }
            }
        }
        // where there is room, a plate stands beside its node, centred on its height
        let beside = placed
            .iter()
            .zip(&sites)
            .filter(|(p, s)| (p.y + PLATE_H / 2. - s.node.y).abs() < 1e-3)
            .count();
        assert!(beside >= 6, "only {beside} of 10 beside their node");
        // the nearer side is blocked by a neighbour's icon: the other side
        let pair = [site(("a", 40., 50.)), site(("b", 20., 50.))];
        let placed = place_plates(&pair, true);
        assert!(placed[0].x > 40., "{placed:?}");
        // a plate with its own entry is placed as written, and the others avoid it
        let mut pair = [site(("a", 40., 50.)), site(("b", 70., 50.))];
        pair[0].spec = Some(crate::art::Plate {
            dx: Some(6.),
            dy: Some(-3.5),
            align: Some(crate::art::Align::Left),
        });
        let placed = place_plates(&pair, true);
        assert_eq!(placed[0], Vec2::new(46., 46.5));
        assert!(!overlap(rect(placed[0]), rect(placed[1])));
        // without `plates_side` nothing moves
        let placed = place_plates(&sites, false);
        assert!(placed.iter().zip(&sites).all(|(p, s)| *p == s.below));
    }

    /// Review probe: a `routes` polyline written from `b` to `a` (layout.json does not say which
    /// way round; drawing does not care) must still be walked along the road, not zigzagged.
    #[test]
    fn a_route_written_backwards_is_walked_along_the_road() {
        let (p, q) = (Vec2::ZERO, Vec2::new(10., 0.));
        let backwards = vec![q, Vec2::new(5., 3.), p];
        let network = RoadNetwork::from_parts(
            vec![("p".into(), p), ("q".into(), q)],
            vec![("p".into(), "q".into(), backwards.clone())],
        );
        let path = network.route(p, "q").unwrap();
        let diff = (polyline_length(&path) - polyline_length(&backwards)).abs();
        assert!(diff < 1e-3, "{path:?}");
        let on_path = path.iter().all(|x| off_road(*x, &backwards) < 1e-3);
        assert!(on_path, "{path:?}");
        // and a journey along it never leaves the road
        let mut journey = Journey::new(p);
        for _ in 0..200 {
            let at = journey.advance_by(q, 1. / 60., |from, _| network.route(from, "q"));
            assert!(off_road(at, &backwards) < 0.05, "{at} off the road");
        }
    }

    /// Review probe: a node with no free place at all (both sides, below and above taken by
    /// neighbours' icons) falls back to the nearer side, kept inside the map.
    #[test]
    fn a_plate_with_no_free_place_takes_the_nearer_side_inside_the_map() {
        let icon = Vec2::new(42. / 10.24, 42. / 9.);
        let site = |x: f32, y: f32| PlateSite {
            node: Vec2::new(x, y),
            below: Vec2::new(x - 11.5, y + 5.5),
            icon,
            spec: None,
        };
        // a node at (40, 50) boxed in by icons left, right, below and above
        let sites = [
            site(40., 50.),
            site(20., 50.),
            site(60., 50.),
            site(36., 60.),
            site(36., 40.),
        ];
        let placed = place_plates(&sites, true);
        let expected = plate_at(sites[0].node, sites[0].below, icon.x, true, None);
        assert_eq!(placed[0], expected);
        let fits_left = expected.x + PLATE_W <= 40. - icon.x;
        assert!(fits_left, "nearer (left) side: {expected}");
    }

    /// Review probe: the same journey at 30 and at 144 frames per second is in the same place at
    /// the same time and arrives at the same point (no frame-rate dependence below the hitch clamp).
    #[test]
    fn travel_is_the_same_at_any_frame_rate() {
        let (network, _) = town();
        let (a, c) = (Vec2::new(14., 20.), Vec2::new(66., 70.));
        let run = |fps: u32, seconds: f32| {
            let mut j = Journey::new(a);
            let mut p = a;
            for _ in 0..(fps as f32 * seconds).round() as u32 {
                p = j.advance_by(c, 1. / fps as f32, |from, _| network.route(from, "c"));
            }
            p
        };
        for s in [0.5, 1.0, 1.5] {
            assert!(
                run(30, s).distance(run(144, s)) < 0.05,
                "{s} s: {} vs {}",
                run(30, s),
                run(144, s)
            );
        }
        assert_eq!(run(30, 5.), c);
        assert_eq!(run(144, 5.), c);
    }

    /// Review probe: the cell joins the nearest point *of a road*, not of a road's extension.
    #[test]
    fn a_trip_joins_the_nearest_point_of_a_road_segment() {
        let network = RoadNetwork::from_parts(
            vec![
                ("p".into(), Vec2::new(10., 3.)),
                ("q".into(), Vec2::new(20., 3.)),
                ("r".into(), Vec2::new(3., 8.)),
                ("s".into(), Vec2::new(4., 8.)),
            ],
            vec![
                (
                    "p".into(),
                    "q".into(),
                    vec![Vec2::new(10., 3.), Vec2::new(20., 3.)],
                ),
                (
                    "r".into(),
                    "s".into(),
                    vec![Vec2::new(3., 8.), Vec2::new(4., 8.)],
                ),
            ],
        );
        let path = network.route(Vec2::new(0., 5.), "s").unwrap();
        assert_eq!(path[1], Vec2::new(3., 8.), "{path:?}");
    }

    /// Colour codes: `#rrggbb` as written, `#rgb` as CSS reads it (`#abc` is `#aabbcc`), and
    /// anything else the default colour, never a shifted or truncated value.
    #[test]
    fn colour_codes_are_read_as_written_or_not_at_all() {
        let default = pigment("not a colour");
        assert_eq!(default, [0x73, 0xd5, 0xb4, 255]);
        assert_eq!(pigment("#73d5b4"), [0x73, 0xd5, 0xb4, 255]);
        assert_eq!(pigment("#1A2b3C"), [0x1a, 0x2b, 0x3c, 255]);
        assert_eq!(pigment("#abc"), [0xaa, 0xbb, 0xcc, 255]);
        for odd in [
            "#12345678",
            "#1234567",
            "#12345",
            "#+12345",
            "#",
            "",
            "#ab",
            "##abcdef",
            "#abcdeg",
        ] {
            assert_eq!(pigment(odd), default, "{odd:?}");
        }
    }

    /// The whole map draw (water, roads, district markers) with the built-in content and the
    /// code-drawn art: a full-size picture, not one flat colour, and cached until something changes.
    #[test]
    fn the_map_draws_with_the_code_drawn_art() {
        let content = Content::builtin();
        let mut images = Assets::<Image>::default();
        let mut artwork = Artwork::default();
        let handle = artwork.get(&content, &mut images);
        let data = images
            .get(&handle)
            .and_then(|i| i.data.clone())
            .expect("map image");
        assert_eq!(data.len(), W * H * 4);
        let (pixels, _) = data.as_chunks::<4>();
        let varied = pixels.iter().any(|p| *p != pixels[0]);
        assert!(varied, "the map is one flat colour");
        let opaque = pixels.iter().all(|p| p[3] == 255);
        assert!(opaque, "the map has holes");
        let cached = artwork.get(&content, &mut images);
        assert_eq!(cached, handle, "an unchanged map is drawn again");
    }
}

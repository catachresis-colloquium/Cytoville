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
    crate::art::layout().nodes.get(id).map(|n| Vec2::new(n[0], n[1]))
}

pub fn position(id: &str, content: &Content) -> Vec2 {
    if let Some(node) = placed(id) {
        // the name plate keeps its usual place relative to the node
        return node - if id == "home" { Vec2::new(6., -5.5) } else { Vec2::new(11.5, -5.5) };
    }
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

pub fn destination(id: &str, content: &Content) -> Vec2 {
    if let Some(node) = placed(id) {
        return node;
    }
    // Keep the central cell illustration clear of the registry's two-line card.
    if id == "home" {
        return Vec2::new(44., 34.5);
    }
    position(id, content) + Vec2::new(11.5, -5.5)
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
            p[0] * (u * u * u) + p[1] * (3. * u * u * t) + p[2] * (3. * u * t * t) + p[3] * (t * t * t)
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
    if length < 1. {
        return [from; 4];
    }
    let dir = chord / length;
    let mut axes = ground_axes();
    axes.sort_by(|a, b| b.dot(dir).total_cmp(&a.dot(dir)));
    let (start, end) = if bend >= 0. { (axes[0], axes[1]) } else { (axes[1], axes[0]) };
    let h = length * handle;
    [from, from + start * h, to - end * h, to]
}

fn pigment(hex: &str) -> Rgba {
    let value = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(0x73d5b4);
    [(value >> 16) as u8, (value >> 8) as u8, value as u8, 255]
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
        for y in (at.y - radius.y - 2.) as i32..=(at.y + radius.y + 2.) as i32 {
            for x in (at.x - radius.x - 2.) as i32..=(at.x + radius.x + 2.) as i32 {
                let distance = ((Vec2::new(x as f32, y as f32) - at) / radius).length();
                let edge = radius.min_element();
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
        let lines: Vec<Vec<Vec2>> = roads.iter().map(|r| resample(r, 1.2)).collect();
        for (r, color) in [(half + 1.8, [64, 150, 140, 255]), (half, [20, 42, 50, 255])] {
            for line in &lines {
                for p in line {
                    self.ellipse(*p, Vec2::new(r, r * 0.5), color, false);
                }
            }
        }
        for line in &lines {
            let (mut walked, mut last) = (0., line.first().copied().unwrap_or(Vec2::ZERO));
            for q in line.iter().skip(1) {
                walked += last.distance(*q);
                last = *q;
                if (walked / 10.) as i32 % 2 == 0 {
                    self.ellipse(*q, Vec2::new(1.6, 0.8), [150, 205, 195, 210], false);
                }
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
        let roads = [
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
        let road_style = &layout.roads;
        let draw_roads = |canvas: &mut Canvas| {
            let links: Vec<_> = roads
                .iter()
                .filter(|(a, b, _)| c.locations.contains_key(*a) && c.locations.contains_key(*b))
                .collect();
            if road_style.grid {
                let lines: Vec<Vec<Vec2>> = links
                    .iter()
                    .map(|(a, b, bend)| match road_style.routes.get(&format!("{a}|{b}")) {
                        Some(route) if route.len() >= 2 => route.iter().map(|p| Vec2::new(p[0], p[1])).collect(),
                        _ => curve_points(road_curve(point(a), point(b), *bend, road_style.handle)),
                    })
                    .collect();
                canvas.ground_roads(&lines, road_style.width);
            } else {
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
            if let Some(picture) = crate::art::get(&crate::art::building(id)) {
                scenery.push((layout.building(id), order, point(id), picture));
            }
        }
        // back to front: `z` first (an isometric city sorts by ground depth), then the location order
        scenery.sort_by_key(|(spec, order, _, _)| (spec.z, *order));
        for (spec, _, node, picture) in &scenery {
            let w = spec.w as usize;
            let sprite = picture.square(w);
            let at = match (spec.x, spec.y) {
                (Some(x), Some(y)) => Vec2::new(x, y),
                _ => *node + Vec2::new(spec.dx, spec.dy),
            };
            crate::art::over(
                &mut canvas.0,
                W,
                H,
                &sprite,
                (at.x - spec.ax * w as f32) as i32,
                (at.y - spec.ay * w as f32) as i32,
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
                if crate::art::get(&crate::art::building(id)).is_some() {
                    let size = layout.node_icon as usize;
                    let icon = picture.square(size).with_opacity(layout.icon_opacity);
                    let half = (size / 2) as i32;
                    // A dark plate under the icon (painted node icons carry their own ring).
                    let r = Vec2::splat(size as f32 / 2. + 3.);
                    canvas.ellipse(p, r, [10, 24, 30, (layout.plate_opacity.clamp(0., 1.) * 255.) as u8], false);
                    crate::art::over(
                        &mut canvas.0,
                        W,
                        H,
                        &icon,
                        p.x as i32 - half,
                        p.y as i32 - half,
                    );
                } else {
                    let icon = picture.square(DISTRICT_ICON);
                    let half = (DISTRICT_ICON / 2) as i32;
                    crate::art::over(
                        &mut canvas.0,
                        W,
                        H,
                        &icon,
                        p.x as i32 - half,
                        p.y as i32 - half - 6,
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
            for (shapes, color) in [(&layout.debug.model, [64, 220, 255, 255]), (&layout.debug.bases, [255, 64, 210, 255])] {
                for (id, corners) in shapes {
                    if !c.locations.contains_key(id) {
                        continue;
                    }
                    for k in 0..corners.len() {
                        let (a, b) = (corners[k], corners[(k + 1) % corners.len()]);
                        canvas.line(Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1]), 1.3, color);
                    }
                }
            }
            for id in layout.debug.bases.keys() {
                if !c.locations.contains_key(id) {
                    continue;
                }
                let p = point(id);
                canvas.line(p - Vec2::new(5., 0.), p + Vec2::new(5., 0.), 1.0, [255, 230, 64, 255]);
                canvas.line(p - Vec2::new(0., 5.), p + Vec2::new(0., 5.), 1.0, [255, 230, 64, 255]);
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

#[derive(Clone, Copy)]
struct Journey {
    current: Vec2,
    from: Vec2,
    to: Vec2,
    elapsed: f32,
    duration: f32,
}

impl Journey {
    fn new(at: Vec2) -> Self {
        Self {
            current: at,
            from: at,
            to: at,
            elapsed: 1.,
            duration: 1.,
        }
    }

    fn advance(&mut self, target: Vec2, delta: f32) -> Vec2 {
        if self.to != target {
            self.from = self.current;
            self.to = target;
            self.elapsed = 0.;
            self.duration = (self.from.distance(target) / 45.).clamp(0.65, 1.5);
        }
        // Presentation only. A stalled frame must not skip the whole journey;
        // authoritative travel and its ATP charge remain instantaneous.
        self.elapsed = (self.elapsed + delta.clamp(0., 0.1)).min(self.duration);
        let t = self.elapsed / self.duration;
        self.current = self.from.lerp(self.to, t * t * (3. - 2. * t));
        self.current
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
    for (marker, mut transform) in &mut markers {
        let mut target = destination(
            &s.runtime.game.actors[marker.0].location,
            &s.runtime.content,
        ) + Vec2::new(if marker.0 == 0 { -3.0 } else { 3.0 }, 0.);
        target.x = target.x.clamp(1.0, 99.0);
        let journey = motion.0[marker.0].get_or_insert_with(|| Journey::new(target));
        if settings.preferences.reduced_motion {
            *journey = Journey::new(target);
        }
        let current = journey.advance(target, time.delta_secs());
        transform.translation = bevy::ui::Val2::percent(current.x, current.y);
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
                assert!((slope - 0.5).abs() < 1e-3, "tangent {tangent} is off the grid");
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
}

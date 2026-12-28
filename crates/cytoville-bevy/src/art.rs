// SPDX-License-Identifier: AGPL-3.0-or-later
//! Painted artwork, loaded at run time from `assets/art/`.
//!
//! Every picture is optional. Where a file is missing the game keeps drawing
//! that element in code (`city.rs`, `portrait.rs`), so the game is complete
//! with no art at all and each file that appears replaces exactly one element.
//! The directory is polled about once a second: a PNG that is added, replaced or
//! removed while the game is running is picked up without a restart.
//!
//! Layout below the art directory (see `assets/art/README.adoc`):
//!
//! | file                       | replaces                                   |
//! |----------------------------|--------------------------------------------|
//! | `city/backdrop.png`        | the code-drawn water, glow and particulates |
//! | `districts/<id>.png`       | the code-drawn icon of one district (with `buildings/`: a small node icon on top of the roads) |
//! | `buildings/<id>.png`       | (new) scenery: a painted building drawn BEHIND the roads at its own size |
//! | `specimens/<id>.png`       | the code-drawn cell portrait               |
//! | `organelles/<id>.png`      | (new) icon beside an organelle's name      |
//! | `layout.json`              | optional: building sizes and offsets, node icon, marker and portrait sizes |
//!
//! The art directory is `CYTOVILLE_ART` when set (`off` or empty disables
//! painted art), otherwise the first existing `assets/art` next to the working
//! directory, the executable or the source tree.
//!
//! Art packs: a folder with a `pack.json` manifest is a complete art set that can be
//! switched to while the game runs, like a texture pack (F7, the Video settings tab,
//! `--art-pack <id>`). Packs are the folders of the packs root: `CYTOVILLE_ART_PACKS`,
//! else the folder that holds `CYTOVILLE_ART`, else the first existing `assets/art-packs`.
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::SystemTime,
};

pub const BACKDROP: &str = "city/backdrop.png";
pub fn district(id: &str) -> String {
    format!("districts/{id}.png")
}
pub fn building(id: &str) -> String {
    format!("buildings/{id}.png")
}
pub fn specimen(id: &str) -> String {
    format!("specimens/{id}.png")
}
pub fn organelle(id: &str) -> String {
    format!("organelles/{id}.png")
}

const SUBDIRS: [&str; 5] = ["city", "buildings", "districts", "specimens", "organelles"];
/// Pictures are shrunk on load and retained in a bounded on-demand cache so a
/// large pack cannot exhaust memory.
const MAX_SIDE_CITY: usize = 1024;
const MAX_SIDE_BUILDING: usize = 768;
const MAX_SIDE: usize = 512;
const MAX_FILE_BYTES: u64 = 48 << 20;
const MAX_DIMENSION: u32 = 4096;
const MAX_PACK_DECODED_BYTES: usize = 96 << 20;

/// Straight-alpha RGBA8, sRGB.
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl Picture {
    /// Box-filter resize in premultiplied alpha, so transparent pixels never
    /// bleed their colour into the edge of a cut-out.
    pub fn resized(&self, dw: usize, dh: usize) -> Picture {
        let (dw, dh) = (dw.max(1), dh.max(1));
        self.resized_region((dw, dh), (0, 0), (dw, dh))
    }

    /// The `w` x `h` window at (`left`, `top`) of this picture resized to `dw` x `dh`.
    fn resized_region(
        &self,
        (dw, dh): (usize, usize),
        (left, top): (usize, usize),
        (w, h): (usize, usize),
    ) -> Picture {
        let mut out = vec![0u8; w * h * 4];
        for dy in top..top + h {
            let y0 = dy * self.h / dh;
            let y1 = ((dy + 1) * self.h).div_ceil(dh).clamp(y0 + 1, self.h);
            for dx in left..left + w {
                let x0 = dx * self.w / dw;
                let x1 = ((dx + 1) * self.w).div_ceil(dw).clamp(x0 + 1, self.w);
                let (mut r, mut g, mut b, mut a, mut n) = (0f32, 0f32, 0f32, 0f32, 0f32);
                for y in y0..y1 {
                    for x in x0..x1 {
                        let k = (y * self.w + x) * 4;
                        let alpha = self.rgba[k + 3] as f32;
                        r += self.rgba[k] as f32 * alpha;
                        g += self.rgba[k + 1] as f32 * alpha;
                        b += self.rgba[k + 2] as f32 * alpha;
                        a += alpha;
                        n += 1.0;
                    }
                }
                if a > 0.0 {
                    let o = ((dy - top) * w + (dx - left)) * 4;
                    out[o] = (r / a + 0.5) as u8;
                    out[o + 1] = (g / a + 0.5) as u8;
                    out[o + 2] = (b / a + 0.5) as u8;
                    out[o + 3] = (a / n + 0.5) as u8;
                }
            }
        }
        Picture { w, h, rgba: out }
    }

    /// Scale to fill `dw` x `dh` exactly, keeping the aspect and cropping the
    /// overflow equally on both sides.
    pub fn cover(&self, dw: usize, dh: usize) -> Picture {
        let scale = (dw as f32 / self.w as f32).max(dh as f32 / self.h as f32);
        let sw = ((self.w as f32 * scale).ceil() as usize).max(dw);
        let sh = ((self.h as f32 * scale).ceil() as usize).max(dh);
        // Only the visible window is made: a narrow picture scaled whole can need gigabytes.
        let (left, top) = ((sw - dw) / 2, (sh - dh) / 2);
        self.resized_region((sw, sh), (left, top), (dw, dh))
    }

    /// Scale to fit inside `size` x `size`, keeping the aspect, centred on a
    /// transparent square.
    pub fn square(&self, size: usize) -> Picture {
        let size = size.max(1);
        let scale = (size as f32 / self.w as f32).min(size as f32 / self.h as f32);
        let fw = ((self.w as f32 * scale).round() as usize).clamp(1, size);
        let fh = ((self.h as f32 * scale).round() as usize).clamp(1, size);
        let fit = self.resized(fw, fh);
        let mut canvas = Picture {
            w: size,
            h: size,
            rgba: vec![0; size * size * 4],
        };
        let ox = (size - fw) / 2;
        let oy = (size - fh) / 2;
        for sy in 0..fh {
            let src_start = sy * fw * 4;
            let dst_start = ((oy + sy) * size + ox) * 4;
            canvas.rgba[dst_start..dst_start + fw * 4]
                .copy_from_slice(&fit.rgba[src_start..src_start + fw * 4]);
        }
        canvas
    }

    /// Composite this picture fitted inside a `side` x `side` square at (`left`, `top`) on a
    /// `dw` x `dh` canvas, resizing only the region that overlaps the canvas so a large
    /// `side` (up to `MAX_SIDE_LAYOUT`) never allocates or touches off-canvas pixels.
    #[allow(clippy::too_many_arguments)]
    pub fn blit_square(
        &self,
        dst: &mut [u8],
        dw: usize,
        dh: usize,
        side: usize,
        left: i32,
        top: i32,
        opacity: f32,
    ) {
        let side = side.max(1);
        let scale = (side as f32 / self.w as f32).min(side as f32 / self.h as f32);
        let fw = ((self.w as f32 * scale).round() as usize).clamp(1, side);
        let fh = ((self.h as f32 * scale).round() as usize).clamp(1, side);
        let ox = left + ((side - fw) / 2) as i32;
        let oy = top + ((side - fh) / 2) as i32;
        let vx0 = ox.max(0);
        let vy0 = oy.max(0);
        let vx1 = (ox + fw as i32).min(dw as i32);
        let vy1 = (oy + fh as i32).min(dh as i32);
        if vx0 >= vx1 || vy0 >= vy1 {
            return;
        }
        let region = ((vx0 - ox) as usize, (vy0 - oy) as usize);
        let dims = ((vx1 - vx0) as usize, (vy1 - vy0) as usize);
        let patch = self.resized_region((fw, fh), region, dims);
        let patch = if opacity.clamp(0., 1.) < 1. {
            patch.with_opacity(opacity)
        } else {
            patch
        };
        over(dst, dw, dh, &patch, vx0, vy0);
    }

    /// The same picture with its alpha scaled by `opacity` (0..1).
    pub fn with_opacity(&self, opacity: f32) -> Picture {
        let o = opacity.clamp(0., 1.);
        let mut rgba = self.rgba.clone();
        for px in rgba.as_chunks_mut::<4>().0 {
            px[3] = (px[3] as f32 * o).round() as u8;
        }
        Picture {
            w: self.w,
            h: self.h,
            rgba,
        }
    }

    pub fn to_image(&self) -> Image {
        Image::new(
            Extent3d {
                width: self.w as u32,
                height: self.h as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            self.rgba.clone(),
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        )
    }
}

/// Alpha-composite `src` onto a straight-alpha RGBA8 buffer with its top-left at (`left`, `top`).
pub fn over(dst: &mut [u8], dw: usize, dh: usize, src: &Picture, left: i32, top: i32) {
    for sy in 0..src.h {
        let y = top + sy as i32;
        if y < 0 || y >= dh as i32 {
            continue;
        }
        for sx in 0..src.w {
            let x = left + sx as i32;
            if x < 0 || x >= dw as i32 {
                continue;
            }
            let k = (sy * src.w + sx) * 4;
            let sa = src.rgba[k + 3] as u32;
            if sa == 0 {
                continue;
            }
            let o = (y as usize * dw + x as usize) * 4;
            let da = dst[o + 3] as u32;
            if da == 0 || sa == 255 {
                dst[o..o + 4].copy_from_slice(&src.rgba[k..k + 4]);
            } else {
                let sa_f = sa as f32 / 255.0;
                let da_f = da as f32 / 255.0;
                let out_a = sa_f + da_f * (1.0 - sa_f);
                for c in 0..3 {
                    let sc = src.rgba[k + c] as f32;
                    let dc = dst[o + c] as f32;
                    dst[o + c] = ((sc * sa_f + dc * da_f * (1.0 - sa_f)) / out_a + 0.5)
                        .clamp(0.0, 255.0) as u8;
                }
                dst[o + 3] = (out_a * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn load(path: &Path, cap: usize) -> Option<Picture> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut decoder = png::Decoder::new(std::io::BufReader::new(fs::File::open(path).ok()?));
    // Palettes, low bit depths and tRNS become plain 8-bit channels.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.width == 0
        || info.height == 0
        || info.width > MAX_DIMENSION
        || info.height > MAX_DIMENSION
    {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let src = buf.get(..frame.buffer_size())?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    match frame.color_type {
        png::ColorType::Rgba => rgba.extend_from_slice(src),
        png::ColorType::Rgb => {
            for &[r, g, b] in src.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in src {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for &[g, a] in src.as_chunks::<2>().0 {
                rgba.extend_from_slice(&[g, g, g, a]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    if rgba.len() != w * h * 4 {
        return None;
    }
    let picture = Picture { w, h, rgba };
    let longest = w.max(h);
    Some(if longest > cap {
        let s = cap as f32 / longest as f32;
        picture.resized(
            ((w as f32 * s).round() as usize).max(1),
            ((h as f32 * s).round() as usize).max(1),
        )
    } else {
        picture
    })
}

/// Where one painted building sits. Every field is optional; a building's own entry wins over
/// `all`, which wins over the built-in default.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Placement {
    /// Width of the (square) sprite on the map, in map pixels; the built-in default is per id.
    pub w: Option<u32>,
    /// Offset from the building's node.
    pub dx: Option<f32>,
    pub dy: Option<f32>,
    /// Absolute map position instead of node + offset (both needed).
    pub x: Option<f32>,
    pub y: Option<f32>,
    /// Draw order, back to front (smaller first). Default 0; ties keep the location order.
    pub z: Option<i32>,
    /// The point of the sprite (as a fraction of its width, 0..1) that sits on the position.
    /// Default the centre; an isometric sprite uses its ground point.
    pub ax: Option<f32>,
    pub ay: Option<f32>,
}

/// A placement with every default filled in.
#[derive(Clone, Copy, Debug)]
pub struct Resolved {
    pub w: u32,
    pub dx: f32,
    pub dy: f32,
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub z: i32,
    pub ax: f32,
    pub ay: f32,
}

/// How the roads between districts are drawn. Off by default (flat curves as before).
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Roads {
    /// Draw roads on the isometric ground: curves that leave and arrive along the two ground
    /// axes, stroked with ground-plane circles (2:1 ellipses on screen) so they foreshorten.
    pub grid: bool,
    /// Draw the roads under the buildings (a road behind a building is hidden by it) instead of over them.
    pub under: bool,
    /// Half the road's width on the ground, in map pixels (the width along the horizontal axis).
    pub width: f32,
    /// Length of the curve's end handles as a fraction of the road's length (0.2 tight, 0.5 loose).
    pub handle: f32,
    /// Finished routes, `"a|b": [[x, y], ...]` in map pixels, drawn as given (a layout planner can
    /// route them around the buildings' footprints). A road without a route uses the curve.
    pub routes: HashMap<String, Vec<[f32; 2]>>,
}
impl Default for Roads {
    fn default() -> Self {
        Self {
            grid: false,
            under: false,
            width: 8.0,
            handle: 0.36,
            routes: HashMap::new(),
        }
    }
}

/// Where one district's name plate sits (`layout.json` `plates.<id>`). Every field is optional;
/// a missing one keeps the value of the current placement (below the node, or beside it with
/// `plates_side`).
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Plate {
    /// From the node to the plate's anchor, in percent of the map; `dy` is the plate's top edge.
    pub dx: Option<f32>,
    pub dy: Option<f32>,
    /// Which edge of the plate stands on the anchor's `x`.
    pub align: Option<Align>,
}

/// Horizontal alignment of a name plate on its anchor.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    /// The plate's left edge is on the anchor (the plate reaches right).
    Left,
    /// The plate's right edge is on the anchor (the plate reaches left).
    Right,
    Center,
}

/// Debug drawing for layout work: outlines painted over the map (never needed to play).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Debug {
    /// Paint the outlines.
    pub show: bool,
    /// Per building: the corners (map pixels) of the base the layout was planned with.
    pub bases: HashMap<String, Vec<[f32; 2]>>,
    /// Per building: the base the plain block model predicts (to compare with `bases`).
    pub model: HashMap<String, Vec<[f32; 2]>>,
}

/// `layout.json`: every field is optional. Sizes are in map pixels (the map is 1024 x 900) or
/// screen pixels for `marker` and `portrait`.
#[derive(Clone, Debug, Deserialize)]
#[serde(default)]
pub struct Layout {
    /// Side of the small icon drawn on top of a node when its building is painted.
    pub node_icon: u32,
    /// How opaque the node icon is (0 invisible .. 1 solid), and the dark plate behind it.
    pub icon_opacity: f32,
    pub plate_opacity: f32,
    /// Side of the cell marker that travels the map.
    pub marker: u32,
    /// Parsed and validated for `layout.json` compatibility (no map corner portrait is drawn).
    pub portrait: u32,
    /// Defaults for every building (for example one shared width and anchor for an isometric set).
    pub all: Placement,
    pub buildings: HashMap<String, Placement>,
    /// Where each district's node (its icon, name plate, roads and the travelling cells) stands,
    /// in percent of the map. Lets an isometric layout put every node on its building's front corner.
    pub nodes: HashMap<String, [f32; 2]>,
    pub roads: Roads,
    pub debug: Debug,
    /// Name plates beside their nodes (left or right, towards the nearer map edge) instead of below.
    pub plates_side: bool,
    /// Per district: where its name plate sits.
    pub plates: HashMap<String, Plate>,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            node_icon: 52,
            icon_opacity: 1.0,
            plate_opacity: 0.92,
            marker: 48,
            portrait: 130,
            all: Placement::default(),
            buildings: HashMap::new(),
            nodes: HashMap::new(),
            roads: Roads::default(),
            debug: Debug::default(),
            plates_side: false,
            plates: HashMap::new(),
        }
    }
}
/// Safety limits for `layout.json`, far beyond any real layout. A value outside them would crash
/// the map (a sprite 0 pixels wide), exhaust memory (one four billion wide) or stall it (roads and
/// outlines are walked pixel by pixel, so a point at 1e38 never finishes): such a file is refused
/// like a half-written one and the last good layout stays.
const MAX_LAYOUT_BYTES: u64 = 4 << 20;
/// Sprite, icon, marker and portrait sides, in pixels.
const MAX_SIDE_LAYOUT: u32 = 4096;
/// Map-pixel positions and offsets (the map is 1024 x 900).
const MAX_MAP_PX: f32 = 4096.;
/// Node and plate positions, in percent of the map.
const MAX_PERCENT: f32 = 400.;
/// Points in one route or outline, and the length of one route in map pixels.
const MAX_POINTS: usize = 1024;
const MAX_ROUTE_PX: f32 = 20_000.;

impl Layout {
    /// Why this layout cannot be drawn safely, if it cannot (see [`MAX_LAYOUT_BYTES`] and below).
    pub fn check(&self) -> Result<(), String> {
        let side = |what: &str, v: u32| {
            (1..=MAX_SIDE_LAYOUT)
                .contains(&v)
                .then_some(())
                .ok_or(format!("{what}: {v} is not 1..={MAX_SIDE_LAYOUT}"))
        };
        let number = |what: &str, v: f32, max: f32| {
            (v.is_finite() && v.abs() <= max)
                .then_some(())
                .ok_or(format!("{what}: {v} is outside ±{max}"))
        };
        side("node_icon", self.node_icon)?;
        side("marker", self.marker)?;
        side("portrait", self.portrait)?;
        number("icon_opacity", self.icon_opacity, 100.)?;
        number("plate_opacity", self.plate_opacity, 100.)?;
        for (id, p) in std::iter::once(("all", &self.all))
            .chain(self.buildings.iter().map(|(k, v)| (k.as_str(), v)))
        {
            if let Some(w) = p.w {
                side(id, w)?;
            }
            for v in [p.dx, p.dy, p.x, p.y].into_iter().flatten() {
                number(id, v, MAX_MAP_PX)?;
            }
            for v in [p.ax, p.ay].into_iter().flatten() {
                number(id, v, 4.)?;
            }
        }
        for (id, node) in &self.nodes {
            node.iter().try_for_each(|v| number(id, *v, MAX_PERCENT))?;
        }
        for (id, plate) in &self.plates {
            [plate.dx, plate.dy]
                .into_iter()
                .flatten()
                .try_for_each(|v| number(id, v, MAX_PERCENT))?;
        }
        number("roads.width", self.roads.width, 64.)?;
        number("roads.handle", self.roads.handle, 4.)?;
        for (id, points) in self
            .roads
            .routes
            .iter()
            .chain(&self.debug.bases)
            .chain(&self.debug.model)
        {
            if points.len() > MAX_POINTS {
                return Err(format!("{id}: more than {MAX_POINTS} points"));
            }
            points
                .iter()
                .flatten()
                .try_for_each(|v| number(id, *v, MAX_MAP_PX))?;
        }
        for (id, route) in &self.roads.routes {
            let length: f32 = route
                .windows(2)
                .map(|p| Vec2::from(p[0]).distance(Vec2::from(p[1])))
                .sum();
            number(id, length, MAX_ROUTE_PX)?;
        }
        Ok(())
    }

    /// The placement of one building with the defaults filled in.
    pub fn building(&self, id: &str) -> Resolved {
        let b = self.buildings.get(id).copied().unwrap_or_default();
        let a = self.all;
        Resolved {
            w: b.w.or(a.w).unwrap_or_else(|| default_width(id)),
            dx: b.dx.or(a.dx).unwrap_or(0.0),
            dy: b.dy.or(a.dy).unwrap_or(0.0),
            x: b.x.or(a.x),
            y: b.y.or(a.y),
            z: b.z.or(a.z).unwrap_or(0),
            ax: b.ax.or(a.ax).unwrap_or(0.5),
            ay: b.ay.or(a.ay).unwrap_or(0.5),
        }
    }
}
/// Different buildings get different sizes so the map reads as a city.
fn default_width(id: &str) -> u32 {
    match id {
        "university" => 260,
        "home" => 230,
        "solar" => 250,
        "checkpoint" => 220,
        "security" => 210,
        "detritus" => 250,
        "boutique" => 210,
        "rift" => 210,
        "gym" => 240,
        "diner" => 200,
        _ => 180,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: SystemTime,
    len: u64,
    hash: Option<u64>,
    #[cfg(unix)]
    identity: (u64, u64),
}

fn same_meta(prev: Stamp, next: Stamp) -> bool {
    Stamp {
        hash: prev.hash,
        ..next
    } == prev
}

struct Entry {
    disk_path: PathBuf,
    stamp: Stamp,
    picture: Option<Arc<Picture>>,
    failed_stamp: Option<Stamp>,
    last_used: u64,
}

struct PendingEntry {
    rel: String,
    disk_path: PathBuf,
    meta: fs::Metadata,
}

fn cap_for(rel: &str) -> usize {
    if rel.starts_with("city/") {
        MAX_SIDE_CITY
    } else if rel.starts_with("buildings/") {
        MAX_SIDE_BUILDING
    } else {
        MAX_SIDE
    }
}

fn subdir_index(rel: &str) -> Option<usize> {
    let (sub, _) = rel.split_once('/')?;
    SUBDIRS.iter().position(|dir| *dir == sub)
}

fn in_scanned_subdir(key: &str, scanned: &[bool; SUBDIRS.len()]) -> bool {
    subdir_index(key).is_some_and(|i| scanned[i])
}

/// Aggregate polling budgets so a huge or densely populated pack cannot stall the update thread.
const MAX_PACK_FILES: usize = 512;
const MAX_SCAN_ENTRIES: usize = 2048;
const MAX_POLL_HASH_BYTES: u64 = 16 << 20;

/// Fingerprint a regular file up to `max_bytes`, detecting replacements that keep the same
/// modification timestamp and length. Returns `Err(io::Error)` on transient I/O errors so a
/// failed scan does not look like a deletion.
fn file_stamp(path: &Path, meta: &fs::Metadata, max_bytes: u64) -> std::io::Result<Option<Stamp>> {
    if !meta.is_file() {
        return Ok(None);
    }
    let modified = meta.modified()?;
    let len = meta.len();
    let hash = if len <= max_bytes && max_bytes > 0 {
        let mut digest = 0xcbf29ce484222325u64;
        let mut reader = fs::File::open(path)?.take(max_bytes.saturating_add(1));
        let mut buf = [0u8; 16384];
        let mut total = 0u64;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > max_bytes {
                break;
            }
            for &byte in &buf[..n] {
                digest ^= byte as u64;
                digest = digest.wrapping_mul(0x100000001b3);
            }
        }
        Some(digest)
    } else {
        None
    };
    #[cfg(unix)]
    let identity = {
        use std::os::unix::fs::MetadataExt;
        (meta.dev(), meta.ino())
    };
    Ok(Some(Stamp {
        modified,
        len,
        hash,
        #[cfg(unix)]
        identity,
    }))
}

/// The pictures found in one art directory, and a counter that goes up
/// whenever what the game would draw changes.
pub struct Library {
    entries: BTreeMap<String, Entry>,
    generation: u64,
    use_tick: u64,
    hash_cursor: usize,
    layout: Arc<Layout>,
    layout_stamp: Option<Stamp>,
    /// The directory the entries were read from.
    dir: Option<PathBuf>,
}

impl Library {
    fn decoded_bytes(&self) -> usize {
        self.entries
            .values()
            .filter_map(|e| e.picture.as_ref())
            .map(|p| p.rgba.len())
            .sum()
    }

    fn evict_to_fit(&mut self, needed: usize, keep: &str) {
        while self.decoded_bytes() + needed > MAX_PACK_DECODED_BYTES {
            let victim = self
                .entries
                .iter()
                .filter(|(k, e)| k.as_str() != keep && e.picture.is_some())
                .min_by_key(|(_, e)| e.last_used)
                .map(|(k, _)| k.clone());
            let Some(key) = victim else {
                break;
            };
            if let Some(e) = self.entries.get_mut(&key) {
                e.picture = None;
            }
        }
    }

    /// Re-read `dir` and report whether any picture appeared, changed or went
    /// away. A file that fails to decode (a half-written upload, say) keeps the
    /// last good picture, and is tried again as soon as its size, time or content moves.
    /// Pictures are decoded on demand into a pack-wide byte budget. When `dir` is
    /// a different directory (another art pack), nothing of the old one is kept.
    pub fn refresh_in(&mut self, dir: Option<&Path>) -> bool {
        self.refresh_with_budget(dir, MAX_POLL_HASH_BYTES)
    }

    fn refresh_with_budget(&mut self, dir: Option<&Path>, poll_hash_budget: u64) -> bool {
        let mut switched = false;
        if self.dir.as_deref() != dir {
            switched = !self.entries.is_empty() || self.layout_stamp.is_some();
            self.entries.clear();
            self.hash_cursor = 0;
            self.layout = Arc::new(Layout::default());
            self.layout_stamp = None;
            self.dir = dir.map(Path::to_path_buf);
        }
        let mut seen: BTreeMap<String, (PathBuf, Stamp)> = BTreeMap::new();
        let mut scanned_subdirs = [true; SUBDIRS.len()];
        let mut pending: Vec<PendingEntry> = Vec::new();
        let mut total_scanned = 0usize;
        if let Some(dir) = dir {
            for (idx, sub) in SUBDIRS.iter().enumerate() {
                let subdir = dir.join(sub);
                // A pack's pictures live in the pack: a symbolic link is skipped whether it
                // is a picture (below) or one of these folders.
                match fs::symlink_metadata(&subdir) {
                    Ok(m) if m.file_type().is_symlink() => continue,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(_) => {
                        scanned_subdirs[idx] = false;
                        continue;
                    }
                    Ok(_) => {}
                }
                let files = match fs::read_dir(&subdir) {
                    Ok(files) => files,
                    Err(e) if e.kind() == ErrorKind::NotFound => continue,
                    Err(_) => {
                        scanned_subdirs[idx] = false;
                        continue;
                    }
                };
                let remaining = MAX_PACK_FILES.saturating_sub(pending.len());
                if remaining == 0 || total_scanned >= MAX_SCAN_ENTRIES {
                    scanned_subdirs[idx] = false;
                    continue;
                }
                let mut candidates: BTreeMap<String, (PathBuf, bool)> = BTreeMap::new();
                for entry in files {
                    if total_scanned >= MAX_SCAN_ENTRIES {
                        scanned_subdirs[idx] = false;
                        break;
                    }
                    total_scanned += 1;
                    let Ok(file) = entry else {
                        scanned_subdirs[idx] = false;
                        continue;
                    };
                    let path = file.path();
                    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
                        continue;
                    };
                    if !ext.eq_ignore_ascii_case("png") {
                        continue;
                    }
                    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    let canonical = format!("{stem}.png");
                    let exact = ext == "png";
                    let replace = candidates
                        .get(&canonical)
                        .is_none_or(|(_, prev_exact)| exact && !*prev_exact);
                    if replace {
                        candidates.insert(canonical, (path, exact));
                        if candidates.len() > remaining {
                            scanned_subdirs[idx] = false;
                            candidates.pop_last();
                        }
                    }
                }
                for (name, (path, _)) in candidates {
                    let meta = match fs::symlink_metadata(&path) {
                        Ok(meta) => meta,
                        Err(e) if e.kind() == ErrorKind::NotFound => continue,
                        Err(_) => {
                            scanned_subdirs[idx] = false;
                            continue;
                        }
                    };
                    if meta.file_type().is_symlink() || !meta.is_file() {
                        continue;
                    }
                    if pending.len() >= MAX_PACK_FILES {
                        scanned_subdirs[idx] = false;
                        break;
                    }
                    pending.push(PendingEntry {
                        rel: format!("{sub}/{name}"),
                        disk_path: path,
                        meta,
                    });
                }
            }
        }
        let count = pending.len();
        if count > 0 {
            let start = self.hash_cursor % count;
            let mut next_cursor = start;
            let mut first_unhashed = None;
            let mut hashed_any = false;
            let mut hash_budget = poll_hash_budget;
            for offset in 0..count {
                let pos = (start + offset) % count;
                let item = &pending[pos];
                let len = item.meta.len();
                let wants_hash = len <= hash_budget;
                let limit = if wants_hash { len } else { 0 };
                match file_stamp(&item.disk_path, &item.meta, limit) {
                    Ok(Some(mut stamp)) => {
                        if wants_hash {
                            hash_budget = hash_budget.saturating_sub(limit);
                            next_cursor = (pos + 1) % count;
                            hashed_any = true;
                        } else {
                            if len <= poll_hash_budget && first_unhashed.is_none() {
                                first_unhashed = Some(pos);
                            }
                            if let Some(prev) = self.entries.get(&item.rel)
                                && same_meta(prev.stamp, stamp)
                            {
                                stamp.hash = prev.stamp.hash;
                            }
                        }
                        seen.insert(item.rel.clone(), (item.disk_path.clone(), stamp));
                    }
                    Ok(None) => {}
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(_) => {
                        if let Some(idx) = subdir_index(&item.rel) {
                            scanned_subdirs[idx] = false;
                        }
                    }
                }
            }
            if let Some(pos) = first_unhashed {
                self.hash_cursor = pos;
            } else if hashed_any {
                self.hash_cursor = next_cursor;
            }
        }
        let mut changed = switched;
        // layout.json: re-read when it changes; an unreadable (half-written) file keeps the last good one.
        if let Some(dir) = dir {
            let layout_path = dir.join("layout.json");
            match fs::symlink_metadata(&layout_path) {
                Ok(meta) => {
                    if !meta.file_type().is_symlink() && meta.is_file() {
                        if let Ok(Some(stamp)) = file_stamp(&layout_path, &meta, MAX_LAYOUT_BYTES)
                            && Some(stamp) != self.layout_stamp
                        {
                            if let Some(layout) = read_layout(&layout_path) {
                                self.layout = Arc::new(layout);
                                changed = true;
                            }
                            self.layout_stamp = Some(stamp);
                        }
                    } else if self.layout_stamp.is_some() {
                        self.layout = Arc::new(Layout::default());
                        self.layout_stamp = None;
                        changed = true;
                    }
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    if self.layout_stamp.is_some() {
                        self.layout = Arc::new(Layout::default());
                        self.layout_stamp = None;
                        changed = true;
                    }
                }
                Err(_) => {}
            }
        } else if self.layout_stamp.is_some() {
            self.layout = Arc::new(Layout::default());
            self.layout_stamp = None;
            changed = true;
        }
        let gone: Vec<String> = self
            .entries
            .keys()
            .filter(|k| {
                let covered = dir.is_none() || in_scanned_subdir(k, &scanned_subdirs);
                covered && !seen.contains_key(*k)
            })
            .cloned()
            .collect();
        for key in gone {
            if let Some(removed) = self.entries.remove(&key) {
                changed |= removed.picture.is_some() || removed.failed_stamp.is_none();
            }
        }
        for (rel, (disk_path, stamp)) in seen {
            if let Some(prev) = self.entries.get(&rel)
                && prev.stamp == stamp
                && prev.disk_path == disk_path
            {
                continue;
            }
            let was_decoded = self.entries.get(&rel).is_some_and(|e| e.picture.is_some());
            if was_decoded {
                let fresh = load(&disk_path, cap_for(&rel)).map(Arc::new);
                match fresh {
                    Some(pic) if pic.rgba.len() <= MAX_PACK_DECODED_BYTES => {
                        self.evict_to_fit(pic.rgba.len(), &rel);
                        self.use_tick += 1;
                        let tick = self.use_tick;
                        if let Some(entry) = self.entries.get_mut(&rel) {
                            entry.disk_path = disk_path;
                            entry.stamp = stamp;
                            entry.picture = Some(pic);
                            entry.failed_stamp = None;
                            entry.last_used = tick;
                        }
                        changed = true;
                    }
                    _ => {
                        if let Some(entry) = self.entries.get_mut(&rel) {
                            entry.disk_path = disk_path;
                            entry.stamp = stamp;
                            entry.failed_stamp = Some(stamp);
                        }
                    }
                }
            } else if let Some(entry) = self.entries.get_mut(&rel)
                && entry.disk_path == disk_path
                && entry.stamp.hash.is_none()
                && entry.failed_stamp.is_none()
                && same_meta(entry.stamp, stamp)
            {
                entry.stamp = stamp;
            } else {
                self.entries.insert(
                    rel,
                    Entry {
                        disk_path,
                        stamp,
                        picture: None,
                        failed_stamp: None,
                        last_used: 0,
                    },
                );
                changed = true;
            }
        }
        if changed {
            self.generation += 1;
        }
        changed
    }

    pub fn has_entry(&self, rel: &str) -> bool {
        self.entries
            .get(rel)
            .is_some_and(|e| e.failed_stamp != Some(e.stamp))
    }

    pub fn get(&mut self, rel: &str) -> Option<Arc<Picture>> {
        let (disk_path, stamp, existing, failed) = {
            let entry = self.entries.get(rel)?;
            (
                entry.disk_path.clone(),
                entry.stamp,
                entry.picture.clone(),
                entry.failed_stamp,
            )
        };
        if let Some(pic) = existing {
            self.use_tick += 1;
            let tick = self.use_tick;
            if let Some(entry) = self.entries.get_mut(rel) {
                entry.last_used = tick;
            }
            return Some(pic);
        }
        if failed == Some(stamp) {
            return None;
        }
        match load(&disk_path, cap_for(rel)).map(Arc::new) {
            Some(pic) if pic.rgba.len() <= MAX_PACK_DECODED_BYTES => {
                self.evict_to_fit(pic.rgba.len(), rel);
                self.use_tick += 1;
                let tick = self.use_tick;
                if let Some(entry) = self.entries.get_mut(rel) {
                    entry.picture = Some(pic.clone());
                    entry.failed_stamp = None;
                    entry.last_used = tick;
                }
                Some(pic)
            }
            _ => {
                if let Some(entry) = self.entries.get_mut(rel) {
                    entry.failed_stamp = Some(stamp);
                }
                None
            }
        }
    }
}

/// `layout.json` when it is small enough, parses, and passes [`Layout::check`].
fn read_layout(path: &Path) -> Option<Layout> {
    // A regular file only: opening a FIFO waits for a writer (the game would hang).
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_LAYOUT_BYTES {
        return None;
    }
    let mut text = String::new();
    let file = fs::File::open(path).ok()?;
    let mut limited = file.take(MAX_LAYOUT_BYTES + 1);
    limited.read_to_string(&mut text).ok()?;
    if text.len() as u64 > MAX_LAYOUT_BYTES {
        return None;
    }
    let layout: Layout = serde_json::from_str(&text).ok()?;
    layout.check().ok()?;
    Some(layout)
}

impl Default for Library {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            generation: 0,
            use_tick: 0,
            hash_cursor: 0,
            layout: Arc::new(Layout::default()),
            layout_stamp: None,
            dir: None,
        }
    }
}

/// The art folder in use: the pack chosen while playing, else [`default_dir`].
fn find_dir() -> Option<PathBuf> {
    match CHOICE.lock().map(|c| c.clone()).unwrap_or(Choice::Auto) {
        Choice::Dir(dir) => Some(dir),
        Choice::Off => None,
        Choice::Auto => default_dir(),
    }
}

fn find_asset_dir_in(roots: &[PathBuf], rel: &str) -> Option<PathBuf> {
    roots.iter().map(|r| r.join(rel)).find(|p| p.is_dir())
}

fn find_asset_dir(rel: &str) -> Option<PathBuf> {
    let mut roots = vec![PathBuf::from(".")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.to_path_buf());
        if let Some(root) = dir.parent().and_then(Path::parent) {
            roots.push(root.to_path_buf());
        }
    }
    roots.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    find_asset_dir_in(&roots, rel)
}

/// The art folder the game starts with: `CYTOVILLE_ART`, else the first existing `assets/art`.
fn default_dir() -> Option<PathBuf> {
    let forced = std::env::var_os("CYTOVILLE_ART");
    // Unit tests never read the repository's real art unless they ask to.
    if cfg!(test) && forced.is_none() {
        return None;
    }
    if let Some(value) = forced {
        return (!value.is_empty() && value != "off").then(|| PathBuf::from(value));
    }
    find_asset_dir("assets/art")
}

/// Which art the player picked while playing (F7, settings, `--art-pack`).
#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// No choice: [`default_dir`].
    Auto,
    Dir(PathBuf),
    /// The code-drawn art.
    Off,
}
static CHOICE: Mutex<Choice> = Mutex::new(Choice::Auto);

/// The manifest that makes a folder a switchable art pack. Only `name` is used by the game;
/// the other fields are for people and tools (`look`, `version`, seeds, provenance, ...).
pub const MANIFEST: &str = "pack.json";
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Manifest {
    /// Shown in the game ("Papercut"). Empty: the folder name.
    pub name: String,
}

/// A manifest larger than this is not a manifest.
const MAX_MANIFEST_BYTES: u64 = 64 << 10;

/// The manifest of the pack in `dir`, if it has a readable one.
pub fn manifest(dir: &Path) -> Option<Manifest> {
    let path = dir.join(MANIFEST);
    // A regular file only: opening a FIFO waits for a writer, and a symlink must not escape.
    let meta = fs::symlink_metadata(&path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(path).ok()?;
    let mut limited = file.take(MAX_MANIFEST_BYTES + 1);
    limited.read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_MANIFEST_BYTES {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

/// One art set the player can switch to.
#[derive(Clone, Debug, PartialEq)]
pub struct Pack {
    /// What settings and `--art-pack` store: the folder name, or `off` for the code-drawn art.
    pub id: String,
    /// Shown to the player.
    pub name: String,
    /// `None` for the code-drawn art.
    pub dir: Option<PathBuf>,
}
pub const OFF: &str = "off";

impl Pack {
    fn off() -> Self {
        Self {
            id: OFF.into(),
            name: "Code-drawn".into(),
            dir: None,
        }
    }
    fn at(dir: &Path, manifest: Option<Manifest>) -> Self {
        let id = match dir.file_name() {
            Some(name) => name.to_string_lossy().into_owned(),
            None => "art".into(),
        };
        let name = manifest
            .map(|m| m.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| id.clone());
        Self {
            id,
            name,
            dir: Some(dir.to_path_buf()),
        }
    }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let cans = (fs::canonicalize(a), fs::canonicalize(b));
    a == b || matches!(cans, (Ok(x), Ok(y)) if x == y)
}

/// Every pack the player can switch to, in this order: the folders of `root` that have a
/// readable `pack.json` (by folder name), then `start` (the art the game would use by itself)
/// when it is not one of them, then the code-drawn art.
pub fn list_packs(root: Option<&Path>, start: Option<&Path>) -> Vec<Pack> {
    let mut dirs: Vec<PathBuf> = root
        .and_then(|r| fs::read_dir(r).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    let mut packs: Vec<Pack> = dirs
        .iter()
        .filter_map(|d| manifest(d).map(|m| Pack::at(d, Some(m))))
        .collect();
    if let Some(start) = start
        && start.is_dir()
    {
        let listed = packs
            .iter()
            .any(|p| p.dir.as_deref().is_some_and(|d| same_dir(d, start)));
        if !listed {
            packs.push(Pack::at(start, manifest(start)));
        }
    }
    unique_ids(&mut packs);
    packs.push(Pack::off());
    packs
}

fn lossless_path_id(path: &Path) -> String {
    if let Some(text) = path.to_str() {
        return text.to_string();
    }
    let mut out = String::from("path:");
    for b in path.as_os_str().as_encoded_bytes() {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// The settings store a pack by its id, so no two packs may share one and none may be `off`
/// (the code-drawn art). Every member of a colliding folder name (e.g. `art-packs/art` and
/// `assets/art`, or a folder named `off`) is stored by its full path instead so adding a pack
/// never redirects a previously persisted id; [`resolve`] finds listed packs by id at startup.
fn unique_ids(packs: &mut [Pack]) {
    let ids: Vec<String> = packs.iter().map(|p| p.id.clone()).collect();
    for pack in packs.iter_mut() {
        let count = ids.iter().filter(|id| **id == pack.id).count();
        if (pack.id == OFF || count > 1)
            && let Some(dir) = &pack.dir
        {
            let full = fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
            pack.id = lossless_path_id(&full);
        }
    }
}

/// The folder that holds the packs: `CYTOVILLE_ART_PACKS`, else the folder that holds
/// `CYTOVILLE_ART` (so its sibling packs can be cycled), else the first existing `assets/art-packs`.
fn packs_root() -> Option<PathBuf> {
    if let Some(root) = std::env::var_os("CYTOVILLE_ART_PACKS").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(root));
    }
    if let Some(art) = std::env::var_os("CYTOVILLE_ART").filter(|v| !v.is_empty() && v != OFF) {
        return parent_folder(Path::new(&art));
    }
    if cfg!(test) {
        return None;
    }
    find_asset_dir("assets/art-packs")
}

/// The folder that holds `art`.
fn parent_folder(art: &Path) -> Option<PathBuf> {
    // `darkfield` has the empty parent, which cannot be listed.
    art.parent().map(|p| {
        if p.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            p.to_path_buf()
        }
    })
}

/// Every pack available now (see [`list_packs`]), led by the pack chosen at launch when it
/// is not one of them (see [`with_launch`]).
pub fn available() -> Vec<Pack> {
    let launched = LAUNCHED.lock().ok().and_then(|l| l.clone());
    let packs = list_packs(packs_root().as_deref(), default_dir().as_deref());
    with_launch(packs, launched.as_ref())
}

/// The pack chosen at launch (`--art-pack`, or the saved choice), if any.
static LAUNCHED: Mutex<Option<Pack>> = Mutex::new(None);

/// `packs` with `launched` as the first entry when it is a folder that is not already one of
/// them (`--art-pack <path>` outside the packs root), so F7 can come back to it.
fn with_launch(mut packs: Vec<Pack>, launched: Option<&Pack>) -> Vec<Pack> {
    if let Some(pack) = launched
        && pack.dir.is_some()
        && index_of(&packs, pack.dir.as_deref()).is_none()
    {
        packs.insert(0, pack.clone());
    }
    packs
}

/// The pack a stored or typed name means: `off`, the id (folder name) of a listed pack, or a
/// path to a folder. A path to a listed pack is that pack; any other folder's id is the path as
/// given, so that saving it and resolving it again at the next start finds the same folder.
pub fn resolve(name: &str, packs: &[Pack]) -> Option<Pack> {
    if name.is_empty() {
        return None;
    }
    if name == OFF {
        return Some(Pack::off());
    }
    if let Some(pack) = packs.iter().find(|p| p.id == name && p.dir.is_some()) {
        return Some(pack.clone());
    }
    let path = Path::new(name);
    path.is_dir().then(|| match index_of(packs, Some(path)) {
        Some(i) => packs[i].clone(),
        None => Pack {
            id: name.into(),
            ..Pack::at(path, manifest(path))
        },
    })
}

/// Which of `packs` is drawn now, if any.
pub fn current_index(packs: &[Pack]) -> Option<usize> {
    index_of(packs, find_dir().as_deref())
}
fn index_of(packs: &[Pack], dir: Option<&Path>) -> Option<usize> {
    // The very path first: a link to a pack is listed too, and finding the first of the two from
    // the second would make F7 go to the second for ever.
    packs
        .iter()
        .position(|p| p.dir.as_deref() == dir)
        .or_else(|| {
            let same = |p: &Pack| matches!((&p.dir, dir), (Some(a), Some(b)) if same_dir(a, b));
            packs.iter().position(same)
        })
}

/// The next (or previous) of `len` packs after `current`; from a pack that is not in the
/// list, forward goes to the first and backward to the last.
pub fn step(len: usize, current: Option<usize>, forward: bool) -> usize {
    if len == 0 {
        return 0;
    }
    match (current, forward) {
        (Some(i), true) => (i + 1) % len,
        (Some(i), false) => (i + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    }
}

/// Draw `pack` from now on. The next [`refresh`] loads it; nothing of the old pack is kept.
pub fn select(pack: &Pack) {
    if let Ok(mut choice) = CHOICE.lock() {
        *choice = pack.dir.clone().map_or(Choice::Off, Choice::Dir);
    }
}

/// Start with `pack`, and keep it in the F7 cycle for the rest of the session (as the first
/// entry when it is outside the packs root).
pub fn launch(pack: &Pack) {
    if let Ok(mut launched) = LAUNCHED.lock() {
        *launched = Some(pack.clone());
    }
    select(pack);
}

/// The name of the art drawn now.
pub fn current_name() -> String {
    let packs = available();
    match current_index(&packs) {
        Some(i) => packs[i].name.clone(),
        None => find_dir().map_or_else(|| Pack::off().name, |d| Pack::at(&d, manifest(&d)).name),
    }
}

static LIBRARY: OnceLock<Mutex<Library>> = OnceLock::new();
fn library() -> &'static Mutex<Library> {
    LIBRARY.get_or_init(|| {
        let mut library = Library::default();
        library.refresh_in(find_dir().as_deref());
        Mutex::new(library)
    })
}

/// Whether `rel` is available in the active art pack (without decoding it).
pub fn has(rel: &str) -> bool {
    library().lock().is_ok_and(|l| l.has_entry(rel))
}

/// The painted picture at `rel` (for example `specimens/amoeba.png`), if any.
pub fn get(rel: &str) -> Option<Arc<Picture>> {
    library().lock().ok()?.get(rel)
}

/// The current layout (defaults when there is no `layout.json`).
pub fn layout() -> Arc<Layout> {
    library()
        .lock()
        .map(|l| l.layout.clone())
        .unwrap_or_default()
}

/// Goes up whenever any painted picture appears, changes or goes away; caches
/// of anything drawn from pictures include it in their key.
pub fn generation() -> u64 {
    library().lock().map(|l| l.generation).unwrap_or(0)
}

/// Re-scan the art directory. True when something the game draws changed.
pub fn refresh() -> bool {
    let dir = find_dir();
    library()
        .lock()
        .map(|mut l| l.refresh_in(dir.as_deref()))
        .unwrap_or(false)
}

/// Bevy texture handles for square icons, rebuilt when the art changes.
#[derive(Resource, Default)]
pub struct Icons {
    generation: u64,
    handles: HashMap<(String, usize), Handle<Image>>,
}

impl Icons {
    pub fn get(
        &mut self,
        rel: &str,
        size: usize,
        images: &mut Assets<Image>,
    ) -> Option<Handle<Image>> {
        let generation = generation();
        if generation != self.generation {
            self.handles.clear();
            self.generation = generation;
        }
        let key = (rel.to_string(), size);
        if let Some(handle) = self.handles.get(&key) {
            return Some(handle.clone());
        }
        let handle = images.add(get(rel)?.square(size).to_image());
        self.handles.insert(key, handle.clone());
        Some(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pack shows only pictures inside it: a symbolic link is skipped whether it is a
    /// picture or a whole subfolder (`city -> /elsewhere` showed what lay elsewhere).
    #[cfg(unix)]
    #[test]
    fn a_pack_shows_no_pictures_through_a_symbolic_link() {
        let dir = scratch("symlinks");
        let outside = dir.join("outside");
        write_png(
            &outside.join("backdrop.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[1, 2, 3, 255],
        );
        let pack = dir.join("pack");
        fs::create_dir_all(pack.join("buildings")).unwrap();
        std::os::unix::fs::symlink(&outside, pack.join("city")).unwrap();
        std::os::unix::fs::symlink(
            outside.join("backdrop.png"),
            pack.join("buildings/home.png"),
        )
        .unwrap();
        let mut lib = Library::default();
        lib.refresh_in(Some(&pack));
        let no_home = lib.get("buildings/home.png").is_none();
        assert!(no_home, "a linked picture was shown");
        let no_water = lib.get("city/backdrop.png").is_none();
        assert!(no_water, "a picture in a linked folder was shown");
        let _ = fs::remove_dir_all(&dir);
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cytoville-art-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Pictures are shown at most 1024 px wide; a source over 4096 px only costs decode time
    /// and memory on the frame that loads it (an 8192 px square is 256 MiB decoded).
    #[test]
    fn a_picture_over_4096_px_is_not_decoded() {
        let dir = scratch("dimension");
        let path = dir.join("wide.png");
        write_png(&path, 4097, 1, png::ColorType::Grayscale, &[0; 4097]);
        let refused = load(&path, MAX_SIDE).is_none();
        assert!(refused, "a 4097 px picture was decoded");
        write_png(&path, 4096, 1, png::ColorType::Grayscale, &[0; 4096]);
        let accepted = load(&path, MAX_SIDE).is_some();
        assert!(accepted, "a 4096 px picture was refused");
        let _ = fs::remove_dir_all(&dir);
    }

    fn write_png(path: &Path, w: u32, h: u32, color: png::ColorType, data: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut encoder = png::Encoder::new(fs::File::create(path).unwrap(), w, h);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(data)
            .unwrap();
    }

    #[test]
    fn decodes_every_colour_type_to_rgba() {
        let dir = scratch("decode");
        write_png(&dir.join("a.png"), 1, 1, png::ColorType::Rgb, &[10, 20, 30]);
        write_png(&dir.join("b.png"), 1, 1, png::ColorType::Grayscale, &[77]);
        write_png(
            &dir.join("c.png"),
            1,
            1,
            png::ColorType::GrayscaleAlpha,
            &[50, 128],
        );
        write_png(
            &dir.join("d.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[1, 2, 3, 4],
        );
        assert_eq!(
            load(&dir.join("a.png"), 64).unwrap().rgba,
            [10, 20, 30, 255]
        );
        assert_eq!(
            load(&dir.join("b.png"), 64).unwrap().rgba,
            [77, 77, 77, 255]
        );
        assert_eq!(
            load(&dir.join("c.png"), 64).unwrap().rgba,
            [50, 50, 50, 128]
        );
        assert_eq!(load(&dir.join("d.png"), 64).unwrap().rgba, [1, 2, 3, 4]);
        assert!(load(&dir.join("missing.png"), 64).is_none());
        fs::write(dir.join("junk.png"), b"not a png").unwrap();
        assert!(load(&dir.join("junk.png"), 64).is_none());
        // Tests clean up after themselves: the temp folder is shared with other accounts.
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resize_does_not_bleed_colour_from_transparent_pixels() {
        // Alternating opaque red and fully transparent green pixels.
        let mut rgba = Vec::new();
        for _ in 0..4 {
            rgba.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 0]);
        }
        let out = Picture { w: 8, h: 1, rgba }.resized(2, 1);
        assert_eq!(&out.rgba[..4], &[255, 0, 0, 128]);
        assert_eq!(&out.rgba[4..8], &[255, 0, 0, 128]);
    }

    #[test]
    fn cover_fills_and_square_pads() {
        let wide = Picture {
            w: 4,
            h: 2,
            rgba: [200u8, 10, 10, 255].repeat(8),
        };
        let covered = wide.cover(3, 3);
        assert_eq!((covered.w, covered.h, covered.rgba.len()), (3, 3, 36));
        assert!(covered.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        let squared = wide.square(4);
        assert_eq!((squared.w, squared.h), (4, 4));
        // 4x2 fits as 4x2, centred: top row and bottom row stay transparent.
        let row_alpha = |row: usize| squared.rgba[row * 4 * 4 + 3];
        assert_eq!(row_alpha(0), 0);
        assert_eq!(row_alpha(1), 255);
        assert_eq!(row_alpha(3), 0);
    }

    /// A very narrow backdrop: scaling it whole before cropping would need 4 GiB.
    #[test]
    fn cover_allocates_only_the_visible_region() {
        let src = Picture {
            w: 1,
            h: 1024,
            rgba: [7u8, 8, 9, 255].repeat(1024),
        };
        let out = src.cover(1024, 900);
        assert_eq!((out.w, out.h, out.rgba.len()), (1024, 900, 1024 * 900 * 4));
        assert!(
            out.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [7, 8, 9, 255])
        );
    }

    /// The cropped resize gives the pixels that resizing and then cropping gave.
    #[test]
    fn cover_matches_resize_then_crop() {
        let src = Picture {
            w: 7,
            h: 3,
            rgba: (0..7 * 3 * 4).map(|i| (i * 37 % 251) as u8).collect(),
        };
        let (dw, dh) = (5, 8);
        let scale = (dw as f32 / 7.0).max(dh as f32 / 3.0);
        let (sw, sh) = ((7.0 * scale).ceil() as usize, (3.0 * scale).ceil() as usize);
        let big = src.resized(sw, sh);
        let (left, top) = ((sw - dw) / 2, (sh - dh) / 2);
        let want: Vec<u8> = (0..dh)
            .flat_map(|y| {
                let k = ((top + y) * sw + left) * 4;
                big.rgba[k..k + dw * 4].to_vec()
            })
            .collect();
        assert_eq!(src.cover(dw, dh).rgba, want);
    }

    #[test]
    fn over_blends_and_clips() {
        let mut dst = [0, 0, 100, 255].repeat(4); // 2x2 blue
        let src = Picture {
            w: 2,
            h: 2,
            rgba: [200, 0, 0, 255, 200, 0, 0, 0, 200, 0, 0, 0, 200, 0, 0, 255].to_vec(),
        };
        over(&mut dst, 2, 2, &src, 0, 0);
        assert_eq!(&dst[..4], &[200, 0, 0, 255]);
        assert_eq!(&dst[4..8], &[0, 0, 100, 255]);
        over(&mut dst, 2, 2, &src, 5, 5); // fully outside: no panic, no change
        over(&mut dst, 2, 2, &src, -1, -1); // overlaps one pixel only
        assert_eq!(&dst[..4], &[200, 0, 0, 255]);
    }

    #[test]
    fn art_added_changed_and_removed_while_running_is_picked_up() {
        let dir = scratch("hot");
        let mut library = Library::default();
        // No directory, then an empty one: nothing to draw, no change reported.
        assert!(!library.refresh_in(None));
        assert!(!library.refresh_in(Some(&dir)));
        assert_eq!(library.generation, 0);

        // A picture appears.
        let file = dir.join("specimens/amoeba.png");
        write_png(&file, 1, 1, png::ColorType::Rgba, &[9, 9, 9, 255]);
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(library.generation, 1);
        assert_eq!(
            library.get("specimens/amoeba.png").unwrap().rgba,
            [9, 9, 9, 255]
        );
        // Nothing moved: no change.
        assert!(!library.refresh_in(Some(&dir)));

        // It is replaced with a different size.
        write_png(
            &file,
            2,
            1,
            png::ColorType::Rgba,
            &[1, 1, 1, 255, 2, 2, 2, 255],
        );
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(library.get("specimens/amoeba.png").unwrap().w, 2);

        // A half-written upload keeps the last good picture, then recovers.
        let good = fs::read(&file).unwrap();
        fs::write(&file, &good[..good.len() / 2]).unwrap();
        assert!(!library.refresh_in(Some(&dir)));
        assert_eq!(library.get("specimens/amoeba.png").unwrap().w, 2);
        write_png(
            &file,
            1,
            2,
            png::ColorType::Rgba,
            &[7, 7, 7, 255, 8, 8, 8, 255],
        );
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(library.get("specimens/amoeba.png").unwrap().h, 2);

        // Files that are not PNGs, or sit outside the known folders, are ignored.
        fs::write(dir.join("specimens/notes.txt"), b"x").unwrap();
        fs::create_dir_all(dir.join("elsewhere")).unwrap();
        write_png(
            &dir.join("elsewhere/x.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[0, 0, 0, 255],
        );
        assert!(!library.refresh_in(Some(&dir)));
        assert!(library.get("elsewhere/x.png").is_none());

        // Removing it goes back to the code-drawn fallback.
        fs::remove_file(&file).unwrap();
        assert!(library.refresh_in(Some(&dir)));
        assert!(library.get("specimens/amoeba.png").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_pictures_are_shrunk_on_load() {
        let dir = scratch("cap");
        let data = vec![128u8; 600 * 300 * 4];
        write_png(&dir.join("big.png"), 600, 300, png::ColorType::Rgba, &data);
        let picture = load(&dir.join("big.png"), 200).unwrap();
        assert_eq!((picture.w, picture.h), (200, 100));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_defaults_and_overrides_and_hot_reload() {
        // defaults: different buildings get different sizes, nothing else changes
        let d = Layout::default();
        assert_eq!((d.node_icon, d.marker, d.portrait), (52, 48, 130));
        assert!(d.building("university").w > d.building("diner").w);
        assert_eq!(d.building("something-new").w, 180);

        let dir = scratch("layout");
        let mut library = Library::default();
        assert!(!library.refresh_in(Some(&dir)));
        assert_eq!(library.layout.marker, 48);

        // a layout file appears: partial files are fine, missing fields keep their defaults
        fs::write(
            dir.join("layout.json"),
            br#"{"marker": 72, "portrait": 170, "buildings": {"diner": {"w": 120, "dx": 5.5}}}"#,
        )
        .unwrap();
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!((library.layout.marker, library.layout.portrait), (72, 170));
        assert_eq!(library.layout.node_icon, 52);
        let diner = library.layout.building("diner");
        assert_eq!((diner.w, diner.dx, diner.dy), (120, 5.5, 0.0));
        assert_eq!(library.layout.building("gym").w, 240);

        // a half-written file keeps the last good layout, and the next good one is picked up
        fs::write(dir.join("layout.json"), br#"{"marker": 9"#).unwrap();
        library.refresh_in(Some(&dir));
        assert_eq!(library.layout.marker, 72);
        fs::write(
            dir.join("layout.json"),
            br#"{"marker": 80, "node_icon": 60}"#,
        )
        .unwrap();
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!((library.layout.marker, library.layout.node_icon), (80, 60));

        // removing it goes back to the defaults
        fs::remove_file(dir.join("layout.json")).unwrap();
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(library.layout.marker, 48);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn cycling_gets_past_an_alias_of_a_pack() {
        let root = scratch("alias");
        fs::create_dir_all(root.join("a")).unwrap();
        fs::write(root.join("a").join(MANIFEST), br#"{"name":"A"}"#).unwrap();
        std::os::unix::fs::symlink(root.join("a"), root.join("b")).unwrap();
        let packs = list_packs(Some(&root), None);
        assert_eq!(packs.len(), 3);
        for (i, pack) in packs.iter().enumerate() {
            assert_eq!(index_of(&packs, pack.dir.as_deref()), Some(i));
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_bare_art_folder_name_has_the_current_folder_as_its_parent() {
        let bare = parent_folder(Path::new("darkfield"));
        assert_eq!(bare, Some(PathBuf::from(".")));
        let nested = parent_folder(Path::new("packs/darkfield"));
        assert_eq!(nested, Some(PathBuf::from("packs")));
        assert_eq!(parent_folder(Path::new("/")), None);
    }

    #[test]
    fn manifest_fields_the_game_ignores_may_be_anything() {
        let dir = scratch("loose-manifest");
        fs::write(
            dir.join(MANIFEST),
            br#"{"name":"A","version":2,"look":["a"],"seed":7}"#,
        )
        .unwrap();
        assert_eq!(manifest(&dir).map(|m| m.name).as_deref(), Some("A"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_all_absolute_position_order_and_anchor() {
        let layout: Layout = serde_json::from_str(
            r#"{"all": {"w": 400, "ax": 0.5, "ay": 0.75},
                "buildings": {"gym": {"x": 100.0, "y": 200.0, "z": 3},
                              "diner": {"w": 100, "ay": 0.5, "dy": -7.0}}}"#,
        )
        .unwrap();
        let gym = layout.building("gym");
        assert_eq!(
            (gym.w, gym.x, gym.y, gym.z, gym.ay),
            (400, Some(100.0), Some(200.0), 3, 0.75)
        );
        let diner = layout.building("diner");
        assert_eq!(
            (diner.w, diner.ay, diner.dy, diner.x, diner.z),
            (100, 0.5, -7.0, None, 0)
        );
        // no `all` and nothing set: the per-id built-in width and the centre anchor
        let plain = Layout::default().building("university");
        assert_eq!((plain.w, plain.ax, plain.ay), (260, 0.5, 0.5));
    }

    #[test]
    fn layout_plates() {
        // off by default: existing layouts keep their plates where they were
        let d = Layout::default();
        assert!(!d.plates_side && d.plates.is_empty());
        let layout: Layout = serde_json::from_str(
            r#"{"plates_side": true,
                "plates": {"gym": {"dx": 4.5, "dy": -3, "align": "left"},
                           "diner": {"align": "center"}}}"#,
        )
        .unwrap();
        assert!(layout.plates_side);
        assert_eq!(
            layout.plates["gym"],
            Plate {
                dx: Some(4.5),
                dy: Some(-3.0),
                align: Some(Align::Left),
            }
        );
        assert_eq!(
            layout.plates["diner"],
            Plate {
                dx: None,
                dy: None,
                align: Some(Align::Center),
            }
        );
        // an unknown alignment is a bad file (the last good layout is kept)
        assert!(
            serde_json::from_str::<Layout>(r#"{"plates": {"gym": {"align": "middle"}}}"#).is_err()
        );
    }

    /// Two packs whose files have the same names, sizes and times (a pack made by copying
    /// another and repainting): switching must load the new pictures and the new layout, and a
    /// file the new pack lacks must go back to the code-drawn art, not keep the old pack's.
    #[test]
    fn switching_packs_keeps_nothing_of_the_old_pack() {
        let root = scratch("switch");
        let (a, b) = (root.join("a"), root.join("b"));
        write_png(
            &a.join("specimens/amoeba.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[1, 1, 1, 255],
        );
        write_png(
            &a.join("city/backdrop.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[5, 5, 5, 255],
        );
        fs::write(a.join("layout.json"), br#"{"marker": 70}"#).unwrap();
        write_png(
            &b.join("specimens/amoeba.png"),
            1,
            1,
            png::ColorType::Rgba,
            &[2, 2, 2, 255],
        );
        // same length and modification time as a's file
        let meta = fs::metadata(a.join("specimens/amoeba.png")).unwrap();
        let when = meta.modified().unwrap();
        fs::File::options()
            .write(true)
            .open(b.join("specimens/amoeba.png"))
            .unwrap()
            .set_modified(when)
            .unwrap();
        let mut library = Library::default();
        assert!(library.refresh_in(Some(&a)));
        assert_eq!(
            library.get("specimens/amoeba.png").unwrap().rgba,
            [1, 1, 1, 255]
        );
        assert_eq!(library.layout.marker, 70);
        let before = library.generation;
        assert!(library.refresh_in(Some(&b)));
        assert!(library.generation > before);
        assert_eq!(
            library.get("specimens/amoeba.png").unwrap().rgba,
            [2, 2, 2, 255]
        );
        let no_backdrop = library.get("city/backdrop.png").is_none();
        assert!(no_backdrop, "b has no backdrop: code-drawn water");
        let marker = library.layout.marker;
        assert_eq!(marker, 48, "b has no layout.json: the defaults, not a's");
        // switching to the code-drawn art clears everything; back to a loads a again
        assert!(library.refresh_in(None));
        assert!(library.get("specimens/amoeba.png").is_none());
        assert!(library.refresh_in(Some(&a)));
        assert_eq!(library.layout.marker, 70);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn packs_are_folders_with_a_manifest_then_the_start_art_then_code_drawn() {
        let root = scratch("packs");
        for (dir, manifest) in [
            (
                "papercut_iso",
                Some(r#"{"name": "Papercut", "look": "papercut", "version": "1", "seeds": [1]}"#),
            ),
            ("darkfield_iso", Some(r#"{"name": "  "}"#)),
            ("isometric", None),
            ("broken", Some("{not json")),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            if let Some(text) = manifest {
                fs::write(root.join(dir).join(MANIFEST), text).unwrap();
            }
        }
        fs::write(root.join("notes.txt"), b"x").unwrap();
        let packs = list_packs(Some(&root), None);
        let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["darkfield_iso", "papercut_iso", OFF]);
        let n = &packs[0].name;
        assert_eq!(n, "darkfield_iso", "a blank name falls back to the folder");
        assert_eq!(packs[1].name, "Papercut");
        assert_eq!(packs[2].dir, None);
        // the art the game started with is listed once, also when it has no manifest
        let with_start = list_packs(Some(&root), Some(&root.join("isometric")));
        assert_eq!(
            with_start.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["darkfield_iso", "papercut_iso", "isometric", OFF]
        );
        let listed_count = list_packs(Some(&root), Some(&root.join("papercut_iso"))).len();
        assert_eq!(listed_count, 3);
        // no packs root at all: the start art and the code-drawn art
        assert_eq!(list_packs(None, None), [Pack::off()]);
        // names resolve to packs; unknown names do not
        assert_eq!(resolve("papercut_iso", &packs).unwrap().name, "Papercut");
        assert_eq!(resolve("off", &packs).unwrap().dir, None);
        assert!(resolve("missing", &packs).is_none());
        let bad_missing = resolve("broken", &packs).is_none();
        assert!(bad_missing, "a bad manifest is not a pack");
        let isometric = root.join("isometric");
        let by_path = resolve(isometric.to_str().unwrap(), &packs).unwrap();
        assert_eq!(
            by_path.id,
            isometric.to_str().unwrap(),
            "a folder outside the list is saved as its path"
        );
        assert_eq!(by_path.dir.as_deref(), Some(isometric.as_path()));
        assert_eq!(
            resolve(root.join("papercut_iso").to_str().unwrap(), &packs)
                .unwrap()
                .id,
            "papercut_iso"
        );
        assert_eq!(index_of(&packs, Some(&root.join("papercut_iso"))), Some(1));
        assert_eq!(index_of(&packs, None), Some(2));
        assert_eq!(index_of(&packs, Some(&root.join("isometric"))), None);
        let _ = fs::remove_dir_all(&root);
    }

    /// `--art-pack <path>` with a folder outside the packs root: it is the first entry of the
    /// cycle, so F7 from it goes to the first pack and Shift+F7 from there comes back to it.
    #[test]
    fn a_pack_given_by_path_at_launch_is_first_in_the_cycle() {
        let root = scratch("launch");
        let elsewhere = scratch("launch-elsewhere");
        let dirs = [
            root.join("darkfield_iso"),
            root.join("papercut_iso"),
            elsewhere.join("mine"),
        ];
        for dir in dirs {
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join(MANIFEST), r#"{"name": "x"}"#).unwrap();
        }
        let listed = list_packs(Some(&root), None);
        let mine = resolve(elsewhere.join("mine").to_str().unwrap(), &listed).unwrap();
        let packs = with_launch(listed.clone(), Some(&mine));
        let ids: Vec<&str> = packs.iter().map(|p| p.id.as_str()).collect();
        let expected = [mine.id.as_str(), "darkfield_iso", "papercut_iso", OFF];
        assert_eq!(ids, expected);
        let start = index_of(&packs, mine.dir.as_deref());
        assert_eq!(start, Some(0));
        assert_eq!(step(packs.len(), start, true), 1);
        let back = step(packs.len(), Some(1), false);
        assert_eq!(back, 0, "Shift+F7 returns to the launch pack");
        // the saved id finds the same folder at the next start
        assert_eq!(resolve(&mine.id, &packs).unwrap().dir, mine.dir);
        // a launch pack that is already listed, or the code-drawn art, is not added twice
        assert_eq!(with_launch(listed.clone(), Some(&listed[1])), listed);
        assert_eq!(with_launch(listed.clone(), Some(&Pack::off())), listed);
        assert_eq!(with_launch(listed.clone(), None), listed);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&elsewhere);
    }

    /// A `layout.json` that would crash the map (a zero-sized sprite panics in `square`), exhaust
    /// memory (a sprite four billion pixels wide) or stall it (a road wider than the map, a route
    /// or outline that runs off to 3e38, which `resample` and `Canvas::line` walk pixel by pixel)
    /// is refused like a half-written file. So is a file far larger than any layout.
    #[test]
    fn a_layout_that_would_crash_or_stall_the_map_is_refused() {
        for (k, bad) in [
            r#"{"marker": 70, "node_icon": 0}"#,
            r#"{"marker": 70, "all": {"w": 0}}"#,
            r#"{"marker": 70, "buildings": {"gym": {"w": 4000000000}}}"#,
            r#"{"marker": 0}"#,
            r#"{"marker": 70, "roads": {"width": 1e9}}"#,
            concat!(
                r#"{"marker": 70, "roads": {"grid": true,"#,
                r#" "routes": {"university|home": [[0, 0], [3e38, 0]]}}}"#,
            ),
            r#"{"marker": 70, "nodes": {"home": [3e38, 5]}}"#,
            r#"{"marker": 70, "debug": {"show": true, "bases": {"home": [[0, 0], [0, 3e38]]}}}"#,
        ]
        .into_iter()
        .enumerate()
        {
            let dir = scratch(&format!("hostile-{k}"));
            fs::write(dir.join("layout.json"), bad).unwrap();
            let mut library = Library::default();
            library.refresh_in(Some(&dir));
            assert_eq!(library.layout.marker, 48, "accepted {bad}");
            let _ = fs::remove_dir_all(&dir);
        }
        let dir = scratch("hostile-big");
        let mut big = br#"{"marker": 70}"#.to_vec();
        big.resize(5 << 20, b' ');
        fs::write(dir.join("layout.json"), &big).unwrap();
        let mut library = Library::default();
        library.refresh_in(Some(&dir));
        assert_eq!(library.layout.marker, 48, "read a 5 MiB layout");
        // the shapes real packs use are still read
        let valid_layout = concat!(
            r#"{"node_icon": 84, "marker": 80, "portrait": 190,"#,
            r#" "icon_opacity": 0.6, "plate_opacity": 0.4,"#,
            r#" "roads": {"grid": true, "under": true, "width": 8, "handle": 0.26,"#,
            r#" "routes": {"university|home": [[148.5, 176.4], [300, 250], [534.6, 398.3]]}},"#,
            r#" "all": {"w": 323, "ax": 0.5, "ay": 0.7292},"#,
            r#" "buildings": {"home": {"x": 534.6, "y": 398.3, "z": 4},"#,
            r#" "gym": {"dx": -12, "dy": 30}},"#,
            r#" "nodes": {"home": [52.2, 44.3]}, "plates": {"gym": {"dx": 4.5, "dy": -3}},"#,
            r#" "debug": {"show": false,"#,
            r#" "bases": {"home": [[530.9, 365.3], [586.9, 393.3], [530.9, 421.4]]}}}"#,
        );
        fs::write(dir.join("layout.json"), valid_layout.as_bytes()).unwrap();
        library.refresh_in(Some(&dir));
        assert_eq!((library.layout.marker, library.layout.node_icon), (80, 84));
        let _ = fs::remove_dir_all(&dir);
        // squaring to nothing gives a one-pixel picture, not a panic
        let one = Picture {
            w: 1,
            h: 1,
            rgba: vec![1, 2, 3, 255],
        };
        assert_eq!((one.square(0).w, one.square(0).h), (1, 1));
    }

    #[test]
    fn stepping_through_packs_wraps_both_ways() {
        assert_eq!(step(3, Some(0), true), 1);
        assert_eq!(step(3, Some(2), true), 0);
        assert_eq!(step(3, Some(0), false), 2);
        assert_eq!(step(3, None, true), 0);
        assert_eq!(step(3, None, false), 2);
        assert_eq!(step(1, Some(0), true), 0);
        assert_eq!(step(0, None, true), 0);
    }

    /// The settings store a pack by its id, so every listed pack needs its own id that leads
    /// back to it: a pack folder named `off`, a pack named like the start art (`art-packs/art`
    /// beside `assets/art`) and a folder whose name is not UTF-8 all came back as another pack.
    #[test]
    fn every_pack_has_an_id_of_its_own_that_resolves_to_it() {
        let root = scratch("ids");
        let mut names = vec!["art".to_string(), "off".into(), "papercut".into()];
        for name in &names {
            fs::create_dir_all(root.join(name)).unwrap();
            fs::write(root.join(name).join(MANIFEST), "{}").unwrap();
        }
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            for raw in [b"pack\xff".as_slice(), b"pack\xfe".as_slice()] {
                let odd = root.join(std::ffi::OsStr::from_bytes(raw));
                fs::create_dir_all(&odd).unwrap();
                fs::write(odd.join(MANIFEST), "{}").unwrap();
            }
            names.push("pack-ff".into());
            names.push("pack-fe".into());
        }
        let start = scratch("ids-start").join("art");
        fs::create_dir_all(&start).unwrap();
        let packs = list_packs(Some(&root), Some(&start));
        assert_eq!(packs.len(), names.len() + 2, "{packs:?}");
        // Both colliding "art" folders get path IDs so neither steals the bare name "art".
        assert!(packs.iter().all(|p| p.id != "art"));
        for pack in &packs {
            assert_eq!(
                packs.iter().filter(|p| p.id == pack.id).count(),
                1,
                "id {:?} is shared: {packs:?}",
                pack.id
            );
            let back = resolve(&pack.id, &packs)
                .unwrap_or_else(|| panic!("id {:?} resolves to nothing", pack.id));
            assert_eq!(back.dir, pack.dir, "id {:?}", pack.id);
        }
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(start.parent().unwrap());
    }

    /// A pack is someone else's folder: a `pack.json` or `layout.json` that is not a regular
    /// file (a FIFO here; a link to `/dev/zero` likewise) must be ignored, not block the game
    /// (opening a FIFO waits for a writer) or be read without end.
    #[cfg(unix)]
    #[test]
    fn a_pack_file_that_is_not_a_regular_file_never_blocks_the_game() {
        let dir = scratch("fifo");
        for name in [MANIFEST, "layout.json"] {
            let made = std::process::Command::new("mkfifo")
                .arg(dir.join(name))
                .status()
                .unwrap();
            assert!(made.success());
        }
        let (done, result) = std::sync::mpsc::channel();
        let pack = dir.clone();
        std::thread::spawn(move || {
            let manifest = manifest(&pack);
            let mut library = Library::default();
            library.refresh_in(Some(&pack));
            let _ = done.send((manifest, library.layout.marker));
        });
        let (manifest, marker) = result
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("reading the pack blocked on a FIFO");
        assert_eq!(manifest, None);
        assert_eq!(marker, 48, "the default layout");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn square_and_over_preserve_straight_alpha_on_transparent_canvas() {
        let src = Picture {
            w: 2,
            h: 1,
            rgba: vec![200, 100, 50, 128, 40, 80, 160, 200],
        };
        let squared = src.square(2);
        // 2x1 centered vertically on 2x2 leaves row 0 filled and row 1 transparent.
        assert_eq!(&squared.rgba[..8], &[200, 100, 50, 128, 40, 80, 160, 200]);
        assert_eq!(&squared.rgba[8..16], &[0; 8]);

        let mut dst = vec![0; 2 * 2 * 4];
        over(&mut dst, 2, 2, &src, 0, 1);
        assert_eq!(&dst[8..16], &[200, 100, 50, 128, 40, 80, 160, 200]);

        // blit_square matches square + with_opacity + over and crops oversized sides cheaply.
        let mut a = vec![25u8; 8 * 6 * 4];
        let mut b = a.clone();
        let fitted = src.square(4).with_opacity(0.5);
        over(&mut a, 8, 6, &fitted, 2, -1);
        src.blit_square(&mut b, 8, 6, 4, 2, -1, 0.5);
        assert_eq!(a, b);
        let started = std::time::Instant::now();
        src.blit_square(&mut b, 8, 6, 4096, -1000, -1000, 1.0);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn replacement_with_same_size_and_timestamp_is_detected() {
        let dir = scratch("same-stamp");
        let pic = dir.join("specimens/amoeba.png");
        let layout = dir.join("layout.json");
        write_png(&pic, 1, 1, png::ColorType::Rgba, &[10, 20, 30, 255]);
        fs::write(&layout, br#"{"marker": 60}"#).unwrap();
        let pic_len = fs::metadata(&pic).unwrap().len();
        let pic_time = fs::metadata(&pic).unwrap().modified().unwrap();
        let lay_time = fs::metadata(&layout).unwrap().modified().unwrap();

        let mut library = Library::default();
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(
            library.get("specimens/amoeba.png").unwrap().rgba,
            [10, 20, 30, 255]
        );
        assert_eq!(library.layout.marker, 60);

        // Overwrite in place with different contents of the exact same byte length and timestamp.
        write_png(&pic, 1, 1, png::ColorType::Rgba, &[40, 50, 60, 255]);
        assert_eq!(fs::metadata(&pic).unwrap().len(), pic_len);
        fs::File::options()
            .write(true)
            .open(&pic)
            .unwrap()
            .set_modified(pic_time)
            .unwrap();
        fs::write(&layout, br#"{"marker": 75}"#).unwrap();
        fs::File::options()
            .write(true)
            .open(&layout)
            .unwrap()
            .set_modified(lay_time)
            .unwrap();

        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(
            library.get("specimens/amoeba.png").unwrap().rgba,
            [40, 50, 60, 255]
        );
        assert_eq!(library.layout.marker, 75);
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn failed_scan_does_not_discard_cached_artwork() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("scan-fail");
        let file = dir.join("specimens/amoeba.png");
        write_png(&file, 1, 1, png::ColorType::Rgba, &[9, 9, 9, 255]);
        let mut library = Library::default();
        assert!(library.refresh_in(Some(&dir)));
        assert!(library.get("specimens/amoeba.png").is_some());

        let subdir = dir.join("specimens");
        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read_dir(&subdir).is_err() {
            assert!(!library.refresh_in(Some(&dir)));
            assert!(
                library.get("specimens/amoeba.png").is_some(),
                "unreadable folder dropped cached picture"
            );
        }
        fs::set_permissions(&subdir, fs::Permissions::from_mode(0o755)).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn decoded_pack_memory_stays_bounded_and_loads_on_demand() {
        let dir = scratch("budget");
        let row = vec![42u8; 512 * 512 * 4];
        for i in 0..105 {
            write_png(
                &dir.join(format!("buildings/b{i:03}.png")),
                512,
                512,
                png::ColorType::Rgba,
                &row,
            );
        }
        let mut library = Library::default();
        assert!(library.refresh_in(Some(&dir)));
        let decoded = library.decoded_bytes();
        assert_eq!(decoded, 0, "refresh must not eagerly decode all images");
        for i in 0..105 {
            let rel = format!("buildings/b{i:03}.png");
            assert!(library.get(&rel).is_some());
            assert!(library.decoded_bytes() <= MAX_PACK_DECODED_BYTES);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn packs_root_discovers_art_packs_without_assets_art() {
        let dir = scratch("no-default-art");
        let packs = dir.join("assets/art-packs");
        fs::create_dir_all(&packs).unwrap();
        assert_eq!(
            find_asset_dir_in(std::slice::from_ref(&dir), "assets/art"),
            None
        );
        let found = find_asset_dir_in(std::slice::from_ref(&dir), "assets/art-packs");
        assert_eq!(found, Some(packs));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_preserves_whitespace_and_accepts_relative_directories() {
        let dir = scratch("resolve-rel");
        let padded = dir.join("paper ");
        fs::create_dir_all(&padded).unwrap();
        fs::write(padded.join(MANIFEST), br#"{"name":"Padded"}"#).unwrap();
        let packs = list_packs(Some(&dir), None);
        assert_eq!(resolve("paper ", &packs).unwrap().name, "Padded");
        assert!(resolve("paper", &packs).is_none());

        if Path::new("crates").is_dir() {
            assert_eq!(resolve("crates", &packs).unwrap().id, "crates");
            assert_eq!(resolve("crates/", &packs).unwrap().id, "crates/");
            let shadowed = vec![Pack {
                id: "crates".into(),
                name: "Listed".into(),
                dir: Some(padded.clone()),
            }];
            assert_eq!(resolve("crates", &shadowed).unwrap().name, "Listed");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_manifest_is_ignored() {
        let dir = scratch("manifest-symlink");
        let outside = dir.join("outside.json");
        fs::write(&outside, br#"{"name": "Escaped"}"#).unwrap();
        let pack = dir.join("pack");
        fs::create_dir_all(&pack).unwrap();
        std::os::unix::fs::symlink(&outside, pack.join(MANIFEST)).unwrap();
        assert_eq!(manifest(&pack), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn uppercase_png_extension_is_loaded_under_lowercase_key() {
        let dir = scratch("upper-png");
        let pic = dir.join("specimens/amoeba.PNG");
        write_png(&pic, 1, 1, png::ColorType::Rgba, &[11, 22, 33, 255]);
        let mut library = Library::default();
        assert!(library.refresh_in(Some(&dir)));
        assert!(library.has_entry("specimens/amoeba.png"));
        let loaded = library.get("specimens/amoeba.png").unwrap();
        assert_eq!(loaded.rgba, [11, 22, 33, 255]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_budget_rotates_across_polls() {
        let dir = scratch("hash-rotate");
        let a = dir.join("specimens/a.png");
        let b = dir.join("specimens/b.png");
        write_png(&a, 1, 1, png::ColorType::Rgba, &[1, 2, 3, 255]);
        write_png(&b, 1, 1, png::ColorType::Rgba, &[10, 20, 30, 255]);
        let len_a = fs::metadata(&a).unwrap().len();
        let len_b = fs::metadata(&b).unwrap().len();
        let time_b = fs::metadata(&b).unwrap().modified().unwrap();
        let budget = len_a.max(len_b);
        let mut library = Library::default();
        assert!(library.refresh_with_budget(Some(&dir), budget));
        let loaded_b = library.get("specimens/b.png").unwrap();
        assert_eq!(loaded_b.rgba, [10, 20, 30, 255]);

        // Overwrite `b` in place with matching length and timestamp after `a` spent poll 1's budget.
        write_png(&b, 1, 1, png::ColorType::Rgba, &[11, 21, 31, 255]);
        assert_eq!(fs::metadata(&b).unwrap().len(), len_b);
        fs::File::options()
            .write(true)
            .open(&b)
            .unwrap()
            .set_modified(time_b)
            .unwrap();
        assert!(library.refresh_with_budget(Some(&dir), budget));
        let reloaded_b = library.get("specimens/b.png").unwrap();
        assert_eq!(reloaded_b.rgba, [11, 21, 31, 255]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dense_folder_bounds_scanned_candidates() {
        let dir = scratch("dense");
        let sub = dir.join("buildings");
        fs::create_dir_all(&sub).unwrap();
        for i in 0..=MAX_PACK_FILES {
            fs::write(sub.join(format!("b{i:04}.png")), b"").unwrap();
        }
        let mut library = Library::default();
        assert!(library.refresh_in(Some(&dir)));
        assert_eq!(library.entries.len(), MAX_PACK_FILES);
        let _ = fs::remove_dir_all(&dir);
    }
}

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
use bevy::{
    asset::RenderAssetUsages,
    prelude::*,
    render::render_resource::{Extent3d, TextureDimension, TextureFormat},
};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::BufReader,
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
/// Pictures are shrunk on load so forty large files cannot exhaust memory.
const MAX_SIDE_CITY: usize = 1024;
const MAX_SIDE_BUILDING: usize = 768;
const MAX_SIDE: usize = 512;
const MAX_FILE_BYTES: u64 = 48 << 20;
const MAX_DIMENSION: u32 = 8192;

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
        let mut out = vec![0u8; dw * dh * 4];
        for dy in 0..dh {
            let y0 = dy * self.h / dh;
            let y1 = ((dy + 1) * self.h).div_ceil(dh).clamp(y0 + 1, self.h);
            for dx in 0..dw {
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
                    let o = (dy * dw + dx) * 4;
                    out[o] = (r / a + 0.5) as u8;
                    out[o + 1] = (g / a + 0.5) as u8;
                    out[o + 2] = (b / a + 0.5) as u8;
                    out[o + 3] = (a / n + 0.5) as u8;
                }
            }
        }
        Picture {
            w: dw,
            h: dh,
            rgba: out,
        }
    }

    /// Scale to fill `dw` x `dh` exactly, keeping the aspect and cropping the
    /// overflow equally on both sides.
    pub fn cover(&self, dw: usize, dh: usize) -> Picture {
        let scale = (dw as f32 / self.w as f32).max(dh as f32 / self.h as f32);
        let sw = ((self.w as f32 * scale).ceil() as usize).max(dw);
        let sh = ((self.h as f32 * scale).ceil() as usize).max(dh);
        let big = self.resized(sw, sh);
        let (left, top) = ((sw - dw) / 2, (sh - dh) / 2);
        let mut rgba = Vec::with_capacity(dw * dh * 4);
        for y in 0..dh {
            let k = ((top + y) * sw + left) * 4;
            rgba.extend_from_slice(&big.rgba[k..k + dw * 4]);
        }
        Picture { w: dw, h: dh, rgba }
    }

    /// Scale to fit inside `size` x `size`, keeping the aspect, centred on a
    /// transparent square.
    pub fn square(&self, size: usize) -> Picture {
        let scale = (size as f32 / self.w as f32).min(size as f32 / self.h as f32);
        let fw = ((self.w as f32 * scale).round() as usize).clamp(1, size);
        let fh = ((self.h as f32 * scale).round() as usize).clamp(1, size);
        let fit = self.resized(fw, fh);
        let mut canvas = Picture {
            w: size,
            h: size,
            rgba: vec![0; size * size * 4],
        };
        over(
            &mut canvas.rgba,
            size,
            size,
            &fit,
            ((size - fw) / 2) as i32,
            ((size - fh) / 2) as i32,
        );
        canvas
    }

    /// The same picture with its alpha scaled by `opacity` (0..1).
    pub fn with_opacity(&self, opacity: f32) -> Picture {
        let o = opacity.clamp(0., 1.);
        let mut rgba = self.rgba.clone();
        for px in rgba.chunks_exact_mut(4) {
            px[3] = (px[3] as f32 * o).round() as u8;
        }
        Picture { w: self.w, h: self.h, rgba }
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

/// Alpha-composite `src` onto an RGBA8 buffer with its top-left at (`left`, `top`).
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
            let a = src.rgba[k + 3] as u32;
            if a == 0 {
                continue;
            }
            let o = (y as usize * dw + x as usize) * 4;
            for c in 0..3 {
                dst[o + c] = ((src.rgba[k + c] as u32 * a + dst[o + c] as u32 * (255 - a) + 127)
                    / 255) as u8;
            }
            dst[o + 3] = (a + dst[o + 3] as u32 * (255 - a) / 255) as u8;
        }
    }
}

fn load(path: &Path, cap: usize) -> Option<Picture> {
    if fs::metadata(path).ok()?.len() > MAX_FILE_BYTES {
        return None;
    }
    let mut decoder = png::Decoder::new(BufReader::new(fs::File::open(path).ok()?));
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
            for p in src.chunks_exact(3) {
                rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
            }
        }
        png::ColorType::Grayscale => {
            for &g in src {
                rgba.extend_from_slice(&[g, g, g, 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for p in src.chunks_exact(2) {
                rgba.extend_from_slice(&[p[0], p[0], p[0], p[1]]);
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
        Self { grid: false, under: false, width: 8.0, handle: 0.36, routes: HashMap::new() }
    }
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
    /// Side of the big portrait in the map's corner.
    pub portrait: u32,
    /// Defaults for every building (for example one shared width and anchor for an isometric set).
    pub all: Placement,
    pub buildings: HashMap<String, Placement>,
    /// Where each district's node (its icon, name plate, roads and the travelling cells) stands,
    /// in percent of the map. Lets an isometric layout put every node on its building's front corner.
    pub nodes: HashMap<String, [f32; 2]>,
    pub roads: Roads,
    pub debug: Debug,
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
        }
    }
}
impl Layout {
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

type Stamp = (SystemTime, u64);
struct Entry {
    stamp: Stamp,
    picture: Option<Arc<Picture>>,
}

/// The pictures found in one art directory, and a counter that goes up
/// whenever what the game would draw changes.
pub struct Library {
    entries: BTreeMap<String, Entry>,
    generation: u64,
    layout: Arc<Layout>,
    layout_stamp: Option<Stamp>,
}

impl Library {
    /// Re-read `dir` and report whether any picture appeared, changed or went
    /// away. A file that fails to decode (a half-written upload, say) keeps the
    /// last good picture, and is tried again as soon as its size or time moves.
    pub fn refresh_in(&mut self, dir: Option<&Path>) -> bool {
        let mut seen: BTreeMap<String, Stamp> = BTreeMap::new();
        if let Some(dir) = dir {
            for sub in SUBDIRS {
                let Ok(files) = fs::read_dir(dir.join(sub)) else {
                    continue;
                };
                for file in files.flatten() {
                    let path = file.path();
                    let is_png = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    let Ok(meta) = file.metadata() else { continue };
                    let Ok(modified) = meta.modified() else {
                        continue;
                    };
                    if is_png && meta.is_file() {
                        seen.insert(format!("{sub}/{name}"), (modified, meta.len()));
                    }
                }
            }
        }
        let mut changed = false;
        // layout.json: re-read when it changes; an unreadable (half-written) file keeps the last good one.
        let layout_path = dir.map(|d| d.join("layout.json"));
        let stamp = layout_path
            .as_ref()
            .and_then(|p| fs::metadata(p).ok())
            .and_then(|m| Some((m.modified().ok()?, m.len())));
        if stamp != self.layout_stamp {
            match (&stamp, &layout_path) {
                (Some(_), Some(path)) => {
                    if let Some(layout) = fs::read_to_string(path)
                        .ok()
                        .and_then(|t| serde_json::from_str::<Layout>(&t).ok())
                    {
                        self.layout = Arc::new(layout);
                        changed = true;
                    }
                }
                _ => {
                    self.layout = Arc::new(Layout::default());
                    changed = true;
                }
            }
            self.layout_stamp = stamp;
        }
        let gone: Vec<String> = self
            .entries
            .keys()
            .filter(|k| !seen.contains_key(*k))
            .cloned()
            .collect();
        for key in gone {
            changed |= self
                .entries
                .remove(&key)
                .is_some_and(|e| e.picture.is_some());
        }
        for (rel, stamp) in seen {
            if self.entries.get(&rel).is_some_and(|e| e.stamp == stamp) {
                continue;
            }
            let cap = if rel.starts_with("city/") {
                MAX_SIDE_CITY
            } else if rel.starts_with("buildings/") {
                MAX_SIDE_BUILDING
            } else {
                MAX_SIDE
            };
            let fresh = dir.and_then(|d| load(&d.join(&rel), cap)).map(Arc::new);
            changed |= fresh.is_some();
            let picture = fresh.or_else(|| self.entries.get(&rel).and_then(|e| e.picture.clone()));
            self.entries.insert(rel, Entry { stamp, picture });
        }
        if changed {
            self.generation += 1;
        }
        changed
    }

    pub fn get(&self, rel: &str) -> Option<Arc<Picture>> {
        self.entries.get(rel)?.picture.clone()
    }
}

impl Default for Library {
    fn default() -> Self {
        Self {
            entries: BTreeMap::new(),
            generation: 0,
            layout: Arc::new(Layout::default()),
            layout_stamp: None,
        }
    }
}

fn find_dir() -> Option<PathBuf> {
    let forced = std::env::var_os("CYTOVILLE_ART");
    // Unit tests never read the repository's real art unless they ask to.
    if cfg!(test) && forced.is_none() {
        return None;
    }
    if let Some(value) = forced {
        return (!value.is_empty() && value != "off").then(|| PathBuf::from(value));
    }
    let mut candidates = vec![PathBuf::from("assets/art")];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join("assets/art"));
        if let Some(root) = dir.parent().and_then(Path::parent) {
            candidates.push(root.join("assets/art"));
        }
    }
    candidates.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/art"));
    candidates.into_iter().find(|p| p.is_dir())
}

static LIBRARY: OnceLock<Mutex<Library>> = OnceLock::new();
fn library() -> &'static Mutex<Library> {
    LIBRARY.get_or_init(|| {
        let mut library = Library::default();
        library.refresh_in(find_dir().as_deref());
        Mutex::new(library)
    })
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

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cytoville-art-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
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
        assert!(covered.rgba.chunks_exact(4).all(|p| p[3] == 255));
        let squared = wide.square(4);
        assert_eq!((squared.w, squared.h), (4, 4));
        // 4x2 fits as 4x2, centred: top row and bottom row stay transparent.
        assert_eq!(squared.rgba[3], 0);
        assert_eq!(squared.rgba[(1 * 4) * 4 + 3], 255);
        assert_eq!(squared.rgba[(3 * 4) * 4 + 3], 0);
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
}

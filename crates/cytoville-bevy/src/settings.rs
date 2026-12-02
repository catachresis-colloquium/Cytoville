// SPDX-License-Identifier: AGPL-3.0-or-later
//! Local presentation preferences; authoritative game configuration is separate.
use super::{BG, Click, INK, MINT, PANEL, Session, button, column, text};
use bevy::{
    prelude::*,
    render::renderer::RenderAdapterInfo,
    window::{MonitorSelection, PresentMode, WindowMode},
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
type ResearchResult = Result<cytoville_runtime::research::HarnessReceipt, String>;
type ResearchInbox = std::sync::Mutex<std::sync::mpsc::Receiver<ResearchResult>>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Performance,
    Accessibility,
    Video,
    Game,
    Players,
    Server,
}
impl Tab {
    pub const ALL: [Self; 6] = [
        Self::Performance,
        Self::Accessibility,
        Self::Video,
        Self::Game,
        Self::Players,
        Self::Server,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Performance => "Performance",
            Self::Accessibility => "Accessibility",
            Self::Video => "Video",
            Self::Game => "Game",
            Self::Players => "Players",
            Self::Server => "Server",
        }
    }
    pub fn next(self, offset: usize) -> Self {
        Self::ALL
            [(Self::ALL.iter().position(|t| *t == self).unwrap_or(0) + offset) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preference {
    FrameQueue,
    Contrast,
    Motion,
    Music,
    Vsync,
    Fullscreen,
    Border,
    Resolution,
    Adiabatic,
    Weevil,
    AiCapability,
    AiName,
    ArtPack,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    pub difficulty: usize,
    pub rival: cytoville_runtime::RivalSettings,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub music: bool,
    pub vsync: bool,
    pub fullscreen: bool,
    pub decorated: bool,
    pub resolution: usize,
    pub frame_queue: u32,
    /// The art pack chosen while playing (`art::Pack::id`); none: the art the game finds by itself.
    /// Kept in its own file beside the settings file ([`art_pack_path`]), never in this one: this
    /// struct denies unknown fields, so a build without art packs would reject a settings file
    /// that names it and fall back to defaults for every setting.
    #[serde(skip)]
    pub art_pack: Option<String>,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            difficulty: 1,
            rival: Default::default(),
            high_contrast: false,
            reduced_motion: false,
            music: true,
            vsync: true,
            fullscreen: false,
            decorated: true,
            resolution: 0,
            frame_queue: 0,
            art_pack: None,
        }
    }
}

#[derive(Resource, Default)]
pub struct Settings {
    pub open: bool,
    pub tab: Tab,
    pub selected: usize,
    pub contribute: bool,
    pub notice: String,
    pub research_open: bool,
    pub preferences: Preferences,
    pub adapter: String,
    pub focus: usize,
    pub edit_ai_name: Option<String>,
    pub research_summary: String,
    pub research_pending: Option<ResearchInbox>,
    pub(crate) path: Option<PathBuf>,
    pub(crate) apply_pending: bool,
    pub(crate) last_video: Option<(bool, bool, bool, usize, u32)>,
}

impl Settings {
    pub fn start_research(&mut self, runtime: &cytoville_runtime::Runtime, seat: usize) {
        if self.research_pending.is_some() {
            return;
        }
        let districts = ["university", "solar", "detritus", "diner"];
        let Some(actor) = runtime.game.actors.get(seat) else {
            return;
        };
        let mut costs = [0; 4];
        for (i, district) in districts.iter().enumerate() {
            let Some(cost) = cytoville_core::rules::travel_cost(&runtime.content, actor, district)
            else {
                self.research_summary = "This content package lacks a harness district.".into();
                return;
            };
            costs[i] = cost;
        }
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        match std::thread::Builder::new()
            .name("cytoville-research".into())
            .spawn(move || {
                let _ = send.send(cytoville_runtime::research::run_local_harness(costs));
            }) {
            Ok(_) => {
                self.research_pending = Some(std::sync::Mutex::new(receive));
                self.research_summary = "Running bounded CPU reference checks…".into();
            }
            Err(error) => self.research_summary = format!("Cannot start local harness: {error}"),
        }
    }
    pub fn load(path: PathBuf) -> Self {
        let mut result = Self {
            path: Some(path.clone()),
            apply_pending: true,
            ..default()
        };
        match read_capped(&path, 16 * 1024) {
            Ok(bytes) => {
                match serde_json::from_slice::<Preferences>(&bytes) {
                    Ok(prefs)
                        if prefs.resolution < 3
                            && prefs.frame_queue <= 3
                            && prefs.difficulty < 3
                            && prefs.rival.validate().is_ok() =>
                    {
                        result.preferences = prefs
                    }
                    _ => result.notice = "Saved settings were invalid; using defaults.".into(),
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
                result.notice = "Saved settings were too large; using defaults.".into()
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => result.notice = format!("Cannot read settings: {error}"),
        }
        // A pack whose folder name another pack has is stored by its full path (art::list_packs).
        match read_art_pack_choice(&path) {
            Ok(Some(id)) => result.preferences.art_pack = Some(id),
            Ok(None) => {}
            Err(error) => {
                let warn = if error.kind() == std::io::ErrorKind::InvalidData {
                    "The saved art pack choice was invalid; using the default art.".into()
                } else {
                    format!("Cannot read the saved art pack choice: {error}")
                };
                if result.notice.is_empty() {
                    result.notice = warn;
                } else {
                    result.notice.push(' ');
                    result.notice.push_str(&warn);
                }
            }
        }
        result
    }

    pub fn options(&self) -> &'static [Preference] {
        use Preference::*;
        match self.tab {
            Tab::Performance => &[FrameQueue, Adiabatic],
            Tab::Accessibility => &[Contrast, Motion, Music],
            Tab::Video => &[Vsync, Fullscreen, Border, Resolution, ArtPack],
            Tab::Game => &[Weevil],
            Tab::Players => &[AiCapability, AiName],
            _ => &[],
        }
    }

    pub fn change(&mut self, pref: Preference) {
        use Preference::*;
        let p = &mut self.preferences;
        match pref {
            FrameQueue => p.frame_queue = (p.frame_queue + 1) % 4,
            Contrast => p.high_contrast = !p.high_contrast,
            Motion => p.reduced_motion = !p.reduced_motion,
            Music => p.music = !p.music,
            Vsync => p.vsync = !p.vsync,
            Fullscreen => p.fullscreen = !p.fullscreen,
            Border => p.decorated = !p.decorated,
            Resolution if p.fullscreen => {
                self.notice = "Leave fullscreen to change the window resolution.".into();
                return;
            }
            Resolution => p.resolution = (p.resolution + 1) % 3,
            Weevil => p.rival.inject_weevil = !p.rival.inject_weevil,
            AiCapability => p.rival.capability = (p.rival.capability + 1) % 3,
            AiName => {
                self.edit_ai_name = Some(p.rival.name.clone().unwrap_or_else(|| "Rival".into()));
                return;
            }
            ArtPack => {
                self.notice = self.cycle_art_pack(true);
                return;
            }
            Adiabatic => {
                self.research_open = !self.research_open;
                self.selected = 7;
                self.contribute = false;
                return;
            }
        }
        self.apply_pending = true;
        self.notice.clear();
        self.persist();
    }
    pub fn set_ai_name(&mut self, name: String) {
        let mut candidate = self.preferences.rival.clone();
        candidate.name = Some(name.trim().to_string());
        if let Err(error) = candidate.validate() {
            self.notice = error;
            return;
        }
        self.preferences.rival = candidate;
        self.notice.clear();
        self.persist();
    }
    /// Switch to the next (or previous) art pack, remember it, and say what is drawn now.
    /// The pictures change on the next art refresh (at most a second later).
    pub fn cycle_art_pack(&mut self, forward: bool) -> String {
        let packs = crate::art::available();
        if packs.len() < 2 {
            return concat!(
                "No art packs found: put pack folders (each with a pack.json) ",
                "in assets/art-packs or CYTOVILLE_ART_PACKS.",
            )
            .into();
        }
        let index = crate::art::step(packs.len(), crate::art::current_index(&packs), forward);
        let pack = &packs[index];
        crate::art::select(pack);
        let switched = format!(
            "Art: {} ({}/{}) · F7 next, Shift+F7 back",
            pack.name,
            index + 1,
            packs.len()
        );
        self.remember_art_pack(pack.id.clone(), switched)
    }
    /// Save the choice and return the line to show.
    fn remember_art_pack(&mut self, id: String, switched: String) -> String {
        self.preferences.art_pack = Some(id);
        self.notice.clear();
        self.persist();
        match self.notice.as_str() {
            "" => switched,
            failed => format!("{switched} · {failed}"),
        }
    }
    pub fn set_difficulty(&mut self, difficulty: usize) {
        if difficulty < 3 {
            self.preferences.difficulty = difficulty;
            self.persist();
        }
    }
    fn persist(&mut self) {
        if let Some(path) = &self.path {
            let art_pack = self.preferences.art_pack.as_deref();
            let result = serde_json::to_vec_pretty(&self.preferences)
                .map_err(std::io::Error::other)
                .and_then(|bytes| write_replacing(path, &bytes, false))
                .and_then(|()| save_art_pack(path, art_pack));
            if let Err(error) = result {
                self.notice =
                    format!("Settings apply for this session but could not be saved: {error}");
            }
        }
    }
}

fn save_art_pack(settings: &Path, pack: Option<&str>) -> std::io::Result<()> {
    let Some(id) = pack else {
        return Ok(());
    };
    let path = art_pack_path(settings);
    let body = format!("{id}\n");
    write_replacing(&path, body.as_bytes(), false)
}

/// The file beside the settings file that holds the art pack choice:
/// `cytoville-settings.art-pack` next to `cytoville-settings.json`, or
/// `<settings-file>.art-pack` beside custom settings filenames so custom
/// extensions never collide with the settings file itself or another stem.
pub(crate) fn art_pack_path(settings: &Path) -> PathBuf {
    let Some(name) = settings.file_name() else {
        return settings.with_extension("art-pack");
    };
    if name == "cytoville-settings.json" {
        return settings.with_file_name("cytoville-settings.art-pack");
    }
    let mut sidecar = name.to_os_string();
    sidecar.push(".art-pack");
    settings.with_file_name(sidecar)
}

fn legacy_art_pack_path(settings: &Path) -> Option<PathBuf> {
    let legacy = settings.with_extension("art-pack");
    (legacy != settings && legacy != art_pack_path(settings)).then_some(legacy)
}

fn parse_art_pack_id(bytes: &[u8]) -> std::io::Result<String> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid utf-8"))?;
    let id = text
        .strip_suffix('\n')
        .map(|s| s.strip_suffix('\r').unwrap_or(s))
        .unwrap_or(text);
    if id.is_empty() || id.len() > MAX_ART_PACK_ID {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid art pack id",
        ));
    }
    Ok(id.to_string())
}

fn read_art_pack_choice(settings: &Path) -> std::io::Result<Option<String>> {
    match read_capped(&art_pack_path(settings), MAX_ART_PACK_ID as u64 + 2) {
        Ok(bytes) => parse_art_pack_id(&bytes).map(Some),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if let Some(legacy) = legacy_art_pack_path(settings) {
                match read_capped(&legacy, MAX_ART_PACK_ID as u64 + 2) {
                    Ok(bytes) => parse_art_pack_id(&bytes).map(Some),
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                    Err(err) => Err(err),
                }
            } else {
                Ok(None)
            }
        }
        Err(error) => Err(error),
    }
}

/// The longest art pack id the settings keep (a full path, see `art::list_packs`).
const MAX_ART_PACK_ID: usize = 4096;

/// Read `path` whole when it is at most `max` bytes. A larger file is refused
/// ([`std::io::ErrorKind::FileTooLarge`]) after reading at most `max + 1` bytes, not all of it.
pub fn read_capped(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, "file too large"));
    }
    Ok(bytes)
}

/// Write `bytes` to `path` through a temporary file, so neither a crash nor a power cut leaves
/// half a file or an empty one: see [`write_temporary`] and [`replace_with`].
pub fn write_replacing(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    let temp = write_temporary(path, bytes, private)?;
    replace_with(temp, path)
}

/// Write `bytes` to a new temporary file beside `path` and flush it to disk.
/// The file is created securely under a unique name (never following an existing symlink),
/// and is automatically removed on drop if it is never persisted.
/// `private`: only the owner may read it (Unix), from the moment it exists.
pub fn write_temporary(
    path: &Path,
    bytes: &[u8],
    private: bool,
) -> std::io::Result<tempfile::NamedTempFile> {
    use std::io::Write;
    if path.file_name().is_none() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "the destination is not a file name",
        ));
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut builder = tempfile::Builder::new();
    builder.prefix(".cytoville-").suffix(".tmp");
    let mut staged = builder.tempfile_in(parent)?;
    // Apply exact 0o600 regardless of umask when `private` is requested.
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::PermissionsExt;
        staged
            .as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = private;
    staged.write_all(bytes)?;
    staged.as_file().sync_all()?;
    Ok(staged)
}

/// Atomically replace `path` with `temp` (including overwriting existing destinations on Windows),
/// then flush the parent directory on Unix so the rename survives a power cut.
pub fn replace_with(temp: tempfile::NamedTempFile, path: &Path) -> std::io::Result<()> {
    temp.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    if let Some(folder) = path.parent() {
        let folder = if folder.as_os_str().is_empty() {
            Path::new(".")
        } else {
            folder
        };
        let sync_result = std::fs::File::open(folder).and_then(|dir| dir.sync_all());
        if let Err(error) = sync_result {
            return Err(std::io::Error::new(
                error.kind(),
                format!(
                    "replaced {}, but directory durability could not be confirmed: {error}",
                    path.display()
                ),
            ));
        }
    }
    Ok(())
}

pub fn poll_research(mut settings: ResMut<Settings>, mut session: ResMut<Session>) {
    let Some(inbox) = &settings.research_pending else {
        return;
    };
    let result = match inbox.lock() {
        Ok(receiver) => receiver.try_recv(),
        Err(_) => Err(std::sync::mpsc::TryRecvError::Disconnected),
    };
    let message = match result {
        Ok(Ok(receipt)) => format!(
            "Local checks passed: {} QUBO candidates; {} reversible input cases; {} ancilla wires restored. CPU reference only; physical hardware and energy savings untested.",
            receipt.enumerated_states, receipt.reversible_input_cases, receipt.clean_ancilla_wires
        ),
        Ok(Err(error)) => format!("Local harness failed: {error}"),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            "Local harness stopped without a result.".into()
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
    };
    settings.research_pending = None;
    settings.research_summary = message;
    session.dirty = true;
}

pub fn detect_adapter(info: Res<RenderAdapterInfo>, mut settings: ResMut<Settings>) {
    settings.adapter = format!("{} · {:?}", info.name, info.backend);
}

pub fn apply(
    mut settings: ResMut<Settings>,
    mut windows: Query<&mut Window>,
    sound: Option<Res<super::soundtrack::Sound>>,
) {
    if !settings.apply_pending {
        return;
    }
    let Ok(mut window) = windows.single_mut() else {
        return;
    };
    let p = &settings.preferences;
    let video = (
        p.vsync,
        p.fullscreen,
        p.decorated,
        p.resolution,
        p.frame_queue,
    );
    if settings.last_video.is_none_or(|old| old.4 != p.frame_queue) {
        window.desired_maximum_frame_latency = std::num::NonZero::new(p.frame_queue);
    }
    if settings.last_video.is_none_or(|old| old.0 != p.vsync) {
        window.present_mode = if p.vsync {
            PresentMode::AutoVsync
        } else {
            PresentMode::AutoNoVsync
        };
    }
    if settings.last_video.is_none_or(|old| old.2 != p.decorated) {
        window.decorations = p.decorated;
    }
    if settings.last_video.is_none_or(|old| old.1 != p.fullscreen) {
        window.mode = if p.fullscreen {
            WindowMode::BorderlessFullscreen(MonitorSelection::Current)
        } else {
            WindowMode::Windowed
        };
    }
    if !p.fullscreen
        && settings
            .last_video
            .is_none_or(|old| old.1 != p.fullscreen || old.3 != p.resolution)
    {
        if p.resolution == 0 {
            window.set_maximized(true);
        } else {
            window.set_maximized(false);
            let (w, h) = if p.resolution == 1 {
                (1280., 720.)
            } else {
                (1440., 900.)
            };
            window.resolution.set(w, h);
        }
    }
    if let Some(sound) = sound {
        sound
            .enabled
            .store(p.music, std::sync::atomic::Ordering::Relaxed);
    }
    settings.apply_pending = false;
    settings.last_video = Some(video);
}

fn toggle(
    root: &mut ChildSpawnerCommands,
    settings: &Settings,
    pref: Preference,
    label: &str,
    on: bool,
) {
    let focused = settings.options().get(settings.focus) == Some(&pref);
    root.spawn(button(Click::Preference(pref), true))
        .with_child(text(
            format!(
                "{}{}: {}",
                if focused { "› " } else { "" },
                label,
                if on { "On" } else { "Off" }
            ),
            18.,
            if settings.preferences.high_contrast {
                Color::WHITE
            } else {
                INK
            },
        ));
}

pub fn draw(root: &mut ChildSpawnerCommands, settings: &Settings, session: &Session) {
    let p = &settings.preferences;
    let ink = if p.high_contrast { Color::WHITE } else { INK };
    let mint = if p.high_contrast {
        Color::srgb(1., 1., 0.)
    } else {
        MINT
    };
    root.spawn(text("SETTINGS", 28., mint));
    root.spawn(Node {
        column_gap: Val::Px(8.),
        flex_wrap: FlexWrap::Wrap,
        ..default()
    })
    .with_children(|tabs| {
        for tab in Tab::ALL {
            tabs.spawn(button(Click::SettingsTab(tab), true))
                .with_child(text(
                    format!(
                        "{}{}",
                        if tab == settings.tab { "● " } else { "" },
                        tab.name()
                    ),
                    18.,
                    ink,
                ));
        }
    });
    root.spawn((
        Node {
            width: Val::Percent(100.),
            padding: UiRect::all(Val::Px(20.)),
            ..column()
        },
        BackgroundColor(if p.high_contrast { BG } else { PANEL }),
    ))
    .with_children(|body| {
        match settings.tab {
            Tab::Performance => {
                body.spawn(text("Rendering and computation", 22., mint));
                let adapter = &settings.adapter;
                body.spawn(text(format!("Active renderer: {adapter}"), 17., ink));
                let queue_label = [
                    "Automatic",
                    "1 frame · lower latency",
                    "2 frames",
                    "3 frames",
                ][p.frame_queue as usize];
                body.spawn(button(Click::Preference(Preference::FrameQueue), true))
                    .with_child(text(format!("Presentation queue: {queue_label}"), 18., ink));
                body.spawn(text(
                    "A driver hint: fewer queued frames can reduce input delay, with possible throughput trade-offs. V-sync is in Video.",
                    16.,
                    ink,
                ));
                body.spawn(text(
                    "The CPU runs the game rules; Bevy renders the city. Specialist compute backends are being integrated and tested separately from rendering.",
                    17.,
                    ink,
                ));
                body.spawn(text(
                    "CPU / GPU / NPU / TPU / FPGA / DSP / physics / mathematics / crypto / I/O / QPU",
                    15.,
                    ink,
                ));
                body.spawn(text(
                    "Backend controls will name the actual operation, implementation and detected device. Current availability is not inferred from a processor's product name.",
                    16.,
                    ink,
                ));
                body.spawn(Node {
                    height: Val::Px(18.),
                    ..default()
                });
                let adiabatic_label = if settings.research_open {
                    "− Experimental adiabatic computing"
                } else {
                    "+ Experimental adiabatic computing · research and contribution"
                };
                body.spawn(button(Click::Preference(Preference::Adiabatic), true))
                    .with_child(text(adiabatic_label, 16., mint));
                if settings.research_open {
                    super::technology::draw(body, settings);
                }
            }
            Tab::Accessibility => {
                body.spawn(text("Presentation and sound", 22., mint));
                toggle(
                    body,
                    settings,
                    Preference::Contrast,
                    "High contrast",
                    p.high_contrast,
                );
                toggle(
                    body,
                    settings,
                    Preference::Motion,
                    "Reduce animation",
                    p.reduced_motion,
                );
                toggle(body, settings, Preference::Music, "Soundtrack", p.music);
                body.spawn(text(
                    "The current soundtrack is mono. Stereo-to-mono controls and voiceover are still being implemented.",
                    17.,
                    ink,
                ));
                body.spawn(text(
                    "Keyboard: Left/Right tabs · Up/Down controls · Enter change · Escape return.",
                    16.,
                    ink,
                ));
            }
            Tab::Video => {
                body.spawn(text("Display", 22., mint));
                toggle(body, settings, Preference::Vsync, "V-sync", p.vsync);
                toggle(
                    body,
                    settings,
                    Preference::Fullscreen,
                    "Borderless fullscreen",
                    p.fullscreen,
                );
                toggle(
                    body,
                    settings,
                    Preference::Border,
                    "Window borders",
                    p.decorated,
                );
                let resolution = ["Maximised desktop", "1280 × 720", "1440 × 900"][p.resolution];
                body.spawn(button(Click::Preference(Preference::Resolution), !p.fullscreen))
                    .with_child(text(format!("Window resolution: {resolution}"), 18., ink));
                body.spawn(text(
                    "Fullscreen uses the desktop resolution. Window sizes follow your display scaling.",
                    16.,
                    ink,
                ));
                let art_focused =
                    settings.options().get(settings.focus) == Some(&Preference::ArtPack);
                body.spawn(button(Click::Preference(Preference::ArtPack), true))
                    .with_child(text(
                        format!(
                            "{}Art pack: {}",
                            if art_focused { "› " } else { "" },
                            crate::art::current_name()
                        ),
                        18.,
                        ink,
                    ));
                body.spawn(text(
                    "Switches the painted city, cells and icons like a texture pack. F7 cycles while playing.",
                    16.,
                    ink,
                ));
            }
            Tab::Game => {
                body.spawn(text("Next game", 22., mint));
                body.spawn(Node {
                    column_gap: Val::Px(8.),
                    ..default()
                })
                .with_children(|row| {
                    for (i, label) in ["Easy", "Normal", "Hard"].iter().enumerate() {
                        let mark = if session.difficulty == i { "● " } else { "" };
                        row.spawn(button(Click::Difficulty(i), true))
                            .with_child(text(format!("{mark}{label}"), 18., ink));
                    }
                });
                body.spawn(text(
                    "Difficulty applies when you begin a new game. The current game keeps its saved rules.",
                    17.,
                    ink,
                ));
                toggle(
                    body,
                    settings,
                    Preference::Weevil,
                    "Inject Evil Weevil",
                    p.rival.inject_weevil,
                );
                body.spawn(text(
                    "On: native Evil Weevil drives rival intent. Off: a deterministic rule-based rival. Applies to your next single-player game.",
                    17.,
                    ink,
                ));
            }
            Tab::Players => {
                let heading = if session.network.is_some() {
                    "Multiplayer session"
                } else {
                    "Single player"
                };
                body.spawn(text(heading, 22., mint));
                body.spawn(text(
                    "AI rivals: 1 · Additional rival counts are not yet available.",
                    17.,
                    ink,
                ));
                let cap_label = [
                    "Casual · 3 decisions/cycle",
                    "Balanced · 12 decisions/cycle",
                    "Thorough · 80 decisions/cycle",
                ][p.rival.capability as usize];
                body.spawn(button(Click::Preference(Preference::AiCapability), true))
                    .with_child(text(format!("AI capability: {cap_label}"), 18., ink));
                let ai_name = p.rival.name.as_deref().unwrap_or("Specimen name");
                body.spawn(button(Click::Preference(Preference::AiName), true))
                    .with_child(text(format!("AI name: {ai_name}"), 18., ink));
                if let Some(name) = &settings.edit_ai_name {
                    body.spawn(text(
                        format!("Name: {name}_ · Enter saves · Escape cancels"),
                        18.,
                        mint,
                    ));
                }
                body.spawn(text(
                    "AI changes apply to the next single-player game; saved and server-owned games retain their acknowledged settings.",
                    16.,
                    ink,
                ));
                body.spawn(text(
                    "Local encrypted multiplayer remains available through the documented host/join/resume launch options.",
                    17.,
                    ink,
                ));
            }
            Tab::Server => {
                body.spawn(text("Game Server Admin", 22., mint));
                body.spawn(text(
                    "Not connected · Game Server Admin integration is not yet available in this build.",
                    17.,
                    ink,
                ));
                let server_note = if session.network.is_some() {
                    "This game is connected to its multiplayer host. GSA administration is a separate connection."
                } else {
                    "This is a local single-player session. No public server is started by opening Settings."
                };
                body.spawn(text(server_note, 17., ink));
            }
        }
    });
    if !settings.notice.is_empty() {
        root.spawn(text(&settings.notice, 16., ink));
    }
    root.spawn(button(Click::Settings, true))
        .with_child(text("← Return · Escape", 18., mint));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_ai_name_does_not_replace_saved_choice() {
        let mut settings = Settings::default();
        settings.set_ai_name("Ada".into());
        settings.set_ai_name(" \n ".into());
        assert_eq!(settings.preferences.rival.name.as_deref(), Some("Ada"));
        assert!(!settings.notice.is_empty());
    }
    #[test]
    fn changing_accessibility_does_not_reset_the_window_mode() {
        let mut app = App::new();
        let mut settings = Settings {
            last_video: Some((true, false, true, 0, 0)),
            ..default()
        };
        settings.change(Preference::Contrast);
        app.insert_resource(settings).add_systems(Update, apply);
        let mode = WindowMode::BorderlessFullscreen(MonitorSelection::Current);
        let id = app.world_mut().spawn(Window { mode, ..default() }).id();
        app.update();
        assert_eq!(app.world().entity(id).get::<Window>().unwrap().mode, mode);
    }
    #[test]
    fn preference_roundtrip_preserves_real_video_and_ai_controls() {
        let mut settings = Settings::default();
        settings.change(Preference::Motion);
        settings.change(Preference::Vsync);
        settings.change(Preference::Weevil);
        settings.change(Preference::AiCapability);
        settings.set_ai_name("Ada".into());
        let bytes = serde_json::to_vec(&settings.preferences).unwrap();
        let loaded: Preferences = serde_json::from_slice(&bytes).unwrap();
        assert!(loaded.reduced_motion);
        assert!(!loaded.vsync);
        assert!(!loaded.rival.inject_weevil);
        assert_eq!(loaded.rival.capability, 0);
        assert_eq!(loaded.rival.name.as_deref(), Some("Ada"));
    }
    /// The settings file as a build without art packs reads it: the same fields, unknown ones denied.
    #[derive(Default, Deserialize)]
    #[serde(default, deny_unknown_fields)]
    #[allow(dead_code)]
    struct BeforeArtPacks {
        difficulty: usize,
        rival: cytoville_runtime::RivalSettings,
        high_contrast: bool,
        reduced_motion: bool,
        music: bool,
        vsync: bool,
        fullscreen: bool,
        decorated: bool,
        resolution: usize,
        frame_queue: u32,
    }
    #[test]
    fn the_art_pack_choice_is_kept_beside_the_settings_file() {
        let dir =
            std::env::temp_dir().join(format!("cytoville-settings-art-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        let sidecar = art_pack_path(&path);
        assert_eq!(sidecar, dir.join("settings.json.art-pack"));
        assert_eq!(
            art_pack_path(&dir.join("cytoville-settings.json")),
            dir.join("cytoville-settings.art-pack")
        );
        let sidecar_art = art_pack_path(&dir.join("profile.art-pack"));
        assert_ne!(sidecar_art, dir.join("profile.art-pack"));
        assert_ne!(
            art_pack_path(&dir.join("profile.json")),
            art_pack_path(&dir.join("profile.cfg"))
        );

        let mut settings = Settings::load(path.clone());
        settings.preferences.music = false;
        settings.preferences.art_pack = Some("paper ".into());
        settings.persist();
        // an older build still reads every setting after a pack was switched
        let bytes = std::fs::read(&path).unwrap();
        let before: BeforeArtPacks =
            serde_json::from_slice(&bytes).expect("older builds read the settings file");
        assert!(!before.music);
        assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), "paper \n");
        let loaded = Settings::load(path.clone());
        assert_eq!(loaded.preferences.art_pack.as_deref(), Some("paper "));
        assert!(!loaded.preferences.music);
        assert!(loaded.notice.is_empty());

        // a stored name that is far too long is ignored; the other settings stay
        std::fs::write(&sidecar, "x".repeat(MAX_ART_PACK_ID + 1)).unwrap();
        let loaded = Settings::load(path.clone());
        assert_eq!(loaded.preferences.art_pack, None);
        assert!(!loaded.preferences.music);
        assert!(!loaded.notice.is_empty());

        // legacy `<stem>.art-pack` sidecar still loads when `<filename>.art-pack` is absent
        std::fs::remove_file(&sidecar).unwrap();
        std::fs::write(dir.join("settings.art-pack"), "legacy_pack\n").unwrap();
        let migrated = Settings::load(path);
        let migrated_pack = migrated.preferences.art_pack.as_deref();
        assert_eq!(migrated_pack, Some("legacy_pack"));

        // custom `.art-pack` settings filename never collides with its sidecar
        let custom = dir.join("profile.art-pack");
        let mut custom_settings = Settings::load(custom.clone());
        custom_settings.preferences.vsync = false;
        custom_settings.preferences.art_pack = Some("papercut_iso".into());
        custom_settings.persist();
        let reloaded = Settings::load(custom);
        assert!(!reloaded.preferences.vsync);
        let reloaded_pack = reloaded.preferences.art_pack.as_deref();
        assert_eq!(reloaded_pack, Some("papercut_iso"));

        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn a_failed_save_of_the_art_choice_is_shown() {
        let dir = std::env::temp_dir().join(format!(
            "cytoville-settings-unsaved-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = Settings {
            path: Some(dir.join("no-such-folder/settings.json")),
            ..Default::default()
        };
        let line = settings.remember_art_pack("papercut_iso".into(), "Art: Papercut".into());
        assert!(
            line.contains("Art: Papercut") && line.contains("could not be saved"),
            "{line}"
        );
        std::fs::create_dir_all(&dir).unwrap();
        settings.path = Some(dir.join("settings.json"));
        let line = settings.remember_art_pack("papercut_iso".into(), "Art: Papercut".into());
        assert_eq!(line, "Art: Papercut", "an old failure is not repeated");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_save_never_writes_through_a_planted_temporary() {
        let dir = std::env::temp_dir().join(format!(
            "cytoville-settings-planted-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim");
        std::fs::write(&victim, b"keep me").unwrap();
        std::os::unix::fs::symlink(&victim, dir.join("settings.tmp")).unwrap();
        let path = dir.join("settings.json");
        for private in [false, true] {
            write_replacing(&path, b"{}", private).unwrap();
        }
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep me");
        assert!(std::fs::symlink_metadata(&path).unwrap().is_file());
        // The settings file and the art pack choice never stage into the same file.
        let one = write_temporary(&path, b"json", false).unwrap();
        let two = write_temporary(&art_pack_path(&path), b"pack", false).unwrap();
        assert_ne!(one.path(), two.path());
        assert_eq!(std::fs::read(one.path()).unwrap(), b"json");
        assert_eq!(std::fs::read(two.path()).unwrap(), b"pack");
        drop(one);
        drop(two);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn failed_directory_sync_after_replacement_preserves_file_and_reports_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("cytoville-settings-dirsync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");
        std::fs::write(&path, b"old").unwrap();
        // Write+execute without read lets rename succeed while opening the directory fails.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();
        if std::fs::File::open(&dir).is_err() {
            let err = write_replacing(&path, b"new", false).unwrap_err();
            assert!(
                err.to_string().contains("durability could not be confirmed"),
                "{err}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), b"new");
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_destination_without_a_file_name_is_refused_not_retried_for_ever() {
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(write_replacing(Path::new(".."), b"{}", false).is_err());
        });
        let received = receive.recv_timeout(std::time::Duration::from_secs(5));
        assert_eq!(received, Ok(true));
    }

    /// Holds under any umask: run the test binary under `umask 0400` to see it matter.
    #[cfg(unix)]
    #[test]
    fn a_private_save_is_readable_by_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let path =
            std::env::temp_dir().join(format!("cytoville-private-{}.json", std::process::id()));
        write_replacing(&path, b"{}", true).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        std::fs::remove_file(path).unwrap();
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn the_art_pack_control_is_in_the_video_tab() {
        let settings = Settings {
            tab: Tab::Video,
            ..Default::default()
        };
        assert!(settings.options().contains(&Preference::ArtPack));
    }

    #[test]
    fn art_pack_button_shows_keyboard_focus_marker() {
        let mut settings = Settings {
            open: true,
            tab: Tab::Video,
            ..Default::default()
        };
        settings.focus = settings
            .options()
            .iter()
            .position(|p| *p == Preference::ArtPack)
            .unwrap();
        let runtime = cytoville_runtime::Runtime::new(
            cytoville_core::Content::builtin(),
            "euglena",
            "fresh-daughter",
            "standard",
            7,
            false,
        )
        .unwrap();
        let session = Session {
            runtime,
            network: None,
            local: crate::local::Queue::default(),
            menu: true,
            started: false,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: enaction_time::FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            smoke_until: None,
            name_edit: None,
            inspect: false,
        };
        let mut app = App::new();
        app.insert_resource(settings)
            .insert_resource(session)
            .add_systems(
                Update,
                |mut commands: Commands, settings: Res<Settings>, session: Res<Session>| {
                    commands.spawn_empty().with_children(|root| {
                        draw(root, &settings, &session);
                    });
                },
            );
        app.update();
        let world = app.world_mut();
        let focused = world
            .query::<&Text>()
            .iter(world)
            .any(|t| t.0.starts_with("› Art pack:"));
        assert!(focused, "Art pack control missed focus marker");
    }
}

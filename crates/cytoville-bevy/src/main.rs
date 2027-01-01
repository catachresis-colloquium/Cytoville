// SPDX-License-Identifier: AGPL-3.0-or-later
use bevy::input::mouse::{MouseScrollPixelsPerLine, MouseScrollUnit};
use bevy::picking::Pickable;
use bevy::picking::events::PointerScroll;
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui::Pressed;
use bevy::ui_widgets::{Activate, Button, ScrollArea};
use cytoville_bevy::network;
use cytoville_core::{Command as GameCommand, Content, actions, rules, turn};
use cytoville_runtime::Runtime;
use enaction_time::FixedStep;
use std::{path::PathBuf, sync::Arc, time::Instant};
mod art;
mod city;
mod local;
mod performance;
mod portrait;
mod settings;
mod soundtrack;
mod technology;
const BG: Color = Color::srgb(0.025, 0.055, 0.075);
const PANEL: Color = Color::srgb(0.055, 0.11, 0.14);
const INK: Color = Color::srgb(0.85, 0.94, 0.90);
const MINT: Color = Color::srgb(0.36, 0.9, 0.68);
static FONT: std::sync::OnceLock<Handle<Font>> = std::sync::OnceLock::new();
#[derive(Resource)]
struct Session {
    runtime: Arc<Runtime>,
    network: Option<network::Network>,
    local: local::Queue,
    menu: bool,
    /// A game was begun or loaded: false on the title screen at launch, whose runtime is unstarted.
    started: bool,
    dirty: bool,
    specimen: usize,
    scenario: usize,
    difficulty: usize,
    seed: u32,
    page: usize,
    message: String,
    map_message: String,
    save: PathBuf,
    clock: FixedStep,
    visual_phase: f64,
    smoke_until: Option<Instant>,
    name_edit: Option<String>,
    inspect: bool,
    guide: bool,
}
#[derive(Component, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Selection,
    Game,
    Guide,
    Results,
    Settings(settings::Tab),
}
#[derive(Component)]
#[require(ScrollPosition)]
struct PanelScroll;
type ScrollContainers<'w, 's> = Query<
    'w,
    's,
    (
        Entity,
        Option<&'static Screen>,
        Has<PanelScroll>,
        &'static ScrollPosition,
    ),
>;
#[derive(Component)]
struct CellPulse;
#[derive(Component)]
struct Activity;
#[derive(Component)]
struct Enabled(bool);
#[derive(Resource)]
struct Capture {
    path: Option<PathBuf>,
    frames: u32,
}
#[derive(Component, Clone)]
enum Click {
    SettingsTab(settings::Tab),
    Preference(settings::Preference),
    Settings,
    Technology(usize),
    TechnologyContribute,
    ResearchHarness,
    TechnologySource,
    TechnologyProject,
    UnavailableTechnology,
    Specimen(usize),
    Scenario(usize),
    Difficulty(usize),
    Start,
    Continue,
    Save,
    Menu,
    Page(usize),
    Pattern,
    Pigment,
    Rename,
    Inspect,
    Guide,
    Replay,
    Game(GameCommand),
}
fn text(value: impl Into<String>, size: f32, color: Color) -> impl Bundle {
    (
        Text::new(value),
        TextFont {
            font: bevy::text::FontSource::Handle(FONT.get().cloned().unwrap_or_default()),
            font_size: bevy::text::FontSize::Px(size),
            ..default()
        },
        TextColor(color),
    )
}
fn column() -> Node {
    Node {
        flex_direction: FlexDirection::Column,
        row_gap: Val::Px(8.0),
        ..default()
    }
}
fn button(action: Click, enabled: bool) -> impl Bundle {
    (
        Button,
        Hovered::default(),
        action,
        Enabled(enabled),
        Node {
            padding: UiRect::axes(Val::Px(12.0), Val::Px(9.0)),
            border: UiRect::all(Val::Px(1.0)),
            border_radius: BorderRadius::all(Val::Px(7.0)),
            flex_shrink: 0.0,
            ..default()
        },
        BackgroundColor(if enabled {
            Color::srgb(0.09, 0.21, 0.23)
        } else {
            Color::srgb(0.08, 0.10, 0.12)
        }),
        BorderColor::all(if enabled {
            Color::srgb(0.21, 0.46, 0.42)
        } else {
            PANEL
        }),
    )
}
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |key: &str| args.windows(2).find(|a| a[0] == key).map(|a| a[1].clone());
    let profile = arg("--profile").map(PathBuf::from);
    if profile.is_some() {
        performance::enable();
    }
    let mut user_settings = settings::Settings::load(PathBuf::from(
        arg("--settings").unwrap_or_else(|| "cytoville-settings.json".into()),
    ));
    user_settings.open = args.contains(&"--technology-settings".into());
    user_settings.research_open = user_settings.open;
    user_settings.selected = 7;
    if args.contains(&"--low-latency-probe".into()) {
        user_settings.preferences.frame_queue = 1;
    }
    let preferred_difficulty = user_settings.preferences.difficulty;
    // Art pack: `--art-pack <id|path|off>`, else the saved choice. CYTOVILLE_ART set by a script
    // (screenshots, tests) wins over the saved choice so its pictures stay reproducible.
    let art_wanted = arg("--art-pack").or_else(|| {
        std::env::var_os("CYTOVILLE_ART")
            .is_none()
            .then(|| user_settings.preferences.art_pack.clone())
            .flatten()
    });
    let mut art_notice = String::new();
    if let Some(wanted) = art_wanted {
        match art::resolve(&wanted, &art::available()) {
            Some(pack) => art::launch(&pack),
            None => {
                art_notice = format!("Art pack '{wanted}' was not found; using the default art.");
            }
        }
    }
    let seed = arg("--seed").and_then(|s| s.parse().ok()).unwrap_or(7);
    let mut content = Content::builtin();
    if let Some(path) = arg("--package") {
        content = load_package(&path).unwrap_or_else(|e| startup_failed(&e));
    }
    let mut runtime =
        start_game(content, preferred_difficulty, seed).unwrap_or_else(|e| startup_failed(&e));
    let mut network = None;
    let mut message = art_notice;
    if args
        .iter()
        .any(|s| ["--host", "--join", "--resume", "--resume-file"].contains(&s.as_str()))
    {
        let address = arg("--server").unwrap_or("127.0.0.1:4280".into());
        let session = arg("--session").unwrap_or("cytoville".into());
        let request = if args.contains(&"--host".into()) {
            serde_json::json!({"op":"create","session":session,"specimen":arg("--specimen").unwrap_or("euglena".into()),"scenario":arg("--scenario").unwrap_or("fresh-daughter".into()),"difficulty":"standard","seed":seed,"multiplayer":!args.contains(&"--native-rival".into())})
        } else {
            serde_json::json!({"op":if args.contains(&"--resume".into()){"resume"}else{"join"},"session":session,"key":arg("--key").unwrap_or_default()})
        };
        let (address, request) = if let Some(file) = arg("--resume-file") {
            read_resume_ticket(&file).unwrap_or_else(|e| startup_failed(&e))
        } else {
            (address, request)
        };
        match network::Network::start(address, request) {
            Ok((net, remote)) => {
                let net_msg = if net.invitation.is_empty() {
                    format!("Connected as cell {}", net.seat + 1)
                } else {
                    format!("Invitation key: {}", net.invitation)
                };
                message = if message.is_empty() {
                    net_msg
                } else {
                    format!("{message} · {net_msg}")
                };
                runtime = remote;
                let path = arg("--connection-file").unwrap_or("cytoville-connection.json".into());
                if let Err(e) = save_ticket(&path, &net.resume) {
                    message.push_str(&format!(" · Cannot save resume ticket: {e}"));
                }
                network = Some(net);
            }
            Err(e) => {
                eprintln!("Cannot join Cytoville: {e}");
                std::process::exit(1);
            }
        }
    }
    let menu = network.is_none() && !args.contains(&"--play".into());
    let smoke_until = arg("--smoke-seconds")
        .and_then(|s| s.parse::<u64>().ok())
        .map(|n| Instant::now() + std::time::Duration::from_secs(n));
    if network.is_none() {
        runtime
            .configure_rival(user_settings.preferences.rival.clone())
            .expect("valid saved AI configuration");
    }
    let local_work = local::Queue::default();
    let mut app = App::new();
    let plugins = DefaultPlugins.set(WindowPlugin {
        primary_window: Some(Window {
            title: concat!(
                "CYTOVILLE · Biofilm Metropolis · ",
                env!("CARGO_PKG_VERSION")
            )
            .into(),
            resolution: (1440, 960).into(),
            desired_maximum_frame_latency: if args.contains(&"--low-latency-probe".into()) {
                std::num::NonZero::new(1)
            } else {
                None
            },
            ..default()
        }),
        ..default()
    });
    let plugins = if args.contains(&"--no-audio-probe".into()) {
        plugins.disable::<bevy::audio::AudioPlugin>()
    } else {
        plugins
    };
    app.add_plugins(plugins)
        .insert_resource(ClearColor(BG))
        .init_resource::<portrait::Cache>()
        .init_resource::<city::Artwork>()
        .init_resource::<art::Icons>()
        .init_resource::<city::Motion>()
        .insert_resource(user_settings)
        .insert_resource(Session {
            runtime: Arc::new(runtime),
            network,
            local: local_work.clone(),
            menu,
            started: !menu,
            dirty: true,
            specimen: 0,
            scenario: 0,
            difficulty: preferred_difficulty,
            seed,
            page: 0,
            message,
            map_message: String::new(),
            save: arg("--save")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("cytoville-save.json")),
            clock: FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            name_edit: None,
            inspect: false,
            guide: false,
            smoke_until,
        })
        .add_systems(
            Startup,
            |mut commands: Commands, mut fonts: ResMut<Assets<Font>>| {
                let font = Font::from_bytes(
                    include_bytes!("../../../assets/fonts/DejaVuSans.ttf").to_vec(),
                );
                let _ = FONT.set(fonts.add(font));
                commands.spawn(Camera2d);
            },
        )
        .insert_resource(Capture {
            path: arg("--screenshot").map(PathBuf::from),
            frames: 0,
        })
        .add_observer(interact)
        .add_observer(scroll_panel)
        .add_systems(
            Update,
            (
                local_updates,
                art_watch,
                keyboard,
                network_updates,
                settings::apply,
                settings::poll_research,
                render,
                activity,
                scroll_screen,
                animate,
                city::animate,
                button_feedback,
                capture,
            )
                .chain(),
        );
    if !args.contains(&"--no-audio-probe".into()) {
        soundtrack::install(&mut app);
    }
    #[cfg(target_os = "windows")]
    app.add_systems(Startup, |mut windows: Query<&mut Window>| {
        // The 1440x960 logical default exceeds many high-DPI laptop desktops.
        // Let the window manager fit the work area while retaining window controls.
        for mut window in &mut windows {
            window.set_maximized(true);
        }
    });
    app.add_systems(Startup, performance::adapter);
    app.add_systems(Startup, settings::detect_adapter);
    app.add_systems(First, performance::frame);
    app.add_systems(Last, performance::exit_requested);
    app.run();
    performance::finished();
    // The window may close while a save is pending; finish that one request
    // before allowing a normal process exit. No detached checkpoint writers.
    let shutdown = {
        let _timing = performance::Span::new("local_shutdown_drain_ms");
        local_work.finish()
    };
    if let Some(path) = profile
        && let Err(error) = performance::write(&path)
    {
        eprintln!("Cannot write performance receipt: {error}");
        std::process::exit(1);
    }
    if let Err(error) = shutdown {
        eprintln!("Pending local operation failed during shutdown: {error}");
        std::process::exit(1);
    }
}
/// A file given on the command line that cannot be used: say why and exit with status 1,
/// instead of a panic and a backtrace.
fn startup_failed(message: &str) -> ! {
    eprintln!("Cytoville cannot start: {message}");
    std::process::exit(1)
}
/// The content package at `path` (`--package`).
fn load_package(path: &str) -> Result<Content, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read the package {path}: {e}"))?;
    let package: cytoville_core::package::Package = serde_json::from_slice(&bytes)
        .map_err(|e| format!("{path} is not a content package: {e}"))?;
    let result = package.load();
    result.map_err(|e| format!("the package {path} is not valid: {e}"))
}
/// The local game the title menu starts from: euglena in fresh-daughter.
fn start_game(content: Content, difficulty: usize, seed: u32) -> Result<Runtime, String> {
    let difficulty = ["gentle", "standard", "fierce"]
        .get(difficulty)
        .copied()
        .unwrap_or("standard");
    let game = Runtime::new(
        content,
        "euglena",
        "fresh-daughter",
        difficulty,
        seed,
        false,
    );
    game.map_err(|e| format!("this content cannot start euglena in fresh-daughter: {e}"))
}
/// The server and resume request of a ticket written by [`save_ticket`] (`--resume-file`).
fn read_resume_ticket(path: &str) -> Result<(String, serde_json::Value), String> {
    let bytes =
        std::fs::read(path).map_err(|e| format!("cannot read the resume file {path}: {e}"))?;
    let ticket: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{path} is not a resume file: {e}"))?;
    let server = ticket["server"]
        .as_str()
        .ok_or_else(|| format!("the resume file {path} names no server"))?;
    if !ticket["request"].is_object() {
        return Err(format!("the resume file {path} holds no resume request"));
    }
    Ok((server.to_string(), ticket["request"].clone()))
}
fn save_ticket(path: &str, ticket: &serde_json::Value) -> std::io::Result<()> {
    // Private (it holds the seat's resume key) and replaced whole: a crash part way through
    // never leaves an empty ticket that cannot resume the seat.
    let bytes = serde_json::to_vec(ticket)?;
    settings::write_replacing(std::path::Path::new(path), &bytes, true)
}
fn start_local(s: &mut Session, command: Option<GameCommand>) -> Result<(), String> {
    if s.network.is_some() {
        return Err("The multiplayer server owns this session".into());
    }
    if s.local.is_some() {
        return Err("Finishing the previous action and saving your progress…".into());
    }
    let _timing = performance::Span::new("local_submit_ms");
    s.local.start(s.runtime.clone(), s.save.clone(), command)?;
    Ok(())
}
fn local_updates(mut s: ResMut<Session>) {
    match s.local.poll() {
        Ok(Some(done)) => {
            s.dirty = true;
            let new_cycle = s.runtime.game.turn != done.runtime.game.turn;
            s.runtime = done.runtime;
            s.message = if done.manual_save {
                "Saved".into()
            } else {
                String::new()
            };
            if new_cycle || s.runtime.game.status != "playing" {
                s.inspect = false;
                s.page = 0;
                s.map_message.clear();
            } else if done.travelled {
                s.inspect = false;
                let id = &s.runtime.game.actors[0].location;
                s.map_message = format!(
                    "Now at {}. Choose an action on the right →",
                    s.runtime.content.locations[id].name
                );
            }
        }
        Err(error) => {
            s.dirty = true;
            s.map_message.clear();
            s.message = error;
        }
        Ok(None) => {}
    }
}
fn save(s: &mut Session) {
    s.message = start_local(s, None)
        .map(|_| "Saving your progress…".into())
        .unwrap_or_else(|e| e);
    s.dirty = true;
}
fn load(s: &mut Session) -> Result<(), String> {
    if s.local.is_some() {
        return Err("Finish saving before loading another game.".into());
    }
    // An oversized save is refused after reading at most the limit, not all of it.
    let bytes = settings::read_capped(&s.save, local::MAX_SAVE_BYTES as u64).map_err(|e| {
        if e.kind() == std::io::ErrorKind::FileTooLarge {
            "Save too large".to_string()
        } else {
            e.to_string()
        }
    })?;
    let rt: Runtime = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    rt.validate()?;
    s.runtime = Arc::new(rt);
    // A save brings its own content: keep the menu's choices inside its lists.
    if s.specimen >= s.runtime.content.specimen_order.len() {
        s.specimen = 0;
    }
    if s.scenario >= s.runtime.content.scenario_order.len() {
        s.scenario = 0;
    }
    s.started = true;
    s.menu = false;
    s.page = 0;
    s.guide = false;
    s.inspect = false;
    s.name_edit = None;
    s.map_message.clear();
    s.message.clear();
    Ok(())
}
// A single, fixed header label gives immediate feedback without destroying
// the map, its hit targets and the district panel on every submission.
fn activity(s: Res<Session>, mut labels: Query<&mut Text, With<Activity>>) {
    let label = if s.local.is_some() {
        "Saving progress…"
    } else {
        "ONE CELL. ONE LIFETIME. A WHOLE CITY."
    };
    for mut text in &mut labels {
        if text.0 != label {
            text.0 = label.into();
        }
    }
}
fn command(s: &mut Session, cmd: GameCommand) {
    if s.runtime.game.status != "playing" || s.menu || !s.started {
        return;
    }
    let result = if let Some(net) = &s.network {
        let _timing = performance::Span::new("command_and_autosave_ms");
        net.command(s.runtime.game.revision, &cmd)
    } else {
        start_local(s, Some(cmd))
    };
    s.dirty |= result.is_err() || s.network.is_some() || s.name_edit.is_some();
    s.message = result.err().unwrap_or_default();
}
fn interact(
    event: On<Activate>,
    mut s: ResMut<Session>,
    mut settings: ResMut<settings::Settings>,
    q: Query<(&Click, &Enabled)>,
) {
    let Ok((click, enabled)) = q.get(event.entity) else {
        return;
    };
    if !enabled.0 {
        return;
    }
    if s.local.is_some()
        && matches!(
            click,
            Click::Start
                | Click::Replay
                | Click::Continue
                | Click::Menu
                | Click::Save
                | Click::Game(_)
                | Click::Pattern
                | Click::Pigment
                | Click::Rename
        )
    {
        s.message = "Finishing the previous action and saving your progress…".into();
        s.dirty = true;
        return;
    }
    match click.clone() {
        Click::SettingsTab(tab) => {
            settings.tab = tab;
            settings.focus = 0;
            settings.edit_ai_name = None;
            settings.research_open = false;
            settings.contribute = false;
        }
        Click::Preference(pref) => settings.change(pref),
        Click::Settings => settings.open = !settings.open,
        Click::Technology(i) => {
            settings.selected = i.min(technology::TECHNOLOGIES.len() - 1);
            settings.contribute = false;
            settings.notice.clear();
        }
        Click::TechnologyContribute => settings.contribute = !settings.contribute,
        Click::ResearchHarness => {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            settings.start_research(&s.runtime, seat);
        }
        Click::TechnologySource | Click::TechnologyProject => {
            if let Err(error) = technology::open_source(
                settings.selected,
                matches!(click, Click::TechnologyProject),
            ) {
                settings.notice = format!("Cannot open browser: {error}");
            }
        }
        Click::UnavailableTechnology => return,
        Click::Specimen(i) => s.specimen = i,
        Click::Scenario(i) => s.scenario = i,
        Click::Difficulty(i) => {
            s.difficulty = i;
            settings.set_difficulty(i);
        }
        Click::Start => {
            let c = s.runtime.content.clone();
            let sp = c.specimen_order[s.specimen].clone();
            let sc = c.scenario_order[s.scenario].clone();
            match Runtime::new(
                c,
                &sp,
                &sc,
                ["gentle", "standard", "fierce"][s.difficulty],
                s.seed,
                false,
            )
            .and_then(|mut rt| {
                rt.configure_rival(settings.preferences.rival.clone())?;
                Ok(rt)
            }) {
                Ok(rt) => {
                    s.runtime = Arc::new(rt);
                    s.started = true;
                    s.menu = false;
                    s.page = 0;
                    s.guide = false;
                    s.inspect = false;
                    s.name_edit = None;
                    s.map_message.clear();
                    s.message.clear();
                }
                Err(e) => s.message = e,
            }
        }
        Click::Replay => {
            if let Err(error) = replay(&mut s) {
                s.message = error;
            }
        }
        Click::Continue => {
            if let Err(e) = load(&mut s) {
                s.message = e;
            }
        }
        Click::Save => {
            if s.started {
                save(&mut s);
            }
        }
        Click::Menu => {
            if s.network.is_none() {
                s.menu = true;
                s.guide = false;
                s.name_edit = None;
            }
        }
        Click::Guide => {
            s.name_edit = None;
            s.guide = !s.guide;
        }
        Click::Page(p) => s.page = p,
        Click::Pattern => {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            let a = &s.runtime.game.looks[seat];
            let patterns = ["plain", "spots", "stripes", "glow"];
            let i = patterns.iter().position(|p| *p == a.pattern).unwrap_or(0);
            let cmd = GameCommand::Customize {
                name: a.name.clone(),
                membrane: a.membrane.clone(),
                accent: a.accent.clone(),
                pattern: patterns[(i + 1) % 4].into(),
            };
            command(&mut s, cmd);
        }
        Click::Pigment => {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            let a = &s.runtime.game.looks[seat];
            let palette = [
                "#4ade80", "#38bdf8", "#c084fc", "#fb7185", "#fbbf24", "#f8fafc",
            ];
            let i = palette.iter().position(|p| *p == a.membrane).unwrap_or(0);
            let cmd = GameCommand::Customize {
                name: a.name.clone(),
                membrane: palette[(i + 1) % palette.len()].into(),
                accent: palette[(i + 3) % palette.len()].into(),
                pattern: a.pattern.clone(),
            };
            command(&mut s, cmd);
        }
        Click::Rename => {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            s.name_edit = Some(s.runtime.game.looks[seat].name.clone());
        }
        Click::Inspect => {
            s.inspect = !s.inspect;
            s.page = 0;
        }
        Click::Game(cmd) => {
            play(&mut s, cmd);
            return;
        }
    }
    s.dirty = true;
}
fn outcome(g: &cytoville_core::Game, seat: usize) -> (&'static str, String) {
    match g.winner {
        Some(who) if who == seat => (
            "You won",
            "Your cell completed every objective first.".into(),
        ),
        Some(_) => (
            "Rival victory",
            format!(
                "{} completed every objective first.",
                g.actors[1 - seat].name
            ),
        ),
        None if g.multiplayer => (
            "Draw",
            "Neither cell finished before the last cycle.".into(),
        ),
        None => (
            "Time ran out",
            "Your cell still had unfinished objectives.".into(),
        ),
    }
}

fn replay(s: &mut Session) -> Result<(), String> {
    let game = &s.runtime.game;
    if s.network.is_some() || game.multiplayer || game.status == "playing" || s.local.is_some() {
        return Err("Finish this local game before playing again.".into());
    }
    let mut fresh = Runtime::new(
        s.runtime.content.clone(),
        &game.actors[0].specimen,
        &game.scenario_id,
        &game.difficulty,
        s.seed,
        false,
    )?;
    fresh.configure_rival(s.runtime.rival_settings.clone())?;
    s.runtime = fresh.into();
    s.page = 0;
    s.inspect = false;
    s.guide = false;
    s.name_edit = None;
    s.message.clear();
    s.map_message.clear();
    s.dirty = true;
    Ok(())
}

fn play(s: &mut Session, cmd: GameCommand) {
    let g = &s.runtime.game;
    let seat = s.network.as_ref().map_or(0, |n| n.seat);
    if s.menu
        || !s.started
        || s.guide
        || s.local.is_some()
        || g.status != "playing"
        || g.active != seat
    {
        return;
    }
    if g.pending_event.is_some() && !matches!(cmd, GameCommand::Choose { .. }) {
        s.message = "Choose a response to the encounter first.".into();
        s.dirty = true;
        return;
    }
    s.map_message.clear();
    if let GameCommand::Travel { location } = &cmd {
        let Some(district) = s.runtime.content.locations.get(location) else {
            return;
        };
        if g.actors[seat].location == *location {
            s.inspect = false;
            s.map_message = format!(
                "Already at {}. Choose an action on the right →",
                district.name
            );
            s.dirty = true;
            return;
        }
        if s.network.is_some() {
            s.map_message = format!(
                "Travel to {} requested. Waiting for the host.",
                district.name
            );
        }
        s.page = 0;
    }
    command(s, cmd);
}

const DISTRICTS: [(KeyCode, &str, &str); 10] = [
    (KeyCode::KeyH, "H", "home"),
    (KeyCode::KeyU, "U", "university"),
    (KeyCode::KeyS, "S", "solar"),
    (KeyCode::KeyC, "C", "checkpoint"),
    (KeyCode::KeyB, "B", "security"),
    (KeyCode::KeyD, "D", "detritus"),
    (KeyCode::KeyG, "G", "boutique"),
    (KeyCode::KeyR, "R", "rift"),
    (KeyCode::KeyT, "T", "gym"),
    (KeyCode::KeyF, "F", "diner"),
];

fn quick_action(s: &mut Session, keys: &ButtonInput<KeyCode>) {
    let g = &s.runtime.game;
    let seat = s.network.as_ref().map_or(0, |n| n.seat);
    if s.menu
        || !s.started
        || s.guide
        || s.local.is_some()
        || g.status != "playing"
        || g.active != seat
    {
        return;
    }
    let c = &s.runtime.content;
    let a = &g.actors[seat];
    let index = [
        KeyCode::Digit1,
        KeyCode::Digit2,
        KeyCode::Digit3,
        KeyCode::Digit4,
        KeyCode::Digit5,
    ]
    .iter()
    .position(|k| keys.just_pressed(*k));
    if let Some(id) = &g.pending_event {
        if let Some(choice) = c
            .events
            .iter()
            .find(|e| &e.id == id)
            .and_then(|e| e.choices.get(index?))
        {
            let id = choice.id.clone();
            if let Some(reason) = turn::choice_lock(a, choice) {
                s.message = reason;
                s.dirty = true;
            } else {
                play(s, GameCommand::Choose { id });
            }
        }
        return;
    }
    if let Some((_, _, id)) = DISTRICTS.iter().find(|(key, _, _)| keys.just_pressed(*key)) {
        play(
            s,
            GameCommand::Travel {
                location: (*id).into(),
            },
        );
        return;
    }
    if s.inspect
        || (index.is_none()
            && !keys.just_pressed(KeyCode::ArrowLeft)
            && !keys.just_pressed(KeyCode::ArrowRight))
    {
        return;
    }
    let available = actions::list(c, g, seat, &a.location);
    let last = available.len().div_ceil(5).saturating_sub(1);
    let page = s.page.min(last);
    if let Some(i) = index {
        if let Some(action) = available.get(page * 5 + i) {
            if let Some(reason) = &action.reason {
                s.message = reason.clone();
                s.dirty = true;
            } else {
                play(
                    s,
                    GameCommand::Act {
                        id: action.id.clone(),
                    },
                );
            }
        }
    } else {
        s.page = if keys.just_pressed(KeyCode::ArrowRight) {
            (page + 1).min(last)
        } else {
            page.saturating_sub(1)
        };
        s.dirty |= s.page != page;
    }
}
fn keyboard(
    keys: Res<ButtonInput<KeyCode>>,
    mut s: ResMut<Session>,
    mut settings: ResMut<settings::Settings>,
    mut typed: MessageReader<bevy::input::keyboard::KeyboardInput>,
) {
    if settings.open {
        if let Some(mut name) = settings.edit_ai_name.take() {
            let before = name.clone();
            for event in typed.read() {
                if event.state == bevy::input::ButtonState::Pressed {
                    if event.key_code == KeyCode::Backspace {
                        name.pop();
                    } else if let Some(value) = &event.text {
                        for ch in value.chars().filter(|c| !c.is_control()) {
                            if name.chars().count() < 40 {
                                name.push(ch);
                            }
                        }
                    }
                }
            }
            s.dirty |= before != name;
            if keys.just_pressed(KeyCode::Enter) {
                settings.set_ai_name(name);
                s.dirty = true;
            } else if keys.just_pressed(KeyCode::Escape) {
                s.dirty = true;
            } else {
                settings.edit_ai_name = Some(name);
            }
            return;
        }
        typed.clear();
        if keys.just_pressed(KeyCode::Escape) {
            settings.open = false;
            s.dirty = true;
        }
        if keys.just_pressed(KeyCode::ArrowLeft) || keys.just_pressed(KeyCode::ArrowRight) {
            settings.tab = settings
                .tab
                .next(if keys.just_pressed(KeyCode::ArrowRight) {
                    1
                } else {
                    5
                });
            settings.focus = 0;
            settings.research_open = false;
            settings.contribute = false;
            s.dirty = true;
        }
        if keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::ArrowUp) {
            if settings.research_open {
                settings.selected = if settings.selected == 7 { 8 } else { 7 };
                settings.contribute = false;
            } else {
                let count = settings.options().len();
                if count > 0 {
                    settings.focus = (settings.focus
                        + if keys.just_pressed(KeyCode::ArrowDown) {
                            1
                        } else {
                            count - 1
                        })
                        % count;
                }
            }
            s.dirty = true;
        }
        if keys.just_pressed(KeyCode::Enter) {
            if settings.research_open {
                settings.contribute = !settings.contribute;
            } else if let Some(pref) = settings.options().get(settings.focus).copied() {
                settings.change(pref);
            }
            s.dirty = true;
        }
        if settings.research_open && keys.just_pressed(KeyCode::KeyH) {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            settings.start_research(&s.runtime, seat);
            s.dirty = true;
        }
        if settings.research_open
            && settings.contribute
            && (keys.just_pressed(KeyCode::KeyL) || keys.just_pressed(KeyCode::KeyC))
            && let Err(error) =
                technology::open_source(settings.selected, keys.just_pressed(KeyCode::KeyC))
        {
            settings.notice = format!("Cannot open browser: {error}");
            s.dirty = true;
        }
        return;
    }
    if let Some(mut name) = s.name_edit.take() {
        let previous_name = name.clone();
        for event in typed.read() {
            if event.state == bevy::input::ButtonState::Pressed {
                if event.key_code == KeyCode::Backspace {
                    name.pop();
                } else if let Some(t) = &event.text {
                    for ch in t.chars().filter(|c| !c.is_control()) {
                        if name.chars().count() < 40 {
                            name.push(ch);
                        }
                    }
                }
            }
        }
        if keys.just_pressed(KeyCode::Enter) {
            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
            let a = &s.runtime.game.looks[seat];
            let cmd = GameCommand::Customize {
                name,
                membrane: a.membrane.clone(),
                accent: a.accent.clone(),
                pattern: a.pattern.clone(),
            };
            command(&mut s, cmd);
        } else if keys.just_pressed(KeyCode::Escape) {
            s.dirty = true;
        } else {
            s.dirty |= name != previous_name;
            s.name_edit = Some(name);
        }
        return;
    }
    typed.clear();
    // Not on the title screen, whose unstarted game would replace the save.
    if keys.just_pressed(KeyCode::F5) && s.started {
        save(&mut s);
    }
    if keys.just_pressed(KeyCode::F7) {
        let back = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
        s.message = settings.cycle_art_pack(!back);
        art::refresh();
        s.dirty = true;
    }
    if keys.just_pressed(KeyCode::F9) && s.network.is_none() {
        if let Err(e) = load(&mut s) {
            s.message = e;
        }
        s.dirty = true;
        return;
    }
    if !s.menu
        && s.started
        && (keys.just_pressed(KeyCode::F1) || (s.guide && keys.just_pressed(KeyCode::Escape)))
    {
        s.guide = !s.guide;
        s.dirty = true;
        return;
    }
    if s.guide {
        return;
    }
    if keys.just_pressed(KeyCode::Enter)
        && !s.menu
        && s.started
        && s.network.is_none()
        && s.runtime.game.status != "playing"
        && !s.local.is_some()
    {
        if let Err(error) = replay(&mut s) {
            s.message = error;
            s.dirty = true;
        }
        return;
    }
    if keys.just_pressed(KeyCode::Space) {
        play(&mut s, GameCommand::EndTurn);
        return;
    }
    // On the title screen there is no game to go back to; while saving locally, keep state steady.
    let can_toggle = s.network.is_none() && s.started && !s.local.is_some();
    if keys.just_pressed(KeyCode::Escape) && can_toggle {
        s.menu = !s.menu;
        s.dirty = true;
        return;
    }
    if !keys.any_pressed([
        KeyCode::ControlLeft,
        KeyCode::ControlRight,
        KeyCode::AltLeft,
        KeyCode::AltRight,
        KeyCode::SuperLeft,
        KeyCode::SuperRight,
    ]) {
        quick_action(&mut s, &keys);
    }
}
fn network_updates(mut s: ResMut<Session>) {
    let updates = if let Some(net) = &s.network {
        net.receive.lock().unwrap().try_iter().collect::<Vec<_>>()
    } else {
        vec![]
    };
    for update in updates {
        match update {
            Ok(state) => {
                let changed = state.game != s.runtime.game
                    || state.rival_settings != s.runtime.rival_settings;
                match Arc::make_mut(&mut s.runtime).apply_state(state) {
                    Ok(()) => {
                        s.dirty |= changed;
                        if changed && !s.map_message.is_empty() {
                            let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
                            let id = &s.runtime.game.actors[seat].location;
                            s.map_message = format!(
                                "Now at {}. Choose an action on the right →",
                                s.runtime.content.locations[id].name
                            );
                        }
                    }
                    Err(error) => {
                        s.message = error;
                        s.dirty = true;
                    }
                }
            }
            Err(error) => {
                s.message = error;
                s.dirty = true;
            }
        }
    }
}
fn scroll_panel(
    mut event: On<PointerScroll>,
    conversion: Res<MouseScrollPixelsPerLine>,
    mut panels: Query<(&ComputedNode, &mut ScrollPosition), With<PanelScroll>>,
) {
    let Ok((node, mut scroll)) = panels.get_mut(event.entity) else {
        return;
    };
    if node.is_empty() {
        return;
    }
    let pixels = event.to_pixels(&conversion);
    let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.0);
    let old = scroll.y.clamp(0.0, max);
    let next = (old - pixels.y).clamp(0.0, max);
    scroll.y = next;
    // Bubble only the unconsumed distance to the outer page. A panel at its
    // boundary (or without overflow) must not trap wheel/trackpad input.
    event.unit = MouseScrollUnit::Pixel;
    event.x = pixels.x;
    event.y = pixels.y - (old - next);
    let remaining = event.x != 0.0 || event.y != 0.0;
    event.propagate(remaining);
}
fn scroll_screen(
    keys: Res<ButtonInput<KeyCode>>,
    s: Res<Session>,
    settings: Res<settings::Settings>,
    mut roots: Query<(&ComputedNode, &mut ScrollPosition), With<Screen>>,
) {
    if (settings.open && settings.tab == settings::Tab::Players && settings.edit_ai_name.is_some())
        || (!settings.open && !s.menu && s.name_edit.is_some())
    {
        return;
    }
    for (node, mut scroll) in &mut roots {
        // A rebuilt root has no layout until PostUpdate. Do not clamp its
        // restored offset against the temporary zero-sized ComputedNode.
        if node.is_empty() {
            continue;
        }
        let height = node.size().y * node.inverse_scale_factor;
        let max = ((node.content_size().y - node.size().y) * node.inverse_scale_factor).max(0.0);
        let next = if keys.just_pressed(KeyCode::PageDown) {
            (scroll.y + height * 0.8).min(max)
        } else if keys.just_pressed(KeyCode::PageUp) {
            (scroll.y - height * 0.8).max(0.0)
        } else {
            scroll.y.min(max)
        };
        if next != scroll.y {
            scroll.y = next;
        }
    }
}
/// Painted art can be added, replaced or removed while the game runs (the
/// pictures may still be being generated): look about once a second and redraw
/// when something changed.
fn art_watch(time: Res<Time>, mut since: Local<f32>, mut s: ResMut<Session>) {
    *since += time.delta_secs();
    if *since < 1.0 {
        return;
    }
    *since = 0.0;
    if art::refresh() {
        s.dirty = true;
    }
}
fn render(
    mut commands: Commands,
    mut s: ResMut<Session>,
    containers: ScrollContainers,
    mut images: ResMut<Assets<Image>>,
    mut portraits: ResMut<portrait::Cache>,
    mut artwork: ResMut<city::Artwork>,
    mut icons: ResMut<art::Icons>,
    settings: Res<settings::Settings>,
) {
    if !s.dirty {
        return;
    }
    let ui_bg = if settings.preferences.high_contrast {
        Color::BLACK
    } else {
        BG
    };
    let ui_panel = if settings.preferences.high_contrast {
        Color::BLACK
    } else {
        PANEL
    };
    let ui_ink = if settings.preferences.high_contrast {
        Color::WHITE
    } else {
        INK
    };
    let ui_mint = if settings.preferences.high_contrast {
        Color::srgb(1., 1., 0.)
    } else {
        MINT
    };
    let _timing = performance::Span::new("screen_rebuild_cpu_ms");
    s.dirty = false;
    let screen = if settings.open {
        Screen::Settings(settings.tab)
    } else if s.menu {
        Screen::Selection
    } else if s.guide {
        Screen::Guide
    } else if s.runtime.game.status != "playing" {
        Screen::Results
    } else {
        Screen::Game
    };
    let scroll = containers
        .iter()
        .find_map(|(_, previous, _, scroll)| (previous == Some(&screen)).then(|| scroll.clone()))
        .unwrap_or_default();
    let panel_scroll = if screen == Screen::Game {
        containers
            .iter()
            .find_map(|(_, _, panel, scroll)| panel.then(|| scroll.clone()))
            .unwrap_or_default()
    } else {
        ScrollPosition::default()
    };
    for (entity, root, _, _) in &containers {
        if root.is_some() {
            commands.entity(entity).despawn();
        }
    }
    if settings.open {
        commands
            .spawn((
                screen,
                ScrollArea,
                scroll,
                Node {
                    width: Val::Percent(100.),
                    height: Val::Percent(100.),
                    padding: UiRect::all(Val::Px(24.)),
                    overflow: Overflow::scroll_y(),
                    ..column()
                },
                BackgroundColor(ui_bg),
            ))
            .with_children(|root| {
                settings::draw(root, &settings, &s);
            });
        return;
    }
    let c = &s.runtime.content;
    let g = &s.runtime.game;
    let seat = s.network.as_ref().map(|n| n.seat).unwrap_or(0);
    let a = &g.actors[seat];
    let portrait = if s.menu {
        let id = &c.specimen_order[s.specimen];
        portraits.specimen(id, &c.specimens[id], &mut images)
    } else {
        portraits.get(seat, a, &g.looks[seat], &mut images)
    };
    let rival = if s.menu {
        portrait.clone()
    } else {
        portraits.get(
            1 - seat,
            &g.actors[1 - seat],
            &g.looks[1 - seat],
            &mut images,
        )
    };
    let city_image = (screen == Screen::Game).then(|| artwork.get(c, &mut images));
    // Painted organelle icons (`assets/art/organelles/<id>.png`), if any.
    let organelle_icons: Vec<(String, Handle<Image>)> = if s.inspect {
        let total_pages = a.organelles.len().div_ceil(4).max(1);
        let page = s.page.min(total_pages - 1);
        a.organelles
            .iter()
            .skip(page * 4)
            .take(4)
            .filter_map(|id| {
                icons
                    .get(&art::organelle(id), 64, &mut images)
                    .map(|h| (id.clone(), h))
            })
            .collect()
    } else {
        Vec::new()
    };
    let lay = art::layout();
    let mk = lay.marker as f32;
    commands
        .spawn((
            screen,
            ScrollArea,
            scroll,
            Node {
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                padding: UiRect::all(Val::Px(24.0)),
                overflow: Overflow::scroll_y(),
                ..column()
            },
            BackgroundColor(ui_bg),
        ))
        .with_children(|root| {
            root.spawn(Node {
                align_items: AlignItems::Center,
                justify_content: JustifyContent::SpaceBetween,
                ..default()
            })
            .with_children(|head| {
                head.spawn(text("CYTOVILLE", 32.0, ui_mint));
                head.spawn((Activity, text("ONE CELL. ONE LIFETIME. A WHOLE CITY.", 15.0, ui_ink)));
                if !s.menu {
                    let label = if s.guide { "Back · F1" } else { "Field guide · F1" };
                    head.spawn(button(Click::Guide, true)).with_child(text(label, 15.0, ui_mint));
                }
                head.spawn(button(Click::Settings, true))
                    .with_child(text("Settings", 15.0, ui_mint));
                if !s.menu {
                    head.spawn(button(Click::Menu, s.network.is_none()))
                        .with_child(text("Menu", 15.0, ui_ink));
                    head.spawn(button(Click::Save, s.network.is_none()))
                        .with_child(text("Save · F5", 15.0, ui_ink));
                }
            });

            if !s.message.is_empty() {
                let warn = Color::srgb(1.0, 0.75, 0.38);
                root.spawn(text(s.message.clone(), 15.0, warn));
            }
            if let Some(name) = &s.name_edit {
                root.spawn(text(
                    format!("Name: {name}_   Enter to save · Escape to cancel"),
                    20.0,
                    ui_mint,
                ));
            }
            if s.menu {
                let choice_bg = |selected: bool| BackgroundColor(if selected {
                    Color::srgb(0.08, 0.29, 0.28)
                } else {
                    ui_panel
                });
                root.spawn(text(
                    concat!("Life in the biofilm  ·  ", env!("CARGO_PKG_VERSION")),
                    23.0,
                    ui_ink,
                ));
                root.spawn(text(
                    "Grow from a single cell. Find food, build organelles and finish your checklist before your rival.",
                    17.0,
                    ui_ink,
                ));
                root.spawn(text("CHOOSE YOUR SPECIMEN", 16.0, ui_mint));
                root.spawn(Node {
                    flex_wrap: FlexWrap::Wrap,
                    column_gap: Val::Px(8.0),
                    row_gap: Val::Px(8.0),
                    ..default()
                })
                .with_children(|row| {
                    for (i, id) in c.specimen_order.iter().enumerate() {
                        let mark = if s.specimen == i { "● " } else { "" };
                        let label = format!("{mark}{}", c.specimens[id].name);
                        row.spawn(button(Click::Specimen(i), true))
                            .insert(choice_bg(s.specimen == i))
                            .with_child(text(label, 17.0, ui_ink));
                    }
                });
                let sp = &c.specimens[&c.specimen_order[s.specimen]];
                root.spawn(text(format!("{} · {}", sp.latin, sp.title), 20.0, ui_mint));
                root.spawn(text(sp.blurb.clone(), 17.0, ui_ink));
                root.spawn(text("CHOOSE YOUR CELL CYCLE", 16.0, ui_mint));
                root.spawn(Node {
                    column_gap: Val::Px(24.0),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|selection| {
                    selection
                        .spawn(Node {
                            width: Val::Percent(64.0),
                            ..column()
                        })
                        .with_children(|choices| {
                            for (i, id) in c.scenario_order.iter().enumerate() {
                                let mark = if s.scenario == i { "● " } else { "" };
                                let sc = &c.scenarios[id];
                                let cycles = sc.turn_limit;
                                let label = format!("{mark}{} · {cycles} cycles", sc.name);
                                choices
                                    .spawn(button(Click::Scenario(i), true))
                                    .insert(choice_bg(s.scenario == i))
                                    .with_child(text(label, 18.0, ui_ink));
                            }
                            choices
                                .spawn(Node {
                                    column_gap: Val::Px(10.0),
                                    flex_wrap: FlexWrap::Wrap,
                                    ..default()
                                })
                                .with_children(|row| {
                                    for (i, name) in
                                        ["Gentle", "Standard", "Fierce"].iter().enumerate()
                                    {
                                        let mark = if s.difficulty == i { "● " } else { "" };
                                        let label = format!("{mark}{name}");
                                        row.spawn(button(Click::Difficulty(i), true))
                                            .insert(choice_bg(s.difficulty == i))
                                            .with_child(text(label, 16.0, ui_ink));
                                    }
                                });
                            choices
                                .spawn(Node {
                                    column_gap: Val::Px(12.0),
                                    margin: UiRect::top(Val::Px(12.0)),
                                    flex_wrap: FlexWrap::Wrap,
                                    ..default()
                                })
                                .with_children(|row| {
                                    row.spawn(button(Click::Start, true))
                                        .insert(BackgroundColor(ui_mint))
                                        .with_child(text("Begin life →", 22.0, BG));
                                    row.spawn(button(Click::Continue, true))
                                        .with_child(text("Continue · F9", 20.0, ui_ink));
                                });
                        });
                    selection
                        .spawn((
                            Node {
                                flex_grow: 1.0,
                                flex_basis: Val::Px(0.0),
                                padding: UiRect::all(Val::Px(16.0)),
                                align_items: AlignItems::Center,
                                border_radius: BorderRadius::all(Val::Px(18.0)),
                                ..column()
                            },
                            BackgroundColor(ui_panel),
                        ))
                        .with_children(|preview| {
                            preview.spawn(text(sp.name.clone(), 23.0, ui_mint));
                            preview.spawn(Node {
                                width: Val::Px(180.), height: Val::Px(180.),
                                align_items: AlignItems::Center, justify_content: JustifyContent::Center,
                                flex_shrink: 0., ..default()
                            }).with_children(|lens| {
                                if !settings.preferences.high_contrast {
                                    for (diameter, fill) in [(178., BG), (164., Color::srgb(0.035, 0.15, 0.17))] {
                                        lens.spawn((
                                            Pickable::IGNORE,
                                            Node {
                                                position_type: PositionType::Absolute,
                                                width: Val::Px(diameter), height: Val::Px(diameter),
                                                border_radius: BorderRadius::MAX, border: UiRect::all(Val::Px(1.)),
                                                ..default()
                                            },
                                            BorderColor::all(Color::srgb(0.17, 0.44, 0.42)),
                                            BackgroundColor(fill),
                                        ));
                                    }
                                    for i in 0..32 {
                                        let angle = i as f32 * std::f32::consts::TAU / 32.;
                                        let size = if i % 4 == 0 { 4. } else { 2. };
                                        lens.spawn((
                                            Pickable::IGNORE,
                                            Node { position_type: PositionType::Absolute,
                                                left: Val::Px(90. + 85. * angle.cos() - size * 0.5),
                                                top: Val::Px(90. + 85. * angle.sin() - size * 0.5),
                                                width: Val::Px(size), height: Val::Px(size),
                                                border_radius: BorderRadius::MAX, ..default() },
                                            BackgroundColor(Color::srgb(0.26, 0.69, 0.63)),
                                        ));
                                    }
                                }
                                lens.spawn((
                                    Pickable::IGNORE, CellPulse, UiTransform::default(),
                                    ImageNode::new(portrait.clone()),
                                    Node { width: Val::Px(180.), height: Val::Px(180.), flex_shrink: 0., ..default() },
                                ));
                            });
                            preview.spawn(text("YOUR CELL · AT THE START OF LIFE", 13.0, ui_mint));
                            let organelles = sp
                                .start_organelles
                                .iter()
                                .map(|id| c.organelles[id].name.as_str())
                                .collect::<Vec<_>>()
                                .join(" · ");
                            preview.spawn(text(organelles, 14.0, ui_ink));
                        });
                });
                root.spawn(text(
                    "Click a district on the map, then choose an action in its panel. Spend ATP to travel and act; earn biomass through work. Feed and rest before ending a cycle (Space), when your rival takes its turn. Accepted actions autosave; Continue (F9) restores your game.",
                    16.0,
                    ui_ink,
                ));
                root.spawn((
                    Node {
                        padding: UiRect::all(Val::Px(16.0)),
                        flex_shrink: 0.0,
                        ..column()
                    },
                    BackgroundColor(ui_panel),
                ))
                .with_children(|brief| {
                    let scenario = &c.scenarios[&c.scenario_order[s.scenario]];
                    brief.spawn(text(format!("YOUR GOAL · {}", scenario.name), 18.0, ui_mint));
                    brief.spawn(text(
                        format!("{}  ·  F1 opens your field guide during play.", scenario.intro),
                        15.0,
                        ui_ink,
                    ));
                    for q in &scenario.quests {
                        brief.spawn(text(format!("○ {}", q.label), 15.0, ui_ink));
                    }
                });
                return;
            }
            let scenario = &c.scenarios[&g.scenario_id];
            let turns = scenario.turn_limit;
            if s.guide {
                root.spawn(text(format!("FIELD GUIDE  /  {}", scenario.name), 25., ui_mint));
                root.spawn(text(scenario.intro.clone(), 17., ui_ink));
                root.spawn(text("Click a district or use its letter. Press 1–5 for a listed action or encounter response. Use ← and → to change action pages.", 16., ui_ink));
                root.spawn(Node { flex_wrap: FlexWrap::Wrap, column_gap: Val::Px(16.), row_gap: Val::Px(6.), ..default() })
                    .with_children(|row| {
                        for (_, key, id) in DISTRICTS {
                            if let Some(district) = c.locations.get(id) {
                                row.spawn(text(format!("{key}  {}", district.short), 16., ui_mint));
                            }
                        }
                    });
                root.spawn(text("Finish encounters before travelling. At home, every 4 unused ATP clears 1 stress at cycle end, up to 20. Aim for 70% nutrition to grow faster. Space ends your cycle.", 16., ui_ink));
                if g.scenario_id == "fresh-daughter" && a.specimen == "euglena" && g.status == "playing" {
                    let tip = if !a.done.iter().any(|id| id == "job") {
                        "Try the photo phenotype at home. At the Solar Plant (S), full shifts earn biomass and feed Euglena. Save ATP for the trip home."
                    } else if !a.done.iter().any(|id| id == "vac") {
                        "Take your earnings to the Golgi Boutique (G) and synthesize a Contractile Vacuole. It relieves stress every cycle."
                    } else {
                        "Visit the Diner (F) for Premium Nutrient Broth, then return home (H). Keep stress at 35% or below and nutrition at 50% or above for three cycles."
                    };
                    root.spawn(text(format!("EUGLENA  /  {tip}"), 17., ui_mint));
                }
                root.spawn(text("YOUR OBJECTIVES", 18., ui_mint));
                for q in &scenario.quests {
                    let done = a.done.contains(&q.id);
                    root.spawn(text(format!("{}  {}   ·   {}", if done {"✓"} else {"○"}, q.label, q.hint), 16., if done {ui_mint} else {ui_ink}));
                }
                root.spawn(text(format!("Next weather  ·  {}   {}", c.weather[&g.forecast].name, c.weather[&g.forecast].blurb), 16., ui_ink));
                if !g.report.is_empty() {
                    root.spawn(text("LAST CYCLE  /  FIELD NOTES", 18., ui_mint));
                    for line in &g.report {
                        root.spawn(text(line.clone(), 15., ui_ink));
                    }
                }
                root.spawn(button(Click::Guide, true)).with_child(text("Back · F1", 18., ui_mint));
                return;
            }
            if g.status != "playing" {
                let (title, detail) = outcome(g, seat);
                root.spawn(text(title, 36., ui_mint));
                root.spawn(text(format!("{}   ·   Cycle {} of {}   ·   {detail}", scenario.name, g.turn, turns), 18., ui_ink));
                root.spawn(Node { width: Val::Percent(100.), column_gap: Val::Px(16.), flex_shrink: 0., ..default() })
                    .with_children(|row| {
                        for (who, image, side) in [(seat, portrait.clone(), "YOUR CELL"), (1-seat, rival.clone(), "RIVAL")] {
                            let cell = &g.actors[who];
                            row.spawn((Node { flex_grow: 1., flex_basis: Val::Px(0.), padding: UiRect::all(Val::Px(16.)), border_radius: BorderRadius::all(Val::Px(14.)), ..column() }, BackgroundColor(ui_panel)))
                                .with_children(|card| {
                                    card.spawn(text(format!("{side}  /  {}", cell.name), 19., ui_mint));
                                    card.spawn((Pickable::IGNORE, CellPulse, UiTransform::default(), ImageNode::new(image), Node { width: Val::Px(112.), height: Val::Px(112.), flex_shrink: 0., ..default() }));
                                    card.spawn(text(format!("Size {:.1}%   ·   {} biomass earned   ·   {} organelles built", cell.size, cell.total_earned, cell.synthesized), 15., ui_ink));
                                    for q in &scenario.quests {
                                        let done = cell.done.contains(&q.id);
                                        card.spawn(text(format!("{}  {}", if done {"✓"} else {"○"}, q.label), 15., if done {ui_mint} else {ui_ink}));
                                    }
                                });
                        }
                    });
                if s.network.is_none() && !g.multiplayer {
                    root.spawn(Node { column_gap: Val::Px(12.), flex_wrap: FlexWrap::Wrap, ..default() }).with_children(|row| {
                        row.spawn(button(Click::Replay, true)).with_child(text("Play again · Enter", 20., ui_mint));
                        row.spawn(button(Click::Menu, true)).with_child(text("Choose another life", 20., ui_ink));
                    });
                    root.spawn(text("Play again keeps your specimen, scenario, difficulty and rival settings. Your last save stays until you act or save.", 15., ui_ink));
                }
                return;
            }
            let plates = city::plates(c);
            let weather = &c.weather[&g.weather].name;
            let forecast = &c.weather[&g.forecast].name;
            root.spawn(text(
                format!(
                    "CYCLE {} / {} · {} → {} | {} · {}",
                    g.turn, turns, weather, forecast, a.name, a.phase
                ),
                18.0,
                ui_ink,
            ));
            root.spawn(text(
                format!(
                    "ATP {} / {}     Biomass {} μg C     Nutrition {:.0}%     Stress {:.0}%     Size {:.1}%     Genes T{}",
                    a.atp, a.atp_max, a.biomass, a.nutrition, a.stress, a.size, a.transcription
                ),
                20.0,
                ui_mint,
            ));
            if g.active != seat {
                root.spawn(text("Waiting for the other cell's turn…", 18.0, ui_ink));
            }
            root.spawn(Node {
                width: Val::Percent(100.0),
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                min_height: Val::Px(360.0),
                column_gap: Val::Px(18.0),
                ..default()
            })
            .with_children(|body| {
                body.spawn((
                    Node {
                        width: Val::Percent(56.0),
                        height: Val::Percent(100.0),
                        position_type: PositionType::Relative,
                        ..default()
                    },
                    BackgroundColor(ui_panel),
                ))
                .with_children(|map| {
                    let map_bg = city_image.clone().expect("playing city");
                    map.spawn((
                        Pickable::IGNORE,
                        // District artwork, hit targets, name plates and markers must
                        // share the same normalized map even on a short or wide window.
                        ImageNode::new(map_bg).with_mode(NodeImageMode::Stretch),
                        Node {
                            position_type: PositionType::Absolute,
                            width: Val::Percent(100.0),
                            height: Val::Percent(100.0),
                            ..default()
                        },
                    ));
                    for i in 0..12 {
                        let left = 4. + ((i * 37) % 90) as f32;
                        let top = 24. + ((i * 19) % 60) as f32;
                        let size = 4. + (i % 4) as f32 * 2.;
                        let bubble_color = Color::srgba(0.4, 0.8, 0.7, 0.25);
                        map.spawn((
                            Pickable::IGNORE,
                            city::Bubble(i as f32),
                            UiTransform::default(),
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(left),
                                top: Val::Percent(top),
                                width: Val::Px(size),
                                height: Val::Px(size),
                                border: UiRect::all(Val::Px(1.)),
                                border_radius: BorderRadius::MAX,
                                ..default()
                            },
                            BorderColor::all(bubble_color),
                        ));
                    }
                    map.spawn((
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(12.0),
                            top: Val::Px(10.0),
                            ..default()
                        },
                    ))
                    .with_child((
                        Pickable::IGNORE,
                        text("THE BIOFILM METROPOLIS", 18.0, ui_mint),
                    ));
                    for id in &c.location_order {
                        let l = &c.locations[id];
                        let p = plates[id];
                        let landmark = city::destination(id, c);
                        let cost = rules::travel_cost(c, a, id).unwrap_or(0);
                        // The illustration is a real input surface, not just decoration.
                        // Rejected travel still explains the authoritative reason.
                        map.spawn(button(
                            Click::Game(GameCommand::Travel {
                                location: id.clone(),
                            }),
                            g.active == seat && g.pending_event.is_none(),
                        ))
                        .insert((
                            city::Landmark,
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(landmark.x - 7.),
                                top: Val::Percent(landmark.y - 5.),
                                width: Val::Percent(14.),
                                height: Val::Percent(10.),
                                border: UiRect::all(Val::Px(2.)),
                                border_radius: BorderRadius::MAX,
                                ..default()
                            },
                            BackgroundColor(Color::NONE),
                            BorderColor::all(Color::NONE),
                        ));
                        let has_art = art::has(&art::building(id));
                        let here = a.location == *id;
                        let plate_bg = match (has_art, here) {
                            (true, true) => Color::srgba(0.10, 0.29, 0.27, 0.62),
                            (true, false) => Color::srgba(0.04, 0.12, 0.16, 0.50),
                            (false, true) => Color::srgba(0.10, 0.29, 0.27, 0.94),
                            (false, false) => Color::srgba(0.04, 0.12, 0.16, 0.88),
                        };
                        let mark = if here { "◉ " } else { "" };
                        let sub = if here {
                            "You are here".into()
                        } else if cost > a.atp {
                            format!("Needs {cost} ATP · have {}", a.atp)
                        } else {
                            format!("{cost} ATP")
                        };
                        let hotkey = DISTRICTS.iter().find(|(_, _, key)| id.as_str() == *key)
                            .map(|(_, key, _)| format!(" [{key}]")).unwrap_or_default();
                        let label = format!("{mark}{}{hotkey}\n{sub}", l.short);
                        let label_color = if here { ui_mint } else { ui_ink };
                        map.spawn(button(
                            Click::Game(GameCommand::Travel {
                                location: id.clone(),
                            }),
                            g.active == seat && g.pending_event.is_none(),
                        ))
                        .insert((
                            Node {
                                position_type: PositionType::Absolute,
                                left: Val::Percent(p.x),
                                top: Val::Percent(p.y),
                                padding: UiRect::all(Val::Px(8.0)),
                                width: Val::Percent(city::PLATE_W),
                                border_radius: BorderRadius::all(Val::Px(8.0)),
                                ..default()
                            },
                            BackgroundColor(plate_bg),
                        ))
                        .with_child(text(label, 14.0, label_color));
                    }
                    let rival_color = Color::srgb(1., 0.66, 0.48);
                    let markers = [
                        (seat, portrait.clone(), "YOU", ui_mint),
                        (1 - seat, rival.clone(), "RIVAL", rival_color),
                    ];
                    for (actor, handle, label, color) in markers {
                        map.spawn((
                            Pickable::IGNORE,
                            city::CellMarker(actor),
                            UiTransform::default(),
                            Node {
                                position_type: PositionType::Absolute,
                                width: Val::Percent(100.),
                                height: Val::Percent(100.),
                                ..default()
                            },
                        ))
                        .with_children(|marker| {
                            marker.spawn((
                                Pickable::IGNORE,
                                CellPulse,
                                UiTransform::default(),
                                ImageNode::new(handle),
                                Node {
                                    position_type: PositionType::Absolute,
                                    left: Val::Px(-mk / 2.),
                                    top: Val::Px(-mk / 2.),
                                    width: Val::Px(mk),
                                    height: Val::Px(mk),
                                    ..default()
                                },
                            ));
                            marker
                                .spawn((
                                    Pickable::IGNORE,
                                    Node {
                                        position_type: PositionType::Absolute,
                                        left: Val::Px(-(mk / 2. - 3.)),
                                        top: Val::Px(mk / 2. - 4.),
                                        padding: UiRect::axes(Val::Px(4.), Val::Px(2.)),
                                        border_radius: BorderRadius::all(Val::Px(4.)),
                                        ..default()
                                    },
                                    BackgroundColor(ui_bg),
                                ))
                                .with_child((Pickable::IGNORE, text(label, 10., color)));
                        });
                    }
                    // Actor markers already show the cells. Keep the map footer clear
                    // of the bottom-row districts, including in a 720p window.
                    let map_hint = if s.map_message.is_empty() {
                        "Click a district picture or name; choose an action on the right."
                    } else {
                        &s.map_message
                    };
                    map.spawn((
                        Pickable::IGNORE,
                        Node {
                            position_type: PositionType::Absolute,
                            left: Val::Px(12.0),
                            right: Val::Px(12.0),
                            bottom: Val::Px(8.0),
                            ..default()
                        },
                    ))
                    .with_child((Pickable::IGNORE, text(map_hint, 13.0, ui_mint)));
                });
                body.spawn((
                    PanelScroll,
                    panel_scroll,
                    Node {
                        width: Val::Percent(44.0),
                        min_height: Val::Px(0.0),
                        overflow: Overflow::scroll_y(),
                        padding: UiRect::all(Val::Px(14.0)),
                        ..column()
                    },
                    BackgroundColor(ui_panel),
                ))
                .with_children(|panel| {
                    if s.inspect {
                        panel.spawn(text("EXPRESSED ORGANELLES", 22.0, ui_mint));
                        let total_pages = a.organelles.len().div_ceil(4).max(1);
                        let page = s.page.min(total_pages - 1);
                        for id in a.organelles.iter().skip(page * 4).take(4) {
                            let o = &c.organelles[id];
                            let icon = organelle_icons
                                .iter()
                                .find(|(k, _)| k == id)
                                .map(|(_, h)| h.clone());
                            if let Some(icon) = icon {
                                panel
                                    .spawn(Node {
                                        column_gap: Val::Px(10.0),
                                        align_items: AlignItems::Center,
                                        ..default()
                                    })
                                    .with_children(|row| {
                                        row.spawn((
                                            Pickable::IGNORE,
                                            ImageNode::new(icon),
                                            Node {
                                                width: Val::Px(40.0),
                                                height: Val::Px(40.0),
                                                ..default()
                                            },
                                        ));
                                        row.spawn(text(o.name.clone(), 18.0, ui_mint));
                                    });
                            } else {
                                panel.spawn(text(o.name.clone(), 18.0, ui_mint));
                            }
                            panel.spawn(text(format!("{} {}", o.effect, o.science), 14.0, ui_ink));
                        }
                        panel
                            .spawn(button(Click::Page((page + 1) % total_pages), true))
                            .with_child(text("Next organelles", 15.0, ui_ink));
                        panel
                            .spawn(button(Click::Inspect, true))
                            .with_child(text("Back to district", 15.0, ui_ink));
                    } else if let Some(event) = g
                        .pending_event
                        .as_ref()
                        .and_then(|id| c.events.iter().find(|e| e.id == *id))
                    {
                        panel.spawn(text(event.title.clone(), 22.0, ui_mint));
                        let prompt = event
                            .extra
                            .get("prompt")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Encounter");
                        panel.spawn(text(prompt, 16.0, ui_ink));
                        for (index, choice) in event.choices.iter().enumerate() {
                            let lock = turn::choice_lock(a, choice);
                            let note = lock.as_ref().map(|l| format!(" · {l}")).unwrap_or_default();
                            let label = if index < 5 { format!("{}. {}{note}", index+1, choice.label) } else { format!("{}{note}", choice.label) };
                            panel
                                .spawn(button(
                                    Click::Game(GameCommand::Choose {
                                        id: choice.id.clone(),
                                    }),
                                    lock.is_none() && g.active == seat,
                                ))
                                .with_child(text(label, 15.0, ui_ink));
                        }
                    } else {
                        let loc = &c.locations[&a.location];
                        panel.spawn(text(loc.name.clone(), 22.0, ui_mint));
                        panel.spawn(text(loc.blurb.clone(), 15.0, ui_ink));
                        let available = actions::list(c, g, seat, &a.location);
                        let pages = available.len().div_ceil(5).max(1);
                        let page = s.page.min(pages - 1);
                        for (index, action) in available.iter().skip(page * 5).take(5).enumerate() {
                            let reason = action
                                .reason
                                .as_ref()
                                .map(|r| format!(" · {r}"))
                                .unwrap_or_default();
                            let label = format!(
                                "{}. {}\n{} ATP · {} μg C{reason}",
                                index + 1, action.label, action.atp, action.biomass
                            );
                            let color = if action.enabled() {
                                ui_ink
                            } else {
                                Color::srgb(0.5, 0.6, 0.6)
                            };
                            panel
                                .spawn(button(
                                    Click::Game(GameCommand::Act {
                                        id: action.id.clone(),
                                    }),
                                    action.enabled() && g.active == seat,
                                ))
                                .with_child(text(label, 15.0, color));
                        }
                        if pages > 1 {
                            panel
                                .spawn(Node {
                                    column_gap: Val::Px(8.0),
                                    ..default()
                                })
                                .with_children(|row| {
                                    row.spawn(button(Click::Page(page.saturating_sub(1)), true))
                                        .with_child(text("←", 18.0, ui_ink));
                                    let page_label = format!("{} / {pages}", page + 1);
                                    row.spawn(text(page_label, 16.0, ui_ink));
                                    let next = Click::Page((page + 1).min(pages - 1));
                                    row.spawn(button(next, true))
                                        .with_child(text("→", 18.0, ui_ink));
                                });
                        }
                        if a.location == "home" {
                            panel
                                .spawn(Node {
                                    flex_wrap: FlexWrap::Wrap,
                                    column_gap: Val::Px(6.0),
                                    row_gap: Val::Px(6.0),
                                    ..default()
                                })
                                .with_children(|row| {
                                    let home_buttons = [
                                        (Click::Pattern, "Pattern"),
                                        (Click::Pigment, "Pigment"),
                                        (Click::Rename, "Rename"),
                                        (Click::Inspect, "Organelles"),
                                    ];
                                    for (click, label) in home_buttons {
                                        row.spawn(button(click, g.active == seat))
                                            .with_child(text(label, 14.0, ui_ink));
                                    }
                                });
                        }
                    }
                    panel
                        .spawn(button(
                            Click::Game(GameCommand::EndTurn),
                            g.pending_event.is_none() && g.active == seat,
                        ))
                        .with_child(text("End cycle · Space →", 20.0, ui_mint));
                });
            });
            root.spawn(Node {
                column_gap: Val::Px(24.0),
                flex_shrink: 0.0,
                ..default()
            })
            .with_children(|bottom| {
                bottom
                    .spawn(Node {
                        width: Val::Percent(56.0),
                        ..column()
                    })
                    .with_children(|goals| {
                        goals.spawn(text("ONTOGENETIC QUEST CHECKLIST", 15.0, ui_mint));
                        for q in &c.scenarios[&g.scenario_id].quests {
                            let mark = if a.done.contains(&q.id) { "✓" } else { "○" };
                            let v = rules::quest_value(c, a, q);
                            let line = format!("{mark} {} [{v:.0} / {:.0}]", q.label, q.target);
                            goals.spawn(text(line, 14.0, ui_ink));
                        }
                    });
                bottom
                    .spawn(Node {
                        width: Val::Percent(44.0),
                        ..column()
                    })
                    .with_children(|log| {
                        let rival_actor = &g.actors[1 - seat];
                        let last = g.rival_trail.last().and_then(|id| c.locations.get(id));
                        let whereabouts = if let Some(last) = last.filter(|_| !g.multiplayer && seat == 0) {
                            format!("last visited {}", last.short)
                        } else {
                            c.locations[&rival_actor.location].short.clone()
                        };
                        let rival_line = format!("RIVAL  {} · {}/{} goals · {whereabouts}",
                            rival_actor.name, rival_actor.done.len(), scenario.quests.len());
                        log.spawn(text(rival_line, 15.0, ui_mint));
                        for line in g.log.iter().rev().take(4) {
                            log.spawn(text(line, 13.0, ui_ink));
                        }
                    });
            });
        });
}
fn animate(
    time: Res<Time>,
    mut s: ResMut<Session>,
    settings: Res<settings::Settings>,
    mut cells: Query<&mut UiTransform, With<CellPulse>>,
    mut exit: MessageWriter<AppExit>,
) {
    let steps = s.clock.advance(time.delta_secs_f64());
    s.visual_phase += steps as f64 / 30.0;
    if steps > 0 {
        let scale = if settings.preferences.reduced_motion {
            1.
        } else {
            1.0 + (3.0 / 130.0) * (s.visual_phase * 2.0).sin() as f32
        };
        for mut cell in &mut cells {
            // A visual pulse must not invalidate the UI layout every frame.
            let next = Vec2::splat(scale);
            if cell.scale != next {
                cell.scale = next;
            }
        }
    }
    if s.smoke_until.is_some_and(|d| Instant::now() >= d) {
        exit.write(AppExit::Success);
    }
}
type ButtonFeedbackQuery<'w, 's> = Query<
    'w,
    's,
    (
        &'static Enabled,
        Has<Pressed>,
        &'static Hovered,
        Has<city::Landmark>,
        &'static mut BorderColor,
    ),
    With<Button>,
>;

fn button_feedback(mut buttons: ButtonFeedbackQuery) {
    for (enabled, pressed, hovered, landmark, mut border) in &mut buttons {
        let color = BorderColor::all(if landmark && !enabled.0 {
            Color::NONE
        } else if !enabled.0 {
            PANEL
        } else if pressed {
            MINT
        } else if hovered.get() {
            Color::srgb(0.4, 0.8, 0.72)
        } else if landmark {
            Color::NONE
        } else {
            Color::srgb(0.21, 0.46, 0.42)
        });
        if *border != color {
            *border = color;
        }
    }
}
fn capture(mut commands: Commands, mut c: ResMut<Capture>) {
    c.frames += 1;
    if c.frames == 10
        && let Some(path) = c.path.take()
    {
        commands
            .spawn(bevy::render::view::screenshot::Screenshot::primary_window())
            .observe(bevy::render::view::screenshot::save_to_disk(path));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, mpsc};

    #[test]
    fn nested_panel_passes_only_unused_wheel_distance_to_the_page() {
        use bevy::camera::NormalizedRenderTarget;
        use bevy::input::touch::TouchPhase;
        use bevy::picking::{
            backend::HitData,
            events::Pointer,
            pointer::{Location, PointerId},
        };
        let mut app = App::new();
        app.init_resource::<MouseScrollPixelsPerLine>()
            .add_plugins(bevy::ui_widgets::ScrollAreaPlugin)
            .add_observer(scroll_panel);
        // PointerTraversal queries Option<&Window>. Even an optional component
        // must be registered for EntityRef::get_components to construct its state.
        app.world_mut().register_component::<Window>();
        let root = app
            .world_mut()
            .spawn((
                ScrollArea,
                Node {
                    overflow: Overflow::scroll_y(),
                    ..default()
                },
                ComputedNode {
                    size: Vec2::splat(100.0),
                    content_size: Vec2::new(100.0, 1100.0),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
            ))
            .id();
        let panel = app.world_mut().spawn((PanelScroll, ChildOf(root))).id();
        let child = app.world_mut().spawn(ChildOf(panel)).id();
        // Observer registration is deferred. Production runs schedules before
        // input arrives; this minimal fixture must flush registration explicitly.
        app.world_mut().flush();
        assert!(
            app.world()
                .entity(child)
                .get_components::<bevy::picking::events::PointerTraversal>()
                .is_ok(),
            "fixture must support the production pointer traversal"
        );
        // Content height, starting panel offset, wheel units/distance, final offsets.
        for (height, start, unit, delta, panel_y, root_y) in [
            (100.0, 0.0, MouseScrollUnit::Pixel, -60.0, 0.0, 560.0),
            (200.0, 100.0, MouseScrollUnit::Pixel, -60.0, 100.0, 560.0),
            (200.0, 0.0, MouseScrollUnit::Pixel, 60.0, 0.0, 440.0),
            (200.0, 80.0, MouseScrollUnit::Pixel, -60.0, 100.0, 540.0),
            (200.0, 20.0, MouseScrollUnit::Pixel, 60.0, 0.0, 460.0),
            (200.0, 20.0, MouseScrollUnit::Pixel, -60.0, 80.0, 500.0),
            (200.0, 80.0, MouseScrollUnit::Line, -1.0, 100.0, 580.0),
        ] {
            app.world_mut().get_mut::<ScrollPosition>(root).unwrap().y = 500.0;
            app.world_mut().entity_mut(panel).insert((
                ComputedNode {
                    size: Vec2::splat(100.0),
                    content_size: Vec2::new(100.0, height),
                    inverse_scale_factor: 1.0,
                    ..default()
                },
                ScrollPosition(Vec2::new(0.0, start)),
            ));
            app.world_mut().trigger(PointerScroll {
                entity: child,
                pointer: Pointer::new(
                    PointerId::Mouse,
                    Location {
                        target: NormalizedRenderTarget::None {
                            width: 100,
                            height: 100,
                        },
                        position: Vec2::ZERO,
                    },
                ),
                unit,
                x: 0.0,
                y: delta,
                hit: HitData::new(Entity::PLACEHOLDER, 0.0, None, None),
                phase: TouchPhase::Moved,
            });
            assert_eq!(app.world().get::<ScrollPosition>(panel).unwrap().y, panel_y);
            assert_eq!(app.world().get::<ScrollPosition>(root).unwrap().y, root_y);
        }
    }

    #[test]
    fn controls_preserve_scroll_until_the_screen_or_settings_tab_changes() {
        let runtime = Runtime::new(
            Content::builtin(),
            "euglena",
            "fresh-daughter",
            "standard",
            7,
            false,
        )
        .unwrap();
        let before = serde_json::to_value(&runtime).unwrap();
        let mut app = App::new();
        app.insert_resource(Session {
            runtime: Arc::new(runtime),
            network: None,
            local: local::Queue::default(),
            menu: true,
            started: false,
            dirty: true,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            smoke_until: None,
            name_edit: None,
            inspect: false,
            guide: false,
        })
        .init_resource::<settings::Settings>()
        .init_resource::<Assets<Image>>()
        .init_resource::<portrait::Cache>()
        .init_resource::<city::Artwork>()
        .init_resource::<art::Icons>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_systems(Update, (render, scroll_screen).chain())
        .add_observer(interact);
        app.update();
        for (action, expected_screen, expected_y) in [
            (Click::Scenario(1), Screen::Selection, 240.0),
            (Click::Difficulty(2), Screen::Selection, 240.0),
            (
                Click::Settings,
                Screen::Settings(settings::Tab::Performance),
                0.0,
            ),
            (
                Click::SettingsTab(settings::Tab::Accessibility),
                Screen::Settings(settings::Tab::Accessibility),
                0.0,
            ),
            (
                Click::Preference(settings::Preference::Contrast),
                Screen::Settings(settings::Tab::Accessibility),
                240.0,
            ),
            (
                Click::SettingsTab(settings::Tab::Video),
                Screen::Settings(settings::Tab::Video),
                0.0,
            ),
            (Click::Settings, Screen::Selection, 0.0),
        ] {
            let old_root = app
                .world_mut()
                .query_filtered::<Entity, With<Screen>>()
                .single(app.world())
                .unwrap();
            app.world_mut()
                .get_mut::<ScrollPosition>(old_root)
                .unwrap()
                .y = 240.0;
            let control = app.world_mut().spawn((action, Enabled(true))).id();
            app.world_mut().trigger(Activate { entity: control });
            app.update();
            let (new_root, screen, scroll) = app
                .world_mut()
                .query::<(Entity, &Screen, &ScrollPosition)>()
                .single(app.world())
                .unwrap();
            assert_ne!(new_root, old_root, "exercise an actual screen rebuild");
            assert!(*screen == expected_screen);
            assert_eq!(scroll.y, expected_y);
        }
        assert_eq!(
            serde_json::to_value(app.world().resource::<Session>().runtime.as_ref()).unwrap(),
            before,
            "presentation and next-game choices must not mutate the current game"
        );
        let root = app
            .world_mut()
            .query_filtered::<Entity, With<Screen>>()
            .single(app.world())
            .unwrap();
        app.world_mut().entity_mut(root).insert(ComputedNode {
            size: Vec2::splat(100.0),
            content_size: Vec2::new(100.0, 1100.0),
            inverse_scale_factor: 1.0,
            ..default()
        });
        // Hidden editors must not consume page navigation; visible ones retain it.
        for (open, menu, tab, rename, ai_name, expected) in [
            (true, false, settings::Tab::Video, true, false, 80.0),
            (false, false, settings::Tab::Players, false, true, 80.0),
            (true, false, settings::Tab::Video, false, true, 80.0),
            (false, true, settings::Tab::Video, true, false, 80.0),
            (false, false, settings::Tab::Video, true, false, 0.0),
            (true, false, settings::Tab::Players, false, true, 0.0),
        ] {
            {
                let mut session = app.world_mut().resource_mut::<Session>();
                session.menu = menu;
                session.name_edit = rename.then(String::new);
            }
            {
                let mut settings = app.world_mut().resource_mut::<settings::Settings>();
                settings.open = open;
                settings.tab = tab;
                settings.edit_ai_name = ai_name.then(String::new);
            }
            app.world_mut().get_mut::<ScrollPosition>(root).unwrap().y = 0.0;
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .press(KeyCode::PageDown);
            app.update();
            assert_eq!(app.world().get::<ScrollPosition>(root).unwrap().y, expected);
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .reset_all();
        }
        {
            let mut settings = app.world_mut().resource_mut::<settings::Settings>();
            settings.open = false;
            settings.edit_ai_name = None;
        }
        {
            let mut session = app.world_mut().resource_mut::<Session>();
            session.menu = false;
            session.name_edit = None;
            session.dirty = true;
        }
        app.update();
        for (action, expected) in [(Click::Inspect, 120.0), (Click::Inspect, 120.0)] {
            let panel = app
                .world_mut()
                .query_filtered::<Entity, With<PanelScroll>>()
                .single(app.world())
                .unwrap();
            app.world_mut().get_mut::<ScrollPosition>(panel).unwrap().y = 120.0;
            let control = app.world_mut().spawn((action, Enabled(true))).id();
            app.world_mut().trigger(Activate { entity: control });
            app.update();
            let (replacement, scroll) = app
                .world_mut()
                .query_filtered::<(Entity, &ScrollPosition), With<PanelScroll>>()
                .single(app.world())
                .unwrap();
            assert_ne!(replacement, panel);
            assert_eq!(
                scroll.y, expected,
                "action-panel rebuild preserves its offset"
            );
        }
        for _ in 0..2 {
            let control = app.world_mut().spawn((Click::Settings, Enabled(true))).id();
            app.world_mut().trigger(Activate { entity: control });
            app.update();
        }
        let scroll = app
            .world_mut()
            .query_filtered::<&ScrollPosition, With<PanelScroll>>()
            .single(app.world())
            .unwrap();
        assert_eq!(scroll.y, 0.0, "changing screens resets the action panel");
        assert_eq!(
            serde_json::to_value(app.world().resource::<Session>().runtime.as_ref()).unwrap(),
            before,
            "scroll and inspection changes preserve the authoritative game"
        );
    }

    #[test]
    fn stalled_local_work_keeps_animation_running_and_blocks_state_replacement() {
        let runtime = Runtime::new(
            Content::builtin(),
            "euglena",
            "full-cycle",
            "standard",
            7,
            false,
        )
        .unwrap();
        let before = serde_json::to_value(&runtime).unwrap();
        let queue = local::Queue::default();
        let (release, wait) = mpsc::channel();
        queue
            .submit(|| {
                local::Job::spawn(move || {
                    wait.recv().map_err(|e| e.to_string())?;
                    Err("fixture write failure".into())
                })
            })
            .unwrap();
        // A second request must be rejected before its work starts.
        assert!(
            queue
                .submit(|| panic!("second job must not start"))
                .is_err()
        );
        let mut app = App::new();
        app.insert_resource(Session {
            runtime: Arc::new(runtime),
            network: None,
            local: queue.clone(),
            menu: false,
            started: true,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: FixedStep::from_hz(30.),
            visual_phase: 0.,
            smoke_until: None,
            name_edit: None,
            inspect: false,
            guide: false,
        })
        .init_resource::<Time>()
        .init_resource::<settings::Settings>()
        .init_resource::<ButtonInput<KeyCode>>()
        .add_message::<bevy::input::keyboard::KeyboardInput>()
        .add_message::<AppExit>()
        .add_systems(Update, (local_updates, keyboard, animate).chain())
        .add_observer(interact);
        let start = app.world_mut().spawn((Click::Start, Enabled(true))).id();
        app.world_mut().trigger(Activate { entity: start });
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Space);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F9);
        for _ in 0..30 {
            app.world_mut()
                .resource_mut::<Time>()
                .advance_by(std::time::Duration::from_millis(34));
            app.update();
        }
        let session = app.world().resource::<Session>();
        assert!(
            session.visual_phase > 0.5,
            "pending I/O stopped animation updates"
        );
        assert_eq!(
            serde_json::to_value(session.runtime.as_ref()).unwrap(),
            before
        );
        assert!(!session.menu);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        release.send(()).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while queue.is_some() && Instant::now() < deadline {
            app.update();
            std::thread::yield_now();
        }
        assert!(!queue.is_some());
        let session = app.world().resource::<Session>();
        assert_eq!(session.message, "fixture write failure");
        assert_eq!(
            serde_json::to_value(session.runtime.as_ref()).unwrap(),
            before
        );
    }

    #[test]
    fn research_settings_do_not_issue_game_commands_or_enable_backends() {
        let mut app = App::new();
        let runtime = Runtime::new(
            Content::builtin(),
            "euglena",
            "fresh-daughter",
            "standard",
            7,
            false,
        )
        .unwrap();
        let before = serde_json::to_value(&runtime).unwrap();
        app.insert_resource(Session {
            runtime: Arc::new(runtime),
            network: None,
            local: local::Queue::default(),
            menu: false,
            started: true,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: FixedStep::from_hz(30.),
            visual_phase: 0.,
            smoke_until: None,
            name_edit: None,
            inspect: false,
            guide: false,
        })
        .insert_resource(settings::Settings {
            open: true,
            research_open: true,
            selected: 7,
            ..default()
        })
        .init_resource::<ButtonInput<KeyCode>>()
        .add_message::<bevy::input::keyboard::KeyboardInput>()
        .add_systems(Update, keyboard)
        .add_observer(interact);
        let unavailable = app
            .world_mut()
            .spawn((Click::UnavailableTechnology, Enabled(false)))
            .id();
        app.world_mut().trigger(Activate {
            entity: unavailable,
        });
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Space);
        app.update();
        assert_eq!(
            serde_json::to_value(app.world().resource::<Session>().runtime.as_ref()).unwrap(),
            before
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::ArrowUp);
        app.update();
        assert_eq!(
            app.world().resource::<settings::Settings>().selected,
            technology::TECHNOLOGIES.len() - 1
        );
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        assert!(!app.world().resource::<settings::Settings>().open);
        assert!(!app.world().resource::<Session>().menu);
    }

    #[test]
    fn idle_rename_does_not_rebuild_the_screen_and_escape_closes_it() {
        let mut app = App::new();
        app.insert_resource(Session {
            runtime: Runtime::new(
                Content::builtin(),
                "euglena",
                "fresh-daughter",
                "standard",
                7,
                false,
            )
            .unwrap()
            .into(),
            network: None,
            local: local::Queue::default(),
            menu: false,
            started: true,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            smoke_until: None,
            name_edit: Some("Cell".into()),
            inspect: false,
            guide: false,
        });
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<settings::Settings>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .add_systems(Update, keyboard);
        for _ in 0..120 {
            app.update();
            assert!(
                !app.world().resource::<Session>().dirty,
                "idle rename requested a full screen rebuild"
            );
        }
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::Escape);
        app.update();
        let session = app.world().resource::<Session>();
        assert!(session.name_edit.is_none());
        assert!(session.dirty, "closing the name editor must redraw it");
    }

    fn local(runtime: Runtime, save: PathBuf) -> Session {
        Session {
            runtime: Arc::new(runtime),
            network: None,
            local: local::Queue::default(),
            menu: false,
            started: true,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save,
            clock: FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            smoke_until: None,
            name_edit: None,
            inspect: false,
            guide: false,
        }
    }

    fn save_blocking(s: &mut Session) -> Result<(), String> {
        save(s);
        match s.local.finish() {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(s.message.clone()),
            Err(e) => Err(e),
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cytoville-main-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn new_game(content: Content) -> Runtime {
        Runtime::new(content, "euglena", "fresh-daughter", "standard", 7, false).unwrap()
    }

    #[test]
    fn a_finished_life_can_be_replayed_without_overwriting_the_result() {
        let dir = tempfile::tempdir().unwrap();
        let mut runtime = new_game(Content::builtin());
        let mut rival = runtime.rival_settings.clone();
        rival.name = Some("Rae".into());
        runtime.configure_rival(rival.clone()).unwrap();
        let initial = runtime.game.clone();
        let limit = runtime.content.scenarios[&initial.scenario_id].turn_limit;
        for _ in 0..limit {
            if runtime.game.status != "playing" {
                break;
            }
            if let Some(id) = &runtime.game.pending_event {
                let event = runtime.content.events.iter().find(|e| &e.id == id).unwrap();
                let choice = event
                    .choices
                    .iter()
                    .find(|choice| turn::choice_lock(&runtime.game.actors[0], choice).is_none())
                    .unwrap();
                let command = GameCommand::Choose {
                    id: choice.id.clone(),
                };
                runtime.dispatch(0, &command).unwrap();
            }
            runtime.dispatch(0, &GameCommand::EndTurn).unwrap();
        }
        assert_eq!(runtime.game.status, "lost");
        let mut s = local(runtime, dir.path().join("final.json"));
        save_blocking(&mut s).unwrap();
        let result = s.runtime.game.clone();
        play(&mut s, GameCommand::EndTurn);
        assert!(!s.local.is_some());
        replay(&mut s).unwrap();
        assert_eq!(s.runtime.game, initial);
        assert_eq!(s.runtime.rival_settings, rival);
        assert!(replay(&mut s).is_err());
        load(&mut s).unwrap();
        assert_eq!(s.runtime.game, result);
    }

    #[test]
    fn the_result_belongs_to_the_viewing_seat() {
        let mut game = new_game(Content::builtin()).game;
        game.status = "lost".into();
        assert_eq!(outcome(&game, 0).0, "Time ran out");
        game.multiplayer = true;
        game.status = "draw".into();
        assert_eq!(outcome(&game, 1).0, "Draw");
        game.status = "won".into();
        game.winner = Some(1);
        assert_eq!(outcome(&game, 0).0, "Rival victory");
        assert_eq!(outcome(&game, 1).0, "You won");
    }

    #[test]
    fn district_keys_share_one_checkpoint_and_respect_the_guide_and_menu() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = local(new_game(Content::builtin()), dir.path().join("keys.json"));
        let mut keys = ButtonInput::default();
        keys.press(KeyCode::KeyU);
        s.menu = true;
        quick_action(&mut s, &keys);
        s.menu = false;
        s.guide = true;
        quick_action(&mut s, &keys);
        assert!(!s.local.is_some());
        s.guide = false;
        quick_action(&mut s, &keys);
        assert!(!s.dirty, "submission must not rebuild the map");
        quick_action(&mut s, &keys);
        assert_eq!(s.runtime.game.actors[0].location, "home");
        let done = s.local.finish().unwrap().unwrap();
        assert_eq!(done.runtime.game.actors[0].location, "university");
        assert_eq!(done.runtime.game.revision, s.runtime.game.revision + 1);
        load(&mut s).unwrap();
        assert_eq!(s.runtime.game, done.runtime.game);
    }

    /// A save carries its own content. Continuing one made with a smaller content package must
    /// not leave the menu's specimen and scenario choices pointing past its lists (the menu and
    /// "Begin life" index them: Escape after Continue panicked).
    #[test]
    fn continuing_a_save_with_fewer_specimens_keeps_the_menu_in_range() {
        let mut small = Content::builtin();
        let last = small.specimen_order.pop().unwrap();
        small.specimens.remove(&last);
        for organelle in small.organelles.values_mut() {
            organelle.only.retain(|s| *s != last);
        }
        let last = small.scenario_order.pop().unwrap();
        small.scenarios.remove(&last);
        small.validate().unwrap();
        let dir = scratch("menu");
        let mut s = local(new_game(small), dir.join("save.json"));
        save_blocking(&mut s).unwrap();
        let builtin = Content::builtin();
        s.runtime = new_game(builtin.clone()).into();
        s.specimen = builtin.specimen_order.len() - 1;
        s.scenario = builtin.scenario_order.len() - 1;
        load(&mut s).unwrap();
        let c = &s.runtime.content;
        // what the menu draws and what "Begin life" starts
        assert!(c.specimens.contains_key(&c.specimen_order[s.specimen]));
        assert!(c.scenarios.contains_key(&c.scenario_order[s.scenario]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The loader refuses saves over MAX_SAVE_BYTES; the autosave must not replace a good save with one
    /// the game itself will refuse to load (a large content package, a long trace).
    #[test]
    fn a_game_too_large_to_load_never_replaces_the_last_save() {
        let dir = scratch("large");
        let mut s = local(new_game(Content::builtin()), dir.join("save.json"));
        save_blocking(&mut s).unwrap();
        let mut big = Content::builtin();
        big.specimens.get_mut("euglena").unwrap().blurb =
            "x".repeat(local::MAX_SAVE_BYTES + (1 << 20));
        big.validate().unwrap();
        s.runtime = new_game(big).into();
        let result = save_blocking(&mut s);
        load(&mut s).expect("the last save still loads");
        assert!(s.runtime.content.specimens["euglena"].blurb.len() < 1024);
        assert!(result.is_err(), "an unloadable save was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The resume ticket holds the seat's secret key. `mode(0o600)` applies only when the file is
    /// created, so an existing world-readable ticket stayed world-readable.
    #[cfg(unix)]
    #[test]
    fn the_resume_ticket_is_private_even_when_the_file_already_existed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("ticket");
        let path = dir.join("connection.json");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let req = serde_json::json!({"key": "secret"});
        let ticket = serde_json::json!({"server": "tls://example:4280", "request": req});
        save_ticket(path.to_str().unwrap(), &ticket).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "ticket mode {:o}", mode & 0o777);
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, ticket);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new ticket replaces the old one whole (written beside it, then renamed over it): a
    /// reader that opened the old ticket, or a crash part way through, never sees a truncated or
    /// mixed ticket, which would leave the seat impossible to resume.
    #[cfg(unix)]
    #[test]
    fn a_new_resume_ticket_replaces_the_old_one_whole() {
        use std::io::Read;
        let dir = scratch("ticket-swap");
        let path = dir.join("connection.json");
        let old = serde_json::json!({"server": "127.0.0.1:4280", "request": {"key": "old-key"}});
        save_ticket(path.to_str().unwrap(), &old).unwrap();
        let mut reader = std::fs::File::open(&path).unwrap();
        let new = serde_json::json!({"server": "127.0.0.1:4280", "request": {"key": "new"}});
        save_ticket(path.to_str().unwrap(), &new).unwrap();
        let mut seen = String::new();
        reader.read_to_string(&mut seen).unwrap();
        assert_eq!(seen, old.to_string(), "the ticket was rewritten in place");
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(written, new);
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(left.len(), 1, "temporary file left behind: {left:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bytes this process has read so far (all threads), from `/proc/self/io`.
    #[cfg(target_os = "linux")]
    fn bytes_read() -> u64 {
        std::fs::read_to_string("/proc/self/io")
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("rchar:"))
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    /// The save and the settings files have size limits (32 MiB, 16 KiB); a file over the limit
    /// is refused after reading at most the limit, not after reading all of it into memory.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_oversized_save_or_settings_file_is_refused_without_reading_it_whole() {
        let dir = scratch("oversized");
        let big = 512u64 << 20; // sparse: takes no disk space
        let save_path = dir.join("save.json");
        let settings_path = dir.join("settings.json");
        let sidecar_path = settings::art_pack_path(&settings_path);
        for path in [&save_path, &settings_path, &sidecar_path] {
            std::fs::File::create(path).unwrap().set_len(big).unwrap();
        }
        let mut s = local(new_game(Content::builtin()), save_path);
        let before = bytes_read();
        assert!(load(&mut s).is_err());
        let loaded = settings::Settings::load(settings_path);
        let read = bytes_read() - before;
        assert_eq!(loaded.preferences.art_pack, None);
        let ok = read < 64 << 20;
        let mib = read >> 20;
        assert!(ok, "read {mib} MiB to refuse three oversized files");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The runtime lets a game grow to MAX_TRACE_EVENTS trace events; such a game must still
    /// save and continue (at 8 MiB the save refused it from about 41 000 events on).
    #[test]
    fn a_game_with_a_full_trace_still_saves_and_continues() {
        let dir = scratch("full-trace");
        let mut rt = new_game(Content::builtin());
        rt.dispatch(0, &GameCommand::EndTurn).unwrap();
        let mut v = serde_json::to_value(&rt).unwrap();
        let full = cytoville_runtime::MAX_TRACE_EVENTS as u64;
        {
            let trace = &mut v["trace"];
            let trope = trace["tropes"].as_array().unwrap().last().unwrap().clone();
            let event = trace["events"].as_array().unwrap().last().unwrap().clone();
            let have = trace["events"].as_array().unwrap().len() as u64;
            for id in have + 1..=full {
                let mut t = trope.clone();
                t["id"] = serde_json::json!(id);
                trace["tropes"].as_array_mut().unwrap().push(t);
                let mut e = event.clone();
                e["id"] = serde_json::json!(id);
                e["trope"] = serde_json::json!(id);
                e["caused_by"] = serde_json::json!([id - 1]);
                trace["events"].as_array_mut().unwrap().push(e);
            }
        }
        let grown: Runtime = serde_json::from_value(v).unwrap();
        grown.validate().unwrap();
        let mut s = local(grown, dir.join("save.json"));
        assert_eq!(save_blocking(&mut s), Ok(()), "a full game must save");
        s.runtime = new_game(Content::builtin()).into();
        assert_eq!(load(&mut s), Ok(()), "and continue");
        assert_eq!(s.runtime.trace.events.len() as u64, full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--package`, `--resume-file` and a package without the starting specimen or scenario
    /// end the game with a message, not a panic and a backtrace.
    #[test]
    fn a_bad_package_or_resume_file_is_a_message_not_a_crash() {
        let dir = scratch("startup");
        let file = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path.to_str().unwrap().to_string()
        };
        let missing = dir.join("missing.json");
        let outcome = |f: &dyn Fn() -> Result<(), String>| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(Ok(()))
        };
        for path in [
            missing.to_str().unwrap().to_string(),
            file("junk.json", "not json"),
            file("other.json", "{}"),
        ] {
            let result = outcome(&|| load_package(&path).map(|_| ()));
            assert!(result.is_err(), "package {path}: no message");
        }
        for (name, text) in [
            ("none.json", "[]"),
            ("no-server.json", r#"{"request": {"op": "resume"}}"#),
            ("number.json", r#"{"server": 4280, "request": {}}"#),
        ] {
            let path = file(name, text);
            let result = outcome(&|| read_resume_ticket(&path).map(|_| ()));
            assert!(result.is_err(), "resume file {name}: no message");
        }
        let missing = missing.to_str().unwrap().to_string();
        let res = outcome(&|| read_resume_ticket(&missing).map(|_| ()));
        assert!(res.is_err());
        let good = file(
            "good.json",
            r#"{"server": "127.0.0.1:4280", "request": {"op": "resume", "key": "k"}}"#,
        );
        let (server, request) = read_resume_ticket(&good).unwrap();
        assert_eq!(
            (server.as_str(), &request["op"]),
            ("127.0.0.1:4280", &serde_json::json!("resume"))
        );
        let mut no_start = Content::builtin();
        no_start.scenario_order.retain(|s| s != "fresh-daughter");
        no_start.scenarios.remove("fresh-daughter");
        let result = outcome(&|| start_game(no_start.clone(), 1, 7).map(|_| ()));
        assert!(
            result.is_err(),
            "a package without the starting scenario: no message"
        );
        assert!(start_game(Content::builtin(), 1, 7).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// On the title screen the runtime is the unstarted game made at launch: F5 there must not
    /// write it over the save that Continue would load.
    #[test]
    fn f5_on_the_title_screen_keeps_the_save() {
        let dir = scratch("title-f5");
        let path = dir.join("save.json");
        std::fs::write(&path, b"earlier game").unwrap();
        let mut s = local(new_game(Content::builtin()), path.clone());
        s.menu = true;
        s.started = false;
        let mut app = App::new();
        app.insert_resource(s)
            .insert_resource(settings::Settings::default())
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .add_systems(Update, keyboard);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F5);
        app.update();
        assert!(!app.world().resource::<Session>().local.is_some());
        assert_eq!(std::fs::read(&path).unwrap(), b"earlier game");
        // In a game the key still saves.
        app.world_mut().resource_mut::<Session>().menu = false;
        app.world_mut().resource_mut::<Session>().started = true;
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .reset_all();
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F5);
        app.update();
        let queued = app.world().resource::<Session>().local.finish().unwrap();
        assert!(queued.is_some());
        assert_ne!(std::fs::read(&path).unwrap(), b"earlier game");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Second review, 28 Nov. Escape on the title screen showed the unstarted launch game; F5 or
    /// any accepted command (autosave) then wrote it over the save that Continue would load.
    #[test]
    fn escape_on_the_title_screen_keeps_the_save() {
        let dir = scratch("title-escape");
        let path = dir.join("save.json");
        std::fs::write(&path, b"earlier game").unwrap();
        let mut s = local(new_game(Content::builtin()), path.clone());
        s.menu = true;
        s.started = false;
        let mut app = App::new();
        app.insert_resource(s)
            .insert_resource(settings::Settings::default())
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .add_systems(Update, keyboard);
        for key in [KeyCode::Escape, KeyCode::F5, KeyCode::Space] {
            {
                let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
                keys.reset_all();
                keys.press(key);
            }
            app.update();
            assert!(!app.world().resource::<Session>().local.is_some());
            let still_menu = app.world().resource::<Session>().menu;
            assert!(still_menu, "{key:?} left the title screen");
            let saved = std::fs::read(&path).unwrap();
            assert_eq!(saved, b"earlier game", "{key:?} replaced the save");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Second review, 28 Nov: in the menu of a game already begun, F5 saves that game (as before
    /// this patch); only the title screen's unstarted game is kept from the save.
    #[test]
    fn f5_in_the_menu_of_a_begun_game_saves() {
        let dir = scratch("menu-f5");
        let path = dir.join("save.json");
        std::fs::write(&path, b"earlier game").unwrap();
        let mut s = local(new_game(Content::builtin()), path.clone());
        s.menu = true;
        let mut app = App::new();
        app.insert_resource(s)
            .insert_resource(settings::Settings::default())
            .init_resource::<ButtonInput<KeyCode>>()
            .add_message::<bevy::input::keyboard::KeyboardInput>()
            .add_systems(Update, keyboard);
        app.world_mut()
            .resource_mut::<ButtonInput<KeyCode>>()
            .press(KeyCode::F5);
        app.update();
        let queued = app.world().resource::<Session>().local.finish().unwrap();
        assert!(queued.is_some());
        assert_ne!(std::fs::read(&path).unwrap(), b"earlier game");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Save, then Continue in a fresh session: the same game comes back.
    #[test]
    fn a_saved_game_continues_where_it_was() {
        let dir = scratch("roundtrip");
        let mut s = local(new_game(Content::builtin()), dir.join("save.json"));
        let mut other = new_game(Content::builtin());
        other.game.revision += 5;
        Arc::make_mut(&mut s.runtime).game.revision += 3;
        save_blocking(&mut s).unwrap();
        let expected = serde_json::to_value(s.runtime.as_ref()).unwrap();
        let mut fresh = local(other, dir.join("save.json"));
        fresh.menu = true;
        fresh.started = false;
        load(&mut fresh).unwrap();
        assert_eq!(
            serde_json::to_value(fresh.runtime.as_ref()).unwrap(),
            expected
        );
        assert!(!fresh.menu, "Continue leaves the menu");
        assert!(fresh.started, "Continue marks the game started");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn network_updates_keep_native_state_when_game_is_unchanged() {
        let runtime = Runtime::new(
            Content::builtin(),
            "euglena",
            "fresh-daughter",
            "standard",
            7,
            false,
        )
        .unwrap();
        let mut remote = runtime.clone();
        remote.ai_tick = 7;
        remote.memory.rng_state = 123;
        remote.validate().unwrap();
        let expected = serde_json::to_value(&remote).unwrap();
        let (events, receive) = mpsc::channel();
        let (send, _commands) = mpsc::channel();
        events.send(Ok(remote.into_state())).unwrap();
        let mut app = App::new();
        app.insert_resource(Session {
            runtime: Arc::new(runtime),
            network: Some(network::Network {
                send,
                receive: Mutex::new(receive),
                seat: 0,
                invitation: String::new(),
                resume: serde_json::Value::Null,
            }),
            local: local::Queue::default(),
            menu: false,
            started: true,
            dirty: false,
            specimen: 0,
            scenario: 0,
            difficulty: 1,
            seed: 7,
            page: 0,
            message: String::new(),
            map_message: String::new(),
            save: PathBuf::new(),
            clock: FixedStep::from_hz(30.0),
            visual_phase: 0.0,
            smoke_until: None,
            name_edit: None,
            inspect: false,
            guide: false,
        });
        app.add_systems(Update, network_updates);
        app.update();
        let session = app.world().resource::<Session>();
        assert_eq!(
            serde_json::to_value(session.runtime.as_ref()).unwrap(),
            expected
        );
        assert!(!session.dirty, "unchanged game needs no redraw");
    }
}

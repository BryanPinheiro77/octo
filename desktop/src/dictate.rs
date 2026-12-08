use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use orkai::fsutil;
use orkai::util::lock;
use serde::{Deserialize, Serialize};
use tauri::{
    AppHandle, Emitter, Manager, Monitor, PhysicalPosition, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

use crate::island::{self, DragAction, Region};
use crate::link::Link;

const LABEL: &str = "dictate";
const PAGE: &str = "dictate.html";
const SIDE_EVENT: &str = "dictate-side";
const TITLE: &str = "Octo";
const COMPACT: f64 = 28.0;
const MAX_WIDTH: f64 = 240.0;
const MARGIN: f64 = 24.0;
const DRAG_POLL: Duration = Duration::from_millis(16);
const DRAG_TIMEOUT: Duration = Duration::from_secs(30);
const GLIDE_STEPS: u32 = 10;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Anchor {
    TopLeft,
    Top,
    TopRight,
    Left,
    Right,
    BottomLeft,
    #[default]
    Bottom,
    BottomRight,
}

impl Anchor {
    const ALL: [Anchor; 8] = [
        Anchor::TopLeft,
        Anchor::Top,
        Anchor::TopRight,
        Anchor::Left,
        Anchor::Right,
        Anchor::BottomLeft,
        Anchor::Bottom,
        Anchor::BottomRight,
    ];

    fn spot(self, area: Region, width: f64, height: f64, margin: f64) -> (f64, f64) {
        let left = area.x + margin;
        let right = area.x + area.width - width - margin;
        let middle_x = area.x + (area.width - width) / 2.0;
        let top = area.y + margin;
        let bottom = area.y + area.height - height - margin;
        let middle_y = area.y + (area.height - height) / 2.0;
        match self {
            Anchor::TopLeft => (left, top),
            Anchor::Top => (middle_x, top),
            Anchor::TopRight => (right, top),
            Anchor::Left => (left, middle_y),
            Anchor::Right => (right, middle_y),
            Anchor::BottomLeft => (left, bottom),
            Anchor::Bottom => (middle_x, bottom),
            Anchor::BottomRight => (right, bottom),
        }
    }

    fn side(self) -> &'static str {
        match self {
            Anchor::TopLeft | Anchor::Left | Anchor::BottomLeft => "left",
            Anchor::Top | Anchor::Bottom => "center",
            Anchor::TopRight | Anchor::Right | Anchor::BottomRight => "right",
        }
    }

    fn nearest(area: Region, width: f64, height: f64, margin: f64, x: f64, y: f64) -> Anchor {
        let distance = |anchor: &Anchor| {
            let (spot_x, spot_y) = anchor.spot(area, width, height, margin);
            (spot_x - x).powi(2) + (spot_y - y).powi(2)
        };
        Self::ALL.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or_default()
    }
}

#[derive(Serialize, Deserialize)]
struct Dock {
    anchor: Anchor,
    monitor: Option<String>,
    origin: [i32; 2],
}

pub struct Pill {
    dragging: AtomicBool,
    width: Mutex<f64>,
}

impl Default for Pill {
    fn default() -> Self {
        Self { dragging: AtomicBool::new(false), width: Mutex::new(COMPACT) }
    }
}

fn fitted_width(width: f64) -> f64 {
    if width.is_finite() { width.clamp(COMPACT, MAX_WIDTH).round() } else { COMPACT }
}

fn dock_file(app: &AppHandle) -> PathBuf {
    app.state::<Link>().hub().store().home().root().join("dictate-position.json")
}

fn scale_of(monitor: &Monitor) -> f64 {
    monitor.scale_factor() / island::desktop_scale(monitor.scale_factor())
}

fn extent(monitor: &Monitor, width: f64) -> (f64, f64, f64) {
    let scale = scale_of(monitor);
    (width * scale, COMPACT * scale, MARGIN * scale)
}

fn saved_dock(app: &AppHandle) -> Option<Dock> {
    fsutil::read_json_opt::<Dock>(&dock_file(app)).ok().flatten()
}

fn place(window: &WebviewWindow, dock: Option<&Dock>, width: f64) -> Anchor {
    let anchor = dock.map_or(Anchor::default(), |dock| dock.anchor);
    let monitor = dock
        .and_then(|dock| island::saved_monitor(window, dock.monitor.as_ref(), dock.origin))
        .or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return anchor };
    let (width, height, margin) = extent(&monitor, width);
    let (x, y) = anchor.spot(island::monitor_area(&monitor, true), width, height, margin);
    let _ = island::move_window(window, x, y);
    anchor
}

fn glide(window: &WebviewWindow, from: (f64, f64), to: (f64, f64)) {
    for step in 1..=GLIDE_STEPS {
        let progress = f64::from(step) / f64::from(GLIDE_STEPS);
        let eased = 1.0 - (1.0 - progress).powi(3);
        let _ = island::move_window(window, from.0 + (to.0 - from.0) * eased, from.1 + (to.1 - from.1) * eased);
        thread::sleep(DRAG_POLL);
    }
}

fn snap(app: &AppHandle, window: &WebviewWindow) {
    let Ok(spot) = island::position(window) else { return };
    let pill_width = *lock(&app.state::<Pill>().width);
    let monitors = window.available_monitors().unwrap_or_default();
    let at = |monitor: &Monitor| {
        let (width, height, _) = extent(monitor, pill_width);
        island::monitor_area(monitor, false)
            .contains(PhysicalPosition::new(spot.x + width / 2.0, spot.y + height / 2.0))
    };
    let monitor =
        monitors.iter().find(|monitor| at(monitor)).cloned().or_else(|| window.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else { return };
    let (width, height, margin) = extent(&monitor, pill_width);
    let area = island::monitor_area(&monitor, true);
    let anchor = Anchor::nearest(area, width, height, margin, spot.x, spot.y);
    glide(window, (spot.x, spot.y), anchor.spot(area, width, height, margin));
    let _ = app.emit_to(LABEL, SIDE_EVENT, anchor.side());
    let dock = Dock { anchor, monitor: monitor.name().cloned(), origin: [monitor.position().x, monitor.position().y] };
    if let Err(err) = fsutil::write_json_atomic(&dock_file(app), &dock) {
        eprintln!("octo: could not save the dictation pill position: {err}");
    }
}

fn follow(app: AppHandle, start: PhysicalPosition<f64>, origin: PhysicalPosition<f64>) {
    let pill = app.state::<Pill>();
    let began = Instant::now();
    let mut last = start;
    while pill.dragging.load(Ordering::SeqCst) && island::mouse_pressed() && began.elapsed() < DRAG_TIMEOUT {
        let Some(window) = app.get_webview_window(LABEL) else { break };
        if let Ok(point) = island::cursor(&window)
            && point != last
        {
            let _ = island::move_window(&window, origin.x + point.x - start.x, origin.y + point.y - start.y);
            last = point;
        }
        thread::sleep(DRAG_POLL);
    }
    pill.dragging.store(false, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window(LABEL) {
        snap(&app, &window);
    }
}

fn open(app: &AppHandle) -> tauri::Result<()> {
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title(TITLE)
        .inner_size(COMPACT, COMPACT)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .closable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible_on_all_workspaces(true)
        .focused(false)
        .focusable(false)
        .accept_first_mouse(true)
        .visible(false)
        .build()?;
    *lock(&app.state::<Pill>().width) = COMPACT;
    place(&window, saved_dock(app).as_ref(), COMPACT);
    window.show()?;
    Ok(())
}

pub fn show(app: &AppHandle, show: bool) {
    match (show, app.get_webview_window(LABEL)) {
        (true, None) => {
            if let Err(err) = open(app) {
                eprintln!("octo: the dictation pill could not open: {err}");
            }
        }
        (false, Some(window)) => {
            let _ = window.destroy();
        }
        _ => {}
    }
}

#[tauri::command]
pub fn transcribe_pill_drag(
    app: AppHandle,
    window: WebviewWindow,
    pill: State<'_, Pill>,
    action: DragAction,
) -> Result<(), String> {
    if window.label() != LABEL {
        return Err("only the dictation pill can be dragged".into());
    }
    match action {
        DragAction::Start => {
            let start = island::cursor(&window).map_err(|err| err.to_string())?;
            let origin = island::position(&window).map_err(|err| err.to_string())?;
            if pill.dragging.swap(true, Ordering::SeqCst) {
                return Ok(());
            }
            thread::Builder::new()
                .name("orkai-desktop-dictate-drag".into())
                .spawn(move || follow(app, start, origin))
                .map_err(|err| err.to_string())?;
        }
        DragAction::Drop | DragAction::Cancel => pill.dragging.store(false, Ordering::SeqCst),
    }
    Ok(())
}

// The pill page asks for its width: a small circle while idle, wider while
// it listens or transcribes. The window grows from the side it is snapped to,
// and the answer tells the page which side that is, so it can grow the same way.
#[tauri::command(async)]
pub fn transcribe_pill_fit(app: AppHandle, window: WebviewWindow, width: f64) -> Result<&'static str, String> {
    if window.label() != LABEL {
        return Err("only the dictation pill can be resized".into());
    }
    let width = fitted_width(width);
    *lock(&app.state::<Pill>().width) = width;
    window.set_size(tauri::LogicalSize::new(width, COMPACT)).map_err(|err| err.to_string())?;
    Ok(place(&window, saved_dock(&app).as_ref(), width).side())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Region = Region { x: 0.0, y: 0.0, width: 1920.0, height: 1040.0 };

    #[test]
    fn the_eight_spots_are_the_corners_and_the_middle_of_each_edge_inside_the_margin() {
        let spot = |anchor: Anchor| anchor.spot(SCREEN, 168.0, 44.0, 24.0);
        assert_eq!(spot(Anchor::TopLeft), (24.0, 24.0));
        assert_eq!(spot(Anchor::Top), (876.0, 24.0));
        assert_eq!(spot(Anchor::TopRight), (1728.0, 24.0));
        assert_eq!(spot(Anchor::Left), (24.0, 498.0));
        assert_eq!(spot(Anchor::Right), (1728.0, 498.0));
        assert_eq!(spot(Anchor::BottomLeft), (24.0, 972.0));
        assert_eq!(spot(Anchor::Bottom), (876.0, 972.0));
        assert_eq!(spot(Anchor::BottomRight), (1728.0, 972.0));
    }

    #[test]
    fn a_drop_anywhere_snaps_to_the_nearest_of_the_eight_spots() {
        let nearest = |x: f64, y: f64| Anchor::nearest(SCREEN, 168.0, 44.0, 24.0, x, y);
        assert_eq!(nearest(5.0, 3.0), Anchor::TopLeft);
        assert_eq!(nearest(900.0, 80.0), Anchor::Top);
        assert_eq!(nearest(1700.0, 470.0), Anchor::Right);
        assert_eq!(nearest(300.0, 900.0), Anchor::BottomLeft);
        assert_eq!(nearest(870.0, 990.0), Anchor::Bottom);
        assert_eq!(nearest(1900.0, 1030.0), Anchor::BottomRight);
    }

    #[test]
    fn a_screen_that_does_not_start_at_zero_keeps_the_spots_on_that_screen() {
        let second = Region { x: 1920.0, y: -200.0, width: 1280.0, height: 1024.0 };
        assert_eq!(Anchor::TopLeft.spot(second, 168.0, 44.0, 24.0), (1944.0, -176.0));
        assert_eq!(Anchor::BottomRight.spot(second, 168.0, 44.0, 24.0), (3008.0, 756.0));
    }

    #[test]
    fn the_pill_grows_from_the_side_it_is_snapped_to_and_stays_within_bounds() {
        assert_eq!(Anchor::TopLeft.side(), "left");
        assert_eq!(Anchor::Bottom.side(), "center");
        assert_eq!(Anchor::Right.side(), "right");
        assert_eq!(fitted_width(4.0), COMPACT);
        assert_eq!(fitted_width(5000.0), MAX_WIDTH);
        assert_eq!(fitted_width(f64::NAN), COMPACT);
        assert_eq!(fitted_width(97.4), 97.0);
        let narrow = Anchor::Right.spot(SCREEN, COMPACT, COMPACT, 24.0);
        let wide = Anchor::Right.spot(SCREEN, 110.0, COMPACT, 24.0);
        assert_eq!(narrow.0 + COMPACT, wide.0 + 110.0, "the right edge stays put as the pill grows");
    }

    #[test]
    fn the_default_spot_is_the_bottom_middle_and_survives_a_save() {
        assert_eq!(Anchor::default(), Anchor::Bottom);
        let dock = Dock { anchor: Anchor::TopRight, monitor: Some("DISPLAY1".into()), origin: [0, 0] };
        let saved = serde_json::to_string(&dock).unwrap();
        assert!(saved.contains("\"top-right\""), "{saved}");
        let back: Dock = serde_json::from_str(&saved).unwrap();
        assert_eq!(back.anchor, Anchor::TopRight);
    }
}

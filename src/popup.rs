//! Position a GPUI panel on X11 and negotiate optional Wayland protocols. All geometry below is in
//! compositor logical pixels, including the blur region.
use crate::config::xdg;
use anyhow::Result;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::fs;
use wayland_client::{
    Connection, Dispatch, Proxy, QueueHandle,
    backend::{Backend, ObjectId},
    delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_compositor::WlCompositor, wl_output::WlOutput, wl_region::WlRegion, wl_registry,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::{
    ext::background_effect::v1::client::{
        ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
        ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
    },
    xdg::xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1},
};
use wayland_protocols_plasma::plasma_shell::client::{
    org_kde_plasma_shell::OrgKdePlasmaShell,
    org_kde_plasma_surface::{OrgKdePlasmaSurface, Role},
};

pub const WIDTH: i32 = 352;
pub const HEIGHT: i32 = 460;
pub const RADIUS: i32 = 32;
const GAP: i32 = 8;

#[derive(Default, Debug, Clone, Copy)]
struct Screen {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl Screen {
    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}
#[derive(Default)]
struct Protocols(Vec<Screen>);
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Protocols {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for Protocols {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let output = &mut state.0[*idx];
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                output.x = x;
                output.y = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                output.w = width;
                output.h = height;
            }
            _ => {}
        }
    }
}
delegate_noop!(Protocols: ignore WlCompositor);
delegate_noop!(Protocols: ignore WlRegion);
delegate_noop!(Protocols: ignore WlOutput);
delegate_noop!(Protocols: ignore ZxdgOutputManagerV1);
delegate_noop!(Protocols: ignore OrgKdePlasmaShell);
delegate_noop!(Protocols: ignore OrgKdePlasmaSurface);
delegate_noop!(Protocols: ignore ExtBackgroundEffectManagerV1);
delegate_noop!(Protocols: ignore ExtBackgroundEffectSurfaceV1);

fn entry<'a>(data: &'a str, group: &str, key: &str) -> Option<&'a str> {
    data.lines()
        .skip_while(|s| *s != group)
        .skip(1)
        .take_while(|s| !s.starts_with('['))
        .find_map(|s| s.split_once('=').filter(|(k, _)| *k == key).map(|(_, v)| v))
}
fn settings() -> (f64, Option<(u8, i32)>) {
    let base = xdg("XDG_CONFIG_HOME", ".config");
    let read = |file: &str| fs::read_to_string(base.join(file)).unwrap_or_default();
    // Plasma converts SNI positions to Xwayland coordinates even for native clients.
    let scale = entry(&read("kwinrc"), "[Xwayland]", "Scale")
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|v| (0.5..=8.).contains(v))
        .unwrap_or(1.);
    let layout = read("plasma-org.kde.plasma.desktop-appletsrc");
    let views = read("plasmashellrc");
    let mut section = "";
    for line in layout.lines() {
        if line.starts_with('[') {
            section = line;
        }
        if line != "plugin=org.kde.plasma.systemtray" {
            continue;
        }
        let Some((container, _)) = section.split_once("[Applets]") else {
            continue;
        };
        let Some(number) = container
            .strip_prefix("[Containments][")
            .and_then(|s| s.strip_suffix(']'))
        else {
            continue;
        };
        let Some(side) = entry(&layout, container, "location").and_then(|s| s.parse().ok()) else {
            continue;
        };
        let group = format!("[PlasmaViews][Panel {number}]");
        let thickness = entry(&views, &format!("{group}[Defaults]"), "thickness")
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(40)
            .clamp(16, 160);
        let inset = if entry(&views, &group, "floating") == Some("1") {
            8
        } else {
            0
        };
        return (scale, Some((side, thickness + inset)));
    }
    (scale, None)
}

fn place(screen: Screen, (x, y): (i32, i32), panel: Option<(u8, i32)>) -> (i32, i32) {
    let left = screen.x;
    let right = left + screen.w;
    let top = screen.y;
    let bottom = top + screen.h;
    let (mut px, mut py) = (x - WIDTH / 2, y - HEIGHT - GAP - 18);
    let (edge, thickness) = panel.unwrap_or_else(|| {
        let side = [(3, y - top), (4, bottom - y), (5, x - left), (6, right - x)]
            .into_iter()
            .min_by_key(|s| s.1)
            .unwrap()
            .0;
        (side, 40)
    });
    match edge {
        3 => py = (top + thickness).max(y) + GAP,
        4 => py = (bottom - thickness).min(y) - HEIGHT - GAP,
        5 => {
            px = (left + thickness).max(x) + GAP;
            py = y - HEIGHT / 2;
        }
        6 => {
            px = (right - thickness).min(x) - WIDTH - GAP;
            py = y - HEIGHT / 2;
        }
        _ => {}
    }
    (
        px.clamp(left + GAP, (right - WIDTH - GAP).max(left + GAP)),
        py.clamp(top + GAP, (bottom - HEIGHT - GAP).max(top + GAP)),
    )
}

fn position(
    click: (i32, i32),
    screens: &[Screen],
    scale: f64,
    panel: Option<(u8, i32)>,
) -> Option<(i32, i32)> {
    let x = (click.0 as f64 / scale).round() as i32;
    let y = (click.1 as f64 / scale).round() as i32;
    let screen = screens
        .iter()
        .find(|s| s.contains(x, y))
        .or_else(|| screens.first())?;
    // A second monitor may have its own panel on a different edge.
    let panel = panel.filter(|(edge, h)| match edge {
        3 => y - screen.y <= h + 16,
        4 => screen.y + screen.h - y <= h + 16,
        5 => x - screen.x <= h + 16,
        6 => screen.x + screen.w - x <= h + 16,
        _ => false,
    });
    Some(place(*screen, (x, y), panel))
}

pub fn initial_bounds(cx: &gpui::App, click: Option<(i32, i32)>) -> gpui::Bounds<gpui::Pixels> {
    use gpui::{Bounds, point, px, size};
    let mut bounds = Bounds::centered(None, size(px(WIDTH as f32), px(HEIGHT as f32)), cx);
    // X11 accepts an initial position directly. For Wayland use the actual
    // xdg-output geometry below, which includes fractional output scaling.
    if let Some(click) = click
        && cx.compositor_name() == "X11"
    {
        let screens = cx
            .displays()
            .iter()
            .map(|d| {
                let r = d.bounds();
                Screen {
                    x: f32::from(r.origin.x) as i32,
                    y: f32::from(r.origin.y) as i32,
                    w: f32::from(r.size.width) as i32,
                    h: f32::from(r.size.height) as i32,
                }
            })
            .collect::<Vec<_>>();
        // X11 and Xwayland already use the tray host's coordinate space.
        // Stale Plasma config must not affect another desktop.
        let plasma = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|s| s.split(':').any(|d| d.eq_ignore_ascii_case("KDE")));
        let panel = if plasma { settings().1 } else { None };
        if let Some((x, y)) = position(click, &screens, 1., panel) {
            bounds.origin = point(px(x as f32), px(y as f32));
        }
    }
    bounds
}

fn rounded_region(width: i32, height: i32) -> Vec<(i32, i32, i32, i32)> {
    let mut rects = vec![(0, RADIUS, width, height - 2 * RADIUS)];
    for y in 0..RADIUS {
        let dy = (RADIUS - y) as f32 - 0.5;
        let x = RADIUS - ((RADIUS * RADIUS) as f32 - dy * dy).sqrt().round() as i32;
        rects.push((x, y, width - 2 * x, 1));
        rects.push((x, height - y - 1, width - 2 * x, 1));
    }
    rects
}

/// Bind additional protocols on GPUI's existing connection. No display or
/// surface ownership is transferred. Only the extra queue is dispatched here.
pub fn attach(
    window: &gpui::Window,
    click: Option<(i32, i32)>,
    width: i32,
    height: i32,
) -> Result<bool> {
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(handle)) = (
        window
            .display_handle()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_raw(),
        HasWindowHandle::window_handle(window)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_raw(),
    ) else {
        return Ok(false);
    };
    // SAFETY: both handles come from the same live GPUI window. This guest
    // backend and its proxies are confined to the duration of this borrow.
    let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
    let connection = Connection::from_backend(backend);
    // SAFETY: the handle above is the wl_surface GPUI owns; never destroy it.
    let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast()) }?;
    let surface = WlSurface::from_id(&connection, id)?;
    let (globals, mut queue) = registry_queue_init::<Protocols>(&connection)?;
    let q = queue.handle();
    let mut state = Protocols::default();
    let mut anchored = false;
    if let Some(click) = click
        && let Ok(shell) = globals.bind::<OrgKdePlasmaShell, _, _>(&q, 2..=8, ())
    {
        if let Ok(outputs) = globals.bind::<ZxdgOutputManagerV1, _, _>(&q, 1..=3, ()) {
            for g in globals
                .contents()
                .clone_list()
                .into_iter()
                .filter(|g| g.interface == "wl_output")
            {
                let output: WlOutput = globals.registry().bind(g.name, g.version.min(4), &q, ());
                outputs.get_xdg_output(&output, &q, state.0.len());
                state.0.push(Screen::default());
            }
            queue.roundtrip(&mut state)?;
            state.0.retain(|s| s.w > 0 && s.h > 0);
        }
        let popup = shell.get_surface(&surface, &q, ());
        if popup.version() >= 8 {
            popup.set_role(Role::Appletpopup as u32);
        }
        popup.set_skip_taskbar(1);
        if popup.version() >= 5 {
            popup.set_skip_switcher(1);
        }
        if popup.version() >= 4 {
            popup.set_panel_takes_focus(1);
        }
        let (scale, panel) = settings();
        if let Some((x, y)) = position(click, &state.0, scale, panel) {
            anchored = true;
            popup.set_position(x, y);
        } else if popup.version() >= 7 {
            popup.open_under_cursor();
            anchored = true;
        }
    }
    // KWin 6.8 advertises ext-background-effect in place of org_kde_kwin_blur.
    if let Ok(manager) = globals.bind::<ExtBackgroundEffectManagerV1, _, _>(&q, 1..=1, ()) {
        let compositor: WlCompositor = globals.bind(&q, 1..=4, ())?;
        let effect = manager.get_background_effect(&surface, &q, ());
        let region = compositor.create_region(&q, ());
        for (x, y, w, h) in rounded_region(width, height) {
            region.add(x, y, w, h);
        }
        effect.set_blur_region(Some(&region));
        region.destroy();
        manager.destroy();
    }
    connection.flush()?;
    Ok(anchored)
}

#[cfg(test)]
mod tests {
    use super::*;
    const S: Screen = Screen {
        x: 0,
        y: 0,
        w: 1986,
        h: 1241,
    };
    #[test]
    fn fractional_scaling() {
        assert_eq!(
            position((2330, 24), &[S], 1.45, Some((3, 33))),
            Some((1431, 41))
        );
        assert_eq!(
            position((1450, 1770), &[S], 1.45, Some((3, 33))),
            Some((1000 - WIDTH / 2, S.h - 40 - HEIGHT - GAP))
        );
    }
    #[test]
    fn panel_edges() {
        assert_eq!(place(S, (1300, 14), Some((3, 33))), (1300 - WIDTH / 2, 41));
        assert_eq!(
            place(S, (1300, 1210), Some((4, 50))),
            (1300 - WIDTH / 2, 1241 - 50 - GAP - HEIGHT)
        );
    }
    #[test]
    fn clamp_on_other_screen() {
        let screen = Screen {
            x: -1280,
            y: 10,
            w: 1280,
            h: 720,
        };
        assert_eq!(place(screen, (-15, 22), Some((3, 33))), (-WIDTH - GAP, 51));
        assert_eq!(
            place(screen, (-1270, 690), Some((5, 45))),
            (-1280 + 45 + GAP, 730 - HEIGHT - GAP)
        );
    }
}

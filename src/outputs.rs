//! Shared tray output controls. Each platform dispatches its own audio commands.
use super::Panel;
use crate::{audio::Action, device::Device, ui::*};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

use crate::video::{Mode, Request};
use std::time::{Duration, Instant};

#[derive(Clone, PartialEq, Debug)]
enum Target {
    Output(String),
    Television(String),
}

#[derive(Clone)]
struct Source {
    target: Target,
    level: u8,
    muted: bool,
    active: bool,
    adjustable: bool,
}

struct Press {
    source: Source,
    bounds: Bounds<Pixels>,
    start: Point<Pixels>,
    level: u8,
    dragging: bool,
    adjustable: bool,
    cancelled: bool,
    last: Option<(Instant, u8)>,
}

#[derive(Default)]
pub(super) struct VolumeControl {
    press: Option<Press>,
    feedback: Option<(Target, u8, Instant)>,
}

impl Press {
    fn new(source: Source, bounds: Bounds<Pixels>, start: Point<Pixels>) -> Self {
        let level = source.level;
        Self {
            source,
            bounds,
            start,
            level,
            dragging: false,
            adjustable: true,
            cancelled: false,
            last: None,
        }
    }

    fn update(&mut self, pos: Point<Pixels>) {
        let dx = pos.x - self.start.x;
        let dy = pos.y - self.start.y;
        if self.cancelled || self.bounds.size.width <= px(0.) {
            return;
        }
        if !self.dragging {
            if dy.abs() > px(5.) && dy.abs() > dx.abs() {
                self.cancelled = true;
                return;
            }
            if dx.abs() < px(4.) {
                return;
            }
            if !self.adjustable {
                self.cancelled = true;
                return;
            }
            self.dragging = true;
        }
        // Relative motion preserves the level at pointer-down, even on
        // the far end of the row. A full sweep spans the whole range.
        let value = f32::from(self.source.level) + 100. * (dx / self.bounds.size.width);
        self.level = value.round().clamp(0., 100.) as u8;
    }
    fn write(&mut self, now: Instant, release: bool) -> Option<u8> {
        if !self.dragging || self.cancelled {
            return None;
        }
        if let Some((time, value)) = self.last {
            if self.level == value
                || (!release && now.duration_since(time) < Duration::from_millis(55))
            {
                return None;
            }
        } else if self.level == self.source.level {
            return None;
        }
        self.last = Some((now, self.level));
        Some(self.level)
    }
    fn tap(&self, pos: Point<Pixels>) -> bool {
        !self.dragging && !self.cancelled && self.bounds.contains(&pos)
    }
}

impl VolumeControl {
    fn shown(&self, target: &Target) -> Option<u8> {
        if let Some(press) = &self.press
            && press.dragging
            && &press.source.target == target
        {
            return Some(press.level);
        }
        self.feedback
            .as_ref()
            .filter(|(id, _, _)| id == target)
            .map(|(_, level, _)| *level)
    }
}

// The panel and controller are separate processes on both platforms.
fn request(r: Request) {
    #[cfg(target_os = "linux")]
    crate::tray::video_request(r);
    #[cfg(windows)]
    super::send(super::Request::Video(r));
}

impl Panel {
    pub(super) fn destinations(
        &self,
        mut list: Div,
        devices: &[Device],
        video: &crate::video::View,
        send: impl Fn(crate::video::Request) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        if !self.selecting {
            if let Some(warning) = &video.warning {
                list = list.child(text(warning.clone(), 13., 0xffd6a2));
            } else if !video.active && !video.status.is_empty() {
                list = list.child(text(video.status.clone(), 13., ACCENT));
            }
            for (index, group) in crate::multiroom::shortcuts(devices, &video.groups)
                .into_iter()
                .enumerate()
            {
                let active = devices.iter().filter(|d| d.air && d.active).count()
                    == group.ids.len()
                    && group
                        .ids
                        .iter()
                        .all(|id| devices.iter().any(|d| d.id == *id && d.active));
                list = list.child(
                    row()
                        .id(("multiroom", index))
                        .w_full()
                        .px(px(13.))
                        .h(px(40.))
                        .flex_shrink_0()
                        .gap(px(9.))
                        .rounded_full()
                        .bg(rgba(0xffffff14))
                        .border_1()
                        .border_color(rgba(0xffffff25))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgba(0xffffff24)))
                        .child(icon("group", 18., ACCENT))
                        .child(
                            text(group.label, 14., if active { ACCENT } else { WHITE })
                                .flex_1()
                                .truncate(),
                        )
                        .when(active, |el| el.child(icon("check", 16., ACCENT)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !active {
                                #[cfg(windows)]
                                let action = Action::Route(group.ids.clone());
                                #[cfg(target_os = "linux")]
                                let action = Action::Route(group.ids.clone(), this.native);
                                this.send(action, cx);
                            }
                        })),
                );
            }
        }
        // The receiving row never changes position during a connection.
        for (i, destination) in video.destinations(devices).into_iter().enumerate() {
            if !self.selecting
                && let Some(display) = destination.display
            {
                let selected = video.selected.as_ref() == Some(&display.id);
                let dual = destination.speaker.is_some();
                let direct = display.standalone_audio(dual);
                let live = selected && video.active && video.audio_only;
                let playing_picture = selected && video.active && !video.audio_only;
                let open = selected && !video.active;
                if live {
                    let ready = video.audio_ready;
                    let source = Source {
                        target: Target::Television(display.id.clone()),
                        level: 100,
                        muted: false,
                        active: ready,
                        adjustable: false,
                    };
                    let caption = if !ready {
                        &video.status
                    } else {
                        "Volumen en la TV · Sin multiroom"
                    };
                    list = list
                        .child(self.output_row(
                            i,
                            source,
                            display.name.clone(),
                            "tv",
                            Some(caption),
                            None,
                            !ready,
                            cx,
                        ))
                        .child(
                            pill(
                                if ready {
                                    "Detener audio"
                                } else {
                                    "Cancelar conexión"
                                },
                                false,
                            )
                            .on_click(move |_, _, _| send(Request::Stop)),
                        );
                } else if playing_picture
                    || open
                    || display.restricted
                    || display.needs_pairing()
                    || (!direct && !dual)
                    || (video.active && direct)
                {
                    let mut tile = screen_row(display, i, video, dual, send);
                    if let Some((index, d)) = destination.speaker
                        && !playing_picture
                        && (open || d.active)
                    {
                        let mut audio = d.clone();
                        audio.title = if d.active {
                            "Audio activo"
                        } else {
                            "Solo audio"
                        }
                        .into();
                        tile = tile.child(self.device(&audio, index, cx));
                    }
                    list = list.child(tile);
                } else {
                    let source = match destination.speaker {
                        Some((_, d)) => self.source(d),
                        None => Source {
                            target: Target::Television(display.id.clone()),
                            level: 100,
                            muted: false,
                            active: false,
                            adjustable: false,
                        },
                    };
                    let pending =
                        matches!(&source.target,Target::Output(id) if self.connecting.contains(id));
                    let hint = if source.active && !source.adjustable {
                        Some("Volumen en la TV")
                    } else if source.active {
                        None
                    } else if direct {
                        Some("Solo audio · Sin multiroom")
                    } else {
                        Some("Solo audio")
                    };
                    list = list.child(self.output_row(
                        i,
                        source,
                        display.name.clone(),
                        "tv",
                        hint,
                        (!video.active).then(|| display.id.clone()),
                        pending,
                        cx,
                    ));
                }
            } else if let Some((index, d)) = destination.speaker {
                list = list.child(self.device(d, index, cx));
            } else if self.selecting
                && let Some(tv) = destination.display
            {
                list = list.child(text(
                    format!("{} no admite multiroom con estas salidas.", tv.name),
                    12.,
                    DIM,
                ));
            }
        }
        list
    }

    fn source(&self, d: &Device) -> Source {
        #[cfg(windows)]
        let video = &self.view.video;
        #[cfg(target_os = "linux")]
        let video = &self.video;
        let adjustable = video.adjustable(d);
        Source {
            target: Target::Output(d.id.clone()),
            level: d.volume,
            muted: d.muted,
            active: d.active && !video.audio_only,
            adjustable,
        }
    }
    fn set_level(&mut self, source: &Source, level: u8, cx: &mut Context<Self>) {
        if let Target::Output(id) = &source.target
            && source.adjustable
        {
            self.send(Action::Volume(id.clone(), level), cx);
        }
    }
    fn mute(&mut self, source: &Source, cx: &mut Context<Self>) {
        if let Target::Output(id) = &source.target
            && source.adjustable
        {
            self.send(Action::Mute(id.clone(), !source.muted), cx);
        }
    }
    pub(super) fn drag_to(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(press) = &mut self.volume.press else {
            return;
        };
        press.update(pos);
        if let Some(level) = press.write(Instant::now(), false) {
            let source = press.source.clone();
            self.set_level(&source, level, cx);
        }
        cx.notify();
    }
    pub(super) fn finish_drag(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(mut press) = self.volume.press.take() else {
            return;
        };
        press.update(pos);
        let now = Instant::now();
        if press.tap(pos) {
            if self.selecting || !press.source.active {
                match &press.source.target {
                    Target::Output(id) => self.choose(id.clone(), cx),
                    Target::Television(id) => request(Request::Start(id.clone(), Mode::Audio)),
                }
            } else if press.start.x >= press.bounds.right() - px(46.) {
                self.mute(&press.source, cx);
            }
        } else if press.dragging {
            if let Some(level) = press.write(now, true) {
                self.set_level(&press.source, level, cx);
            }
            self.volume.feedback = Some((press.source.target, press.level, now));
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(440))
                    .await;
                let _ = this.update(cx, |this, cx| {
                    if this
                        .volume
                        .feedback
                        .as_ref()
                        .is_some_and(|(_, _, at)| *at == now)
                    {
                        this.volume.feedback = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub(super) fn device(&self, d: &Device, i: usize, cx: &mut Context<Self>) -> Div {
        let glyph = if !d.air {
            "laptop"
        } else if d.model.contains("Beam") || d.model.contains("Arc") {
            "beam"
        } else {
            "speaker"
        };
        let title = if !d.air && d.id.starts_with("alsa_output.") && d.id.ends_with(".Speakers") {
            "Este equipo".to_string()
        } else {
            d.title.clone()
        };
        let mut source = self.source(d);
        if self.selecting {
            source.active = self.selected.contains(&d.id);
        }
        let hint = if d.needs_pairing && !d.active {
            Some("Enlazar")
        } else if !source.adjustable && !self.selecting {
            Some("Volumen en la TV")
        } else {
            None
        };
        self.output_row(
            i,
            source,
            title,
            glyph,
            hint,
            None,
            self.connecting.contains(&d.id),
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn output_row(
        &self,
        i: usize,
        mut source: Source,
        title: String,
        glyph: &'static str,
        hint: Option<&str>,
        disclosure: Option<String>,
        pending: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let tv = glyph == "tv";
        let active = source.active;
        let remote = glyph != "laptop";
        let id = if tv { "audio-tv" } else { "audio-output" };
        let feedback = self.volume.shown(&source.target);
        let changing = feedback.is_some() && !self.selecting;
        let muted = source.muted;
        let level = feedback.unwrap_or(source.level);
        source.level = level;
        let ink = if active { INK } else { WHITE };
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let save = bounds.clone();
        let adjustable = source.adjustable;
        let adjusting = active && !self.selecting;
        let mut body = row()
            .id((id, i))
            .relative()
            .min_w_0()
            .flex_1()
            .h_full()
            .gap(px(11.))
            .pl(px(16.))
            .pr(px(if disclosure.is_some() { 4. } else { 15. }))
            .child(
                canvas(move |rect, _, _| save.set(rect), |_, _, _, _| {})
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
            )
            .when(!pending && (!adjusting || adjustable), |s| {
                s.cursor(if adjusting && adjustable {
                    CursorStyle::ResizeLeftRight
                } else {
                    CursorStyle::PointingHand
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, _| {
                        if this.busy || this.volume.press.is_some() {
                            return;
                        }
                        let mut press = Press::new(source.clone(), bounds.get(), e.position);
                        press.adjustable = !this.selecting && adjustable;
                        this.volume.press = Some(press);
                    }),
                )
            })
            .child(icon(glyph, 22., ink))
            .child(
                col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(title, 16., ink)
                            .font_weight(FontWeight::MEDIUM)
                            .truncate(),
                    )
                    .when_some(hint, |s, caption| {
                        s.child(
                            text(caption.to_string(), 11.5, if active { INK } else { DIM })
                                .truncate(),
                        )
                    }),
            );
        if pending {
            body = body.child(spinner(i, ink));
        } else if changing {
            body = body.child(text(format!("{level}%"), 12., ink)).child(icon(
                if muted || level == 0 {
                    "mute"
                } else if level < 50 {
                    "low"
                } else {
                    "volume"
                },
                18.,
                ink,
            ));
        } else if adjusting {
            let mut mark = row()
                .id((if tv { "tv-mark" } else { "level-mark" }, i))
                .size(px(24.))
                .justify_center()
                .rounded_full()
                .when(adjustable, |s| {
                    s.cursor_pointer().hover(|s| s.bg(rgba(0x311e2630)))
                });
            mark = if muted {
                mark.child(icon("mute", 17., ink))
            } else if remote {
                mark.child(
                    row()
                        .size(px(17.))
                        .justify_center()
                        .rounded_full()
                        .bg(rgb(INK))
                        .child(icon("check", 12., WHITE)),
                )
            } else {
                mark.child(icon("check", 18., ink))
            };
            body = body.child(mark);
        } else if self.selecting {
            body = body.child(
                div()
                    .size(px(18.))
                    .rounded_full()
                    .border_1()
                    .border_color(rgba(0xffffff88))
                    .when(active, |s| s.child(icon("check", 16., ink))),
            );
        } else if muted {
            body = body.child(icon("mute", 16., ink));
        }
        row()
            .w_full()
            .h(px(49.))
            .flex_shrink_0()
            .rounded_full()
            .bg(if active || changing {
                selected_glass(if !adjustable || self.selecting {
                    100
                } else if muted && !changing {
                    0
                } else {
                    level
                })
            } else {
                glass(0xffffff23, 0xffffff18)
            })
            .child(body)
            .when_some(disclosure, |s, key| {
                s.child(
                    row()
                        .id(("show-video", i))
                        .h(px(33.))
                        .mr(px(8.))
                        .px(px(10.))
                        .gap(px(4.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgba(0xffffff15))
                        .hover(|s| s.bg(rgba(0xffffff35)))
                        .child(text("Vídeo", 12., ink))
                        .child(icon("down", 14., ink))
                        .on_click(move |_, _, _| request(Request::Select(key.clone()))),
                )
            })
    }
}
#[cfg(test)]
mod tests {
    use super::{Bounds, Duration, Instant, Press, Source, Target, point, px, size};
    fn press() -> Press {
        Press::new(
            Source {
                target: Target::Output("Sala".into()),
                level: 40,
                muted: false,
                active: true,
                adjustable: true,
            },
            Bounds::new(point(px(0.), px(0.)), size(px(300.), px(48.))),
            point(px(230.), px(20.)),
        )
    }
    #[test]
    fn press_is_relative_and_a_tap_does_not_jump_to_the_pointer() {
        let mut p = press();
        let at = point(px(232.), px(22.));
        p.update(at);
        assert!(p.tap(at));
        assert_eq!(p.level, 40);
        assert_eq!(p.write(Instant::now(), true), None);
        p.update(point(px(290.), px(20.)));
        assert_eq!(p.level, 60);
        assert!(!p.tap(at));
        p.update(point(px(80.), px(20.)));
        assert_eq!(p.level, 0);
        p.update(point(px(480.), px(20.)));
        assert_eq!(p.level, 100);
    }
    #[test]
    fn live_changes_are_bounded_and_mouse_up_flushes_the_final_value() {
        let mut p = press();
        let start = Instant::now();
        p.update(point(px(200.), px(16.)));
        assert_eq!(p.write(start, false), Some(30));
        p.update(point(px(170.), px(15.)));
        assert_eq!(p.write(start + Duration::from_millis(5), false), None);
        assert_eq!(p.write(start + Duration::from_millis(8), true), Some(20));
        assert_eq!(p.write(start + Duration::from_millis(9), true), None);
    }
    #[test]
    fn scrolling_and_dragging_on_an_unconnected_tv_do_not_start_audio() {
        let mut p = press();
        p.update(point(px(230.), px(32.)));
        assert!(!p.tap(p.start));
        p.update(point(px(130.), px(32.)));
        assert!(!p.dragging);
        let mut p = press();
        p.adjustable = false;
        p.update(point(px(240.), px(20.)));
        assert!(!p.tap(p.start));
        assert_eq!(p.write(Instant::now(), true), None);
    }
}

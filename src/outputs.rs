//! Shared tray output controls. Each platform dispatches its own audio commands.
use super::Panel;
use crate::{audio::Action, device::Device, ui::*};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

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
        let mut rows = video.destinations(devices);
        rows.sort_by_key(|row| {
            !row.display
                .is_some_and(|d| video.selected.as_ref() == Some(&d.id))
        });
        for (i, row) in rows.into_iter().enumerate() {
            if !self.selecting
                && let Some(display) = row.display
            {
                let mut tile = screen_row(display, i, video, row.speaker.is_some(), send);
                if let Some((index, speaker)) = row.speaker {
                    let id = speaker.id.clone();
                    tile = tile
                        .child(
                            crate::ui::row()
                                .id(("tv-audio", index))
                                .w_full()
                                .gap(px(6.))
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.choose(id.clone(), cx)),
                                )
                                .child(icon("speaker", 15., DIM))
                                .child(text(
                                    if speaker.active {
                                        "Audio activo"
                                    } else {
                                        "Reproducir audio aquí"
                                    },
                                    13.,
                                    if speaker.active { ACCENT } else { WHITE },
                                )),
                        )
                        .child(self.slider(speaker, index, cx));
                }
                list = list.child(tile);
            } else if let Some((index, d)) = row.speaker {
                list = list.child(self.device(d, index, cx));
            }
        }
        list
    }

    pub(super) fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if let Some((_, rect, v)) = &mut self.drag {
            *v = (((x - rect.origin.x) / rect.size.width).clamp(0., 1.) * 100.).round() as u8;
            cx.notify();
        }
    }
    pub(super) fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _, v)) = self.drag.take() {
            self.send(Action::Volume(id, v), cx);
        }
    }
    pub(super) fn slider(&self, d: &Device, i: usize, cx: &mut Context<Self>) -> Div {
        let id = d.id.clone();
        let mute_id = id.clone();
        let muted = d.muted;
        let v = self
            .drag
            .as_ref()
            .filter(|(name, _, _)| *name == id)
            .map(|t| t.2)
            .unwrap_or(d.volume);
        let bounds = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let save = bounds.clone();
        let tint = if muted {
            DIM
        } else if d.active {
            ACCENT
        } else {
            WHITE
        };
        row()
            .gap(px(10.))
            .w_full()
            .h(px(26.))
            .child(
                row()
                    .id(("mute", i))
                    .justify_center()
                    .size(px(26.))
                    .cursor_pointer()
                    .rounded_full()
                    .hover(|s| s.bg(rgba(0xffffff22)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.send(Action::Mute(mute_id.clone(), !muted), cx)
                    }))
                    .child(icon(if muted { "mute" } else { "volume" }, 18., tint)),
            )
            .child(
                row()
                    .id(("level", i))
                    .relative()
                    .flex_1()
                    .h(px(26.))
                    .cursor_pointer()
                    .child(
                        canvas(move |rect, _, _| save.set(rect), |_, _, _, _| {})
                            .absolute()
                            .size_full(),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if !this.busy {
                                this.drag = Some((id.clone(), bounds.get(), v));
                                this.drag_to(e.position.x, cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .h(px(6.))
                            .w_full()
                            .rounded_full()
                            .bg(rgba(0x05091266))
                            .child(
                                div()
                                    .relative()
                                    .h_full()
                                    .rounded_full()
                                    .w(relative(v as f32 / 100.))
                                    .bg(rgb(tint))
                                    .child(
                                        div()
                                            .absolute()
                                            .size(px(14.))
                                            .right(px(-7.))
                                            .top(px(-4.))
                                            .rounded_full()
                                            .bg(rgb(WHITE))
                                            .shadow_sm(),
                                    ),
                            ),
                    ),
            )
            .child(
                text(format!("{v}%"), 12., DIM)
                    .w(px(40.))
                    .text_right()
                    .font_weight(FontWeight::MEDIUM),
            )
    }
    pub(super) fn device(&self, d: &Device, i: usize, cx: &mut Context<Self>) -> Div {
        let selected = if self.selecting {
            self.selected.contains(&d.id)
        } else {
            d.active
        };
        let id = d.id.clone();
        let glyph = if !d.air {
            "laptop"
        } else if d.model.contains("Beam") || d.model.contains("Arc") {
            "beam"
        } else {
            "speaker"
        };
        let title = if !d.air && d.id.starts_with("alsa_output.") && d.id.ends_with(".Speakers") {
            "Este equipo".into()
        } else {
            d.title.clone()
        };
        let sub = if !d.air {
            "Audio local"
        } else if d.model.is_empty() {
            "AirPlay"
        } else {
            &d.model
        };
        let c = if selected { ACCENT } else { WHITE };
        col()
            .rounded(px(16.))
            .gap(px(6.))
            .px(px(13.))
            .py(px(9.))
            .w_full()
            .flex_shrink_0()
            .border_1()
            .border_color(if selected {
                rgba(0xb1f5d550)
            } else {
                rgba(0xffffff1c)
            })
            .bg(if selected {
                glass(0xb1f5d52d, 0xb1f5d51a)
            } else {
                glass(0xffffff14, 0xffffff0b)
            })
            .child(
                row()
                    .id(("device", i))
                    .gap(px(12.))
                    .w_full()
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.84))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(id.clone(), cx)))
                    .child(
                        row()
                            .justify_center()
                            .size(px(35.))
                            .rounded(px(13.))
                            .bg(rgba(0xffffff15))
                            .child(icon(glyph, 22., c)),
                    )
                    .child(
                        col()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                text(title, 15., WHITE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .child(text(sub.to_owned(), 12., DIM).truncate()),
                    )
                    .when(d.needs_pairing && !d.active, |s| {
                        s.child(icon("lock", 16., ACCENT))
                    })
                    .when(d.running && d.active, |s| {
                        s.child(
                            row().gap(px(2.)).mr(px(4.)).children(
                                [7., 14., 10., 17., 7.].into_iter().map(|h| {
                                    div().h(px(h)).w(px(2.5)).rounded_full().bg(rgb(ACCENT))
                                }),
                            ),
                        )
                    })
                    .child(
                        row()
                            .justify_center()
                            .size(px(22.))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected {
                                rgba(0xb1f5d5ff)
                            } else {
                                rgba(0xffffff66)
                            })
                            .when(selected, |s| {
                                s.bg(rgb(ACCENT)).child(icon("check", 16., 0x071d38))
                            }),
                    ),
            )
            .child(self.slider(d, i, cx))
    }
}

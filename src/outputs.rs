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
                if let Some((index, speaker)) = row.speaker
                    && (speaker.active || video.selected.as_ref() == Some(&display.id))
                    && !(video.active && video.selected.as_ref() == Some(&display.id))
                {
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
                                        "Solo audio"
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
        let title_color = if selected { INK } else { WHITE };
        let expanded = !self.selecting && self.controls.as_ref() == Some(&d.id);
        let level = self
            .drag
            .as_ref()
            .filter(|(id, _, _)| id == &d.id)
            .map_or(d.volume, |(_, _, v)| *v);
        let control = d.id.clone();
        // The percentage opens the full slider without changing the route.
        // The background reflects the current level even while dragging.
        let mut tile = col().w_full().flex_shrink_0().gap(px(7.)).child(
            row()
                .w_full()
                .h(px(49.))
                .rounded_full()
                .px(px(15.))
                .gap(px(8.))
                .bg(if selected {
                    selected_glass(if self.selecting {
                        100
                    } else if d.muted {
                        0
                    } else {
                        level
                    })
                } else {
                    glass(0xffffff23, 0xffffff18)
                })
                .child(
                    row()
                        .id(("device", i))
                        .h_full()
                        .flex_1()
                        .min_w_0()
                        .gap(px(11.))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.8))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(id.clone(), cx)))
                        .child(icon(glyph, 22., title_color))
                        .child(
                            text(title, 16., title_color)
                                .font_weight(FontWeight::MEDIUM)
                                .truncate(),
                        ),
                )
                .when(d.needs_pairing && !d.active, |s| {
                    s.child(icon("lock", 15., title_color))
                })
                .when(!self.selecting, |s| {
                    s.child(
                        row()
                            .id(("controls", i))
                            .cursor_pointer()
                            .rounded_full()
                            .h(px(32.))
                            .px(px(6.))
                            .gap(px(5.))
                            .hover(|s| s.bg(rgba(0xffffff26)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.controls = (!expanded).then(|| control.clone());
                                cx.notify();
                            }))
                            .child(icon(
                                if d.muted { "mute" } else { "volume" },
                                15.,
                                title_color,
                            ))
                            .child(
                                text(format!("{level}%"), 12., title_color)
                                    .font_weight(FontWeight::MEDIUM),
                            ),
                    )
                })
                .when(selected, |s| s.child(icon("check", 18., INK)))
                .when(self.selecting && !selected, |s| {
                    s.child(
                        div()
                            .size(px(18.))
                            .rounded_full()
                            .border_1()
                            .border_color(rgba(0xffffff88)),
                    )
                }),
        );
        if expanded {
            tile = tile.child(self.slider(d, i, cx).px(px(8.)));
        }
        tile
    }
}

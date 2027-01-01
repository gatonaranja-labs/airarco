use gpui::{prelude::*, *};
use std::borrow::Cow;
pub const WHITE: u32 = 0xfaf9f4;
pub const DIM: u32 = 0xe5e3e6;
pub const INK: u32 = 0x211b23;
pub const ACCENT: u32 = 0xb1f5d5;

pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let p = match path {
            "brand" => {
                return Ok(Some(Cow::Borrowed(include_bytes!(
                    "../assets/brand/horizontal-mint.svg"
                ))));
            }
            "tv" => {
                r#"<rect x="2" y="3" width="20" height="14" rx="3"/><path d="M8 21h8m-4-4v4"/>"#
            }
            "air" => {
                return Ok(Some(Cow::Borrowed(include_bytes!(
                    "../assets/brand/symbol-mint.svg"
                ))));
            }
            "speaker" => {
                r#"<rect x="5.2" y="2" rx="3" width="13.6" height="20"/><circle cx="12" cy="14.4" r="3.6"/><circle cx="12" cy="6.8" r="1"/>"#
            }
            "beam" => {
                r#"<rect x="1.5" y="9" width="21" height="6" rx="2.6"/><path d="M5 12h.1m13.8 0h.1"/>"#
            }
            "laptop" => {
                r#"<rect x="3.5" y="4.5" width="17" height="12" rx="2"/><path d="M1.5 19.5h21"/>"#
            }
            "loading" => r#"<path stroke-width="2.3" d="M12 3a9 9 0 1 1-8 5"/>"#,
            "low" => r#"<path d="M3 9h4l5-4v14l-5-4H3zM15.5 8.5a5 5 0 0 1 0 7"/>"#,
            "volume" => {
                r#"<path d="M3 9h4l5-4v14l-5-4H3zM15.5 8.5a5 5 0 0 1 0 7M18.5 5.5a9 9 0 0 1 0 13"/>"#
            }
            "mute" => r#"<path d="M3 9h4l5-4v14l-5-4H3zM16 9l6 6m0-6-6 6"/>"#,
            "settings" => {
                r#"<path d="M3 6h4m4 0h10M3 12h11m4 0h3M3 18h4m4 0h10"/><circle cx="9" cy="6" r="2"/><circle cx="16" cy="12" r="2"/><circle cx="9" cy="18" r="2"/>"#
            }
            "close" => r#"<path d="M6 6l12 12M18 6 6 18"/>"#,
            "back" => r#"<path d="m14 5-7 7 7 7"/>"#,
            "check" => r#"<path d="m5 12 4.5 4.5L19 7" stroke-width="2.8"/>"#,
            "group" => {
                r#"<rect x="2.5" y="4" width="8" height="16" rx="2.5"/><rect x="13.5" y="4" width="8" height="16" rx="2.5"/><circle cx="6.5" cy="14.5" r="1.5"/><circle cx="17.5" cy="14.5" r="1.5"/>"#
            }
            "down" => r#"<path d="m5 9 7 7 7-7"/>"#,
            "up" => r#"<path d="m5 15 7-7 7 7"/>"#,
            "lock" => {
                r#"<rect x="5" y="10" width="14" height="11" rx="3"/><path d="M8 10V7a4 4 0 0 1 8 0v3m-4 4v3"/>"#
            }
            "link" => {
                r#"<path d="m9 15 6-6m-5-2 3-3a5 5 0 0 1 7 7l-3 3m-3 3-3 3a5 5 0 0 1-7-7l3-3"/>"#
            }
            "file" => {
                r#"<rect x="2" y="4" width="20" height="16" rx="4"/><path d="m10 9 5 3-5 3z"/>"#
            }
            "refresh" => r#"<path d="M20 10a8 8 0 1 0-.7 6M20 4v6h-6"/>"#,
            _ => return Ok(None),
        };
        Ok(Some(Cow::Owned(format!(r#"<svg width="24" height="24" viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg" fill="none" stroke="white" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">{p}</svg>"#).into_bytes())))
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
pub fn icon(name: &'static str, n: f32, color: u32) -> Svg {
    svg()
        .path(name)
        .size(px(n))
        .flex_shrink_0()
        .text_color(rgb(color))
}
pub fn row() -> Div {
    div().flex().items_center()
}
pub fn col() -> Div {
    div().flex().flex_col()
}
pub fn text(s: impl Into<SharedString>, n: f32, c: u32) -> Div {
    div()
        .text_size(px(n))
        .line_height(px(n + 5.))
        .text_color(rgb(c))
        .child(s.into())
}
pub fn glass(a: u32, b: u32) -> Background {
    linear_gradient(
        140.,
        linear_color_stop(rgba(a), 0.),
        linear_color_stop(rgba(b), 1.),
    )
}
pub fn round_button(name: &'static str) -> Stateful<Div> {
    row()
        .id(name)
        .size(px(31.))
        .justify_center()
        .rounded_full()
        .bg(glass(0xffffff25, 0xffffff10))
        .border_1()
        .border_color(rgba(0xffffff24))
        .hover(|s| s.bg(rgba(0xffffff38)))
        .cursor_pointer()
        .child(icon(name, 17., WHITE))
}
pub fn pill(title: &str, primary: bool) -> Stateful<Div> {
    row()
        .id(SharedString::from(title.to_string()))
        .justify_center()
        .h(px(40.))
        .w_full()
        .flex_shrink_0()
        .gap(px(9.))
        .rounded_full()
        .border_1()
        .border_color(rgba(0xffffff35))
        .bg(if primary {
            glass(0xfff8f6de, 0xfff9face)
        } else {
            glass(0xffffff26, 0xffffff18)
        })
        .hover(move |s| {
            s.bg(if primary {
                rgba(0xf7fbfbff)
            } else {
                rgba(0xffffff32)
            })
        })
        .cursor_pointer()
        .when(
            primary && (title.contains("Reproducir") || title.contains("Agrupar")),
            |e| e.child(icon("group", 20., 0x071d38)),
        )
        .child(
            text(
                title.to_owned(),
                14.,
                if primary { 0x071d38 } else { WHITE },
            )
            .font_weight(FontWeight::SEMIBOLD),
        )
}

/// A single translucent surface. Compositors that support blur supply the
/// background texture. Keep enough tint for contrast over light desktops.
pub fn frost() -> Background {
    // A neutral tint lets the wallpaper supply the colour of the glass.
    glass(0x39303888, 0x18141e9e)
}

pub fn spinner(i: usize, c: u32) -> impl IntoElement {
    icon("loading", 17., c).with_animation(
        ("connecting", i),
        Animation::new(std::time::Duration::from_millis(850)).repeat(),
        |svg, t| svg.with_transformation(Transformation::rotate(percentage(t))),
    )
}

pub fn selected_glass(level: u8) -> Background {
    let edge = f32::from(level.min(100)) / 100.;
    linear_gradient(
        90.,
        linear_color_stop(rgba(0xfff8f7ed), edge.min(0.998)),
        linear_color_stop(rgba(0xfff3f2ac), (edge + 0.002).min(1.)),
    )
}

use crate::video::{Display, Mode, Request, View};

pub fn screen_row(
    d: &Display,
    i: usize,
    view: &View,
    dual: bool,
    send: impl Fn(Request) + Copy + 'static,
) -> Div {
    let id = d.id.clone();
    let selected = view.selected.as_ref() == Some(&id);
    let playing = selected && view.active;
    let open = selected && !d.restricted;
    let subtitle = if playing {
        &view.status
    } else if d.restricted {
        "Solo miembros de Casa"
    } else if d.standalone_audio(dual) {
        "Volumen en la TV"
    } else if dual {
        "Audio y vídeo"
    } else if d.mirror {
        "Vídeo y pantalla"
    } else {
        "Vídeo"
    };
    let mut tile = col()
        .rounded(px(25.))
        .gap(px(9.))
        .px(px(15.))
        .py(px(9.))
        .w_full()
        .flex_shrink_0()
        .bg(if open {
            glass(0xffffff34, 0xffffff1a)
        } else {
            glass(0xffffff23, 0xffffff18)
        })
        .child(
            row()
                .w_full()
                .gap(px(10.))
                .id(("display", i))
                .when(!view.active && !d.restricted, |s| {
                    s.cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .on_click(move |_, _, _| send(Request::Select(id.clone())))
                })
                .min_h(px(31.))
                .child(icon("tv", 22., WHITE))
                .child(
                    col()
                        .flex_1()
                        .min_w_0()
                        .child(
                            text(d.name.clone(), 16., WHITE)
                                .font_weight(FontWeight::MEDIUM)
                                .truncate(),
                        )
                        .when(open || d.restricted, |s| {
                            s.child(
                                text(subtitle.to_owned(), 12., if playing { ACCENT } else { DIM })
                                    .truncate(),
                            )
                        }),
                )
                .when(
                    !open
                        && !d.needs_pairing()
                        && !d.restricted
                        && (dual || d.standalone_audio(dual)),
                    |s| s.child(icon("volume", 16., WHITE)),
                )
                .when(playing && view.audio_only, |s| {
                    s.child(icon("check", 18., ACCENT))
                })
                .when(d.restricted, |s| s.child(icon("lock", 16., DIM)))
                .when((open || d.needs_pairing()) && !view.active, |s| {
                    let pair = d.id.clone();
                    s.child(
                        row()
                            .id(("pair", i))
                            .rounded_full()
                            .bg(rgba(0xb1f5d52d))
                            .px(px(9.))
                            .py(px(4.))
                            .gap(px(4.))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(0xb1f5d54a)))
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                send(Request::Start(pair.clone(), Mode::Pair))
                            })
                            .child(icon("lock", 12., ACCENT))
                            .child(
                                text(
                                    if d.paired {
                                        "Volver a enlazar"
                                    } else {
                                        "Enlazar"
                                    },
                                    12.,
                                    ACCENT,
                                )
                                .font_weight(FontWeight::MEDIUM),
                            ),
                    )
                })
                .when(!d.restricted && !view.active, |s| {
                    s.child(icon(if open { "up" } else { "down" }, 15., DIM))
                }),
        );
    if playing {
        tile =
            tile.child(pill(view.stop_label(), false).on_click(move |_, _, _| send(Request::Stop)));
    } else if open {
        let mut actions = row().gap(px(6.)).w_full();
        for (mode, label, glyph) in [
            (Mode::Audio, "Solo audio", "volume"),
            (Mode::File, "Archivo", "file"),
            (Mode::Url, "Enlace", "link"),
            (Mode::Mirror, "Duplicar", "tv"),
        ] {
            if (mode == Mode::Mirror && !d.mirror)
                || (mode == Mode::Audio && !d.standalone_audio(dual))
            {
                continue;
            }
            let key = d.id.clone();
            actions = actions.child(
                col()
                    .id(("mode", mode as usize))
                    .items_center()
                    .gap(px(4.))
                    .py(px(8.))
                    .flex_1()
                    .rounded(px(16.))
                    .bg(rgba(0xffffff16))
                    .hover(|s| s.bg(rgba(0xffffff30)))
                    .cursor_pointer()
                    .on_click(move |_, _, _| send(Request::Start(key.clone(), mode)))
                    .child(icon(glyph, 18., WHITE))
                    .child(text(label, 11.5, WHITE).font_weight(FontWeight::MEDIUM)),
            );
        }
        tile = tile.child(actions);
    }
    tile
}
pub fn switch(label: &'static str, checked: bool) -> Stateful<Div> {
    row()
        .id(label)
        .h(px(36.))
        .px(px(3.))
        .justify_between()
        .cursor_pointer()
        .child(text(label, 14., WHITE).font_weight(FontWeight::MEDIUM))
        .child(
            row()
                .w(px(41.))
                .h(px(24.))
                .p(px(3.))
                .rounded_full()
                .bg(if checked {
                    rgba(0x63c8a0ff)
                } else {
                    rgba(0xffffff36)
                })
                .when(checked, |s| s.justify_end())
                .child(
                    div()
                        .size(px(18.))
                        .rounded_full()
                        .bg(rgb(WHITE))
                        .shadow_sm(),
                ),
        )
}

use gpui::{prelude::*, *};
use std::borrow::Cow;
pub const WHITE: u32 = 0xfaf9f4;
pub const DIM: u32 = 0xc9cdd2;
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
            glass(0xe1e9ebf5, 0xc9d7dcf5)
        } else {
            glass(0xffffff24, 0xffffff14)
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
            title.contains("Reproducir") || title.contains("Agrupar"),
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

use crate::video::{Mode, Request, View};

/// A compact destination picker shared between the Linux and Windows popups.
pub fn controls(view: &View, send: impl Fn(Request) + Clone + 'static) -> Div {
    let mut body = col().w_full().gap(px(10.));
    let refresh = send.clone();
    let headline = if view.active {
        "Destino"
    } else if view.scanning {
        "Buscando pantallas…"
    } else {
        "Pantallas AirPlay"
    };
    body = body.child(
        row()
            .w_full()
            .justify_between()
            .px(px(3.))
            .child(text(headline, 13., DIM).font_weight(FontWeight::MEDIUM))
            .when(!view.active, |s| {
                s.child(
                    round_button("refresh")
                        .when(view.scanning, |b| b.opacity(0.4))
                        .on_click(move |_, _, _| refresh(Request::Scan)),
                )
            }),
    );
    if view.active {
        body = body
            .child(
                col()
                    .gap(px(7.))
                    .p(px(16.))
                    .rounded(px(18.))
                    .bg(rgba(0xffffff14))
                    .child(
                        row().gap(px(10.)).child(icon("tv", 24., ACCENT)).child(
                            text(view.selected.clone().unwrap_or_default(), 16., WHITE)
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate(),
                        ),
                    )
                    .child(text(view.status.clone(), 13., DIM)),
            )
            .child(pill("Detener", true).on_click(move |_, _, _| send(Request::Stop)));
        return body;
    }
    if let Some(warning) = &view.warning {
        body = body.child(text(warning.clone(), 13., 0xffcf97));
    } else if !view.status.is_empty() {
        body = body.child(text(view.status.clone(), 13., ACCENT));
    }
    if view.devices.is_empty() {
        body = body.child(
            col()
                .h(px(190.))
                .justify_center()
                .items_center()
                .gap(px(12.))
                .child(icon("tv", 44., ACCENT))
                .child(
                    text(
                        if view.scanning {
                            "Buscando en la red local"
                        } else {
                            "Sin pantallas disponibles"
                        },
                        16.,
                        WHITE,
                    )
                    .font_weight(FontWeight::SEMIBOLD),
                )
                .child(
                    text(
                        "Activa AirPlay en el televisor y conecta ambos equipos a la misma red.",
                        13.,
                        DIM,
                    )
                    .text_center()
                    .px(px(14.)),
                ),
        );
    } else {
        let mut devices = col()
            .rounded(px(18.))
            .bg(rgba(0xffffff12))
            .p(px(4.))
            .gap(px(2.));
        for (i, d) in view.devices.iter().enumerate() {
            let selected = view.selected.as_ref() == Some(&d.name);
            let name = d.name.clone();
            let select = send.clone();
            let caption = if d.restricted {
                "Solo miembros de Casa"
            } else if d.paired {
                "Enlazada"
            } else if d.pin {
                "Código de enlace"
            } else {
                &d.model
            };
            devices = devices.child(
                row()
                    .id(("screen", i))
                    .w_full()
                    .gap(px(12.))
                    .rounded(px(15.))
                    .h(px(58.))
                    .px(px(12.))
                    .when(selected, |s| s.bg(rgba(0xb1f5d51c)))
                    .when(d.restricted, |s| s.opacity(0.6))
                    .when(!d.restricted, |s| {
                        s.cursor_pointer()
                            .hover(|s| s.bg(rgba(0xffffff1c)))
                            .on_click(move |_, _, _| select(Request::Select(name.clone())))
                    })
                    .child(icon("tv", 24., if selected { ACCENT } else { WHITE }))
                    .child(
                        col()
                            .min_w_0()
                            .flex_1()
                            .child(
                                text(d.name.clone(), 15., WHITE)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate(),
                            )
                            .child(text(caption.to_owned(), 12., DIM).truncate()),
                    )
                    .when(selected, |s| s.child(icon("check", 19., ACCENT))),
            );
        }
        body = body.child(devices);
    }
    if let Some(d) = view.selected()
        && !d.restricted
    {
        for (label, mode) in [
            ("Abrir archivo", Mode::File),
            ("Abrir enlace", Mode::Url),
            ("Duplicar pantalla", Mode::Mirror),
        ] {
            let send = send.clone();
            body = body.child(
                pill(label, mode == Mode::File).on_click(move |_, _, _| send(Request::Start(mode))),
            );
        }
        body = body.child(
            row()
                .w_full()
                .justify_center()
                .h(px(28.))
                .id("pair-screen")
                .cursor_pointer()
                .child(
                    text(
                        if d.paired {
                            "Volver a enlazar"
                        } else {
                            "Enlazar pantalla"
                        },
                        13.,
                        ACCENT,
                    )
                    .font_weight(FontWeight::MEDIUM),
                )
                .on_click(move |_, _, _| send(Request::Start(Mode::Pair))),
        );
    }
    body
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

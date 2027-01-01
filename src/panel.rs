use crate::{
    audio::{self, Action, Device, Status},
    config, popup,
    update::{self, Phase, Request},
};
use crate::{ui::*, video};
use gpui::{Context, prelude::*, *};
use std::{cell::Cell, io::BufRead, rc::Rc, sync::mpsc, thread, time::Duration};
fn switch(label: &'static str, checked: bool) -> Stateful<Div> {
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
// The panel is short lived. Let a pending group change finish on window close.
static MUTATION: std::sync::Mutex<()> = std::sync::Mutex::new(());
type Reply = (Status, Option<String>, bool);
struct Panel {
    status: Status,
    settings: bool,
    video_open: bool,
    video: video::View,
    updates: Option<update::View>,
    anchored: bool,
    native: bool,
    selecting: bool,
    selected: Vec<String>,
    tx: mpsc::Sender<(Action, bool)>,
    busy: bool,
    notice: Option<String>,
    drag: Option<(String, Bounds<Pixels>, u8)>,
    focus: FocusHandle,
}
impl Panel {
    fn new(window: &mut Window, anchored: bool, cx: &mut Context<Self>) -> Self {
        let (tx, rx) = mpsc::channel::<(Action, bool)>();
        let (reply, queue) = async_channel::unbounded::<Option<Reply>>();
        if std::env::var_os("AIRARCO_PARENT").is_some() {
            let tell = reply.clone();
            let (state, changes) = async_channel::unbounded::<(update::View, video::View)>();
            cx.spawn(async move |this, cx| {
                while let Ok((view, video)) = changes.recv().await {
                    if this
                        .update(cx, |this, cx| {
                            this.updates = Some(view);
                            this.video = video;
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
            thread::spawn(move || {
                for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    let Ok(view) = serde_json::from_str(&line) else {
                        break;
                    };
                    if state.send_blocking(view).is_err() {
                        break;
                    }
                }
                let _ = tell.send_blocking(None);
            });
        }
        thread::spawn(move || {
            let mut diagnostics = false;
            loop {
                let (action, requested) = match rx.recv_timeout(Duration::from_secs(4)) {
                    Ok((action, settings)) => {
                        diagnostics = settings;
                        (action, true)
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => (Action::Refresh, false),
                    Err(_) => break,
                };
                let mut notice = None;
                if !matches!(action, Action::Refresh) {
                    let _guard = MUTATION.lock().unwrap();
                    match audio::execute(action) {
                        Ok(msg)
                            if !msg.is_empty() && (diagnostics || msg.contains("pendiente")) =>
                        {
                            notice = Some(msg)
                        }
                        Err(err) => notice = Some(format!("{err:#}")),
                        _ => {}
                    }
                }
                let snapshot = audio::status(diagnostics).unwrap_or_else(|e| {
                    notice = Some(e.to_string());
                    Status {
                        setup: config::check(false, crate::platform::AudioServer::detect()),
                        ..Default::default()
                    }
                });
                if reply
                    .send_blocking(Some((snapshot, notice, requested)))
                    .is_err()
                {
                    break;
                }
            }
        });
        cx.spawn(async move |this, cx| {
            while let Ok(msg) = queue.recv().await {
                let Some((status, notice, requested)) = msg else {
                    let _ = cx.update(|cx| cx.quit());
                    break;
                };
                if this
                    .update(cx, |this, cx| {
                        if requested {
                            this.busy = false;
                        }
                        if !this.busy {
                            this.status = status;
                            this.selected
                                .retain(|id| this.status.devices.iter().any(|d| d.id == *id));
                            this.notice = notice;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(15))
                    .await;
                if this
                    .update(cx, |this, _| {
                        if this.video_open && !this.video.active {
                            crate::tray::video_request(video::Request::Scan);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus);
        let _ = tx.send((Action::Refresh, false));
        Self {
            status: Status::default(),
            settings: false,
            video_open: false,
            video: video::View::default(),
            updates: None,
            anchored,
            native: config::native_groups(),
            selecting: false,
            selected: vec![],
            tx,
            busy: true,
            notice: None,
            drag: None,
            focus,
        }
    }
    fn send(&mut self, cmd: Action, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.notice = None;
        let _ = self.tx.send((cmd, self.settings));
        cx.notify();
    }
    fn choose(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selecting {
            if self.selected.contains(&id) {
                self.selected.retain(|v| v != &id);
            } else {
                self.selected.push(id);
            }
            cx.notify();
        } else {
            self.send(Action::Route(vec![id], self.native), cx);
        }
    }
    fn drag_to(&mut self, x: Pixels, cx: &mut Context<Self>) {
        if let Some((_, rect, v)) = &mut self.drag {
            *v = (((x - rect.origin.x) / rect.size.width).clamp(0., 1.) * 100.).round() as u8;
            cx.notify();
        }
    }
    fn finish_drag(&mut self, cx: &mut Context<Self>) {
        if let Some((id, _, v)) = self.drag.take() {
            self.send(Action::Volume(id, v), cx);
        }
    }
    fn slider(&self, d: &Device, i: usize, cx: &mut Context<Self>) -> Div {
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
    fn device(&self, d: &Device, i: usize, cx: &mut Context<Self>) -> Div {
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
    fn outputs(&self, cx: &mut Context<Self>) -> Div {
        let air = self.status.air();
        let count = air.len();
        let mut list = col().w_full().gap(px(8.));
        let caption = if self.selecting {
            "Elige las salidas"
        } else {
            "AirPlay"
        };
        list = list.child(
            row()
                .justify_between()
                .w_full()
                .px(px(3.))
                .child(text(caption, 14., WHITE).font_weight(FontWeight::SEMIBOLD))
                .child(
                    row()
                        .id("refresh")
                        .gap(px(6.))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.75))
                        .on_click(cx.listener(|this, _, _, cx| this.send(Action::Refresh, cx)))
                        .child(text(
                            if self.busy {
                                "Buscando…".to_owned()
                            } else {
                                format!("{count} en la red")
                            },
                            12.,
                            DIM,
                        ))
                        .child(icon("refresh", 14., DIM)),
                ),
        );
        if count == 0 {
            list = list
                .child(
                    col()
                        .items_center()
                        .px(px(14.))
                        .py(px(22.))
                        .rounded(px(18.))
                        .bg(rgba(0xffffff10))
                        .gap(px(8.))
                        .child(icon("air", 31., ACCENT))
                        .child(text(
                            if self.busy {
                                "Buscando en tu red…"
                            } else {
                                "Sin dispositivos AirPlay"
                            },
                            15.,
                            WHITE,
                        ))
                        .child(text("Comprueba que estén en la misma red.", 13., DIM)),
                )
                .child(
                    pill("Configurar AirPlay", true).on_click(cx.listener(|this, _, _, cx| {
                        this.settings = true;
                        this.send(Action::Setup, cx);
                    })),
                );
        }
        for (i, d) in self
            .status
            .devices
            .iter()
            .enumerate()
            .filter(|(_, d)| d.air)
        {
            list = list.child(self.device(d, i, cx));
        }
        if self.status.managed || self.status.mixed {
            list = list.child(
                pill(
                    if self.status.managed {
                        "Separar grupo Sonos"
                    } else {
                        "Dejar de duplicar"
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if this.status.managed {
                        this.send(Action::Release, cx);
                    } else if let Some(d) = this.status.devices.iter().find(|d| d.active || !d.air)
                    {
                        this.send(Action::Route(vec![d.id.clone()], false), cx);
                    }
                })),
            );
        } else if count > 1 {
            let label = if self.selecting {
                "Reproducir selección"
            } else if count == 2 {
                "Reproducir en ambos"
            } else {
                "Agrupar salidas"
            };
            list = list.child(pill(label, true).mt(px(3.)).on_click(cx.listener(
                move |this, _, _, cx| {
                    if this.busy {
                        return;
                    }
                    if count > 2 && !this.selecting {
                        this.selecting = true;
                        this.selected = this
                            .status
                            .active()
                            .into_iter()
                            .filter(|d| d.air)
                            .map(|d| d.id.clone())
                            .collect();
                        cx.notify();
                        return;
                    }
                    let ids = if this.selecting {
                        this.selected.clone()
                    } else {
                        this.status.air().iter().map(|d| d.id.clone()).collect()
                    };
                    if ids.len() < 2 {
                        this.notice = Some("Elige al menos dos salidas.".into());
                        cx.notify();
                        return;
                    }
                    this.selecting = false;
                    this.send(Action::Route(ids, this.native), cx);
                },
            )));
        }
        if self.selecting {
            list = list.child(
                pill("Cancelar", false).on_click(cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    cx.notify();
                })),
            );
        } else {
            for (i, d) in self
                .status
                .devices
                .iter()
                .enumerate()
                .filter(|(_, d)| !d.air)
            {
                list = list.child(self.device(d, i, cx).mt(px(4.)));
            }
        }
        list
    }
    fn update_request(&mut self, request: &Request, cx: &mut Context<Self>) {
        if let Err(e) = crate::tray::update_request(request) {
            self.notice = Some(e.to_string());
            cx.notify();
        }
    }

    fn options(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.status.setup;
        let mut list = col().gap(px(12.)).w_full();
        if let Some(view) = &self.updates {
            let automatic = view.automatic;
            let available = matches!(view.phase, Phase::Available(_));
            let mut button = pill(&view.label(), available);
            if let Some(request) = view.action() {
                button = button.on_click(cx.listener(move |this, _, _, cx| {
                    this.update_request(&request, cx);
                }));
            } else {
                button = button.opacity(0.7).cursor_default();
            }
            list = list.child(
                col()
                    .gap(px(7.))
                    .child(
                        row()
                            .w_full()
                            .justify_between()
                            .child(
                                text(format!("AirArco v{}", update::VERSION), 14., WHITE)
                                    .font_weight(FontWeight::SEMIBOLD),
                            )
                            .child(text(
                                if available {
                                    "Nueva versión"
                                } else {
                                    "Actualizaciones"
                                },
                                12.,
                                if available { ACCENT } else { DIM },
                            )),
                    )
                    .child(button)
                    .child(
                        switch("Búsqueda automática", automatic).on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.update_request(&Request::Automatic(!automatic), cx);
                            },
                        )),
                    ),
            );
        }
        let mut block = col()
            .rounded(px(18.))
            .bg(rgba(0xffffff12))
            .border_1()
            .border_color(rgba(0xffffff25))
            .px(px(16.))
            .py(px(6.));
        for (label, ok) in [
            (s.server.label(), s.plugin),
            ("Avahi", s.avahi),
            ("Detección de AirPlay", s.loaded),
        ] {
            block = block.child(
                row()
                    .h(px(37.))
                    .justify_between()
                    .child(text(label, 14., WHITE))
                    .child(text(
                        if ok { "Activo" } else { "Pendiente" },
                        13.,
                        if ok { ACCENT } else { 0xffcb90 },
                    )),
            );
        }
        list = list.child(block);
        if !s.hint.is_empty() {
            list = list.child(text(s.hint.clone(), 13., DIM));
        }
        if !s.command.is_empty() {
            let cmd = s.command.clone();
            list = list.child(pill("Copiar comando", true).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                    this.notice = Some("Comando copiado".into());
                    cx.notify();
                },
            )));
        } else {
            list = list.child(
                pill("Configurar automáticamente", true)
                    .on_click(cx.listener(|this, _, _, cx| this.send(Action::Setup, cx))),
            );
        }
        let startup = s.startup;
        let native = self.native;
        list = list
            .child(
                switch("Abrir al iniciar sesión", startup).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.send(Action::Startup(!startup), cx);
                    },
                )),
            )
            .child(switch("Usar grupos Sonos", native).on_click(cx.listener(
                move |this, _, _, cx| {
                    match config::prefer_native(!native) {
                        Ok(()) => this.native = !native,
                        Err(e) => this.notice = Some(e.to_string()),
                    }
                    cx.notify();
                },
            )));
        list = list.child(text(
            "Con otras marcas, el sistema duplica el audio. La sincronía depende de cada receptor.",
            13.,
            DIM,
        ));
        if !s.firewall.is_empty() {
            let cmd = s.firewall.clone();
            list = list
                .child(text(
                    "UFW bloqueó tráfico reciente. Revisa las reglas antes de aplicarlas.",
                    13.,
                    0xffcf97,
                ))
                .child(pill("Copiar reglas de UFW", false).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                        this.notice = Some("Reglas copiadas".into());
                        cx.notify();
                    },
                )));
        } else {
            list = list.child(
                pill("Comprobar red", false)
                    .on_click(cx.listener(|this, _, _, cx| this.send(Action::Refresh, cx))),
            );
            list = list.child(text(
                "Sin bloqueos recientes de UFW en el registro accesible.",
                12.,
                DIM,
            ));
        }
        if std::env::var_os("AIRARCO_PARENT").is_some() {
            list = list.child(pill("Salir de AirArco", false).on_click(cx.listener(
                |this, _, window, cx| match crate::tray::run(crate::tray::Launch::Quit) {
                    Ok(()) => window.remove_window(),
                    Err(e) => {
                        this.notice = Some(e.to_string());
                        cx.notify();
                    }
                },
            )));
        }
        list
    }
}
impl Render for Panel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let subpage = self.settings || self.video_open;
        let head = row()
            .w_full()
            .gap(px(9.))
            .h(px(34.))
            .flex_shrink_0()
            .when(subpage, |s| {
                s.child(round_button("back").on_click(cx.listener(|this, _, _, cx| {
                    this.settings = false;
                    this.video_open = false;
                    this.notice = None;
                    cx.notify();
                })))
            })
            .child(
                row()
                    .h_full()
                    .flex_1()
                    .when(!self.anchored, |s| {
                        s.on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                    })
                    .when(subpage, |s| {
                        s.child(
                            text(
                                if self.video_open { "Vídeo" } else { "Ajustes" },
                                20.,
                                WHITE,
                            )
                            .font_weight(FontWeight::SEMIBOLD),
                        )
                    })
                    .when(!subpage, |s| {
                        s.child(
                            svg()
                                .path("brand")
                                .w(px(116.))
                                .h(px(28.))
                                .text_color(rgb(ACCENT)),
                        )
                    }),
            )
            .when(!subpage && self.updates.is_some(), |s| {
                s.child(
                    round_button("tv")
                        .when(self.video.active, |b| b.bg(rgba(0x63c8a068)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.video_open = true;
                            this.notice = None;
                            crate::tray::video_request(video::Request::Scan);
                            cx.notify();
                        })),
                )
            })
            .when(!subpage, |s| {
                s.child(
                    round_button("settings").on_click(cx.listener(|this, _, _, cx| {
                        this.settings = true;
                        this.send(Action::Refresh, cx);
                        cx.notify();
                    })),
                )
            })
            .child(round_button("close").on_click(|_, window, _| window.remove_window()));
        let body = if self.video_open {
            controls(&self.video, crate::tray::video_request)
        } else if self.settings {
            self.options(cx)
        } else {
            self.outputs(cx)
        };
        div()
            .size_full()
            .font_family("Inter")
            .text_color(rgb(WHITE))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                if e.keystroke.key == "escape" {
                    if this.settings || this.selecting || this.video_open {
                        this.settings = false;
                        this.video_open = false;
                        this.selecting = false;
                        cx.notify();
                    } else {
                        w.remove_window();
                    }
                }
            }))
            .on_mouse_move(
                cx.listener(|this, e: &MouseMoveEvent, _, cx| this.drag_to(e.position.x, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_drag(cx)),
            )
            .child(
                div().size_full().relative().child(
                    col()
                        .relative()
                        .size_full()
                        .px(px(15.))
                        .py(px(14.))
                        .gap(px(12.))
                        .rounded(px(popup::RADIUS as f32))
                        .bg(glass(0x192f46cc, 0x071d38dc))
                        .border_1()
                        .border_color(rgba(0xffffff38))
                        .child(head)
                        .child(
                            col()
                                .id(if self.video_open {
                                    "video-scroll"
                                } else if self.settings {
                                    "options-scroll"
                                } else {
                                    "scroll"
                                })
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(body.flex_shrink_0()),
                        )
                        .when_some(
                            self.notice.clone().filter(|_| !self.video_open),
                            |s, msg| s.child(text(msg, 12., WHITE).flex_shrink_0().px(px(4.))),
                        ),
                ),
            )
    }
}
pub fn run(click: Option<(i32, i32)>) -> anyhow::Result<()> {
    Application::new().with_assets(Assets).run(move |cx| {
        let bounds = popup::initial_bounds(cx, click);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("airarco".into()),
                window_decorations: Some(WindowDecorations::Client),
                window_background: WindowBackgroundAppearance::Blurred,
                titlebar: None,
                is_resizable: false,
                is_minimizable: false,
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title("AirArco");
                let anchored = cx.compositor_name() == "Wayland"
                    && popup::attach(window, click).unwrap_or_else(|e| {
                        eprintln!("AirArco: {e:#}");
                        false
                    });
                cx.new(|cx| {
                    if click.is_some() || std::env::var_os("AIRARCO_POPUP").is_some() {
                        let mut activated = window.is_window_active();
                        cx.observe_window_activation(window, move |_: &mut Panel, window, _| {
                            if window.is_window_active() {
                                activated = true;
                            } else if activated {
                                window.remove_window();
                            }
                        })
                        .detach();
                    }
                    Panel::new(window, anchored, cx)
                })
            },
        )
        .expect("No se pudo abrir AirArco");
        cx.activate(true);
    });
    drop(MUTATION.lock().unwrap());
    Ok(())
}

//! A short-lived GPUI process keeps the consent prompt independent of the
//! transient tray window. Replies only travel to the agent's anonymous pipe.
use super::dialogs::Ask;
use crate::ui::*;
use gpui::{prelude::*, *};
use std::{ops::Range, path::Path};

#[derive(Default)]
struct Field {
    value: String,
    caret: usize,
    all: bool,
    marked: Option<Range<usize>>,
}

impl Field {
    fn byte(&self, units: usize) -> usize {
        let mut pos = 0;
        for (index, ch) in self.value.char_indices() {
            if pos >= units {
                return index;
            }
            pos += ch.len_utf16();
        }
        self.value.len()
    }
    fn units(&self, index: usize) -> usize {
        self.value[..index].encode_utf16().count()
    }
    fn selection(&self) -> Range<usize> {
        if self.all {
            0..self.value.len()
        } else {
            self.caret..self.caret
        }
    }
    fn edit(&mut self, range: Option<Range<usize>>, input: &str) {
        if input.chars().any(char::is_control) || input.len() > 16384 {
            return;
        }
        let r = range
            .map(|r| self.byte(r.start)..self.byte(r.end))
            .or_else(|| self.marked.take())
            .unwrap_or_else(|| self.selection());
        if r.end < r.start || self.value.len() - r.len() + input.len() > 16384 {
            return;
        }
        self.caret = r.start + input.len();
        self.value.replace_range(r, input);
        self.all = false;
        self.marked = None;
    }
    fn move_to(&mut self, key: &str) {
        let old = self.caret;
        let prev = self.value[..old]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        let next = old + self.value[old..].chars().next().map_or(0, char::len_utf8);
        self.marked = None;
        match key {
            "backspace" | "delete" if self.all => {
                self.edit(None, "");
            }
            "backspace" => {
                self.value.drain(prev..old);
                self.caret = prev;
            }
            "delete" => {
                self.value.drain(old..next);
            }
            "left" => self.caret = if self.all { 0 } else { prev },
            "right" => self.caret = if self.all { self.value.len() } else { next },
            "home" => self.caret = 0,
            "end" => self.caret = self.value.len(),
            _ => return,
        }
        self.all = false;
    }
}

struct Prompt {
    kind: Ask,
    target: String,
    field: Field,
    reveal: bool,
    focus: FocusHandle,
    warning: Option<&'static str>,
    picking: bool,
}

impl Prompt {
    fn secret(&self) -> bool {
        matches!(self.kind, Ask::Pin | Ask::Password)
    }
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = &self.field.value;
        let result = match self.kind {
            Ask::File if !Path::new(value).is_file() => Err("Elige un archivo de vídeo local."),
            Ask::Url if super::url_input(value).is_err() => {
                Err("Usa una URL directa HTTP o HTTPS sin credenciales.")
            }
            Ask::Pin
                if !(4..=8).contains(&value.trim().len())
                    || !value.trim().bytes().all(|b| b.is_ascii_digit()) =>
            {
                Err("Escribe los dígitos que aparecen en la pantalla.")
            }
            Ask::Password if value.is_empty() => Err("Escribe la contraseña de AirPlay."),
            _ => Ok(()),
        };
        if let Err(message) = result {
            self.warning = Some(message);
            cx.notify();
            return;
        }
        if let Ok(reply) = serde_json::to_string(value) {
            println!("{reply}");
        }
        window.remove_window();
    }
    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(value) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.field.edit(
                None,
                if self.kind == Ask::Password {
                    &value
                } else {
                    value.trim()
                },
            );
            self.warning = None;
        }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let ctrl = k.modifiers.control || k.modifiers.platform;
        if self.field.marked.is_some() {
            return;
        }
        match k.key.as_str() {
            "escape" => w.remove_window(),
            "enter" if self.kind == Ask::File && self.field.value.is_empty() => self.pick(cx),
            "enter" => self.submit(w, cx),
            _ if self.kind == Ask::File => return,
            "v" if ctrl => self.paste(cx),
            "a" if ctrl => self.field.all = true,
            "backspace" | "delete" | "left" | "right" | "home" | "end" => {
                self.warning = None;
                self.field.move_to(&k.key);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
    fn choose(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.warning = None;
        if !path.is_file() || path.to_str().is_none() {
            self.warning = Some("Elige un archivo de vídeo local.");
        } else {
            self.field.value = path.to_string_lossy().into_owned();
            self.field.caret = self.field.value.len();
        }
        cx.notify();
    }
    fn pick(&mut self, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.picking = true;
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Elegir vídeo".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = result.await;
            let _ = this.update(cx, |this, cx| {
                this.picking = false;
                match result {
                    Ok(Ok(Some(paths))) => {
                        if let Some(path) = paths.first() {
                            this.choose(path, cx);
                        }
                    }
                    Ok(Ok(None)) => {}
                    _ => this.warning = Some("Selector no disponible. Arrastra el archivo aquí."),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn input(&self, cx: &mut Context<Self>) -> Div {
        let focus = self.focus.clone();
        let entity = cx.entity();
        let hide = self.secret() && !self.reveal;
        let pin = self.kind == Ask::Pin;
        let f = &self.field;
        let show = |s: &str| -> String {
            if hide {
                "•".repeat(s.chars().count())
            } else {
                s.to_owned()
            }
        };
        let before = show(&f.value[..f.caret]);
        let after = show(&f.value[f.caret..]);
        let n = if pin { 22. } else { 15. };
        row()
            .relative()
            .w_full()
            .h(px(56.))
            .gap(px(8.))
            .rounded(px(21.))
            .px(px(12.))
            .bg(rgba(0x07132266))
            .border_1()
            .border_color(rgba(0xb1f5d59c))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, entity.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(icon(
                if self.secret() { "lock" } else { "link" },
                18.,
                ACCENT,
            ))
            .child(
                row()
                    .id("entry")
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .cursor_text()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.field.move_to("end");
                        cx.notify();
                    }))
                    .when(f.all, |s| s.bg(rgba(0xb1f5d560)))
                    .child(
                        row()
                            .min_w_0()
                            .justify_end()
                            .overflow_hidden()
                            .child(text(before, n, WHITE).whitespace_nowrap().flex_shrink_0()),
                    )
                    .when(!f.all || f.value.is_empty(), |s| {
                        s.child(div().bg(rgb(ACCENT)).w(px(1.5)).h(px(22.)).flex_shrink_0())
                    })
                    .child(
                        text(
                            if f.value.is_empty() {
                                match self.kind {
                                    Ask::Pin => "Código",
                                    Ask::Password => "Contraseña",
                                    _ => "https://…",
                                }
                                .to_owned()
                            } else {
                                after
                            },
                            if f.value.is_empty() { 14. } else { n },
                            if f.value.is_empty() { DIM } else { WHITE },
                        )
                        .whitespace_nowrap()
                        .flex_shrink_0(),
                    ),
            )
            .child(
                row()
                    .id("field-option")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.secret() {
                            this.reveal = !this.reveal;
                            cx.notify();
                        } else {
                            this.paste(cx);
                        }
                    }))
                    .child(text(
                        if hide {
                            "Mostrar"
                        } else if self.secret() {
                            "Ocultar"
                        } else {
                            "Pegar"
                        },
                        13.,
                        ACCENT,
                    )),
            )
    }
}

impl EntityInputHandler for Prompt {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.secret() {
            return None;
        }
        self.field
            .value
            .get(self.field.byte(range.start)..self.field.byte(range.end))
            .map(str::to_owned)
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let r = self.field.selection();
        Some(UTF16Selection {
            range: self.field.units(r.start)..self.field.units(r.end),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.field
            .marked
            .clone()
            .map(|r| self.field.units(r.start)..self.field.units(r.end))
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.field.marked = None;
    }
    fn replace_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.field.edit(r, s);
        self.warning = None;
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        r: Option<Range<usize>>,
        s: &str,
        _: Option<Range<usize>>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_text_in_range(r, s, w, cx);
        let end = self.field.caret;
        if !s.is_empty() && self.field.value[..end].ends_with(s) {
            self.field.marked = Some(end - s.len()..end);
        }
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for Prompt {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, hint) = match self.kind {
            Ask::Url => ("Abrir enlace", "Pega el enlace directo al vídeo."),
            Ask::Pin => (
                "Código de AirPlay",
                "Usa el código que muestra el dispositivo.",
            ),
            Ask::Password => (
                "Contraseña de AirPlay",
                "Usa la contraseña de este dispositivo.",
            ),
            Ask::File => (
                "Abrir archivo",
                "Arrastra un vídeo aquí o elígelo en tu equipo.",
            ),
        };
        let file = self.kind == Ask::File;
        let filename = Path::new(&self.field.value)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Seleccionar vídeo")
            .to_owned();
        let entry = if file {
            row()
                .id("choose")
                .h(px(56.))
                .w_full()
                .gap(px(10.))
                .rounded(px(15.))
                .px(px(14.))
                .cursor_pointer()
                .border_1()
                .border_color(rgba(0xffffff36))
                .bg(rgba(0xffffff1e))
                .hover(|s| s.bg(rgba(0xb1f5d544)))
                .on_click(cx.listener(|this, _, _, cx| this.pick(cx)))
                .child(icon("file", 22., ACCENT))
                .child(text(filename, 15., WHITE).truncate())
                .into_any_element()
        } else {
            self.input(cx).into_any_element()
        };
        col()
            .size_full()
            .rounded(px(32.))
            .p(px(20.))
            .bg(frost())
            .border_1()
            .border_color(rgba(0xffffff55))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .when(file, |s| {
                s.on_drop(cx.listener(|this, files: &ExternalPaths, _, cx| {
                    if let [path] = files.paths() {
                        this.choose(path, cx);
                    } else {
                        this.warning = Some("Elige un solo archivo.");
                        cx.notify();
                    }
                }))
            })
            .child(
                row()
                    .gap(px(8.))
                    .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                    .child(icon("tv", 18., ACCENT))
                    .child(text(self.target.clone(), 14., ACCENT).truncate().flex_1())
                    .child(round_button("close").on_click(|_, w, _| w.remove_window())),
            )
            .child(
                text(title, 21., WHITE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .mt(px(9.)),
            )
            .child(text(hint, 13., DIM).mt(px(3.)).mb(px(14.)))
            .child(entry)
            .child(
                div()
                    .flex_1()
                    .pt(px(5.))
                    .when_some(self.warning, |s, msg| s.child(text(msg, 12., 0xffd5a5))),
            )
            .child(
                row()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .child(pill("Cancelar", false).on_click(|_, w, _| w.remove_window())),
                    )
                    .child(
                        div().flex_1().child(
                            pill(
                                if self.secret() {
                                    "Enlazar"
                                } else {
                                    "Transmitir"
                                },
                                true,
                            )
                            .on_click(cx.listener(|this, _, w, cx| this.submit(w, cx))),
                        ),
                    ),
            )
    }
}

pub fn run() -> anyhow::Result<()> {
    use std::io::Read;
    let (kind, target): (Ask, String) = serde_json::from_reader(std::io::stdin().take(4096))?;
    Application::new().with_assets(Assets).run(move |cx| {
        let bounds = Bounds::centered(None, size(px(394.), px(268.)), cx);
        let opts = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // The prompt draws its own header, drag area and close button.
            // GPUI otherwise asks Wayland for a second, compositor-owned frame.
            titlebar: None,
            window_decorations: Some(WindowDecorations::Client),
            #[cfg(windows)]
            kind: WindowKind::PopUp,
            app_id: Some("airarco".into()),
            window_background: WindowBackgroundAppearance::Blurred,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        if cx
            .open_window(opts, move |window, cx| {
                window.set_window_title("AirArco");
                #[cfg(target_os = "linux")]
                if cx.compositor_name() == "Wayland" {
                    let _ = crate::popup::attach(window, None, 394, 268);
                }
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    window.focus(&focus);
                    Prompt {
                        kind,
                        target,
                        focus,
                        field: Field::default(),
                        reveal: false,
                        warning: None,
                        picking: false,
                    }
                })
            })
            .is_err()
        {
            std::process::exit(2);
        }
        cx.activate(true);
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Field;
    #[test]
    fn handles_unicode_and_replacements() {
        let mut f = Field::default();
        f.edit(None, "café🧡");
        f.move_to("left");
        f.move_to("backspace");
        f.edit(None, "e");
        assert_eq!(f.value, "cafe🧡");
        f.edit(Some(4..6), "!");
        assert_eq!(f.value, "cafe!");
        f.all = true;
        f.edit(None, "0012");
        f.edit(None, "\n");
        assert_eq!(f.value, "0012");
    }
}

//! The native notification icon and sender stay alive when GPUI closes its
//! last window. Each popup has a private two-way pipe to this agent.
#[path = "outputs.rs"]
mod outputs;
use crate::{
    audio::{self, Action},
    ui::*,
    update, video,
};
use anyhow::{Context as _, Result, ensure};
use gpui::{prelude::*, *};
use serde::{Deserialize, Serialize};
use std::{
    io::{BufRead, Write},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::{OnceLock, mpsc},
    thread,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

#[derive(Default, Serialize, Deserialize)]
struct View {
    video: video::View,
    audio: audio::View,
    update: update::View,
    portable: bool,
}

#[derive(Serialize, Deserialize)]
enum Request {
    Video(video::Request),
    Audio(Action),
    Update(update::Request),
    Install,
}

static MENU_DEVICES: std::sync::Mutex<Vec<video::MenuDevice>> = std::sync::Mutex::new(Vec::new());
static MENU_UPDATE: std::sync::Mutex<Option<update::View>> = std::sync::Mutex::new(None);

enum Event {
    Toggle(i32, i32),
    Request(Request),
    Video(video::View),
    Audio(audio::View),
    Update(update::Report),
    Quit,
}
static TX: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
const TRAY: u32 = WM_APP + 1;
const RESTORE_ICON: u32 = WM_APP + 2;
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();

fn emit(e: Event) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(e);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // Only handles created by this thread are used on the message loop.
    unsafe {
        if TASKBAR_CREATED.get() == Some(&msg) {
            // The shell can *send* (rather than post) TaskbarCreated, so the
            // message must be handled here even when GetMessageW never sees it.
            PostMessageW(hwnd, RESTORE_ICON, 0, 0);
            return 0;
        }
        if msg == TRAY {
            let mut point = POINT::default();
            GetCursorPos(&mut point);
            match l as u32 {
                WM_LBUTTONUP => emit(Event::Toggle(point.x, point.y)),
                WM_RBUTTONUP => {
                    let menu = CreatePopupMenu();
                    AppendMenuW(menu, MF_STRING, 1, w!("Abrir AirArco"));
                    // TrackPopupMenu runs its own message loop. Dispatch IDs against
                    // the snapshot it displayed, even if discovery finishes meanwhile.
                    let rows = MENU_DEVICES.lock().map(|v| v.clone()).unwrap_or_default();
                    let mut choices = Vec::new();
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    for device in rows {
                        let title: Vec<_> = device
                            .label
                            .replace('&', "&&")
                            .encode_utf16()
                            .chain([0])
                            .collect();
                        let parent = if device.screen {
                            let sub = CreatePopupMenu();
                            if sub.is_null() {
                                continue;
                            }
                            let flags = if device.actions.is_empty() {
                                MF_POPUP | MF_GRAYED
                            } else {
                                MF_POPUP
                            };
                            if AppendMenuW(menu, flags, sub as usize, title.as_ptr()) == 0 {
                                DestroyMenu(sub);
                                continue;
                            }
                            sub
                        } else {
                            menu
                        };
                        for (label, choice) in device.actions {
                            let name: Vec<_> = label.encode_utf16().chain([0]).collect();
                            AppendMenuW(
                                parent,
                                MF_STRING,
                                100 + choices.len(),
                                if device.screen {
                                    name.as_ptr()
                                } else {
                                    title.as_ptr()
                                },
                            );
                            choices.push(choice);
                        }
                    }
                    AppendMenuW(menu, MF_STRING, 6, w!("Buscar dispositivos"));
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    AppendMenuW(menu, MF_STRING, 4, w!("Detener audio"));
                    AppendMenuW(menu, MF_STRING, 2, w!("Detener vídeo"));
                    let state = MENU_UPDATE
                        .lock()
                        .ok()
                        .and_then(|s| s.clone())
                        .unwrap_or_default();
                    let label: Vec<_> = state.label().encode_utf16().chain([0]).collect();
                    let action = state.action();
                    AppendMenuW(
                        menu,
                        if action.is_some() {
                            MF_STRING
                        } else {
                            MF_GRAYED
                        },
                        5,
                        label.as_ptr(),
                    );
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    AppendMenuW(menu, MF_STRING, 3, w!("Salir de AirArco"));
                    SetForegroundWindow(hwnd);
                    let id = TrackPopupMenu(
                        menu,
                        TPM_RETURNCMD | TPM_RIGHTBUTTON,
                        point.x,
                        point.y,
                        0,
                        hwnd,
                        null(),
                    );
                    // Return the focus held by TrackPopupMenu on the next
                    // message pump iteration, even after dismissal.
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                    DestroyMenu(menu);
                    match id {
                        1 => emit(Event::Toggle(point.x, point.y)),
                        2 => emit(Event::Request(Request::Video(video::Request::Stop))),
                        4 => emit(Event::Request(Request::Audio(Action::Release))),
                        5 => {
                            if let Some(r) = action {
                                emit(Event::Request(Request::Update(r)));
                            }
                        }
                        6 => {
                            emit(Event::Request(Request::Video(video::Request::Scan)));
                            emit(Event::Request(Request::Audio(Action::Refresh)));
                        }
                        100.. => {
                            if let Some(choice) = choices.get((id - 100) as usize) {
                                emit(Event::Request(match choice {
                                    video::Choice::Audio(id) => {
                                        Request::Audio(Action::Route(vec![id.clone()]))
                                    }
                                    video::Choice::Group(ids) => {
                                        Request::Audio(Action::Route(ids.clone()))
                                    }
                                    video::Choice::Video(r) => Request::Video(r.clone()),
                                }));
                            }
                        }
                        3 => PostQuitMessage(0),
                        _ => {}
                    }
                }
                _ => {}
            }
            return 0;
        }
        if msg == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn shell(background: bool) -> Result<()> {
    // All Win32 resources below live on this thread and outlast callbacks.
    unsafe {
        let class = w!("AirArco.Video.Tray");
        let other = FindWindowW(class, null());
        if !other.is_null() {
            if !background {
                PostMessageW(other, TRAY, 0, WM_LBUTTONUP as LPARAM);
            }
            return Ok(());
        }
        let module = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            hInstance: module,
            lpszClassName: class,
            lpfnWndProc: Some(window_proc),
            ..Default::default()
        };
        ensure!(RegisterClassW(&wc) != 0, "No se pudo registrar AirArco.");
        let hwnd = CreateWindowExW(
            0,
            class,
            w!("AirArco"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        ensure!(!hwnd.is_null(), "No se pudo crear la bandeja.");
        let png = include_bytes!("../assets/icons/hicolor/32x32/apps/airarco.png");
        let icon = CreateIconFromResourceEx(png.as_ptr(), png.len() as u32, 1, 0x30000, 32, 32, 0);
        ensure!(!icon.is_null(), "No se pudo cargar el icono.");
        let mut item = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: TRAY,
            hIcon: icon,
            ..Default::default()
        };
        for (c, u) in item.szTip.iter_mut().zip("AirArco".encode_utf16()) {
            *c = u;
        }
        ensure!(
            Shell_NotifyIconW(NIM_ADD, &item) != 0,
            "No se pudo añadir el icono."
        );
        let taskbar = RegisterWindowMessageW(w!("TaskbarCreated"));
        if taskbar != 0 {
            let _ = TASKBAR_CREATED.set(taskbar);
        }
        if std::env::var_os("AIRARCO_UPDATE_FAILED").is_some() {
            warn("No se pudo iniciar la actualización. Se restauró la versión anterior.");
        } else if std::env::var_os("AIRARCO_UPDATED").is_some() {
            notify(
                &format!("AirArco se actualizó a v{}.", update::VERSION),
                NIIF_INFO,
            );
        }
        if !background {
            emit(Event::Toggle(-1, -1));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == RESTORE_ICON && msg.hwnd == hwnd {
                Shell_NotifyIconW(NIM_ADD, &item);
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        Shell_NotifyIconW(NIM_DELETE, &item);
        DestroyIcon(icon);
        DestroyWindow(hwnd);
    }
    Ok(())
}

// The native file and PIN dialogs take focus and dismiss the popup. Keep
// connection errors visible even when that process has already exited.
fn warn(message: &str) {
    notify(message, NIIF_WARNING)
}
fn notify(message: &str, flags: u32) {
    unsafe {
        let hwnd = FindWindowW(w!("AirArco.Video.Tray"), null());
        if hwnd.is_null() {
            return;
        }
        let mut item = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_INFO,
            dwInfoFlags: flags,
            ..Default::default()
        };
        for (c, u) in item.szInfoTitle.iter_mut().zip("AirArco".encode_utf16()) {
            *c = u;
        }
        for (c, u) in item.szInfo.iter_mut().zip(message.encode_utf16().take(255)) {
            *c = u;
        }
        Shell_NotifyIconW(NIM_MODIFY, &item);
    }
}

fn report(child: &mut Child, view: &View) {
    if let Some(pipe) = child.stdin.as_mut()
        && let Ok(msg) = serde_json::to_string(view)
    {
        let _ = writeln!(pipe, "{msg}");
    }
}
fn launch(x: i32, y: i32, view: &View) -> Result<Child> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--popup", &x.to_string(), &y.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let stdout = child.stdout.take().context("No se pudo abrir el panel.")?;
    thread::spawn(move || {
        for line in std::io::BufReader::new(stdout)
            .lines()
            .map_while(Result::ok)
        {
            if let Ok(request) = serde_json::from_str(&line) {
                emit(Event::Request(request));
            }
        }
    });
    report(&mut child, view);
    Ok(child)
}

fn finish_panel(child: &mut Option<Child>) {
    if let Some(mut panel) = child.take() {
        drop(panel.stdin.take());
        let _ = panel.wait();
    }
}

fn exit_tray() {
    // Return control to the owner of the notification icon.
    unsafe {
        let hwnd = FindWindowW(w!("AirArco.Video.Tray"), null());
        if !hwnd.is_null() {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

fn agent(rx: mpsc::Receiver<Event>) -> Result<()> {
    let sender = video::Controller::new(|v| emit(Event::Video(v)));
    let audio = audio::Controller::start(|v| emit(Event::Audio(v)))?;
    let updates = update::start(|report| emit(Event::Update(report)));
    let mut child: Option<Child> = None;
    let mut view = View {
        portable: update::installed_path().is_ok_and(|target| !target.exists()),
        ..View::default()
    };
    let mut next_scan = std::time::Instant::now();
    loop {
        let now = std::time::Instant::now();
        if now >= next_scan {
            sender.request(video::Request::Scan);
            next_scan = now + Duration::from_secs(45);
        }
        let event = match rx.recv_timeout(next_scan.saturating_duration_since(now)) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => break,
        };
        if child
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_some())
        {
            child = None;
        }
        match event {
            Event::Quit => break,
            Event::Toggle(x, y) => {
                if child.is_some() {
                    finish_panel(&mut child);
                } else {
                    child = launch(x, y, &view)
                        .inspect_err(|_| warn("No se pudo abrir el panel."))
                        .ok();
                    audio.request(Action::Refresh);
                    sender.request(video::Request::Scan);
                }
                continue;
            }
            Event::Request(Request::Video(r)) => sender.request(r),
            Event::Request(Request::Audio(r)) => audio.request(r),
            Event::Request(Request::Update(r)) => {
                let _ = updates.send(r);
            }
            Event::Request(Request::Install) if view.portable => {
                if let Err(err) = update::install_user() {
                    warn(&format!("No se pudo instalar AirArco. {err}"));
                } else {
                    if view.audio.startup
                        && let Ok(path) = update::installed_path()
                        && audio::startup(&path, true).is_err()
                    {
                        warn("No se pudo actualizar el inicio automático.");
                    }
                    exit_tray();
                    break;
                }
            }
            Event::Request(Request::Install) => {}
            Event::Video(v) => {
                if let Some(message) = &v.warning
                    && v.warning != view.video.warning
                {
                    warn(message);
                }
                view.video = v;
            }
            Event::Audio(a) => {
                if let Some(message) = &a.warning
                    && a.warning != view.audio.warning
                {
                    warn(message);
                }
                view.audio = a;
            }
            Event::Update(update::Report::Changed(status)) => {
                let _ = MENU_UPDATE
                    .lock()
                    .map(|mut slot| *slot = Some(status.clone()));
                view.update = status;
            }
            Event::Update(update::Report::Notify(message)) => notify(&message, NIIF_INFO),
            Event::Update(update::Report::Ready(stage)) => match stage.restart() {
                Ok(()) => {
                    exit_tray();
                    break;
                }
                Err(_) => {
                    warn("No se pudo reiniciar AirArco. Se conserva la versión actual.");
                    let _ = updates.send(update::Request::Check);
                }
            },
        }
        if let Ok(mut rows) = MENU_DEVICES.lock() {
            *rows = view.video.menu(&view.audio.devices);
        }
        if let Some(c) = child.as_mut() {
            report(c, &view);
        }
    }
    finish_panel(&mut child);
    sender.shutdown();
    audio.shutdown();
    Ok(())
}

fn send(r: Request) {
    if let Ok(line) = serde_json::to_string(&r) {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Page {
    #[default]
    Devices,
    Settings,
}

struct Panel {
    view: View,
    focus: FocusHandle,
    page: Page,
    selecting: bool,
    selected: Vec<String>,
    connecting: Vec<String>,
    volume: outputs::VolumeControl,
    busy: bool,
}

impl Panel {
    fn send(&mut self, action: Action, cx: &mut Context<Self>) {
        if !self.busy || matches!(action, Action::Release) {
            if let Action::Route(ids) = &action {
                self.connecting.clone_from(ids);
            }
            self.busy = !matches!(action, Action::Refresh | Action::Volume(..));
            send(Request::Audio(action));
            cx.notify();
        }
    }

    fn choose(&mut self, id: String, cx: &mut Context<Self>) {
        if self.selecting {
            if self.selected.contains(&id) {
                self.selected.retain(|key| key != &id);
            } else {
                self.selected.push(id);
            }
            cx.notify();
        } else {
            self.send(Action::Route(vec![id]), cx);
        }
    }

    fn outputs(&self, cx: &mut Context<Self>) -> Div {
        let audio = &self.view.audio;
        let active = audio.devices.iter().any(|d| d.active && d.air);
        let caption = if self.busy {
            "Conectando…"
        } else if self.selecting {
            "Elige las salidas"
        } else if audio.scanning || self.view.video.scanning {
            "Buscando dispositivos…"
        } else {
            "AirPlay"
        };
        let mut list = col().gap(px(8.)).child(
            row()
                .justify_between()
                .child(text(caption, 14., WHITE).font_weight(FontWeight::SEMIBOLD))
                .child(
                    round_button("refresh")
                        .when(audio.scanning, |b| b.opacity(0.45))
                        .on_click(cx.listener(|this, _, _, cx| {
                            send(Request::Video(video::Request::Scan));
                            this.send(Action::Refresh, cx)
                        })),
                ),
        );
        if let Some(message) = &audio.warning {
            list = list.child(text(message.clone(), 13., 0xffcb90));
        }
        if let update::Phase::Available(_) = &self.view.update.phase {
            list = list.child(self.update_button());
        }
        if active || audio.managed {
            list = list.child(
                pill(
                    if audio.managed {
                        "Detener y separar grupo"
                    } else {
                        "Detener audio"
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    this.send(Action::Release, cx)
                })),
            );
        }
        let count = audio.devices.iter().filter(|d| d.air).count();
        if count > 1 || self.selecting {
            if self.selecting && !self.selected.is_empty() {
                let caption = format!("Reproducir en {}", self.selected.len());
                list = list.child(pill(&caption, true).on_click(cx.listener(|this, _, _, cx| {
                    this.selecting = false;
                    let ids = std::mem::take(&mut this.selected);
                    this.send(Action::Route(ids), cx);
                })));
            }
            list = list.child(
                pill(
                    if self.selecting {
                        "Cancelar"
                    } else {
                        "Varias salidas"
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selecting = !this.selecting;
                    this.selected = this
                        .view
                        .audio
                        .devices
                        .iter()
                        .filter(|d| d.active && d.air)
                        .map(|d| d.id.clone())
                        .collect();
                    cx.notify();
                })),
            );
        }
        list = self.destinations(
            list,
            &audio.devices,
            &self.view.video,
            |r| send(Request::Video(r)),
            cx,
        );
        for (i, d) in audio.devices.iter().enumerate() {
            if !d.air && !self.selecting {
                list = list.child(self.device(d, i, cx));
            }
        }
        if count == 0
            && !audio.scanning
            && self.view.video.devices.is_empty()
            && !self.view.video.scanning
        {
            list = list.child(text(
                "Conecta el altavoz a esta red y activa AirPlay.",
                13.,
                DIM,
            ));
        } else if count > 0 {
            list = list.child(text(
                "Al transmitir, se silencia la salida elegida en el equipo.",
                12.,
                DIM,
            ));
        }
        list
    }

    fn update_button(&self) -> Stateful<Div> {
        let state = &self.view.update;
        let action = state.action();
        pill(
            &state.label(),
            matches!(state.phase, update::Phase::Available(_)),
        )
        .when(action.is_none(), |s| s.opacity(0.5))
        .on_click(move |_, _, _| {
            if let Some(r) = action.clone() {
                send(Request::Update(r));
            }
        })
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        let a = &self.view.audio;
        let (native, startup, auto) = (a.native, a.startup, self.view.update.automatic);
        let mut list = col()
            .gap(px(9.))
            .child(
                text(format!("AirArco v{}", update::VERSION), 14., WHITE)
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .child(self.update_button())
            .when(self.view.portable, |s| {
                s.child(
                    pill("Instalar para este usuario", false)
                        .on_click(|_, _, _| send(Request::Install)),
                )
                .child(text(
                    "La instalación permite actualizar desde la bandeja y reinicia AirArco.",
                    12.,
                    DIM,
                ))
            })
            .child(
                switch("Búsqueda automática", auto).on_click(move |_, _, _| {
                    send(Request::Update(update::Request::Automatic(!auto)))
                }),
            )
            .child(switch("Iniciar con Windows", startup).on_click(
                cx.listener(move |this, _, _, cx| this.send(Action::Startup(!startup), cx)),
            ))
            .child(switch("Preferir grupos nativos", native).on_click(
                cx.listener(move |this, _, _, cx| this.send(Action::Native(!native), cx)),
            ))
            .child(text(
                "Puedes combinar marcas. La sincronía depende de cada receptor.",
                13.,
                DIM,
            ))
            .child(text("Fuente de audio", 14., WHITE).font_weight(FontWeight::SEMIBOLD));
        if a.devices.iter().any(|d| d.active && d.air) {
            return list.child(text("Detén el audio para cambiar la fuente.", 13., DIM));
        }
        let choices = std::iter::once((None, "Salida predeterminada".to_string())).chain(
            a.sources
                .iter()
                .map(|(id, label)| (Some(id.clone()), label.clone())),
        );
        for (i, (id, label)) in choices.enumerate() {
            let checked = id == a.source;
            list =
                list.child(
                    row()
                        .id(("capture", i))
                        .h(px(33.))
                        .gap(px(8.))
                        .cursor_pointer()
                        .child(
                            text(label, 14., if checked { ACCENT } else { WHITE })
                                .flex_1()
                                .min_w_0()
                                .truncate(),
                        )
                        .when(checked, |s| s.child(icon("check", 18., ACCENT)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.send(Action::Source(id.clone()), cx)
                        })),
                );
        }
        list.child(text("Para escuchar solo en AirPlay, dirige tus aplicaciones a una salida virtual y selecciónala aquí.",12.,DIM))
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sub = self.page != Page::Devices;
        let body = match self.page {
            Page::Devices => self.outputs(cx),
            Page::Settings => self.settings(cx),
        };
        div()
            .size_full()
            .rounded(px(32.))
            .border_1()
            .border_color(rgba(0xffffff40))
            .bg(frost())
            .p(px(15.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .font_family("Segoe UI")
            .text_color(rgb(WHITE))
            .track_focus(&self.focus)
            .on_key_down(|e, w, _| {
                if e.keystroke.key == "escape" {
                    w.remove_window()
                }
            })
            .on_mouse_move(
                cx.listener(|this, e: &MouseMoveEvent, _, cx| this.drag_to(e.position, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.finish_drag(e.position, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, e: &MouseUpEvent, _, cx| this.finish_drag(e.position, cx)),
            )
            .child(
                row()
                    .gap(px(10.))
                    .when(sub, |s| {
                        s.child(round_button("back").on_click(cx.listener(|this, _, _, cx| {
                            this.page = Page::Devices;
                            cx.notify();
                        })))
                    })
                    .child(
                        row()
                            .flex_1()
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                            .when(!sub, |s| {
                                s.child(
                                    svg()
                                        .path("brand")
                                        .w(px(116.))
                                        .h(px(28.))
                                        .text_color(rgb(ACCENT)),
                                )
                            })
                            .when(sub, |s| {
                                s.child(
                                    text("Ajustes", 20., WHITE).font_weight(FontWeight::SEMIBOLD),
                                )
                            }),
                    )
                    .when(!sub, |s| {
                        s.child(
                            round_button("settings").on_click(cx.listener(|this, _, _, cx| {
                                this.page = Page::Settings;
                                cx.notify();
                            })),
                        )
                    })
                    .child(round_button("close").on_click(|_, w, _| w.remove_window())),
            )
            .child(
                col()
                    .id(("scroll", self.page as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body.flex_shrink_0()),
            )
    }
}
fn popup(x: i32, y: i32) {
    let (tx, rx) = async_channel::unbounded::<View>();
    thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(view) = serde_json::from_str(&line)
                && tx.send_blocking(view).is_err()
            {
                break;
            }
        }
    });
    Application::new().with_assets(Assets).run(move |cx| {
        let mut bounds = Bounds::centered(None, size(px(352.), px(460.)), cx);
        let mut display_id = None;
        if (x, y) != (-1, -1) {
            for display in cx.displays() {
                let b = display.bounds();
                let p = point(px(x as f32), px(y as f32));
                if b.contains(&p) {
                    display_id = Some(display.id());
                    bounds.origin = point(
                        (p.x - px(176.))
                            .min(b.right() - px(360.))
                            .max(b.left() + px(8.)),
                        (p.y - px(490.))
                            .min(b.bottom() - px(468.))
                            .max(b.top() + px(8.)),
                    );
                    break;
                }
            }
        }
        let opts = WindowOptions {
            kind: WindowKind::PopUp,
            display_id,
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Blurred,
            is_resizable: false,
            is_minimizable: false,
            ..Default::default()
        };
        if cx
            .open_window(opts, move |window, cx| {
                cx.new(|cx: &mut Context<Panel>| {
                    let focus = cx.focus_handle();
                    window.focus(&focus);
                    let mut activated = window.is_window_active();
                    cx.observe_window_activation(window, move |_, w, _| {
                        if w.is_window_active() {
                            activated = true;
                        } else if activated {
                            w.remove_window();
                        }
                    })
                    .detach();
                    cx.spawn(async move |this, cx| {
                        while let Ok(view) = rx.recv().await {
                            if this
                                .update(cx, |this, cx| {
                                    this.busy = view.audio.busy;
                                    this.connecting.clone_from(&view.audio.connecting);
                                    this.selected.retain(|id| {
                                        view.audio.devices.iter().any(|d| &d.id == id)
                                    });
                                    this.view = view;
                                    cx.notify();
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                        let _ = cx.update(|cx| cx.quit());
                    })
                    .detach();
                    cx.spawn(async move |this, cx| {
                        loop {
                            cx.background_executor()
                                .timer(Duration::from_secs(15))
                                .await;
                            if this
                                .update(cx, |this, _| {
                                    if this.page == Page::Devices {
                                        send(Request::Video(video::Request::Scan));
                                        send(Request::Audio(Action::Refresh));
                                    }
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    })
                    .detach();
                    Panel {
                        view: View::default(),
                        page: Page::Devices,
                        busy: false,
                        selected: vec![],
                        selecting: false,
                        connecting: Vec::new(),
                        volume: Default::default(),
                        focus,
                    }
                })
            })
            .is_err()
        {
            cx.quit();
        }
        cx.activate(true);
    });
}

pub fn run(args: &[String]) -> Result<()> {
    if args.first().is_some_and(|s| s == "--popup") && args.len() == 3 {
        popup(args[1].parse()?, args[2].parse()?);
        return Ok(());
    }
    let (tx, rx) = mpsc::channel();
    let _ = TX.set(tx);
    let worker = thread::spawn(move || agent(rx));
    let result = shell(args.first().is_some_and(|s| s == "--tray"));
    emit(Event::Quit);
    worker
        .join()
        .map_err(|_| anyhow::anyhow!("Error del agente."))??;
    result
}

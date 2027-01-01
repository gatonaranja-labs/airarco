//! The native notification icon and sender stay alive when GPUI closes its
//! last window. Each popup has a private two-way pipe to this agent.
use crate::{
    ui::*,
    video::{Controller, Request, View},
};
use anyhow::{Context as _, Result, ensure};
use gpui::{prelude::*, *};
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

enum Event {
    Toggle(i32, i32),
    Request(Request),
    Changed(View),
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
                    AppendMenuW(menu, MF_STRING, 2, w!("Detener vídeo"));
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
                        2 => emit(Event::Request(Request::Stop)),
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
            dwInfoFlags: NIIF_WARNING,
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

fn agent(rx: mpsc::Receiver<Event>) {
    let sender = Controller::new(|v| emit(Event::Changed(v)));
    let mut child: Option<Child> = None;
    let mut view = View::default();
    while let Ok(event) = rx.recv() {
        if child
            .as_mut()
            .is_some_and(|c| c.try_wait().ok().flatten().is_some())
        {
            child = None;
        }
        match event {
            Event::Quit => break,
            Event::Toggle(x, y) => {
                if let Some(mut c) = child.take() {
                    drop(c.stdin.take());
                    let _ = c.wait();
                } else {
                    child = launch(x, y, &view)
                        .inspect_err(|_| warn("No se pudo abrir el panel."))
                        .ok();
                    sender.request(Request::Scan);
                }
            }
            Event::Request(r) => sender.request(r),
            Event::Changed(v) => {
                if let Some(message) = &v.warning
                    && v.warning != view.warning
                {
                    warn(message);
                }
                view = v;
                if let Some(c) = child.as_mut() {
                    report(c, &view);
                }
            }
        }
    }
    if let Some(mut c) = child {
        drop(c.stdin.take());
        let _ = c.wait();
    }
    sender.shutdown();
}

fn send(r: Request) {
    if let Ok(line) = serde_json::to_string(&r) {
        let _ = writeln!(std::io::stdout(), "{line}");
    }
}
struct Panel {
    view: View,
    focus: FocusHandle,
}
impl Render for Panel {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .rounded(px(22.))
            .border_1()
            .border_color(rgba(0xffffff38))
            .bg(glass(0x192f46ed, 0x071d38f2))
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
            .child(
                row()
                    .gap(px(12.))
                    .child(
                        row()
                            .flex_1()
                            .on_mouse_down(MouseButton::Left, |_, w, _| w.start_window_move())
                            .child(
                                svg()
                                    .path("brand")
                                    .w(px(116.))
                                    .h(px(28.))
                                    .text_color(rgb(ACCENT)),
                            ),
                    )
                    .child(text("Vídeo", 14., DIM))
                    .child(round_button("close").on_click(|_, w, _| w.remove_window())),
            )
            .child(
                col()
                    .id("scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(controls(&self.view, send).flex_shrink_0()),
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
                            if this.update(cx, |_, _| send(Request::Scan)).is_err() {
                                break;
                            }
                        }
                    })
                    .detach();
                    Panel {
                        view: View::default(),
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
    let _ = worker.join();
    result
}

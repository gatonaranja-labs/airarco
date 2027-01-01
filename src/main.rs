#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(target_os = "linux")]
mod audio;
#[cfg(windows)]
#[path = "windows_audio.rs"]
mod audio;
#[cfg(target_os = "linux")]
mod brand;
#[cfg(target_os = "linux")]
mod config;
mod device;
mod discovery;
mod multiroom;
#[cfg(target_os = "linux")]
mod panel;
#[cfg(target_os = "linux")]
mod platform;
#[cfg(target_os = "linux")]
mod popup;
mod realtime;
#[cfg(any(windows, test))]
mod sender;
mod sonos;
#[cfg(target_os = "linux")]
mod tray;
mod ui;
mod update;
mod video;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
mod windows_capture;
use anyhow::Result;
#[cfg(target_os = "linux")]
use anyhow::{Context, bail};
#[cfg(target_os = "linux")]
use audio::Action;
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--prompt") => return video::prompt::run(),
        Some("video-list" | "cast" | "pair" | "mirror") => return video::command(&args),
        #[cfg(windows)]
        Some("--apply-update") => return update::apply_update(),
        Some("--check-updates") => return update::check_cli(),
        Some("--version" | "-V") => {
            println!("AirArco {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    #[cfg(windows)]
    return windows::run(&args);
    #[cfg(target_os = "linux")]
    linux(args)
}
#[cfg(target_os = "linux")]
fn linux(args: Vec<String>) -> Result<()> {
    let arg = |n: usize| args.get(n).cloned().context("Falta un argumento");
    let action = match args.first().map(String::as_str) {
        None => return tray::run(tray::Launch::Open),
        Some("--panel") => {
            return panel::run(if args.len() >= 3 {
                Some((arg(1)?.parse()?, arg(2)?.parse()?))
            } else {
                None
            });
        }
        Some("--tray") => return tray::run(tray::Launch::Background),
        Some("--toggle") => return tray::run(tray::Launch::Toggle),
        Some("--quit") => return tray::run(tray::Launch::Quit),
        Some("status") => {
            println!("{}", serde_json::to_string_pretty(&audio::status(true)?)?);
            return Ok(());
        }
        Some("route") => Action::Route(args[1..].to_vec(), config::native_groups()),
        Some("mix") => Action::Route(args[1..].to_vec(), false),
        Some("volume") => Action::Volume(arg(1)?, arg(2)?.parse()?),
        Some("mute") => Action::Mute(arg(1)?, arg(2)?.parse()?),
        Some("release") => Action::Release,
        Some("setup") => Action::Setup,
        Some("--help" | "-h") => {
            println!(
                "airarco [--version | --check-updates | --tray | --toggle | --quit | --panel | video-list | cast DISPLAY FILE_OR_URL | pair DISPLAY | mirror DISPLAY | status | setup | route ID... | mix ID... | volume ID 0-100 | mute ID true/false | release]"
            );
            return Ok(());
        }
        _ => bail!("Consulta airarco --help"),
    };
    println!("{}", audio::execute(action)?);
    Ok(())
}

mod audio;
mod brand;
mod config;
mod panel;
mod platform;
mod popup;
mod sonos;
mod tray;
mod update;
use anyhow::{Context, Result, bail};
use audio::Action;
fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
        Some("--check-updates") => return update::check_cli(),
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
        Some("--version" | "-V") => {
            println!("AirArco {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        Some("--help" | "-h") => {
            println!(
                "airarco [--version | --check-updates | --tray | --toggle | --quit | --panel | status | setup | route ID... | mix ID... | volume ID 0-100 | mute ID true/false | release]"
            );
            return Ok(());
        }
        _ => bail!("Consulta airarco --help"),
    };
    println!("{}", audio::execute(action)?);
    Ok(())
}

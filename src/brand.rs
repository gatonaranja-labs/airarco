//! Use the hand-tuned cuts from the AirArco kit, including the simplified
//! 16–24 px symbol. The launcher has a separate, boxed hicolor icon.
use crate::config;
use std::{env, io::Cursor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTone {
    Dark,
    Light,
}

impl PanelTone {
    pub fn detect() -> Self {
        match env::var("AIRARCO_PANEL").as_deref() {
            Ok("light") => return Self::Light,
            Ok("dark") => return Self::Dark,
            _ => {}
        }
        // The desktop preference is a hint. A panel may use a different
        // theme, so allow an explicit override on every desktop.
        let result = config::run(
            "gdbus",
            &[
                "call",
                "--session",
                "--timeout",
                "1",
                "--dest",
                "org.freedesktop.portal.Desktop",
                "--object-path",
                "/org/freedesktop/portal/desktop",
                "--method",
                "org.freedesktop.portal.Settings.Read",
                "org.freedesktop.appearance",
                "color-scheme",
            ],
        )
        .unwrap_or_default();
        if result.contains("uint32 2") {
            Self::Light
        } else {
            Self::Dark
        }
    }

    fn stem(self) -> &'static str {
        match self {
            Self::Light => "airarco-tray-light-panel",
            Self::Dark => "airarco-tray-dark-panel",
        }
    }

    pub fn icon_name(self) -> String {
        let icon = format!("icons/hicolor/24x24/status/{}.png", self.stem());
        if config::xdg("XDG_DATA_HOME", ".local/share")
            .join(icon)
            .is_file()
        {
            self.stem().into()
        } else {
            // Source builds and extracted binaries also work before installing.
            String::new()
        }
    }

    pub fn pixmaps(self) -> Vec<ksni::Icon> {
        macro_rules! cut {
            ($size:literal) => {
                match self {
                    Self::Dark => {
                        include_bytes!(concat!("../assets/icons/tray/dark-panel-", $size, ".png"))
                            .as_slice()
                    }
                    Self::Light => {
                        include_bytes!(concat!("../assets/icons/tray/light-panel-", $size, ".png"))
                            .as_slice()
                    }
                }
            };
        }
        [
            cut!(16),
            cut!(20),
            cut!(22),
            cut!(24),
            cut!(32),
            cut!(48),
            cut!(64),
        ]
        .into_iter()
        .map(decode)
        .collect()
    }
}

fn decode(bytes: &[u8]) -> ksni::Icon {
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .expect("tray PNG");
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).expect("tray frame");
    assert_eq!(info.color_type, png::ColorType::Rgba);
    // StatusNotifierItem specifies network-order ARGB. PNG exports RGBA.
    data.as_chunks_mut::<4>()
        .0
        .iter_mut()
        .for_each(|rgba| rgba.rotate_right(1));
    ksni::Icon {
        width: info.width as i32,
        height: info.height as i32,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_cuts_are_transparent_and_use_the_correct_ink() {
        for (tone, ink) in [
            (PanelTone::Dark, [255, 255, 255]),
            (PanelTone::Light, [7, 29, 56]),
        ] {
            let icons = tone.pixmaps();
            assert_eq!(icons.len(), 7);
            for (image, size) in icons.iter().zip([16, 20, 22, 24, 32, 48, 64]) {
                assert_eq!((image.width, image.height), (size, size));
                assert_eq!(image.data.len(), (4 * size * size) as usize);
                assert_eq!(image.data[0], 0);
                assert!(
                    image
                        .data
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|p| p[0] == 255 && p[1..] == ink)
                );
            }
        }
    }
}

//! DNS-SD records for both AirPlay video and audio. A receiver may advertise
//! both services, with different ports and slightly different TXT records.
use anyhow::Result;
use cidermill_airplay::Features;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    time::{Duration, Instant},
};

const VIDEO: &str = "_airplay._tcp.local.";
const AUDIO: &str = "_raop._tcp.local.";

#[derive(Clone, Debug)]
pub struct Receiver {
    pub name: String,
    pub model: String,
    pub addr: SocketAddr,
    pub mac: String,
    pub features: Features,
    pub raop: bool,
    pub pin: bool,
    pub password: bool,
    pub restricted: bool,
}

impl Receiver {
    pub fn parse(
        name: &str,
        addr: SocketAddr,
        raop: bool,
        txt: impl Fn(&str) -> Option<String>,
    ) -> Option<Self> {
        let SocketAddr::V4(socket) = addr else {
            return None;
        };
        if addr.port() == 0 || !(socket.ip().is_private() || socket.ip().is_link_local()) {
            return None;
        }
        let (prefix, name) = if raop {
            name.split_once('@')
                .map_or((None, name), |(id, name)| (Some(id.to_owned()), name))
        } else {
            (None, name)
        };
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return None;
        }
        let mac = prefix
            .or_else(|| txt("deviceid"))
            .unwrap_or_default()
            .replace([':', '-'], "")
            .to_ascii_uppercase();
        let mac = if mac.len() == 12 && mac.bytes().all(|ch| ch.is_ascii_hexdigit()) {
            mac
        } else {
            String::new()
        };
        let features = txt("features")
            .or_else(|| txt("ft"))
            .as_deref()
            .and_then(Features::parse_txt)
            .unwrap_or(Features::EMPTY);
        let flags = txt("flags")
            .or_else(|| txt("sf"))
            .as_deref()
            .and_then(Features::parse_txt)
            .map_or(0, Features::bits);
        let password = flags & 0x80 != 0
            || txt("pw").is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"));
        Some(Self {
            name: name.to_owned(),
            model: txt("model").or_else(|| txt("am")).unwrap_or_default(),
            addr,
            mac,
            features,
            raop,
            password,
            pin: flags & (0x08 | 0x200) != 0,
            restricted: txt("acl").as_deref() == Some("1"),
        })
    }
    pub fn supports_video(&self) -> bool {
        !self.raop
            && (self.features.contains(Features::VIDEO_V1)
                || self.features.contains(Features::SCREEN))
    }
}

fn combine(records: impl IntoIterator<Item = Receiver>) -> Vec<Receiver> {
    // Devices can share a hostname or a friendly name. Only merge advertisements
    // when they describe the same host and identity.
    let mut all: Vec<Receiver> = Vec::new();
    for mut r in records {
        if let Some(old) = all.iter_mut().find(|d| {
            d.addr.ip() == r.addr.ip()
                && (d.raop != r.raop || d.addr == r.addr)
                && (if !d.mac.is_empty() && !r.mac.is_empty() {
                    d.mac == r.mac
                } else {
                    d.name == r.name
                })
        }) {
            if old.raop && !r.raop {
                std::mem::swap(old, &mut r);
            }
            if old.mac.is_empty() {
                old.mac = r.mac;
            }
            if old.model.is_empty() {
                old.model = r.model;
            }
            if r.raop {
                old.features = old.features.with(Features::AUDIO);
            }
            old.restricted |= r.restricted;
            old.pin |= r.pin;
            old.password |= r.password;
        } else {
            all.push(r);
        }
    }
    all
}

pub fn scan(timeout: Duration) -> Result<Vec<Receiver>> {
    let daemon = ServiceDaemon::new()?;
    let result = (|| -> Result<_> {
        let streams = [daemon.browse(VIDEO)?, daemon.browse(AUDIO)?];
        let deadline = Instant::now() + timeout;
        let mut records = BTreeMap::new();
        while Instant::now() < deadline {
            for (stream, ty) in streams.iter().zip([VIDEO, AUDIO]) {
                for event in stream.try_iter().take(128) {
                    match event {
                        ServiceEvent::ServiceResolved(info) => {
                            let full = info.get_fullname();
                            let Some(name) = full.get(..full.len().saturating_sub(ty.len() + 1))
                            else {
                                continue;
                            };
                            for ip in info.get_addresses_v4() {
                                let addr = SocketAddr::new(ip.into(), info.get_port());
                                if let Some(receiver) =
                                    Receiver::parse(name, addr, ty == AUDIO, |k| {
                                        info.get_property_val_str(k).map(str::to_owned)
                                    })
                                {
                                    records.insert((full.to_owned(), ip), receiver);
                                }
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, full) => {
                            records.retain(|(key, _), _| key != &full)
                        }
                        _ => {}
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        Ok(combine(records.into_values()))
    })();
    let _ = daemon.shutdown();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn merge_ports_preserves_audio_and_video_access_controls() {
        let air = Receiver::parse(
            "TV",
            "192.168.0.2:7000".parse().unwrap(),
            false,
            |k| match k {
                "features" => Some("0x81,0x10000".into()),
                "deviceid" => Some("aa:bb:cc:dd:ee:ff".into()),
                _ => None,
            },
        )
        .unwrap();
        let speaker = Receiver::parse(
            "AABBCCDDEEFF@TV",
            "192.168.0.2:5000".parse().unwrap(),
            true,
            |k| (k == "acl").then(|| "1".into()),
        )
        .unwrap();
        for pair in [[air.clone(), speaker.clone()], [speaker, air]] {
            let receivers = combine(pair);
            assert_eq!(receivers.len(), 1);
            let r = &receivers[0];
            assert_eq!(r.mac, "AABBCCDDEEFF");
            assert_eq!(r.addr.port(), 7000);
            assert!(r.supports_video() && r.features.contains(Features::AUDIO) && r.restricted);
        }
    }
    #[test]
    fn rejects_invalid_endpoints_and_ignores_audio_only_for_video() {
        for addr in [
            "127.0.0.1:7000",
            "224.0.0.251:5353",
            "192.168.1.2:0",
            "203.0.113.5:7000",
        ] {
            assert!(Receiver::parse("TV", addr.parse().unwrap(), false, |_| None).is_none());
        }
        let r = Receiver::parse("Solo", "10.0.1.9:7000".parse().unwrap(), false, |k| {
            (k == "features").then(|| "0x200".into())
        })
        .unwrap();
        assert!(!r.supports_video());
    }
}

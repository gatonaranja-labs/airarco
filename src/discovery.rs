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
    pub group: Option<crate::multiroom::Group>,
    pub features: Features,
    pub raop: bool,
    // Keep the RAOP endpoint separate. Dual-service receivers often expose
    // audio on 5000 and the AirPlay video/control service on 7000.
    pub(crate) classic: Option<SocketAddr>,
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
        let normalize = |id: &str| {
            let mac = id.trim().replace([':', '-'], "").to_ascii_uppercase();
            (mac.len() == 12
                && mac != "000000000000"
                && mac != "FFFFFFFFFFFF"
                && mac.bytes().all(|ch| ch.is_ascii_hexdigit()))
            .then_some(mac)
        };
        let (prefix, name) = if raop {
            name.split_once('@')
                .and_then(|(id, name)| normalize(id).map(|mac| (Some(mac), name)))
                .unwrap_or((None, name))
        } else {
            (None, name)
        };
        if name.trim().is_empty() || name.chars().any(char::is_control) {
            return None;
        }
        let mac = prefix
            .or_else(|| txt("deviceid").and_then(|v| normalize(&v)))
            .unwrap_or_default();
        let bits = |key: &str| txt(key).as_deref().and_then(Features::parse_txt);
        let features = bits("features")
            .or_else(|| bits("ft"))
            .unwrap_or(Features::EMPTY);
        let flags = bits("flags")
            .or_else(|| bits("sf"))
            .map_or(0, Features::bits);
        let yes = |key: &str| txt(key).is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true"));
        let password = flags & 0x80 != 0 || yes("pw");
        let pin = flags & (0x08 | 0x200) != 0 || yes("pin");
        // A legacy device may omit a field. When it does declare its
        // transport, require a mode our classic sender actually supports.
        let allows = |key: &str, value: &str| {
            txt(key).is_none_or(|items| {
                items
                    .split(',')
                    .any(|item| item.trim().eq_ignore_ascii_case(value))
            })
        };
        let classic = (raop
            && allows("cn", "1")
            && allows("et", "0")
            && allows("tp", "udp")
            && allows("sr", "44100")
            && allows("ss", "16")
            && allows("ch", "2"))
        .then_some(addr);
        Some(Self {
            name: name.to_owned(),
            model: txt("model").or_else(|| txt("am")).unwrap_or_default(),
            addr,
            mac,
            group: crate::multiroom::Group::parse(&txt),
            features,
            raop,
            classic,
            password,
            pin,
            restricted: yes("acl"),
        })
    }
    pub fn has_modern_pairing(&self) -> bool {
        self.features.intersects(
            Features::CORE_UTILS_PAIRING_AND_ENCRYPTION | Features::HK_PAIRING_AND_ACCESS_CONTROL,
        )
    }

    #[cfg(any(windows, test))]
    pub fn audio_endpoint(&self) -> Option<(SocketAddr, bool)> {
        if self.restricted || (!self.raop && !self.features.contains(Features::AUDIO)) {
            return None;
        }
        // Choose once from the advertisement. Never retry a failed
        // authenticated connection over an unencrypted transport.
        if self.has_modern_pairing()
            || self
                .features
                .intersects(Features::BUFFERED_AUDIO | Features::PTP)
        {
            return Some((self.addr, true));
        }
        if !self.pin
            && !self.password
            && let Some(addr) = self.classic
        {
            return Some((addr, false));
        }
        (!self.raop).then_some((self.addr, true))
    }

    pub fn supports_video(&self) -> bool {
        !self.raop
            && (self.features.contains(Features::VIDEO_V1)
                || self.features.contains(Features::SCREEN))
    }
}

pub fn combine(records: impl IntoIterator<Item = Receiver>) -> Vec<Receiver> {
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
            if old.group.is_none() {
                old.group = r.group;
            }
            old.classic = old.classic.or(r.classic);
            if r.raop {
                // Never infer screen support from a speaker-only service.
                old.features |= Features::AUDIO
                    | (r.features
                        & (Features::CORE_UTILS_PAIRING_AND_ENCRYPTION
                            | Features::HK_PAIRING_AND_ACCESS_CONTROL
                            | Features::PTP
                            | Features::BUFFERED_AUDIO));
            } else {
                old.features |= r.features;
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

    #[test]
    fn separates_classic_audio_from_video_and_prefers_verified_sessions() {
        let endpoint = "192.168.0.9:7000".parse().unwrap();
        let audio = "192.168.0.9:5000".parse().unwrap();
        let speaker = Receiver::parse("AABBCCDDEEFF@Office", audio, true, |key| match key {
            "cn" => Some("0,1".into()),
            "tp" => Some("UDP,TCP".into()),
            "et" => Some("0,1".into()),
            _ => None,
        })
        .unwrap();
        for (bits, expected) in [("0x1", (audio, false)), ("0x281,0x10000", (endpoint, true))] {
            let tv = Receiver::parse("Office", endpoint, false, |k| {
                (k == "features").then(|| bits.into())
            })
            .unwrap();
            for pair in [[tv.clone(), speaker.clone()], [speaker.clone(), tv]] {
                let found = combine(pair);
                assert_eq!(found.len(), 1);
                assert!(found[0].supports_video());
                assert_eq!(found[0].addr, endpoint);
                assert_eq!(found[0].audio_endpoint(), Some(expected));
            }
        }
    }

    #[test]
    fn respects_legacy_receiver_requirements_and_preserves_room_names() {
        for (key, value) in [
            ("tp", "TCP"),
            ("cn", "0,2"),
            ("et", "1,4"),
            ("pin", "true"),
            ("pw", "1"),
            ("sr", "48000"),
            ("acl", "1"),
        ] {
            let r = Receiver::parse("Office@Home", "10.2.0.1:5000".parse().unwrap(), true, |k| {
                (k == key).then(|| value.into())
            })
            .unwrap();
            assert_eq!(r.name, "Office@Home");
            assert_eq!(r.audio_endpoint(), None);
        }
        let receivers = combine(["001122334455", "112233445566"].map(|mac| {
            Receiver::parse("Office", "10.2.0.1:7000".parse().unwrap(), false, |k| {
                (k == "deviceid").then(|| mac.into())
            })
            .unwrap()
        }));
        assert_eq!(receivers.len(), 2);
    }
}

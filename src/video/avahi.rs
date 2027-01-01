use crate::discovery::Receiver;
use std::net::{Ipv4Addr, SocketAddrV4};

fn decoded(s: &str) -> Option<String> {
    let mut out = Vec::new();
    let mut bytes = s.bytes();
    while let Some(b) = bytes.next() {
        if b == b'\\' {
            let digits = [bytes.next()?, bytes.next()?, bytes.next()?];
            out.push(std::str::from_utf8(&digits).ok()?.parse().ok()?);
        } else {
            out.push(b);
        }
    }
    String::from_utf8(out)
        .ok()
        .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

pub(super) fn parse(line: &str) -> Option<Receiver> {
    let f: Vec<_> = line.splitn(10, ';').collect();
    if f.len() != 10 || f[0] != "=" || f[4] != "_airplay._tcp" {
        return None;
    }
    let txt = |key: &str| {
        f[9].split('"')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    };
    let addr: Ipv4Addr = f[7].parse().ok()?;
    let record = Receiver::parse(
        &decoded(f[3])?,
        SocketAddrV4::new(addr, f[8].parse().ok()?).into(),
        false,
        |k| txt(k).and_then(decoded),
    )?;
    (record.supports_video() || record.group.is_some()).then_some(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_audio_and_decodes_names_and_endpoints() {
        let record = r#"=;en0;IPv6;Sala\032TV;_airplay._tcp;local;receiver.local;192.168.1.2;7100;"features=0x7F8AD0,0x38BCB46" "flags=0x08" "model=Roku""#;
        let d = parse(record).unwrap();
        assert_eq!(d.name, "Sala TV");
        assert_eq!(d.model, "Roku");
        assert_eq!(d.addr.to_string(), "192.168.1.2:7100");
        assert!(d.pin);
        for bad in [
            record.replace("0x7F8AD0", "0x10"),
            record.replace("_airplay", "_raop"),
            record.replace("192.168.1.2", "127.0.0.1"),
        ] {
            assert!(parse(&bad).is_none());
        }
    }
}

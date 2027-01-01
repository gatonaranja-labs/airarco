use super::Display;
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

pub(super) fn parse(line: &str) -> Option<Display> {
    let f: Vec<_> = line.splitn(10, ';').collect();
    if f.len() != 10 || f[0] != "=" || f[4] != "_airplay._tcp" {
        return None;
    }
    let txt = |key: &str| {
        f[9].split('"')
            .filter_map(|p| p.split_once('='))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v)
    };
    let number = |s: &str| {
        let lo = s.split(',').next()?;
        if let Some(hex) = lo.strip_prefix("0x").or_else(|| lo.strip_prefix("0X")) {
            u32::from_str_radix(hex, 16).ok()
        } else {
            lo.parse::<u32>().ok()
        }
    };
    if number(txt("features")?)? & (1 << 7) == 0 {
        return None;
    }
    let flags = txt("flags")
        .or_else(|| txt("sf"))
        .and_then(number)
        .unwrap_or_default();
    // Avahi's transport column can differ from the resolved host address.
    let addr: Ipv4Addr = f[7].parse().ok()?;
    let port = f[8].parse().ok()?;
    if addr.is_multicast() || addr.is_loopback() || addr.is_unspecified() || port == 0 {
        return None;
    }
    Some(Display {
        name: decoded(f[3])?,
        endpoint: SocketAddrV4::new(addr, port).to_string(),
        model: txt("model")
            .and_then(decoded)
            .unwrap_or_else(|| "AirPlay".into()),
        paired: false,
        pin: flags & (0x80 | 0x08 | 0x200) != 0 || txt("pw") == Some("true"),
        restricted: txt("acl") == Some("1"),
    })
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
        assert_eq!(d.endpoint, "192.168.1.2:7100");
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

//! Optional LAN controller. The platform backend owns audio playback.
use crate::device::Device;
use anyhow::{Context, Result, bail, ensure};
use roxmltree::Document;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::{fs, net::Ipv4Addr, path::PathBuf, thread, time::Duration};

const TOPO: &str = "ZoneGroupTopology";
const AV: &str = "AVTransport";
const RENDER: &str = "RenderingControl";

fn soap(ip: Ipv4Addr, service: &str, command: &str, args: &str) -> Result<String> {
    ensure!(ip.is_private(), "Se requiere una IP local para Sonos");
    let ns = format!("urn:schemas-upnp-org:service:{service}:1");
    let (prefix, instance) = if service == TOPO {
        ("", "")
    } else {
        ("MediaRenderer/", "<InstanceID>0</InstanceID>")
    };
    let body = format!(
        r#"<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/"><s:Body><u:{command} xmlns:u="{ns}">{instance}{args}</u:{command}></s:Body></s:Envelope>"#
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_millis(1600)))
        .build()
        .into();
    let res = agent
        .post(format!("http://{ip}:1400/{prefix}{service}/Control"))
        .header("content-type", "text/xml; charset=\"utf-8\"")
        .header("soapaction", format!("\"{ns}#{command}\""))
        .send(body.as_str())
        .with_context(|| format!("Sonos {ip} no respondió a {command}"))?
        .body_mut()
        .with_config()
        .limit(512 * 1024)
        .read_to_string()?;
    Ok(res)
}
fn field(body: &str, name: &str) -> Result<String> {
    let doc = Document::parse(body)?;
    Ok(doc
        .descendants()
        .find(|n| n.has_tag_name(name))
        .and_then(|n| n.text())
        .with_context(|| format!("Falta {name} en la respuesta de Sonos"))?
        .into())
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Room {
    pub id: String,
    pub leader: String,
    pub members: Vec<String>,
}
fn parse_group(xml: &str, mac: &str, ip: Ipv4Addr) -> Result<Room> {
    let doc = Document::parse(xml)?;
    for group in doc.descendants().filter(|n| n.has_tag_name("ZoneGroup")) {
        let mut room = Room::default();
        for m in group
            .children()
            .filter(|n| n.has_tag_name("ZoneGroupMember") && n.attribute("Invisible") != Some("1"))
        {
            let uid = m.attribute("UUID").unwrap_or_default();
            room.members.push(uid.to_string());
            if uid == format!("RINCON_{mac}01400")
                && m.attribute("Location")
                    .unwrap_or_default()
                    .starts_with(&format!("http://{ip}:1400/"))
            {
                room.id = uid.into();
                room.leader = group.attribute("Coordinator").unwrap_or_default().into();
            }
        }
        if !room.id.is_empty() && !room.leader.is_empty() {
            room.members.sort();
            return Ok(room);
        }
    }
    bail!("No se pudo identificar la sala Sonos")
}
fn topology(d: &Device) -> Result<Room> {
    let ip = d.ip.context("IP desconocida")?;
    parse_group(
        &field(&soap(ip, TOPO, "GetZoneGroupState", "")?, "ZoneGroupState")?,
        &d.mac,
        ip,
    )
}
fn probe(d: &mut Device) -> Result<()> {
    let ip = d.ip.context("IP desconocida")?;
    d.room = Some(topology(d)?);
    let read = |method: &str, key: &str| {
        field(&soap(ip, RENDER, method, "<Channel>Master</Channel>")?, key)
    };
    let v = read("GetVolume", "CurrentVolume")?.parse::<u8>()?;
    let m = read("GetMute", "CurrentMute")?;
    d.volume = v.min(100);
    d.muted = m == "1";
    d.hardware = true;
    Ok(())
}
pub fn enrich(devices: &mut [Device]) {
    for chunk in devices.chunks_mut(8) {
        thread::scope(|scope| {
            for d in chunk.iter_mut().filter(|d| !d.mac.is_empty()) {
                scope.spawn(|| {
                    d.room = None;
                    d.hardware = false;
                    let _ = probe(d);
                });
            }
        });
    }
}
pub fn level(d: &Device, mute: bool, value: u8) -> Result<()> {
    let kind = if mute { "Mute" } else { "Volume" };
    soap(
        d.ip.context("Falta la IP")?,
        RENDER,
        &format!("Set{kind}"),
        &format!("<Channel>Master</Channel><Desired{kind}>{value}</Desired{kind}>"),
    )?;
    Ok(())
}
fn change(d: &Device, leader: Option<&str>) -> Result<()> {
    let ip = d.ip.context("Falta la IP")?;
    let id = &d.room.as_ref().context("Sala no disponible")?.id;
    ensure!(topology(d)?.id == *id, "La sala ha cambiado");
    if let Some(uid) = leader {
        ensure!(
            uid.starts_with("RINCON_")
                && uid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "Identificador no válido"
        );
        soap(
            ip,
            AV,
            "SetAVTransportURI",
            &format!("<CurrentURI>x-rincon:{uid}</CurrentURI><CurrentURIMetaData/>"),
        )?;
    } else {
        soap(ip, AV, "BecomeCoordinatorOfStandaloneGroup", "")?;
    }
    for _ in 0..10 {
        thread::sleep(Duration::from_millis(180));
        if topology(d)?.leader == leader.unwrap_or(id) {
            return Ok(());
        }
    }
    bail!("Sonos no confirmó el grupo. Actualiza las salidas.")
}
#[derive(Serialize, Deserialize, Default)]
struct Record {
    leader: String,
    joined: Vec<String>,
}
fn file() -> PathBuf {
    #[cfg(target_os = "linux")]
    let dir = crate::config::xdg("XDG_STATE_HOME", ".local/state").join("airarco");
    #[cfg(windows)]
    let dir = crate::audio::state_dir();
    dir.join("group.json")
}
pub fn managed() -> bool {
    file().exists()
}
fn save(record: &Record) -> Result<()> {
    let path = file();
    if record.joined.is_empty() {
        if path.exists() {
            fs::remove_file(&path)?;
        }
    } else {
        fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec(record)?)?;
        fs::rename(tmp, path)?;
    }
    Ok(())
}
pub fn release(devices: &[Device]) -> Result<()> {
    if !managed() {
        return Ok(());
    }
    let mut record: Record = serde_json::from_slice(&fs::read(file())?)?;
    let rooms: HashMap<_, _> = devices
        .iter()
        .filter_map(|d| d.room.as_ref().map(|r| (&r.id, d)))
        .collect();
    for uid in record.joined.clone() {
        let d = rooms
            .get(&uid)
            .context("Falta una sala. Vuelve a conectarla para separar el grupo.")?;
        let room = topology(d)?;
        if room.leader == record.leader {
            change(d, None)?;
        }
        record.joined.retain(|k| k != &uid);
        save(&record)?;
    }
    Ok(())
}
pub fn validate(group: &[&Device]) -> Result<()> {
    ensure!(!group.is_empty(), "Selecciona una sala.");
    let rooms = group
        .iter()
        .map(|d| d.room.as_ref().context("Sala sin control local"))
        .collect::<Result<Vec<_>>>()?;
    let lead = &rooms[0].id;
    for r in &rooms {
        ensure!(
            (r.leader == *lead || (r.leader == r.id && r.members.len() == 1))
                && r.members
                    .iter()
                    .all(|uid| rooms.iter().any(|s| s.id == *uid)),
            "Hay un grupo Sonos previo. Sepáralo en Sonos antes de cambiar las salas."
        );
    }
    Ok(())
}
pub fn join(group: &[&Device]) -> Result<()> {
    validate(group)?;
    let mut record = Record {
        leader: group[0].room.as_ref().unwrap().id.clone(),
        joined: vec![],
    };
    for d in &group[1..] {
        let r = d.room.as_ref().unwrap();
        if r.leader != record.leader {
            ensure!(topology(d)? == *r, "El grupo ha cambiado en Sonos.");
            record.joined.push(r.id.clone());
            save(&record)?;
            change(d, Some(&record.leader))?;
        }
    }
    Ok(())
}

#[test]
fn ignores_surrounds_and_matches_identity() {
    let data = r#"<ZoneGroups><ZoneGroup Coordinator="RINCON_00000000000101400"><ZoneGroupMember UUID="RINCON_00000000000101400" Location="http://192.168.0.1:1400/xml"/><ZoneGroupMember Invisible="1" UUID="rear"/><ZoneGroupMember UUID="second"/></ZoneGroup></ZoneGroups>"#;
    let ip = "192.168.0.1".parse().unwrap();
    assert_eq!(
        parse_group(data, "000000000001", ip).unwrap().members.len(),
        2
    );
    assert!(parse_group(data, "000000000002", ip).is_err());
}

/// Some models split the group at the AirPlay handshake. Rejoin only idle rooms
/// from our persisted selection, once per new playback session.
pub fn reconcile(devices: &[Device], default: &str) -> Result<()> {
    if !managed() {
        return Ok(());
    }
    let rec: Record = serde_json::from_slice(&fs::read(file())?)?;
    let Some(leader) = devices.iter().find(|d| {
        d.id == default
            && d.running
            && d.room
                .as_ref()
                .is_some_and(|r| r.id == rec.leader && r.leader == rec.leader)
    }) else {
        return Ok(());
    };
    if field(
        &soap(leader.ip.unwrap(), AV, "GetTransportInfo", "")?,
        "CurrentTransportState",
    )? != "PLAYING"
    {
        return Ok(());
    }
    for d in devices {
        if let Some(r) = &d.room
            && rec.joined.contains(&r.id)
            && r.leader == r.id
            && r.members.len() == 1
            && field(
                &soap(d.ip.unwrap(), AV, "GetTransportInfo", "")?,
                "CurrentTransportState",
            )? == "STOPPED"
            && topology(d)? == *r
        {
            change(d, Some(&rec.leader))?;
        }
    }
    Ok(())
}

#[test]
fn only_complete_compatible_groups_can_be_managed() {
    let room = |id: &str, leader: &str, members: &[&str]| Device {
        room: Some(Room {
            id: id.to_owned(),
            leader: leader.to_owned(),
            members: members.iter().map(|s| s.to_string()).collect(),
        }),
        ..Device::default()
    };
    let a = room("A", "A", &["A"]);
    let b = room("B", "B", &["B"]);
    assert!(validate(&[&a, &b]).is_ok());
    let leader = room("A", "A", &["A", "B"]);
    let follower = room("B", "A", &["A", "B"]);
    assert!(validate(&[&leader, &follower]).is_ok());
    assert!(validate(&[&follower, &leader]).is_err());
    assert!(validate(&[&leader]).is_err());
    assert!(validate(&[&a, &Device::default()]).is_err());
    assert!(validate(&[]).is_err());
}

//! One routing policy for all playable AirPlay outputs. DNS-SD groups are
//! selection shortcuts only. A confirmed coordinator is required to omit
//! any stream or change native room membership.
use crate::{device::Device, discovery::Receiver, sonos};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::IpAddr};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Group {
    id: String,
    name: Option<String>,
    leader: bool,
}

impl Group {
    pub fn parse(txt: &impl Fn(&str) -> Option<String>) -> Option<Self> {
        let gid = txt("gid")?;
        let uuid = |s: &str| uuid::Uuid::parse_str(s).ok().filter(|id| !id.is_nil());
        let id = if let Some((first, last)) = gid.split_once("+1+") {
            uuid(last)?;
            uuid(first)?
        } else {
            uuid(&gid)?
        };
        let name = txt("gpn").map(|s| s.trim().to_owned()).filter(|s| {
            !s.is_empty() && s.chars().count() <= 48 && !s.chars().any(char::is_control)
        });
        Some(Self {
            id: id.to_string(),
            name,
            leader: txt("igl").is_some_and(|s| s == "1" || s.eq_ignore_ascii_case("true")),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    group: Group,
    mac: String,
    ip: IpAddr,
}

pub fn hints(records: &[Receiver]) -> Vec<Hint> {
    records
        .iter()
        .filter(|d| !d.restricted)
        .filter_map(|d| {
            Some(Hint {
                group: d.group.clone()?,
                mac: d.mac.clone(),
                ip: d.addr.ip(),
            })
        })
        .collect()
}

pub struct Shortcut {
    pub label: String,
    pub ids: Vec<String>,
}

impl Hint {
    fn matches(&self, device: &Device) -> bool {
        if !self.mac.is_empty() && !device.mac.is_empty() {
            return self
                .mac
                .eq_ignore_ascii_case(&device.mac.replace([':', '-'], ""));
        }
        device.ip.is_some_and(|ip| self.ip == ip)
    }
}

// Neither a matching product name nor a shared IP behind a bridge proves
// membership. Ignore ambiguous matches in either direction.
pub fn shortcuts(devices: &[Device], hints: &[Hint]) -> Vec<Shortcut> {
    let mut groups = BTreeMap::new();
    for d in devices.iter().filter(|d| d.air) {
        let mut candidates = hints.iter().filter(|h| h.matches(d));
        let Some(hint) = candidates.next() else {
            continue;
        };
        if candidates.next().is_some()
            || devices
                .iter()
                .any(|other| other.air && other.id != d.id && hint.matches(other))
        {
            continue;
        }
        groups
            .entry(&hint.group.id)
            .or_insert_with(Vec::new)
            .push((d, &hint.group));
    }
    groups
        .into_values()
        .filter(|members| members.len() >= 2)
        .map(|mut members| {
            members.sort_by_key(|(_, g)| !g.leader);
            let name = members
                .iter()
                .find_map(|(_, g)| g.name.as_deref())
                .unwrap_or(&members[0].0.title);
            let short: String = name.chars().take(23).collect();
            Shortcut {
                label: format!("{} · {} salidas", short, members.len()),
                ids: members.iter().map(|(d, _)| d.id.clone()).collect(),
            }
        })
        .collect()
}

pub struct Plan<'a> {
    pub outputs: Vec<&'a Device>,
    pub join: Option<Vec<&'a Device>>,
}

pub fn plan<'a>(
    mut selected: Vec<&'a Device>,
    prefer_native: bool,
    current: Option<&str>,
) -> Result<Plan<'a>> {
    ensure!(
        !selected.is_empty()
            && selected
                .iter()
                .enumerate()
                .all(|(i, d)| (selected.len() == 1 || d.air)
                    && !selected[..i].iter().any(|other| other.id == d.id)),
        "Elige salidas diferentes y disponibles."
    );
    if selected.len() == 1 {
        return Ok(Plan {
            outputs: selected,
            join: None,
        });
    }
    let mut leaders = Vec::new();
    for (index, d) in selected.iter().enumerate() {
        let Some(r) = &d.room else { continue };
        // Probe results can straddle a topology change. A partial selection
        // must never silently include another room or duplicate its audio.
        ensure!(
            r.members.contains(&r.leader)
                && r.members.contains(&r.id)
                && r.members.iter().all(|id| selected
                    .iter()
                    .filter_map(|s| s.room.as_ref())
                    .filter(|s| s.id == *id && s.leader == r.leader && s.members == r.members)
                    .count()
                    == 1),
            "El grupo cambió o está incompleto. Actualiza y selecciona todas sus salas."
        );
        if r.members.len() > 1 && r.id == r.leader {
            leaders.push(index);
        }
    }
    if prefer_native && leaders.len() <= 1 && selected.iter().all(|d| d.room.is_some()) {
        if let Some(i) = leaders
            .first()
            .copied()
            .or_else(|| selected.iter().position(|d| Some(d.id.as_str()) == current))
        {
            selected.swap(0, i);
        }
        sonos::validate(&selected)?;
        return Ok(Plan {
            outputs: vec![selected[0]],
            join: Some(selected),
        });
    }
    // Mixed brands or multiple existing groups. Send once to each
    // independent receiver and each locally verified group coordinator.
    selected.retain(|d| d.room.as_ref().is_none_or(|r| r.id == r.leader));
    ensure!(
        !selected.is_empty(),
        "No se encontró el coordinador del grupo."
    );
    Ok(Plan {
        outputs: selected,
        join: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonos::Room;
    fn speaker(id: &str) -> Device {
        Device {
            id: id.into(),
            air: true,
            title: "Sala".into(),
            ip: Some(format!("192.168.0.{id}").parse().unwrap()),
            ..Device::default()
        }
    }
    fn room(id: &str, leader: &str, members: &[&str]) -> Device {
        Device {
            room: Some(Room {
                id: id.into(),
                leader: leader.into(),
                members: members.iter().map(|s| s.to_string()).collect(),
            }),
            ..speaker(id)
        }
    }
    fn record(id: &str, group: &str, leader: bool) -> Receiver {
        Receiver::parse(
            "Sala",
            format!("192.168.0.{id}:7000").parse().unwrap(),
            false,
            |key| match key {
                "gid" => Some(group.to_owned()),
                "gpn" if leader => Some("Planta baja".into()),
                "igl" if leader => Some("1".into()),
                _ => None,
            },
        )
        .unwrap()
    }
    const ID: &str = "08001234-4567-4850-9090-123456789abc";
    #[test]
    fn identifies_groups_by_advertisement_and_routable_members_only() {
        let mut records = vec![
            record("1", ID, false),
            record("2", &format!("{}+1+{ID}", ID.to_uppercase()), true),
            record("3", "invalid", false),
            record("4", "00000000-0000-0000-0000-000000000000", true),
        ];
        let devices = [speaker("1"), speaker("2"), speaker("3"), speaker("4")];
        assert_eq!(hints(&records).len(), 2);
        let groups = shortcuts(&devices, &hints(&records));
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].ids, ["2", "1"]);
        assert_eq!(groups[0].label, "Planta baja · 2 salidas");
        assert!(shortcuts(&devices[1..], &hints(&records)).is_empty());
        records[0].restricted = true;
        assert!(shortcuts(&devices, &hints(&records)).is_empty());
    }
    #[test]
    fn ambiguous_bridge_addresses_need_distinct_hardware_ids() {
        let mut records = [record("1", ID, false), record("1", ID, true)];
        let mut devices = [speaker("1"), speaker("2")];
        devices[1].ip = devices[0].ip;
        assert!(shortcuts(&devices, &hints(&records)).is_empty());
        for i in 0..2 {
            let id = format!("11223344556{i}");
            devices[i].mac = id.clone();
            records[i].mac = id;
        }
        assert_eq!(shortcuts(&devices, &hints(&records)).len(), 1);
    }
    #[test]
    fn tray_targets_exclude_local_outputs_and_do_not_duplicate_the_whole_group() {
        use crate::video::{Choice, View};
        let view = View {
            groups: hints(&[record("1", ID, true), record("2", ID, false)]),
            ..View::default()
        };
        let mut devices = vec![speaker("1"), speaker("2"), Device::default()];
        let targets = |devices: &[Device]| {
            view.menu(devices)
                .into_iter()
                .flat_map(|m| m.actions)
                .filter_map(|(_, a)| match a {
                    Choice::Group(ids) => Some(ids),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(targets(&devices), [["1", "2"]]);
        devices.push(speaker("3"));
        assert_eq!(targets(&devices), [vec!["1", "2"], vec!["1", "2", "3"]]);
    }
    #[test]
    fn no_model_or_vendor_required_for_multiroom() {
        let a = speaker("1");
        let b = speaker("2");
        let c = room("3", "3", &["3"]);
        let p = plan(vec![&a, &b, &c], true, None).unwrap();
        assert_eq!(p.outputs, [&a, &b, &c]);
        assert!(p.join.is_none());
        assert!(plan(vec![&a, &a], true, None).is_err());
        assert!(plan(vec![&a, &Device::default()], false, None).is_err());
    }
    #[test]
    fn preserves_verified_coordinators_with_other_brands() {
        let a = room("1", "1", &["1", "2"]);
        let b = room("2", "1", &["1", "2"]);
        let c = speaker("3");
        for native in [true, false] {
            let p = plan(vec![&b, &c, &a], native, None).unwrap();
            assert_eq!(p.outputs, [&c, &a]);
            assert!(p.join.is_none());
            assert!(plan(vec![&b, &c], native, None).is_err());
            assert!(plan(vec![&a, &room("2", "2", &["2"])], native, None).is_err());
        }
        let d = room("4", "4", &["4", "5"]);
        let e = room("5", "4", &["4", "5"]);
        let p = plan(vec![&a, &b, &d, &e], true, None).unwrap();
        assert_eq!(p.outputs, [&a, &d]);
        assert!(p.join.is_none());
    }
    #[test]
    fn native_is_an_optional_optimization() {
        let a = room("1", "1", &["1"]);
        let b = room("2", "2", &["2"]);
        let p = plan(vec![&a, &b], true, Some("2")).unwrap();
        assert_eq!(p.outputs, [&b]);
        assert_eq!(p.join.unwrap(), [&b, &a]);
        let p = plan(vec![&a, &b], false, Some("2")).unwrap();
        assert_eq!(p.outputs, [&a, &b]);
        assert!(p.join.is_none());
    }
}

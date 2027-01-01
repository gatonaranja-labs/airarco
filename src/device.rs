//! Output model shared by the OS backends and the Sonos controller.
use crate::sonos::Room;
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Debug)]
pub struct Device {
    pub id: String,
    pub title: String,
    pub air: bool,
    #[serde(default)]
    pub needs_pairing: bool,
    pub active: bool,
    pub running: bool,
    pub volume: u8,
    pub muted: bool,
    pub ip: Option<Ipv4Addr>,
    pub model: String,
    pub mac: String,
    pub room: Option<Room>,
    pub hardware: bool,
    #[serde(default)]
    pub server_volume: bool,
}

// A hardware volume change may be slower than a pointer. Collapse only
// adjacent updates for the same destination, preserving mute and route order.
pub fn latest_level<T>(
    mut first: T,
    rx: &std::sync::mpsc::Receiver<T>,
    deferred: &mut Option<T>,
    key: impl Fn(&T) -> Option<&str>,
) -> T {
    while let Some(id) = key(&first) {
        let Ok(next) = rx.try_recv() else { break };
        if key(&next) != Some(id) {
            *deferred = Some(next);
            break;
        }
        first = next;
    }
    first
}

#[test]
fn quick_drags_preserve_last_level_and_command_order() {
    let (tx, rx) = std::sync::mpsc::channel();
    for item in [("a", 2), ("a", 3), ("b", 4), ("mute", 0), ("b", 5)] {
        tx.send(item).unwrap();
    }
    let mut pending = None;
    let mut output = vec![];
    while let Some(first) = pending.take().or_else(|| rx.try_recv().ok()) {
        output.push(latest_level(first, &rx, &mut pending, |v| {
            (v.0 != "mute").then_some(v.0)
        }));
    }
    assert_eq!(output, [("a", 3), ("b", 4), ("mute", 0), ("b", 5)]);
}

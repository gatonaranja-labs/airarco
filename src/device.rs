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
}

//! Wi-Fi Direct (P2P) through NetworkManager's D-Bus API: find Miracast
//! receivers and connect to them.
//!
//! Works with NetworkManager on the wpa_supplicant backend (iwd has no P2P in
//! NetworkManager yet).

use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::time::Duration;

use zbus::{ObjectPath, OwnedObjectPath, OwnedVariant, Variant};

use crate::Error;

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const P2P_DEVICE: &str = "org.freedesktop.NetworkManager.Device.WifiP2P";
const PEER: &str = "org.freedesktop.NetworkManager.WifiP2PPeer";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const IP4: &str = "org.freedesktop.NetworkManager.IP4Config";
/// NMDeviceType for Wi-Fi P2P devices.
const NM_DEVICE_TYPE_WIFI_P2P: u32 = 30;

/// Wi-Fi Display information element that says "a source, RTSP on port
/// 7236, up to 200 Mbit/s, session available". Sinks look for it.
pub const SOURCE_WFD_IES: [u8; 9] = [0x00, 0x00, 0x06, 0x00, 0x10, 0x1c, 0x44, 0x00, 0xc8];

/// The Wi-Fi Display role a device advertises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WfdRole {
    Source,
    PrimarySink,
    SecondarySink,
    DualRole,
}

/// Parsed Wi-Fi Display "device information" subelement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WfdInfo {
    pub role: WfdRole,
    /// The device will take a new session now.
    pub available: bool,
    /// RTSP control port.
    pub port: u16,
    /// Maximum throughput in Mbit/s.
    pub max_mbps: u16,
}

impl WfdInfo {
    /// True for devices that can show a cast.
    pub fn is_sink(&self) -> bool {
        matches!(
            self.role,
            WfdRole::PrimarySink | WfdRole::SecondarySink | WfdRole::DualRole
        )
    }
}

/// Parses Wi-Fi Display IEs (subelements: id, 16-bit length, data) and returns
/// the device information subelement, if present.
pub fn parse_wfd_ies(ies: &[u8]) -> Option<WfdInfo> {
    let mut rest = ies;
    while rest.len() >= 3 {
        let id = rest[0];
        let len = u16::from_be_bytes([rest[1], rest[2]]) as usize;
        let data = rest.get(3..3 + len)?;
        if id == 0 && len >= 6 {
            let info = u16::from_be_bytes([data[0], data[1]]);
            return Some(WfdInfo {
                role: match info & 0b11 {
                    0 => WfdRole::Source,
                    1 => WfdRole::PrimarySink,
                    2 => WfdRole::SecondarySink,
                    _ => WfdRole::DualRole,
                },
                available: (info >> 4) & 0b11 == 1,
                port: u16::from_be_bytes([data[2], data[3]]),
                max_mbps: u16::from_be_bytes([data[4], data[5]]),
            });
        }
        rest = &rest[3 + len..];
    }
    None
}

/// A Wi-Fi Direct device seen nearby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub path: OwnedObjectPath,
    pub name: String,
    pub manufacturer: String,
    pub hw_address: String,
    /// Signal strength, 0 to 100.
    pub strength: u8,
    pub wfd: Option<WfdInfo>,
}

impl Peer {
    /// True when the peer is a Miracast receiver.
    pub fn is_miracast_sink(&self) -> bool {
        self.wfd.is_some_and(|w| w.is_sink())
    }

    /// True when `query` names this peer: its MAC address, or a case-blind
    /// part of its name.
    pub fn matches(&self, query: &str) -> bool {
        self.hw_address.eq_ignore_ascii_case(query)
            || self.name.to_lowercase().contains(&query.to_lowercase())
    }
}

/// NetworkManager's Wi-Fi P2P device.
pub struct P2pDevice {
    conn: zbus::Connection,
    path: OwnedObjectPath,
}

async fn proxy<'a>(
    conn: &zbus::Connection,
    path: impl TryInto<ObjectPath<'a>, Error = zbus::Error>,
    iface: &'a str,
) -> Result<zbus::Proxy<'a>, Error> {
    Ok(zbus::Proxy::new(conn, NM, path, iface).await?)
}

impl P2pDevice {
    /// Finds the first Wi-Fi P2P device. None when Wi-Fi is off, the card has
    /// no P2P, or NetworkManager uses iwd.
    pub async fn find() -> Result<Option<Self>, Error> {
        let conn = zbus::Connection::system().await?;
        let nm = proxy(&conn, NM_PATH, NM).await?;
        let devices: Vec<OwnedObjectPath> = nm.call("GetDevices", &()).await?;
        for path in devices {
            let dev = proxy(&conn, path.as_str(), DEVICE).await?;
            if dev.get_property::<u32>("DeviceType").await? == NM_DEVICE_TYPE_WIFI_P2P {
                return Ok(Some(P2pDevice { conn, path }));
            }
        }
        Ok(None)
    }

    /// Scans for `secs` seconds and returns what was found.
    pub async fn scan(&self, secs: u32) -> Result<Vec<Peer>, Error> {
        let dev = proxy(&self.conn, self.path.as_str(), P2P_DEVICE).await?;
        let mut opts: HashMap<&str, Variant> = HashMap::new();
        opts.insert("timeout", Variant::I32(secs.clamp(1, 600) as i32));
        let _: () = dev.call("StartFind", &(opts,)).await?;
        tokio::time::sleep(Duration::from_secs(secs as u64)).await;
        self.peers().await
    }

    /// Peers NetworkManager currently knows about.
    pub async fn peers(&self) -> Result<Vec<Peer>, Error> {
        let dev = proxy(&self.conn, self.path.as_str(), P2P_DEVICE).await?;
        let paths: Vec<OwnedObjectPath> = dev.get_property("Peers").await?;
        let mut peers = Vec::new();
        for path in paths {
            let p = proxy(&self.conn, path.as_str(), PEER).await?;
            let ies: Vec<u8> = p.get_property("WfdIEs").await.unwrap_or_default();
            peers.push(Peer {
                name: p.get_property("Name").await.unwrap_or_default(),
                manufacturer: p.get_property("Manufacturer").await.unwrap_or_default(),
                hw_address: p.get_property("HwAddress").await.unwrap_or_default(),
                strength: p.get_property("Strength").await.unwrap_or_default(),
                wfd: parse_wfd_ies(&ies),
                path,
            });
        }
        peers.sort_by_key(|p| std::cmp::Reverse(p.strength));
        Ok(peers)
    }

    /// Connects to `peer` and waits until the link is up and has an IPv4
    /// address. The connection is volatile: NetworkManager forgets it when it
    /// goes down, and drops it if this process exits.
    pub async fn connect(&self, peer: &Peer) -> Result<P2pLink, Error> {
        let nm = proxy(&self.conn, NM_PATH, NM).await?;
        let user = std::env::var("USER").unwrap_or_default();
        let settings = connection_settings(&peer.hw_address, &peer.name, &user);
        let mut opts: HashMap<&str, Variant> = HashMap::new();
        opts.insert("persist", Variant::from("volatile"));
        opts.insert("bind-activation", Variant::from("dbus-client"));
        let (_conn_path, active, _): (
            OwnedObjectPath,
            OwnedObjectPath,
            HashMap<String, OwnedVariant>,
        ) = nm
            .call(
                "AddAndActivateConnection2",
                &(settings, &self.path, &peer.path, opts),
            )
            .await?;

        let ac = proxy(&self.conn, active.as_str(), ACTIVE).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        loop {
            // NMActiveConnectionState: 1 activating, 2 activated, 3/4 going down.
            match ac.get_property::<u32>("State").await {
                Ok(2) => break,
                Ok(3 | 4) | Err(_) => {
                    return Err(Error::P2p(
                        "the receiver refused or dropped the Wi-Fi Direct connection".into(),
                    ));
                }
                _ => {}
            }
            if tokio::time::Instant::now() > deadline {
                let link = P2pLink {
                    conn: self.conn.clone(),
                    active,
                    interface: String::new(),
                    address: Ipv4Addr::UNSPECIFIED,
                };
                link.disconnect().await.ok();
                return Err(Error::P2p(
                    "no Wi-Fi Direct connection after 60 s (accept the prompt on the TV)".into(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }

        let ip4: OwnedObjectPath = ac.get_property("Ip4Config").await?;
        let ip4 = proxy(&self.conn, ip4.as_str(), IP4).await?;
        let data: Vec<HashMap<String, OwnedVariant>> = ip4.get_property("AddressData").await?;
        let address = data
            .iter()
            .filter_map(|a| a.get("address"))
            .filter_map(|v| String::try_from(v.clone()).ok())
            .find_map(|s| s.parse().ok())
            .ok_or_else(|| Error::P2p("the Wi-Fi Direct link has no IPv4 address".into()))?;
        let devices: Vec<OwnedObjectPath> = ac.get_property("Devices").await?;
        let mut interface = String::new();
        if let Some(d) = devices.first() {
            let d = proxy(&self.conn, d.as_str(), DEVICE).await?;
            interface = d.get_property("IpInterface").await.unwrap_or_default();
        }
        Ok(P2pLink {
            conn: self.conn.clone(),
            active,
            interface,
            address,
        })
    }
}

/// NetworkManager settings for a volatile P2P connection to `mac`.
fn connection_settings<'a>(
    mac: &'a str,
    name: &str,
    user: &str,
) -> HashMap<&'static str, HashMap<&'static str, Variant<'a>>> {
    let mut connection = HashMap::new();
    connection.insert("type", Variant::from("wifi-p2p"));
    connection.insert("id", Variant::from(format!("Quantis: {name}")));
    connection.insert("autoconnect", Variant::Bool(false));
    if !user.is_empty() {
        // A connection owned by this user needs no admin rights.
        connection.insert("permissions", Variant::from(vec![format!("user:{user}:")]));
    }
    let mut p2p = HashMap::new();
    p2p.insert("peer", Variant::from(mac));
    p2p.insert("wfd-ies", Variant::from(SOURCE_WFD_IES.to_vec()));
    let mut ipv4 = HashMap::new();
    ipv4.insert("method", Variant::from("auto"));
    // Never route other traffic over the TV link.
    ipv4.insert("never-default", Variant::Bool(true));
    let mut ipv6 = HashMap::new();
    ipv6.insert("method", Variant::from("disabled"));
    HashMap::from([
        ("connection", connection),
        ("wifi-p2p", p2p),
        ("ipv4", ipv4),
        ("ipv6", ipv6),
    ])
}

/// An active Wi-Fi Direct link to a receiver.
pub struct P2pLink {
    conn: zbus::Connection,
    active: OwnedObjectPath,
    /// Network interface of the link, e.g. `p2p-wlp5s0-0`.
    pub interface: String,
    /// This machine's address on the link.
    pub address: Ipv4Addr,
}

impl P2pLink {
    /// Takes the link down.
    pub async fn disconnect(&self) -> Result<(), Error> {
        let nm = proxy(&self.conn, NM_PATH, NM).await?;
        let _: () = nm.call("DeactivateConnection", &(&self.active,)).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_samsung_q70a_ies() {
        // Seen from a Samsung Q70AA on 2026-12-11.
        let info = parse_wfd_ies(&[0, 0, 6, 1, 17, 28, 68, 0, 54]).unwrap();
        assert_eq!(info.role, WfdRole::PrimarySink);
        assert!(info.available);
        assert_eq!(info.port, 7236);
        assert_eq!(info.max_mbps, 54);
        assert!(info.is_sink());
    }

    #[test]
    fn our_ies_say_source() {
        let info = parse_wfd_ies(&SOURCE_WFD_IES).unwrap();
        assert_eq!(info.role, WfdRole::Source);
        assert!(info.available);
        assert_eq!(info.port, 7236);
    }

    #[test]
    fn empty_or_short_ies_are_none() {
        assert_eq!(parse_wfd_ies(&[]), None);
        assert_eq!(parse_wfd_ies(&[0]), None);
        assert_eq!(parse_wfd_ies(&[0, 0, 6, 1, 17]), None);
    }

    #[test]
    fn skips_other_subelements() {
        let ies = [7, 0, 2, 0xaa, 0xbb, 0, 0, 6, 0, 0x11, 0x1c, 0x44, 0, 10];
        let info = parse_wfd_ies(&ies).unwrap();
        assert_eq!(info.role, WfdRole::PrimarySink);
        assert_eq!(info.max_mbps, 10);
    }

    #[test]
    fn peer_matching() {
        let p = Peer {
            path: OwnedObjectPath::try_from("/x").unwrap(),
            name: "Samsung Q70AA 65 TV".into(),
            manufacturer: String::new(),
            hw_address: "72:09:71:97:C0:CA".into(),
            strength: 50,
            wfd: None,
        };
        assert!(p.matches("q70"));
        assert!(p.matches("72:09:71:97:c0:ca"));
        assert!(!p.matches("hp"));
    }

    #[test]
    fn settings_mark_the_connection_private_and_routeless() {
        let s = connection_settings("72:09:71:97:C0:CA", "TV", "james");
        assert_eq!(s["connection"]["type"], Variant::from("wifi-p2p"));
        assert_eq!(s["ipv4"]["never-default"], Variant::Bool(true));
        assert_eq!(s["wifi-p2p"]["peer"], Variant::from("72:09:71:97:C0:CA"));
        assert!(s["connection"].contains_key("permissions"));
    }
}

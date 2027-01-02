use std::io;
use std::net::Ipv4Addr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceAddress {
    pub name: String,
    pub address: Ipv4Addr,
    pub netmask: Ipv4Addr,
    pub ethernet: bool,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LanInterface {
    pub name: String,
    pub address: Ipv4Addr,
    pub prefix: u8,
}

impl LanInterface {
    pub fn reaches(&self, peer: Ipv4Addr) -> bool {
        network(peer, self.prefix) == network(self.address, self.prefix)
    }
}

pub fn interfaces() -> io::Result<Vec<LanInterface>> {
    Ok(eligible(crate::os::interface_addresses()?))
}

pub fn eligible(addresses: Vec<InterfaceAddress>) -> Vec<LanInterface> {
    addresses.into_iter().filter_map(lan_interface).collect()
}

fn lan_interface(candidate: InterfaceAddress) -> Option<LanInterface> {
    let physical = candidate.ethernet
        && candidate
            .name
            .strip_prefix("en")
            .is_some_and(|unit| !unit.is_empty() && unit.bytes().all(|byte| byte.is_ascii_digit()));
    let mask = candidate.netmask.to_bits();
    let prefix = mask.leading_ones();
    let contiguous = mask.count_ones() == prefix;
    let private = private_block(candidate.address)
        .is_some_and(|block| (block..=SMALLEST_SHARED_SUBNET).contains(&prefix));
    (candidate.active && physical && contiguous && private).then_some(LanInterface {
        name: candidate.name,
        address: candidate.address,
        prefix: prefix as u8,
    })
}

const SMALLEST_SHARED_SUBNET: u32 = 30;

fn private_block(address: Ipv4Addr) -> Option<u32> {
    match address.octets() {
        [10, ..] => Some(8),
        [172, second, ..] if (16..32).contains(&second) => Some(12),
        [192, 168, ..] => Some(16),
        _ => None,
    }
}

fn network(address: Ipv4Addr, prefix: u8) -> u32 {
    let host_bits = 32 - u32::from(prefix.min(32));
    address.to_bits().checked_shr(host_bits).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(name: &str, address: [u8; 4], netmask: [u8; 4]) -> InterfaceAddress {
        InterfaceAddress {
            name: name.to_owned(),
            address: address.into(),
            netmask: netmask.into(),
            ethernet: true,
            active: true,
        }
    }

    #[test]
    fn only_private_subnets_of_active_ethernet_and_wifi_interfaces_are_eligible() {
        let home = candidate("en0", [192, 168, 1, 20], [255, 255, 255, 0]);
        let accepted = [
            (home.clone(), 24),
            (candidate("en7", [10, 1, 2, 3], [255, 0, 0, 0]), 8),
            (
                candidate("en12", [172, 20, 10, 2], [255, 255, 255, 240]),
                28,
            ),
            (candidate("en1", [172, 31, 0, 9], [255, 240, 0, 0]), 12),
        ];
        for (address, prefix) in accepted {
            assert_eq!(
                eligible(vec![address.clone()]),
                [LanInterface {
                    name: address.name.clone(),
                    address: address.address,
                    prefix,
                }],
                "{address:?}"
            );
        }
        let refused = [
            candidate("utun4", [10, 1, 2, 3], [255, 0, 0, 0]),
            candidate("utun5", [100, 101, 102, 103], [255, 255, 255, 255]),
            candidate("bridge100", [192, 168, 64, 1], [255, 255, 255, 0]),
            candidate("awdl0", [192, 168, 1, 20], [255, 255, 255, 0]),
            candidate("en", [192, 168, 1, 20], [255, 255, 255, 0]),
            candidate("en0x", [192, 168, 1, 20], [255, 255, 255, 0]),
            candidate("lo0", [127, 0, 0, 1], [255, 0, 0, 0]),
            candidate("en0", [127, 0, 0, 1], [255, 0, 0, 0]),
            candidate("en0", [203, 0, 113, 7], [255, 255, 255, 0]),
            candidate("en0", [100, 64, 0, 7], [255, 255, 255, 0]),
            candidate("en0", [169, 254, 3, 7], [255, 255, 0, 0]),
            candidate("en0", [172, 32, 0, 7], [255, 255, 255, 0]),
            candidate("en0", [0, 0, 0, 0], [255, 255, 255, 0]),
            candidate("en0", [192, 168, 1, 20], [0, 0, 0, 0]),
            candidate("en0", [192, 168, 1, 20], [255, 0, 0, 0]),
            candidate("en0", [172, 16, 1, 20], [255, 0, 0, 0]),
            candidate("en0", [192, 168, 1, 20], [255, 0, 255, 0]),
            candidate("en0", [192, 168, 1, 20], [255, 255, 255, 255]),
            InterfaceAddress {
                active: false,
                ..home.clone()
            },
            InterfaceAddress {
                ethernet: false,
                ..home
            },
        ];
        for address in refused {
            assert_eq!(eligible(vec![address.clone()]), [], "{address:?}");
        }
    }

    #[test]
    fn an_interface_reaches_only_its_own_subnet() {
        let hotspot = LanInterface {
            name: "en0".into(),
            address: Ipv4Addr::new(172, 20, 10, 2),
            prefix: 28,
        };
        for (peer, reached) in [
            ([172, 20, 10, 1], true),
            ([172, 20, 10, 14], true),
            ([172, 20, 10, 16], false),
            ([172, 20, 11, 2], false),
            ([127, 0, 0, 1], false),
            ([203, 0, 113, 7], false),
        ] {
            assert_eq!(hotspot.reaches(peer.into()), reached, "{peer:?}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_system_list_is_read_with_its_netmasks_and_never_offers_loopback() {
        let addresses = crate::os::interface_addresses().unwrap();
        let loopback = addresses
            .iter()
            .find(|address| address.address == Ipv4Addr::LOCALHOST)
            .expect("lo0 has 127.0.0.1");
        assert_eq!(
            (loopback.name.as_str(), loopback.netmask, loopback.ethernet),
            ("lo0", Ipv4Addr::new(255, 0, 0, 0), false)
        );
        assert!(!loopback.active);
        assert!(
            eligible(addresses)
                .iter()
                .all(|interface| interface.name.starts_with("en"))
        );
    }
}

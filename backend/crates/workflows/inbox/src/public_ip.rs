use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => public_v4(ip),
        IpAddr::V6(ip) => public_v6(ip),
    }
}

fn public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, d] = ip.octets();
    if a == 192 && b == 0 && c == 0 && (d == 9 || d == 10) {
        return true;
    }
    !(a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 0 && (c == 0 || c == 2))
        || (a == 192 && b == 88 && c == 99 && d == 2)
        || (a == 192 && b == 168)
        || (a == 198 && (b == 18 || b == 19))
        || (a == 198 && b == 51 && c == 100)
        || (a == 203 && b == 0 && c == 113)
        || a >= 224)
}

type Block = (Ipv6Addr, u32);

const REACHABLE_V6: [Block; 8] = [
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x2001, 1, 0, 0, 0, 0, 0, 1), 128),
    (Ipv6Addr::new(0x2001, 1, 0, 0, 0, 0, 0, 2), 128),
    (Ipv6Addr::new(0x2001, 1, 0, 0, 0, 0, 0, 3), 128),
    (Ipv6Addr::new(0x2001, 3, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x2001, 4, 0x112, 0, 0, 0, 0, 0), 48),
    (Ipv6Addr::new(0x2001, 0x20, 0, 0, 0, 0, 0, 0), 28),
    (Ipv6Addr::new(0x2001, 0x30, 0, 0, 0, 0, 0, 0), 28),
];

const REFUSED_V6: [Block; 11] = [
    (Ipv6Addr::new(0xff00, 0, 0, 0, 0, 0, 0, 0), 8),
    (Ipv6Addr::new(0xfc00, 0, 0, 0, 0, 0, 0, 0), 7),
    (Ipv6Addr::new(0xfe80, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0xfec0, 0, 0, 0, 0, 0, 0, 0), 10),
    (Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 0), 32),
    (Ipv6Addr::new(0x64, 0xff9b, 1, 0, 0, 0, 0, 0), 48),
    (Ipv6Addr::new(0x100, 0, 0, 0, 0, 0, 0, 0), 64),
    (Ipv6Addr::new(0x100, 0, 0, 1, 0, 0, 0, 0), 64),
    (Ipv6Addr::new(0x2001, 0, 0, 0, 0, 0, 0, 0), 23),
    (Ipv6Addr::new(0x3fff, 0, 0, 0, 0, 0, 0, 0), 20),
    (Ipv6Addr::new(0x5f00, 0, 0, 0, 0, 0, 0, 0), 16),
];

fn public_v6(ip: Ipv6Addr) -> bool {
    let words = ip.segments();
    let octets = ip.octets();
    let carried = Ipv4Addr::new(octets[12], octets[13], octets[14], octets[15]);
    let compatible_or_mapped =
        words[..5].iter().all(|word| *word == 0) && (words[5] == 0 || words[5] == 0xffff);
    let nat64 = words[0] == 0x64 && words[1] == 0xff9b && words[2..6].iter().all(|word| *word == 0);
    if compatible_or_mapped || nat64 {
        return public_v4(carried);
    }
    if REACHABLE_V6.iter().any(|block| within(ip, *block)) {
        return true;
    }
    !REFUSED_V6.iter().any(|block| within(ip, *block))
}

fn within(ip: Ipv6Addr, (first, length): Block) -> bool {
    let mask = u128::MAX.checked_shl(128 - length).unwrap_or(0);
    ip.to_bits() & mask == first.to_bits()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_local_addresses_and_allows_public_ones() {
        let refused = [
            "10.0.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "::1",
            "fc00::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
        ];
        for text in refused {
            let ip: IpAddr = text.parse().unwrap();
            assert!(!public_ip(ip), "{text} must be refused");
        }
        let allowed = [
            "192.88.99.0",
            "192.88.99.1",
            "93.184.216.34",
            "2606:4700::1111",
        ];
        for text in allowed {
            let ip: IpAddr = text.parse().unwrap();
            assert!(public_ip(ip), "{text} must be allowed");
        }
    }
}

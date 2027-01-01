//! Where the phone's IPv4 address and its DNS servers come from on a saved
//! network: the network, or what a person typed.

use std::net::{IpAddr, Ipv4Addr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addressing {
    /// None while the network gives the address and the gateway.
    pub fixed: Option<Fixed>,
    /// Used in place of the network's own; empty while the network gives
    /// them.
    pub dns: Vec<String>,
    /// The servers may be IPv6 ones: not where the network's IPv6 is off.
    pub ipv6: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fixed {
    pub address: Ipv4Addr,
    pub prefix: u32,
    /// Typed here it is always there; another program may leave it out.
    pub gateway: Option<Ipv4Addr>,
}

/// What is wrong with each field of the form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Wrong {
    pub address: Option<&'static str>,
    pub gateway: Option<&'static str>,
    pub dns: Option<&'static str>,
}

impl Fixed {
    /// The address and its prefix, as 192.168.1.22/24.
    pub fn cidr(&self) -> String {
        format!("{}/{}", self.address, self.prefix)
    }
}

impl Addressing {
    /// Everything given by the network.
    pub fn automatic(&self) -> Self {
        Self {
            fixed: None,
            dns: Vec::new(),
            ipv6: self.ipv6,
        }
    }

    /// What was typed in the form's fields: an address and its gateway, None
    /// where only the DNS servers are asked for, and the servers.
    pub fn typed(&self, address: Option<(&str, &str)>, dns: &str) -> Result<Self, Wrong> {
        let mut wrong = Wrong::default();
        let mut fixed = None;
        if let Some((address, gateway)) = address {
            let address = take(address_and_prefix(address), &mut wrong.address);
            let gateway = take(gateway_of(gateway, address), &mut wrong.gateway);
            fixed = address.map(|(address, prefix)| Fixed {
                address,
                prefix,
                gateway,
            });
        }
        let dns = take(servers(dns, self.ipv6), &mut wrong.dns).unwrap_or_default();
        if wrong != Wrong::default() {
            return Err(wrong);
        }
        Ok(Self {
            fixed,
            dns,
            ipv6: self.ipv6,
        })
    }
}

/// What a field holds, or None and in `wrong` why not.
fn take<T>(typed: Result<T, &'static str>, wrong: &mut Option<&'static str>) -> Option<T> {
    match typed {
        Ok(typed) => Some(typed),
        Err(why) => {
            *wrong = Some(why);
            None
        }
    }
}

const NOT_A_DEVICE: &str = "No device can have this address";

/// An address and its prefix, as 192.168.1.22/24, or with the netmask in
/// place of the prefix.
fn address_and_prefix(typed: &str) -> Result<(Ipv4Addr, u32), &'static str> {
    let typed = typed.trim();
    let (address, size) = typed
        .split_once('/')
        .or_else(|| typed.split_once(' '))
        .unwrap_or((typed, ""));
    let address: Ipv4Addr = address
        .trim()
        .parse()
        .map_err(|_| "Enter an IPv4 address, such as 192.168.1.22/24")?;
    let size = size.trim();
    if size.is_empty() {
        return Err("Add the prefix, such as /24");
    }
    let prefix = prefix(size).ok_or("The prefix is a number from 1 to 32, or a netmask")?;
    if !usable(address, prefix) {
        return Err(NOT_A_DEVICE);
    }
    Ok((address, prefix))
}

/// 24, or 255.255.255.0, which is the same.
fn prefix(typed: &str) -> Option<u32> {
    let prefix = match typed.parse::<Ipv4Addr>() {
        Ok(netmask) => {
            let bits = u32::from(netmask);
            (bits.count_ones() == bits.leading_ones()).then_some(bits.leading_ones())?
        }
        Err(_) => typed.parse().ok()?,
    };
    (1..=32).contains(&prefix).then_some(prefix)
}

/// The gateway, another device in the network of `address`, which is None
/// while it is wrong itself.
fn gateway_of(typed: &str, address: Option<(Ipv4Addr, u32)>) -> Result<Ipv4Addr, &'static str> {
    let gateway: Ipv4Addr = typed
        .trim()
        .parse()
        .map_err(|_| "Enter an IPv4 address, such as 192.168.1.1")?;
    let Some((address, prefix)) = address else {
        return Ok(gateway);
    };
    if gateway == address {
        return Err("The gateway cannot be the address above");
    }
    if (u32::from(gateway) ^ u32::from(address)) & netmask(prefix) != 0 {
        return Err("The gateway is not in the same network as the address");
    }
    if !usable(gateway, prefix) {
        return Err(NOT_A_DEVICE);
    }
    Ok(gateway)
}

/// IPv4 and IPv6 addresses with commas or spaces between them.
fn servers(typed: &str, ipv6: bool) -> Result<Vec<String>, &'static str> {
    let mut servers = Vec::new();
    let between = |c: char| c.is_whitespace() || matches!(c, ',' | ';' | '，');
    for server in typed.split(between).filter(|server| !server.is_empty()) {
        let server: IpAddr = server
            .parse()
            .map_err(|_| "Enter IP addresses, separated by commas")?;
        if server.is_ipv6() && !ipv6 {
            return Err("IPv6 is off for this network: enter IPv4 addresses");
        }
        let server = server.to_string();
        if !servers.contains(&server) {
            servers.push(server);
        }
    }
    if servers.is_empty() {
        return Err("Enter at least one DNS server");
    }
    Ok(servers)
}

/// The bits of an address that name its network, for a prefix from 1 to 32.
fn netmask(prefix: u32) -> u32 {
    u32::MAX << (32 - prefix)
}

/// Whether a device can have `address`: not one that is for a whole network,
/// for many devices or for the device itself.
fn usable(address: Ipv4Addr, prefix: u32) -> bool {
    let first = address.octets()[0];
    let host = u32::from(address) & !netmask(prefix);
    let whole = prefix < 31 && (host == 0 || host == !netmask(prefix));
    (1..=223).contains(&first) && first != 127 && !whole
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIVEN: Addressing = Addressing {
        fixed: None,
        dns: Vec::new(),
        ipv6: true,
    };

    fn wrong(address: &str, gateway: &str, dns: &str) -> Wrong {
        GIVEN.typed(Some((address, gateway)), dns).unwrap_err()
    }

    #[test]
    fn a_fixed_address_is_read_from_its_fields() {
        let read = GIVEN
            .typed(
                Some((" 192.168.1.22/24", "192.168.1.1 ")),
                "1.1.1.1, 2606:4700:4700::1111",
            )
            .unwrap();
        let fixed = Fixed {
            address: Ipv4Addr::new(192, 168, 1, 22),
            prefix: 24,
            gateway: Some(Ipv4Addr::new(192, 168, 1, 1)),
        };
        assert_eq!(read.fixed, Some(fixed));
        assert_eq!(read.dns, ["1.1.1.1", "2606:4700:4700::1111"]);
        assert_eq!(fixed.cidr(), "192.168.1.22/24");
        assert_eq!(read.automatic(), GIVEN);
    }

    #[test]
    fn a_netmask_is_a_prefix() {
        for typed in [
            "10.0.0.5/20",
            "10.0.0.5 / 20",
            "10.0.0.5/255.255.240.0",
            "10.0.0.5 255.255.240.0",
        ] {
            assert_eq!(
                address_and_prefix(typed),
                Ok((Ipv4Addr::new(10, 0, 0, 5), 20)),
                "{typed}"
            );
        }
        for size in ["0", "33", "-1", "x", "0.0.0.0", "255.0.255.0"] {
            assert_eq!(prefix(size), None, "{size}");
        }
        assert_eq!(prefix("1"), Some(1));
        assert_eq!(prefix("255.255.255.255"), Some(32));
    }

    #[test]
    fn a_wrong_address_is_told_from_the_other_fields() {
        for address in [
            "",
            "192.168.1/24",
            "192.168.1.256/24",
            "192.168.1.22",
            "192.168.1.22/0",
            "192.168.1.0/24",
            "192.168.1.255/24",
            "127.0.0.1/8",
            "224.0.0.5/24",
            "fd00::2/64",
        ] {
            let wrong = wrong(address, "192.168.1.1", "1.1.1.1");
            assert!(wrong.address.is_some(), "{address}");
            assert_eq!((wrong.gateway, wrong.dns), (None, None), "{address}");
        }
    }

    #[test]
    fn the_gateway_is_another_device_in_the_network() {
        for gateway in [
            "",
            "192.168.2.1",
            "192.168.1.22",
            "192.168.1.0",
            "192.168.1.255",
        ] {
            let wrong = wrong("192.168.1.22/24", gateway, "1.1.1.1");
            assert!(wrong.gateway.is_some(), "{gateway}");
            assert_eq!((wrong.address, wrong.dns), (None, None), "{gateway}");
        }
    }

    #[test]
    fn dns_servers_are_fixed_alone() {
        let read = GIVEN.typed(None, "9.9.9.9 1.1.1.1，9.9.9.9;").unwrap();
        assert_eq!(read.fixed, None);
        assert_eq!(read.dns, ["9.9.9.9", "1.1.1.1"]);
        for dns in ["", " , ", "1.1.1", "dns.example.org"] {
            assert!(GIVEN.typed(None, dns).unwrap_err().dns.is_some(), "{dns}");
        }
        let ipv4 = Addressing {
            ipv6: false,
            ..GIVEN
        };
        assert!(ipv4.typed(None, "::1").unwrap_err().dns.is_some());
        assert!(ipv4.typed(None, "1.1.1.1").is_ok());
    }
}

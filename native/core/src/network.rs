//! Whether this computer is on a network, from the system's own view and
//! never by reaching an outside host: the default route on Linux, the
//! network connection profiles on Windows (as `navigator.onLine` told 1.0.0).
//! When it cannot be told, the answer is online, so reconnecting goes on as
//! usual.

/// False only when the system says there is no network.
pub fn online() -> bool {
    connected().unwrap_or(true)
}

#[cfg(target_os = "linux")]
fn connected() -> Option<bool> {
    let v4 = std::fs::read_to_string("/proc/net/route").ok();
    let v6 = std::fs::read_to_string("/proc/net/ipv6_route").ok();
    if v4.is_none() && v6.is_none() {
        return None;
    }
    Some(v4.as_deref().is_some_and(default_route_v4) || v6.as_deref().is_some_and(default_route_v6))
}

#[cfg(target_os = "windows")]
fn connected() -> Option<bool> {
    use windows::Networking::Connectivity::{NetworkConnectivityLevel, NetworkInformation};
    let profiles = NetworkInformation::GetConnectionProfiles().ok()?;
    let mut any = false;
    for i in 0..profiles.Size().ok()? {
        let level = profiles.GetAt(i).ok()?.GetNetworkConnectivityLevel().ok()?;
        any |= level != NetworkConnectivityLevel::None;
    }
    Some(any)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn connected() -> Option<bool> {
    None
}

/// `/proc/net/route`: a default route (destination and mask 0) that is up,
/// on an interface other than loopback.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn default_route_v4(table: &str) -> bool {
    table.lines().skip(1).any(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        f.len() >= 8
            && f[0] != "lo"
            && f[1] == "00000000"
            && f[7] == "00000000"
            && u32::from_str_radix(f[3], 16).is_ok_and(|flags| flags & 1 != 0)
    })
}

/// `/proc/net/ipv6_route`: `::/0` that is up and not a reject route, on an
/// interface other than loopback.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn default_route_v6(table: &str) -> bool {
    const UP: u32 = 0x0001;
    const REJECT: u32 = 0x0200;
    table.lines().any(|line| {
        let f: Vec<&str> = line.split_whitespace().collect();
        f.len() >= 10
            && f[9] != "lo"
            && f[0].bytes().all(|b| b == b'0')
            && f[1] == "00"
            && u32::from_str_radix(f[8], 16)
                .is_ok_and(|flags| flags & UP != 0 && flags & REJECT == 0)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_routes() {
        let v4 = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n\
                  eth0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\t0\t0\n\
                  eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\t0\t0\n";
        assert!(default_route_v4(v4));
        let local_only = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
                          eth0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\n";
        assert!(!default_route_v4(local_only));
        let down = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\n\
                    eth0\t00000000\t0101A8C0\t0002\t0\t0\t100\t00000000\n";
        assert!(!default_route_v4(down));
        let zero = "00000000000000000000000000000000";
        let v6_up = format!(
            "{zero} 00 {zero} 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 wlan0\n"
        );
        assert!(default_route_v6(&v6_up));
        // The kernel's unreachable default on loopback is no route out.
        let v6_reject =
            format!("{zero} 00 {zero} 00 {zero} ffffffff 00000001 00000000 00200200 lo\n");
        assert!(!default_route_v6(&v6_reject));
    }
}

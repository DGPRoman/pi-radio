//! Wi-Fi through NetworkManager's `nmcli`. The radio user may do this thanks
//! to the polkit rule in provision/files/pi-radio-network.rules.
use log::info;
use std::io;
use std::process::Command;

/// Connection name and SSID of the radio's own setup network.
pub const HOTSPOT: &str = "pi-radio-setup";
/// The address NetworkManager gives the radio on its shared (hotspot) network.
pub const HOTSPOT_IP: &str = "10.42.0.1";
const IFACE: &str = "wlan0";

fn nmcli(args: &[&str]) -> io::Result<String> {
    let out = Command::new("nmcli")
        .args(["--wait", "30"])
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(io::Error::other(
            err.trim().trim_start_matches("Error: ").to_string(),
        ))
    }
}

/// Split one line of `nmcli -t` output: fields separated by ':', with ':' and
/// '\' inside a field escaped by '\'.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => {
                if let Some(n) = it.next() {
                    out.last_mut().unwrap().push(n);
                }
            }
            ':' => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Nearby {
    pub ssid: String,
    pub signal: u8,
    pub secure: bool,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    /// NetworkManager connection name (may differ from the SSID).
    pub name: String,
    pub ssid: String,
    pub active: bool,
}

fn parse_scan(text: &str) -> Vec<Nearby> {
    let mut out: Vec<Nearby> = Vec::new();
    for l in text.lines() {
        let f = fields(l);
        let [in_use, ssid, signal, security] = &f[..] else {
            continue;
        };
        if ssid.is_empty() || ssid == HOTSPOT {
            continue;
        }
        let n = Nearby {
            ssid: ssid.clone(),
            signal: signal.parse().unwrap_or(0),
            secure: !security.is_empty() && security != "--",
            active: in_use == "*",
        };
        // one row per SSID: the strongest access point
        match out.iter_mut().find(|o| o.ssid == n.ssid) {
            Some(o) => {
                o.active |= n.active;
                o.signal = o.signal.max(n.signal);
            }
            None => out.push(n),
        }
    }
    out.sort_by_key(|n| std::cmp::Reverse(n.signal));
    out
}

pub fn scan() -> io::Result<Vec<Nearby>> {
    Ok(parse_scan(&nmcli(&[
        "-t",
        "-f",
        "IN-USE,SSID,SIGNAL,SECURITY",
        "device",
        "wifi",
        "list",
        "--rescan",
        "auto",
    ])?))
}

pub fn saved() -> io::Result<Vec<Saved>> {
    let mut out = Vec::new();
    for l in nmcli(&["-t", "-f", "NAME,TYPE,ACTIVE", "connection", "show"])?.lines() {
        let f = fields(l);
        let [name, kind, active] = &f[..] else {
            continue;
        };
        if kind != "802-11-wireless" || name == HOTSPOT {
            continue;
        }
        let ssid = nmcli(&["-g", "802-11-wireless.ssid", "connection", "show", name])
            .map(|s| s.trim().to_string())
            .unwrap_or_default();
        out.push(Saved {
            name: name.clone(),
            ssid,
            active: active == "yes",
        });
    }
    Ok(out)
}

/// Is the radio on a Wi-Fi network (not its own setup network)?
pub fn connected() -> bool {
    let Ok(text) = nmcli(&["-t", "-f", "DEVICE,STATE,CONNECTION", "device"]) else {
        return true; // cannot tell: do not start a hotspot over it
    };
    text.lines()
        .map(fields)
        .any(|f| f.len() == 3 && f[0] == IFACE && f[1] == "connected" && f[2] != HOTSPOT)
}

/// Save a network (or change its password). It connects on its own when in
/// range; `now` switches to it at once.
pub fn add(ssid: &str, pass: &str, now: bool) -> io::Result<()> {
    let existing = saved()?.into_iter().find(|s| s.ssid == ssid);
    let name = match &existing {
        Some(s) => s.name.clone(),
        None => ssid.to_string(),
    };
    let mut args: Vec<&str> = if existing.is_some() {
        vec!["connection", "modify", &name]
    } else {
        vec![
            "connection",
            "add",
            "type",
            "wifi",
            "ifname",
            IFACE,
            "con-name",
            &name,
            "ssid",
            ssid,
        ]
    };
    // An empty password means an open network (or: keep the saved one).
    if !pass.is_empty() {
        args.extend(["wifi-sec.key-mgmt", "wpa-psk", "wifi-sec.psk", pass]);
    }
    args.extend(["connection.autoconnect", "yes"]);
    nmcli(&args)?;
    info!("wifi: saved '{ssid}'");
    if now {
        nmcli(&["connection", "up", &name])?;
    }
    Ok(())
}

pub fn forget(name: &str) -> io::Result<()> {
    let s = saved()?;
    match s.iter().find(|s| s.name == name) {
        None => Err(io::Error::other("no such network")),
        Some(s) if s.active => Err(io::Error::other(
            "the radio is on this network now: it cannot forget it",
        )),
        Some(_) => nmcli(&["connection", "delete", name]).map(drop),
    }
}

/// Start the radio's own network; returns its password.
pub fn hotspot_start() -> io::Result<String> {
    let mut b = [0u8; 8];
    use std::io::Read;
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    let pass: String = b.iter().map(|x| char::from(b'0' + x % 10)).collect();
    nmcli(&[
        "device", "wifi", "hotspot", "ifname", IFACE, "con-name", HOTSPOT, "ssid", HOTSPOT,
        "password", &pass,
    ])?;
    info!("wifi: setup network '{HOTSPOT}' up");
    Ok(pass)
}

/// Stop the radio's own network; NetworkManager then reconnects to a saved one.
pub fn hotspot_stop() {
    let _ = nmcli(&["connection", "down", HOTSPOT]);
    let _ = nmcli(&["connection", "delete", HOTSPOT]);
    info!("wifi: setup network down");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_escaped_fields() {
        assert_eq!(fields(r"a\:b:c\\d:"), ["a:b", r"c\d", ""]);
    }

    #[test]
    fn scan_keeps_strongest_per_ssid() {
        let t = " :Home:40:WPA2\n*:Home:70:WPA2\n :Cafe:55:\n :::\n :pi-radio-setup:99:WPA2\n";
        let n = parse_scan(t);
        assert_eq!(n.len(), 2);
        assert_eq!(
            (n[0].ssid.as_str(), n[0].signal, n[0].active),
            ("Home", 70, true)
        );
        assert!(!n[1].secure);
    }
}

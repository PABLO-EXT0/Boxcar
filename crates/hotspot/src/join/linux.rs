//! Linux: a temporary NetworkManager profile, made and brought up with `nmcli`
//! as the user. No root.

use std::{
    io::Write,
    net::Ipv4Addr,
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use super::{joined, Joined};
use crate::{linux::is_interface_name, Error};

/// The name of the one profile, so that a left-over one can be found.
pub const PROFILE: &str = "boxcar-join";
/// How long NetworkManager may take to connect.
const WAIT_SECONDS: &str = "30";
/// How many scans may miss the network before it counts as not there.
const SCANS: usize = 4;

pub struct Output {
    pub code: Option<i32>,
    pub out: String,
    pub err: String,
}

/// Every call out to the system, so tests can fake them.
pub trait System: Send {
    fn has(&self, program: &str) -> bool;
    /// Runs a command, writing `input` to it. `None` if it could not be run.
    fn run(&self, program: &str, args: &[&str], input: Option<&str>) -> Option<Output>;
    fn pause(&self);
}

#[derive(Default)]
pub struct Linux<S: System> {
    system: S,
    link: Option<Link>,
}

struct Link {
    name: String,
    interface: String,
    /// The connection the card had before, to go back to.
    previous: Option<String>,
}

impl<S: System> Linux<S> {
    pub fn join(&mut self, name: &str, password: &str) -> Result<Joined, Error> {
        self.leave();
        let interface = self.find_wifi()?;
        cleanup_stale(&self.system);
        let link = Link {
            name: name.to_owned(),
            previous: self.active(&interface),
            interface,
        };
        self.find_network(&link.interface, name)?;
        match self.connect(&link.interface, name, password) {
            Ok(joined) => {
                self.link = Some(link);
                Ok(joined)
            }
            Err(error) => {
                self.remove(&link.name);
                self.go_back(&link);
                Err(error)
            }
        }
    }

    pub fn leave(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        // If the user has since chosen another network, leave that alone.
        let ours = self.is_up(&link.interface);
        self.remove(&link.name);
        if ours {
            self.go_back(&link);
        }
    }

    pub fn lost(&mut self) -> bool {
        let Some(link) = &self.link else {
            return false;
        };
        if self.is_up(&link.interface) {
            return false;
        }
        if let Some(link) = self.link.take() {
            self.remove(&link.name);
        }
        true
    }

    pub fn is_joined(&self) -> bool {
        self.link.is_some()
    }

    /// Deletes the profile. Where NetworkManager uses iwd, iwd also writes
    /// down each network it joins, password included, so ask it to forget a
    /// Boxcar one. Other names may be networks the person wants kept.
    fn remove(&self, name: &str) {
        cleanup_stale(&self.system);
        let boxcar = name.starts_with("Boxcar-") || name.starts_with("DIRECT-bx-");
        if boxcar && self.system.has("iwctl") {
            let _ = self
                .system
                .run("iwctl", &["known-networks", name, "forget"], None);
        }
    }

    fn nmcli(&self, args: &[&str], input: Option<&str>) -> Option<Output> {
        self.system.run("nmcli", args, input)
    }

    /// The output of an `nmcli` question, or `None` if it failed.
    fn ask(&self, args: &[&str]) -> Option<String> {
        let output = self.nmcli(args, None)?;
        (output.code == Some(0)).then_some(output.out)
    }

    fn find_wifi(&self) -> Result<String, Error> {
        if !self.system.has("nmcli") {
            return Err(Error::NoNetworkManager);
        }
        let devices = self
            .ask(&["-t", "-f", "DEVICE,TYPE,STATE", "device"])
            .ok_or(Error::NoNetworkManager)?;
        let wifi: Vec<(&str, &str)> = devices
            .lines()
            .filter_map(|line| {
                let mut fields = line.split(':');
                let (name, kind) = (fields.next()?, fields.next()?);
                (kind == "wifi" && is_interface_name(name))
                    .then(|| (name, fields.next().unwrap_or_default()))
            })
            .collect();
        if wifi.is_empty() {
            return Err(Error::NoWifi);
        }
        if self
            .ask(&["radio", "wifi"])
            .is_some_and(|state| state.trim() == "disabled")
        {
            return Err(Error::WifiOff);
        }
        // A card that is doing nothing is best: the other keeps its network.
        wifi.iter()
            .filter(|(_, state)| *state != "unmanaged" && *state != "unavailable")
            .min_by_key(|(_, state)| *state != "disconnected")
            .map(|(name, _)| name.to_string())
            .ok_or(Error::NoWifi)
    }

    /// The UUID of the connection that is up on the card.
    fn active(&self, interface: &str) -> Option<String> {
        self.ask(&["-t", "-f", "UUID,DEVICE", "connection", "show", "--active"])?
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(_, device)| *device == interface)
            .map(|(uuid, _)| uuid.to_owned())
    }

    /// Scans until the network is seen, as NetworkManager cannot join one it
    /// has not heard.
    fn find_network(&self, interface: &str, name: &str) -> Result<(), Error> {
        for scan in 0..SCANS {
            if scan > 0 {
                self.system.pause();
            }
            let Some(seen) = self.ask(&[
                "-t", "-f", "SSID", "device", "wifi", "list", "ifname", interface, "--rescan",
                "yes",
            ]) else {
                // Not being allowed to scan is no proof; let connecting say.
                return Ok(());
            };
            if seen.lines().any(|line| unescape(line) == name) {
                return Ok(());
            }
        }
        Err(Error::NoSuchNetwork)
    }

    fn connect(&self, interface: &str, name: &str, password: &str) -> Result<Joined, Error> {
        let permissions = self.user().map(|user| format!("user:{user}"));
        let mut add = vec![
            "connection",
            "add",
            "save",
            "no",
            "type",
            "wifi",
            "ifname",
            interface,
            "con-name",
            PROFILE,
            "autoconnect",
            "no",
            // nmcli takes the word after a property as its value, whatever it
            // looks like.
            "ssid",
            name,
            "wifi-sec.key-mgmt",
            "wpa-psk",
            // Not stored: it is asked for when connecting.
            "wifi-sec.psk-flags",
            "2",
            "ipv4.method",
            "auto",
            // Nothing but this one network goes over the link: no default
            // route, no routes or name servers that the other device offers.
            "ipv4.never-default",
            "yes",
            "ipv4.ignore-auto-routes",
            "yes",
            "ipv4.ignore-auto-dns",
            "yes",
            "ipv4.may-fail",
            "no",
            "ipv6.method",
            "auto",
            "ipv6.never-default",
            "yes",
            "ipv6.ignore-auto-routes",
            "yes",
            "ipv6.ignore-auto-dns",
            "yes",
        ];
        // A profile of one's own needs no administrator.
        if let Some(permissions) = &permissions {
            add.extend(["connection.permissions", permissions]);
        }
        succeeded(self.nmcli(&add, None))?;
        let secret = format!("802-11-wireless-security.psk:{}\n", escape(password));
        succeeded(self.nmcli(
            &[
                "--wait",
                WAIT_SECONDS,
                "connection",
                "up",
                "id",
                PROFILE,
                "ifname",
                interface,
                "passwd-file",
                "/dev/stdin",
            ],
            Some(&secret),
        ))?;
        self.address(interface)
    }

    fn user(&self) -> Option<String> {
        let output = self.system.run("id", &["-un"], None)?;
        let user = output.out.trim();
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"_.-@$".contains(&b);
        (output.code == Some(0) && !user.is_empty() && user.bytes().all(plain))
            .then(|| user.to_owned())
    }

    fn address(&self, interface: &str) -> Result<Joined, Error> {
        let field = |name: &str| self.ask(&["-g", name, "device", "show", interface]);
        let local: Ipv4Addr = field("IP4.ADDRESS")
            .and_then(|text| text.split(['/', '|', '\n']).next()?.trim().parse().ok())
            .ok_or(Error::NoJoinAddress)?;
        let dhcp = self
            .ask(&["-t", "-f", "DHCP4", "device", "show", interface])
            .and_then(|text| {
                text.lines().find_map(|line| {
                    let (_, value) = line.split_once("dhcp_server_identifier = ")?;
                    value.trim().parse().ok()
                })
            });
        let gateway = field("IP4.GATEWAY").and_then(|text| text.trim().parse().ok());
        Ok(joined(local, dhcp, gateway))
    }

    /// Whether our profile is what the card is connected with.
    fn is_up(&self, interface: &str) -> bool {
        let Some(output) = self.nmcli(
            &[
                "-t",
                "-f",
                "GENERAL.STATE,GENERAL.CONNECTION",
                "device",
                "show",
                interface,
            ],
            None,
        ) else {
            return true;
        };
        match output.code {
            Some(0) => {
                let value = |key: &str| {
                    output
                        .out
                        .lines()
                        .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
                };
                value("GENERAL.STATE").is_some_and(|state| state.starts_with("100 "))
                    && value("GENERAL.CONNECTION") == Some(PROFILE)
            }
            // NetworkManager stopped, or the card is gone.
            Some(8 | 10) => false,
            // A question that failed for another reason says nothing.
            _ => true,
        }
    }

    /// Asks for the earlier network again, without waiting for it.
    fn go_back(&self, link: &Link) {
        if let Some(uuid) = &link.previous {
            let _ = self.nmcli(
                &[
                    "--wait",
                    "0",
                    "connection",
                    "up",
                    "uuid",
                    uuid,
                    "ifname",
                    &link.interface,
                ],
                None,
            );
        }
    }
}

impl<S: System> Drop for Linux<S> {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Deletes the profile, which also disconnects it.
pub fn cleanup_stale(system: &impl System) {
    let _ = system.run("nmcli", &["connection", "delete", "id", PROFILE], None);
}

fn succeeded(output: Option<Output>) -> Result<(), Error> {
    let output = output.ok_or(Error::NoNetworkManager)?;
    if output.code == Some(0) {
        return Ok(());
    }
    let text = output.err.to_ascii_lowercase();
    let says = |words: &[&str]| words.iter().any(|w| text.contains(w));
    Err(
        if says(&[
            "not authorized",
            "insufficient privileges",
            "permission denied",
        ]) {
            Error::JoinNotAllowed
        } else if output.code == Some(8) {
            Error::NoNetworkManager
        } else if says(&["secrets were required", "supplicant"]) {
            Error::WrongPassword
        } else if says(&["could not be found", "no network with ssid"]) {
            Error::NoSuchNetwork
        } else if says(&["ip configuration"]) {
            Error::NoJoinAddress
        } else {
            Error::JoinFailed
        },
    )
}

/// `nmcli` reads backslash escapes in a password file and trims unescaped
/// spaces at both ends.
fn escape(password: &str) -> String {
    password.replace('\\', "\\\\").replace(' ', "\\040")
}

/// Undoes the escaping of `nmcli -t`.
fn unescape(field: &str) -> String {
    let mut text = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => text.extend(chars.next()),
            _ => text.push(c),
        }
    }
    text
}

#[derive(Default)]
pub struct Real;

impl System for Real {
    fn has(&self, program: &str) -> bool {
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .any(|dir| dir.join(program).is_file())
    }

    fn run(&self, program: &str, args: &[&str], input: Option<&str>) -> Option<Output> {
        let mut child = Command::new(program)
            .args(args)
            .env("LC_ALL", "C.UTF-8")
            .env("LANGUAGE", "C")
            // An AppImage's libraries must not leak into system programs.
            .env_remove("LD_LIBRARY_PATH")
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()?;
        if let (Some(input), Some(mut pipe)) = (input, child.stdin.take()) {
            // A command that ended early says why in its exit code.
            let _ = pipe.write_all(input.as_bytes());
        }
        let output = child.wait_with_output().ok()?;
        Some(Output {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    fn pause(&self) {
        thread::sleep(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests;

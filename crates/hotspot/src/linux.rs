//! Linux: a NetworkManager hotspot in "shared" mode, with forwarding dropped.
//!
//! Questions that need no rights are asked here with `nmcli`. Everything that
//! needs root is done by `guard.sh`, run once through `pkexec`.

use std::{
    io::{self, BufRead, BufReader, Write},
    net::Ipv4Addr,
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::Duration,
};

use crate::{new_credentials, Band, Error, Network, Radio};

const GUARD: &str = include_str!("guard.sh");
/// Long, because the person may be typing their password.
const START_TIMEOUT: Duration = Duration::from_secs(300);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Line(String),
    /// The helper ended, with its exit code if it had one.
    Closed(Option<i32>),
    TimedOut,
}

/// The running root helper. Dropping it closes its input, which takes the
/// network down.
pub trait Helper: Send {
    fn send(&mut self, text: &str) -> io::Result<()>;
    fn receive(&mut self, timeout: Duration) -> Reply;
}

/// Every call out to the system, so tests can fake them.
pub trait System {
    fn has(&self, program: &str) -> bool;
    /// The output of an unprivileged command, or `None` if it failed.
    fn run(&self, program: &str, args: &[&str]) -> Option<String>;
    /// Whether the iwd service is running, which means NetworkManager can
    /// only make a slow network.
    fn iwd_running(&self) -> bool;
    fn spawn_helper(&self) -> io::Result<Box<dyn Helper>>;
}

#[derive(Default)]
pub struct Linux<S> {
    system: S,
    helper: Option<Box<dyn Helper>>,
    running: Option<Network>,
}

impl<S: System> Linux<S> {
    pub fn start(&mut self) -> Result<Network, Error> {
        self.lost();
        if let Some(network) = &self.running {
            return Ok(network.clone());
        }
        let interface = self.find_wifi()?;
        let mode = if self.system.iwd_running() {
            for tool in ["hostapd", "iw", "ip"] {
                if !self.system.has(tool) {
                    return Err(Error::MissingTool(tool));
                }
            }
            "own"
        } else {
            "nm"
        };
        let credentials = new_credentials()?;
        if self.helper.is_none() {
            let helper = self.system.spawn_helper();
            self.helper = Some(helper.map_err(|_| Error::MissingTool("pkexec"))?);
        }
        let helper = self.helper.as_mut().ok_or(Error::StartFailed)?;
        let command = format!(
            "start\n{interface}\n{}\n{}\n{mode}\n",
            credentials.ssid, credentials.passphrase
        );
        // A failed write means the helper has ended; `receive` says why.
        let _ = helper.send(&command);
        let error = match answer(helper.as_mut(), START_TIMEOUT) {
            Reply::Line(line) => match line.strip_prefix("ready ") {
                Some(ready) => {
                    let mut words = ready.split(' ');
                    match words.next().unwrap_or_default().parse::<Ipv4Addr>() {
                        Ok(address) => {
                            let network = Network {
                                credentials,
                                address,
                                radio: radio(words),
                            };
                            self.running = Some(network.clone());
                            return Ok(network);
                        }
                        Err(_) => Error::NoAddress,
                    }
                }
                None => {
                    return Err(match line.as_str() {
                        "fail firewall" => Error::CannotBlockInternet,
                        "fail address" => Error::NoAddress,
                        "fail stop" => Error::StopFailed,
                        // The helper exits after this one.
                        "fail busy" => {
                            self.forget();
                            Error::Busy
                        }
                        _ => Error::StartFailed,
                    });
                }
            },
            // pkexec: 126 is a dismissed prompt, 127 is not authorised.
            Reply::Closed(Some(126 | 127)) => Error::PermissionDenied,
            Reply::Closed(_) | Reply::TimedOut => Error::StartFailed,
        };
        self.forget();
        Err(error)
    }

    pub fn stop(&mut self) -> Result<(), Error> {
        if self.running.take().is_none() {
            return Ok(());
        }
        let Some(helper) = self.helper.as_mut() else {
            return Err(Error::StopFailed);
        };
        let _ = helper.send("stop\n");
        match answer(helper.as_mut(), STOP_TIMEOUT) {
            Reply::Line(line) if line == "stopped" => Ok(()),
            _ => {
                // Closing its input makes the helper try once more.
                self.forget();
                Err(Error::StopFailed)
            }
        }
    }

    /// True once, when a running network has gone down by itself. Never waits.
    pub fn lost(&mut self) -> bool {
        if self.running.is_none() {
            return false;
        }
        // A helper that says nothing and has not ended is still on guard.
        match self.helper.as_mut().map(|h| h.receive(Duration::ZERO)) {
            Some(Reply::TimedOut) => false,
            // The helper stays, so the password is not asked again.
            Some(Reply::Line(line)) if line == "lost" => {
                self.running = None;
                true
            }
            _ => {
                self.forget();
                true
            }
        }
    }

    fn forget(&mut self) {
        self.helper = None;
        self.running = None;
    }

    /// Checks everything that can be checked before asking for a password, and
    /// picks the Wi-Fi interface.
    fn find_wifi(&self) -> Result<String, Error> {
        if !self.system.has("nmcli") {
            return Err(Error::NoNetworkManager);
        }
        // NetworkManager runs dnsmasq to give the phone its address; on Arch
        // it is only an optional dependency.
        for tool in ["nft", "pkexec", "flock", "dnsmasq"] {
            if !self.system.has(tool) {
                return Err(Error::MissingTool(tool));
            }
        }
        let nmcli = |args: &[&str]| self.system.run("nmcli", args);
        let devices =
            nmcli(&["-t", "-f", "DEVICE,TYPE", "device"]).ok_or(Error::NoNetworkManager)?;
        let wifi: Vec<&str> = devices
            .lines()
            .filter_map(|line| line.strip_suffix(":wifi"))
            .filter(|name| is_interface_name(name))
            .collect();
        if wifi.is_empty() {
            return Err(Error::NoWifi);
        }
        if nmcli(&["radio", "wifi"]).is_some_and(|state| state.trim() == "disabled") {
            return Err(Error::WifiOff);
        }
        wifi.iter()
            .find(|name| {
                nmcli(&["-g", "WIFI-PROPERTIES.AP", "device", "show", name])
                    .is_some_and(|answer| answer.trim() == "yes")
            })
            .map(|name| name.to_string())
            .ok_or(Error::NotCapable)
    }
}

/// The "<band> <channel> <width>" at the end of "ready"; 0 is not known.
fn radio<'a>(mut words: impl Iterator<Item = &'a str>) -> Option<Radio> {
    let band = match words.next()? {
        "5" => Band::Ghz5,
        "2.4" => Band::Ghz2,
        _ => return None,
    };
    let mut number = || words.next()?.parse::<u16>().ok().filter(|&n| n > 0);
    Some(Radio {
        band,
        channel: number(),
        width_mhz: number(),
    })
}

/// The helper's answer to a command. A "lost" that crossed the command on the
/// way is about the network before it.
fn answer(helper: &mut dyn Helper, timeout: Duration) -> Reply {
    loop {
        match helper.receive(timeout) {
            Reply::Line(line) if line == "lost" => {}
            reply => return reply,
        }
    }
}

pub(crate) fn is_interface_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

#[derive(Default)]
pub struct Real;

impl System for Real {
    fn has(&self, program: &str) -> bool {
        // nft lives in sbin, which is often not on a user's PATH.
        std::env::var_os("PATH")
            .iter()
            .flat_map(std::env::split_paths)
            .chain([PathBuf::from("/usr/sbin"), PathBuf::from("/sbin")])
            .any(|dir| dir.join(program).is_file())
    }

    fn run(&self, program: &str, args: &[&str]) -> Option<String> {
        let output = Command::new(program)
            .args(args)
            .env("LC_ALL", "C")
            // An AppImage's libraries must not leak into system programs.
            .env_remove("LD_LIBRARY_PATH")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn iwd_running(&self) -> bool {
        std::fs::read_dir("/proc").is_ok_and(|processes| {
            processes.flatten().any(|p| {
                std::fs::read_to_string(p.path().join("comm")).is_ok_and(|name| name == "iwd\n")
            })
        })
    }

    fn spawn_helper(&self) -> io::Result<Box<dyn Helper>> {
        let mut command = Command::new("pkexec");
        // The script is a constant; nothing is ever spliced into it.
        command.args(["/bin/sh", "-c", GUARD, "boxcar-hotspot"]);
        Ok(Box::new(Process::spawn(command)?))
    }
}

pub struct Process {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
}

impl Process {
    pub fn spawn(mut command: Command) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(io::Error::other("no pipes"));
        };
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            input,
            lines,
        })
    }
}

impl Helper for Process {
    fn send(&mut self, text: &str) -> io::Result<()> {
        self.input.write_all(text.as_bytes())?;
        self.input.flush()
    }

    fn receive(&mut self, timeout: Duration) -> Reply {
        match self.lines.recv_timeout(timeout) {
            Ok(line) => Reply::Line(line),
            Err(RecvTimeoutError::Timeout) => Reply::TimedOut,
            Err(RecvTimeoutError::Disconnected) => {
                Reply::Closed(self.child.wait().ok().and_then(|status| status.code()))
            }
        }
    }
}

#[cfg(test)]
mod tests;

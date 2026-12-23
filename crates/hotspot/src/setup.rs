//! What this computer still needs before it can make the network, and, on
//! Linux, installing it with the system's own package manager behind `pkexec`.
//!
//! The package names are the fixed lists below; nothing a person typed, and
//! nothing read from a file, ever reaches the command that runs as root.

/// What is missing, in words for the person.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub missing: Vec<String>,
    /// Whether [`install`] can put at least some of it right.
    pub can_install: bool,
    /// Steps to do by hand. Lines indented by four spaces are commands, to be
    /// offered for copying. Empty if nothing is missing.
    pub manual: String,
}

/// How [`install`] ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    pub message: String,
}

#[cfg(any(target_os = "linux", test))]
use linux::{check_on, install_on};

/// Looks for what is missing. Quick, and needs no rights.
pub fn check() -> Report {
    #[cfg(target_os = "linux")]
    return check_on(&linux::Real);
    #[cfg(not(target_os = "linux"))]
    Report::default()
}

/// Installs what is missing. Blocks, possibly for minutes: the person types
/// their password and packages download.
pub fn install() -> Outcome {
    #[cfg(target_os = "linux")]
    {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        install_on(&linux::Real)
    }
    #[cfg(not(target_os = "linux"))]
    Outcome {
        ok: true,
        message: "Nothing needs to be installed.".into(),
    }
}

#[cfg(any(target_os = "linux", test))]
mod linux {
    use super::{Outcome, Report};

    /// How a root command ended.
    pub(crate) struct Ran {
        /// `None` if it could not be run or was killed.
        pub code: Option<i32>,
        /// What it printed as errors.
        pub errors: String,
    }

    /// Every call out to the system, so tests can fake them.
    pub(crate) trait Host {
        fn has(&self, program: &str) -> bool;
        /// The output of an unprivileged command, or `None` if it failed.
        fn run(&self, program: &str, args: &[&str]) -> Option<String>;
        fn iwd_running(&self) -> bool;
        fn read(&self, path: &str) -> Option<String>;
        /// `pkexec` with these arguments.
        fn as_root(&self, args: &[&str]) -> Ran;
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Family {
        Arch,
        Debian,
        Fedora,
        Suse,
    }

    struct Need {
        program: &'static str,
        /// In plain words.
        what: &'static str,
        /// The package for Arch, Debian, Fedora and openSUSE.
        packages: [&'static str; 4],
        /// Only where NetworkManager uses iwd, so the app runs the network.
        own_only: bool,
    }

    const NEEDS: [Need; 7] = [
        need(
            "pkexec",
            "the password window (polkit)",
            ["polkit", "pkexec", "polkit", "polkit"],
            false,
        ),
        need(
            "nft",
            "the firewall tool that keeps the phone off your internet (nftables)",
            ["nftables"; 4],
            false,
        ),
        need(
            "dnsmasq",
            "the helper that gives the phone its address (dnsmasq)",
            ["dnsmasq", "dnsmasq-base", "dnsmasq", "dnsmasq"],
            false,
        ),
        need(
            "flock",
            "a basic system tool (util-linux)",
            ["util-linux"; 4],
            false,
        ),
        need(
            "hostapd",
            "the program that makes a fast Wi-Fi network (hostapd)",
            ["hostapd"; 4],
            true,
        ),
        need("iw", "the Wi-Fi card settings tool (iw)", ["iw"; 4], true),
        need(
            "ip",
            "the network settings tool (iproute2)",
            ["iproute2", "iproute2", "iproute", "iproute2"],
            true,
        ),
    ];

    const fn need(
        program: &'static str,
        what: &'static str,
        packages: [&'static str; 4],
        own_only: bool,
    ) -> Need {
        Need {
            program,
            what,
            packages,
            own_only,
        }
    }

    /// `apt-get`, refreshing the package list only if the first try fails.
    const APT: &str = "export DEBIAN_FRONTEND=noninteractive
apt-get install -y --no-remove --no-install-recommends -- \"$@\" && exit 0
apt-get update
exec apt-get install -y --no-remove --no-install-recommends -- \"$@\"";

    /// The values of `ID` and `ID_LIKE`.
    fn os_ids(host: &dyn Host) -> Vec<String> {
        let release = host
            .read("/etc/os-release")
            .or_else(|| host.read("/usr/lib/os-release"))
            .unwrap_or_default();
        let value = |key: &str| {
            release
                .lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
                .unwrap_or_default()
                .trim_matches(['"', '\''])
                .to_owned()
        };
        format!("{} {}", value("ID"), value("ID_LIKE"))
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    }

    fn family(ids: &[String]) -> Option<Family> {
        ids.iter().find_map(|id| match id.as_str() {
            "arch" => Some(Family::Arch),
            "debian" | "ubuntu" => Some(Family::Debian),
            "fedora" | "rhel" => Some(Family::Fedora),
            "suse" | "opensuse" => Some(Family::Suse),
            _ => None,
        })
    }

    enum Plan {
        /// The package manager can do it.
        Install(Family),
        /// The person has to; the text says how.
        ByHand(String),
    }

    fn plan(host: &dyn Host, missing: &[&Need]) -> Plan {
        let ids = os_ids(host);
        let is = |name: &str| ids.iter().any(|id| id == name);
        let family = family(&ids);
        let list = |column: usize| {
            missing
                .iter()
                .map(|n| n.packages[column])
                .collect::<Vec<_>>()
                .join(" ")
        };
        let programs = missing
            .iter()
            .map(|n| n.program)
            .collect::<Vec<_>>()
            .join(", ");

        if is("nixos") {
            return Plan::ByHand(format!(
                "NixOS installs programs from its settings file. Add the programs {programs} to environment.systemPackages in /etc/nixos/configuration.nix, then run this and open Boxcar again:\n    sudo nixos-rebuild switch"
            ));
        }
        if is("steamos") {
            return Plan::ByHand(format!(
                "SteamOS keeps its system locked, and updates undo changes to it, so Boxcar does not install anything here. It needs the programs: {programs}."
            ));
        }
        if host.read("/run/ostree-booted").is_some() {
            return Plan::ByHand(format!(
                "This system is locked against changes (an image-based system such as Silverblue or Bazzite). Open a terminal, paste this, press Enter, then restart the computer:\n    rpm-ostree install {}",
                list(2)
            ));
        }
        if host.has("transactional-update") {
            return Plan::ByHand(format!(
                "This system is locked against changes (such as openSUSE MicroOS or Aeon). Open a terminal, paste this, press Enter, then restart the computer:\n    sudo transactional-update pkg install {}",
                list(3)
            ));
        }
        let (manager, command) = match family {
            Some(Family::Arch) => ("pacman", format!("sudo pacman -S --needed {}", list(0))),
            Some(Family::Debian) => ("apt-get", format!("sudo apt-get install {}", list(1))),
            Some(Family::Fedora) => ("dnf", format!("sudo dnf install {}", list(2))),
            Some(Family::Suse) => ("zypper", format!("sudo zypper install {}", list(3))),
            None => {
                return Plan::ByHand(format!(
                    "Boxcar does not know how to install programs on this system. Use your system's software tool to install these programs: {programs}."
                ))
            }
        };
        let Some(family) = family.filter(|_| host.has(manager)) else {
            return Plan::ByHand(format!(
                "Boxcar could not find {manager}. Install these programs with your system's software tool: {programs}."
            ));
        };
        // Installing from a package list that is newer than the system is a
        // partial upgrade, which Arch does not support.
        if family == Family::Arch
            && host
                .run("pacman", &["-Qu"])
                .is_some_and(|out| out.lines().any(|l| !l.contains("[ignored]")))
        {
            return Plan::ByHand(format!(
                "Your system has updates waiting. Installing only Boxcar's programs now could break other programs, so Boxcar will not. This updates the system and installs them in one go. Open a terminal, paste it and press Enter:\n    sudo pacman -Syu --needed {}",
                list(0)
            ));
        }
        if !host.has("pkexec") {
            return Plan::ByHand(format!(
                "Boxcar cannot ask for your password on this system. Open a terminal, paste this and press Enter:\n    {command}"
            ));
        }
        Plan::Install(family)
    }

    fn missing(host: &dyn Host) -> Vec<&'static Need> {
        let own = host.iwd_running();
        NEEDS
            .iter()
            .filter(|n| (own || !n.own_only) && !host.has(n.program))
            .collect()
    }

    /// NetworkManager is not installed for the person: putting it in charge of
    /// a computer's network can cut the connection they have.
    fn network_manager(host: &dyn Host) -> Option<&'static str> {
        if !host.has("nmcli") {
            Some("NetworkManager, the system's network manager")
        } else if host.run("nmcli", &["general", "status"]).is_none() {
            Some("NetworkManager is installed but not running")
        } else {
            None
        }
    }

    const NETWORK_MANAGER_STEPS: &str = "Boxcar needs NetworkManager to be the program that runs this computer's network. It does not switch that for you, because doing so can cut your internet connection. Most desktop systems use it already; if yours does not, follow your system's guide for turning on NetworkManager, then open Boxcar again.";

    pub(crate) fn check_on(host: &dyn Host) -> Report {
        let needs = missing(host);
        let manager = network_manager(host);
        let mut report = Report {
            missing: needs.iter().map(|n| n.what.to_owned()).collect(),
            ..Report::default()
        };
        if !needs.is_empty() {
            match plan(host, &needs) {
                Plan::Install(family) => {
                    report.can_install = true;
                    report.manual = "Press Install and type your computer password. Only the programs listed are installed.".into();
                    if family == Family::Arch {
                        report.manual += " The rest of the system is not updated. If a download fails, update the system first:\n    sudo pacman -Syu";
                    }
                }
                Plan::ByHand(steps) => report.manual = steps,
            }
        }
        if let Some(what) = manager {
            report.missing.push(what.to_owned());
            if !report.manual.is_empty() {
                report.manual += "\n\n";
            }
            report.manual += NETWORK_MANAGER_STEPS;
        }
        report
    }

    pub(crate) fn install_on(host: &dyn Host) -> Outcome {
        let done = |ok, message: &str| Outcome {
            ok,
            message: message.to_owned(),
        };
        let needs = missing(host);
        if needs.is_empty() {
            let report = check_on(host);
            return if report.missing.is_empty() {
                done(true, "Everything Boxcar needs is installed.")
            } else {
                done(false, &report.manual)
            };
        }
        let family = match plan(host, &needs) {
            Plan::Install(family) => family,
            Plan::ByHand(steps) => return done(false, &steps),
        };
        let column = family as usize;
        let mut args: Vec<&str> = match family {
            Family::Arch => vec!["pacman", "-S", "--needed", "--noconfirm", "--"],
            Family::Debian => vec!["/bin/sh", "-c", APT, "boxcar-setup"],
            Family::Fedora => vec!["dnf", "install", "-y"],
            Family::Suse => vec!["zypper", "--non-interactive", "install", "--no-recommends"],
        };
        args.extend(needs.iter().map(|n| n.packages[column]));
        let ran = host.as_root(&args);
        match ran.code {
            Some(0) => {}
            // pkexec: 126 is a dismissed window, 127 is not authorised or no
            // way to ask.
            Some(126) => return done(false, "The password window was closed, so nothing was installed."),
            Some(127) => return done(false, "The computer did not let Boxcar install: the password was not accepted, or no password window could be shown (the desktop needs a polkit agent running)."),
            _ => {
                let lines: Vec<&str> = ran.errors.lines().filter(|l| !l.trim().is_empty()).collect();
                let tail = lines[lines.len().saturating_sub(3)..].join(" ");
                let advice = if family == Family::Arch {
                    "Update the system (sudo pacman -Syu), then try again."
                } else {
                    "Check the internet connection, close other software installers, then try again."
                };
                return done(false, &format!("The programs could not be installed. {advice} The system said: {tail}"));
            }
        }
        let left = check_on(host);
        if left.missing.is_empty() {
            done(true, "Installed. You can start the Wi-Fi network now.")
        } else {
            done(
                false,
                &format!("Still missing: {}.", left.missing.join(", ")),
            )
        }
    }

    #[cfg(target_os = "linux")]
    pub(super) struct Real;

    #[cfg(target_os = "linux")]
    impl Host for Real {
        fn has(&self, program: &str) -> bool {
            crate::linux::System::has(&crate::linux::Real, program)
        }

        fn run(&self, program: &str, args: &[&str]) -> Option<String> {
            crate::linux::System::run(&crate::linux::Real, program, args)
        }

        fn iwd_running(&self) -> bool {
            crate::linux::System::iwd_running(&crate::linux::Real)
        }

        fn read(&self, path: &str) -> Option<String> {
            std::fs::read_to_string(path).ok()
        }

        fn as_root(&self, args: &[&str]) -> Ran {
            use std::process::{Command, Stdio};
            let output = Command::new("pkexec")
                .args(args)
                // An AppImage's libraries must not leak into system programs.
                .env_remove("LD_LIBRARY_PATH")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .output();
            match output {
                Ok(o) => Ran {
                    code: o.status.code(),
                    errors: String::from_utf8_lossy(&o.stderr).into_owned(),
                },
                Err(e) => Ran {
                    code: None,
                    errors: e.to_string(),
                },
            }
        }
    }
}

#[cfg(test)]
mod tests;

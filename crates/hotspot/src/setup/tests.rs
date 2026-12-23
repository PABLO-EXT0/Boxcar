use std::{cell::RefCell, collections::HashSet};

use super::{
    linux::{Host, Ran},
    *,
};

struct Fake {
    release: &'static str,
    programs: RefCell<HashSet<&'static str>>,
    files: Vec<&'static str>,
    upgrades: Option<&'static str>,
    nm_running: bool,
    iwd: bool,
    code: Option<i32>,
    ran: RefCell<Vec<Vec<String>>>,
}

impl Fake {
    /// A system with everything but what iwd needs.
    fn new(release: &'static str, manager: &'static str) -> Self {
        Fake {
            release,
            programs: RefCell::new(
                ["nmcli", "pkexec", "flock", "nft", manager]
                    .into_iter()
                    .collect(),
            ),
            files: vec![],
            upgrades: None,
            nm_running: true,
            iwd: true,
            code: Some(0),
            ran: RefCell::default(),
        }
    }
}

impl Host for Fake {
    fn has(&self, program: &str) -> bool {
        self.programs.borrow().contains(program)
    }
    fn run(&self, program: &str, _: &[&str]) -> Option<String> {
        match program {
            "pacman" => self.upgrades.map(str::to_owned),
            _ => self.nm_running.then(String::new),
        }
    }
    fn iwd_running(&self) -> bool {
        self.iwd
    }
    fn read(&self, path: &str) -> Option<String> {
        if path == "/etc/os-release" {
            return Some(self.release.to_owned());
        }
        self.files.contains(&path).then(String::new)
    }
    fn as_root(&self, args: &[&str]) -> Ran {
        self.ran
            .borrow_mut()
            .push(args.iter().map(|a| a.to_string()).collect());
        if self.code == Some(0) {
            self.programs
                .borrow_mut()
                .extend(["dnsmasq", "hostapd", "iw", "ip"]);
        }
        Ran {
            code: self.code,
            errors: "error: failed retrieving file\n".into(),
        }
    }
}

const CACHY: &str = "NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n";

#[test]
fn each_family_installs_its_own_fixed_list() {
    for (release, manager, expected) in [
        (
            CACHY,
            "pacman",
            "pacman -S --needed --noconfirm -- dnsmasq hostapd iw iproute2",
        ),
        (
            "ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n",
            "apt-get",
            "boxcar-setup dnsmasq-base hostapd iw iproute2",
        ),
        (
            "ID=fedora\n",
            "dnf",
            "dnf install -y dnsmasq hostapd iw iproute",
        ),
        (
            "ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n",
            "zypper",
            "zypper --non-interactive install --no-recommends dnsmasq hostapd iw iproute2",
        ),
    ] {
        let host = Fake::new(release, manager);
        let report = check_on(&host);
        assert_eq!(report.missing.len(), 4, "{release}");
        assert!(report.can_install && host.ran.borrow().is_empty());
        let outcome = install_on(&host);
        assert!(outcome.ok, "{}", outcome.message);
        let ran = host.ran.borrow();
        assert_eq!(ran.len(), 1);
        assert!(ran[0].join(" ").ends_with(expected), "{:?}", ran[0]);
        assert_eq!(check_on(&host), Report::default());
    }
}

#[test]
fn what_only_the_apps_own_network_needs_is_not_asked_of_others() {
    let mut host = Fake::new(CACHY, "pacman");
    host.iwd = false;
    assert_eq!(check_on(&host).missing.len(), 1);
}

#[test]
fn arch_says_it_does_not_update_and_refuses_a_partial_upgrade() {
    let mut host = Fake::new(CACHY, "pacman");
    assert!(check_on(&host).manual.contains("not updated"));
    host.upgrades = Some("linux 1 -> 2 [ignored]\n");
    assert!(check_on(&host).can_install);
    host.upgrades = Some("glibc 2.40 -> 2.41\n");
    let report = check_on(&host);
    assert!(!report.can_install);
    assert!(report
        .manual
        .contains("\n    sudo pacman -Syu --needed dnsmasq hostapd iw iproute2"));
    assert!(!install_on(&host).ok);
    assert!(host.ran.borrow().is_empty());
}

#[test]
fn what_cannot_be_installed_gets_steps() {
    let unknown = Fake::new("ID=gentoo\n", "emerge");
    let locked = {
        let mut host = Fake::new("ID=bazzite\nID_LIKE=fedora\n", "dnf");
        host.files = vec!["/run/ostree-booted"];
        host
    };
    let nix = Fake::new("ID=nixos\n", "nix");
    let deck = Fake::new("ID=steamos\nID_LIKE=arch\n", "pacman");
    let micro = Fake::new(
        "ID=opensuse-microos\nID_LIKE=\"suse\"\n",
        "transactional-update",
    );
    let no_polkit = Fake::new("ID=debian\n", "apt-get");
    no_polkit.programs.borrow_mut().remove("pkexec");
    for (host, says) in [
        (unknown, "does not know"),
        (
            locked,
            "\n    rpm-ostree install dnsmasq hostapd iw iproute",
        ),
        (nix, "environment.systemPackages"),
        (deck, "SteamOS"),
        (micro, "\n    sudo transactional-update pkg install"),
        (no_polkit, "\n    sudo apt-get install pkexec dnsmasq-base"),
    ] {
        let report = check_on(&host);
        assert!(!report.can_install, "{says}");
        assert!(report.manual.contains(says), "{}", report.manual);
        assert!(!install_on(&host).ok && host.ran.borrow().is_empty());
    }
}

#[test]
fn network_manager_is_never_installed_or_switched_on_for_the_person() {
    let mut host = Fake::new(CACHY, "pacman");
    host.nm_running = false;
    let report = check_on(&host);
    assert!(report.missing.last().unwrap().contains("not running"));
    let outcome = install_on(&host);
    assert!(!outcome.ok && outcome.message.contains("NetworkManager"));
    assert!(!host.ran.borrow()[0].iter().any(|a| a.contains("etwork")));
    // Nothing left to install: the steps are all there is.
    assert!(install_on(&host).message.contains("NetworkManager"));
    assert_eq!(host.ran.borrow().len(), 1);
}

#[test]
fn failures_are_told_in_plain_words() {
    for (code, says) in [
        (Some(126), "closed"),
        (Some(127), "polkit agent"),
        (Some(1), "pacman -Syu"),
        (None, "failed retrieving file"),
    ] {
        let mut host = Fake::new(CACHY, "pacman");
        host.code = code;
        let outcome = install_on(&host);
        assert!(
            !outcome.ok && outcome.message.contains(says),
            "{}",
            outcome.message
        );
    }
}

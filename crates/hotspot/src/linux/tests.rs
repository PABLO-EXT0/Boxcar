use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use super::*;
use crate::Band;

#[derive(Default)]
struct Log {
    sent: Vec<String>,
    replies: VecDeque<Reply>,
    spawned: usize,
    dropped: usize,
}

#[derive(Default)]
struct Fake {
    log: Arc<Mutex<Log>>,
    missing: Option<&'static str>,
    devices: Option<&'static str>,
    radio: &'static str,
    ap: &'static str,
}

struct FakeHelper(Arc<Mutex<Log>>);

impl Helper for FakeHelper {
    fn send(&mut self, text: &str) -> io::Result<()> {
        self.0.lock().unwrap().sent.push(text.to_owned());
        Ok(())
    }
    fn receive(&mut self, _: Duration) -> Reply {
        let next = self.0.lock().unwrap().replies.pop_front();
        next.unwrap_or(Reply::TimedOut)
    }
}

impl Drop for FakeHelper {
    fn drop(&mut self) {
        self.0.lock().unwrap().dropped += 1;
    }
}

impl System for Fake {
    fn has(&self, program: &str) -> bool {
        self.missing != Some(program)
    }
    fn run(&self, _: &str, args: &[&str]) -> Option<String> {
        match args {
            ["-t", ..] => self.devices.map(str::to_owned),
            ["radio", ..] => Some(format!("{}\n", self.radio)),
            _ => Some(format!("{}\n", self.ap)),
        }
    }
    fn spawn_helper(&self) -> io::Result<Box<dyn Helper>> {
        self.log.lock().unwrap().spawned += 1;
        Ok(Box::new(FakeHelper(self.log.clone())))
    }
}

fn hotspot(replies: &[Reply]) -> (Linux<Fake>, Arc<Mutex<Log>>) {
    let fake = Fake {
        devices: Some("eth0:ethernet\np2p-dev-wlan0:wifi-p2p\nwlan0:wifi\n"),
        radio: "enabled",
        ap: "yes",
        ..Fake::default()
    };
    fake.log.lock().unwrap().replies = replies.iter().map(copy).collect();
    let log = fake.log.clone();
    (
        Linux {
            system: fake,
            helper: None,
            running: None,
        },
        log,
    )
}

fn copy(reply: &Reply) -> Reply {
    match reply {
        Reply::Line(line) => Reply::Line(line.clone()),
        Reply::Closed(code) => Reply::Closed(*code),
        Reply::TimedOut => Reply::TimedOut,
    }
}

fn line(text: &str) -> Reply {
    Reply::Line(text.to_owned())
}

#[test]
fn starts_stops_and_asks_for_the_password_only_once() {
    let (mut hotspot, log) = hotspot(&[
        line("ready 10.42.0.1 5"),
        line("stopped"),
        line("ready 10.42.0.1"),
    ]);
    let network = hotspot.start().unwrap();
    assert_eq!(network.address, Ipv4Addr::new(10, 42, 0, 1));
    assert_eq!(network.band, Some(Band::Ghz5));
    assert_eq!(
        log.lock().unwrap().sent[0],
        format!(
            "start\nwlan0\n{}\n{}\n",
            network.credentials.ssid, network.credentials.passphrase
        )
    );
    assert_eq!(hotspot.stop(), Ok(()));
    assert_eq!(hotspot.stop(), Ok(()));
    hotspot.start().unwrap();
    assert_eq!(log.lock().unwrap().spawned, 1);
}

#[test]
fn a_second_start_returns_the_running_network() {
    let (mut hotspot, log) = hotspot(&[line("ready 10.42.0.1")]);
    let first = hotspot.start().unwrap();
    assert_eq!(hotspot.start().unwrap(), first);
    assert_eq!(log.lock().unwrap().sent.len(), 1);
}

#[test]
fn a_dead_helper_is_replaced() {
    let (mut hotspot, log) = hotspot(&[
        line("ready 10.42.0.1"),
        Reply::Closed(None),
        line("ready 10.42.0.1"),
    ]);
    hotspot.start().unwrap();
    hotspot.start().unwrap();
    assert_eq!(log.lock().unwrap().spawned, 2);
}

#[test]
fn a_network_that_went_down_is_reported_once_without_a_new_password() {
    let (mut hotspot, log) = hotspot(&[
        line("ready 10.42.0.1"),
        Reply::TimedOut,
        line("lost"),
        line("ready 10.42.0.1"),
    ]);
    assert!(!hotspot.lost());
    let first = hotspot.start().unwrap();
    assert!(!hotspot.lost());
    assert!(hotspot.lost());
    assert!(!hotspot.lost());
    assert_eq!(hotspot.stop(), Ok(()));
    assert_ne!(hotspot.start().unwrap(), first);
    assert_eq!(log.lock().unwrap().spawned, 1);
    assert_eq!(log.lock().unwrap().sent.len(), 2);
}

#[test]
fn a_helper_that_ended_means_the_network_is_lost() {
    let (mut hotspot, log) = hotspot(&[line("ready 10.42.0.1"), Reply::Closed(None)]);
    hotspot.start().unwrap();
    assert!(hotspot.lost());
    assert_eq!(log.lock().unwrap().dropped, 1);
}

#[test]
fn a_late_lost_does_not_pass_for_an_answer() {
    let (mut hotspot, _) = hotspot(&[line("ready 10.42.0.1"), line("lost"), line("stopped")]);
    hotspot.start().unwrap();
    assert_eq!(hotspot.stop(), Ok(()));
}

#[test]
fn failures_have_their_own_reason() {
    for (reply, error) in [
        (line("fail firewall"), Error::CannotBlockInternet),
        (line("fail start"), Error::StartFailed),
        (line("fail address"), Error::NoAddress),
        (line("fail stop"), Error::StopFailed),
        (line("fail busy"), Error::Busy),
        (line("ready nonsense"), Error::NoAddress),
        (Reply::Closed(Some(126)), Error::PermissionDenied),
        (Reply::Closed(Some(127)), Error::PermissionDenied),
        (Reply::Closed(Some(1)), Error::StartFailed),
        (Reply::TimedOut, Error::StartFailed),
    ] {
        let (mut hotspot, _) = hotspot(&[reply]);
        assert_eq!(hotspot.start(), Err(error));
        assert_eq!(hotspot.stop(), Ok(()));
    }
}

#[test]
fn a_stop_that_fails_is_reported_and_closes_the_helper() {
    let (mut hotspot, log) = hotspot(&[line("ready 10.42.0.1"), line("fail stop")]);
    hotspot.start().unwrap();
    assert_eq!(hotspot.stop(), Err(Error::StopFailed));
    assert_eq!(log.lock().unwrap().dropped, 1);
}

#[test]
fn problems_are_found_before_any_password_prompt() {
    type Break = fn(&mut Fake);
    let cases: [(Break, Error); 9] = [
        (|f| f.missing = Some("nmcli"), Error::NoNetworkManager),
        (|f| f.missing = Some("nft"), Error::MissingTool("nft")),
        (|f| f.missing = Some("pkexec"), Error::MissingTool("pkexec")),
        (
            |f| f.missing = Some("dnsmasq"),
            Error::MissingTool("dnsmasq"),
        ),
        (|f| f.devices = None, Error::NoNetworkManager),
        (|f| f.devices = Some("eth0:ethernet\n"), Error::NoWifi),
        (|f| f.devices = Some("w;rm -rf:wifi\n"), Error::NoWifi),
        (|f| f.radio = "disabled", Error::WifiOff),
        (|f| f.ap = "no", Error::NotCapable),
    ];
    for (break_it, error) in cases {
        let (mut hotspot, log) = hotspot(&[]);
        break_it(&mut hotspot.system);
        assert_eq!(hotspot.start(), Err(error));
        assert_eq!(log.lock().unwrap().spawned, 0);
    }
}

/// The real root script, run without root against fake `nmcli` and `nft`.
#[cfg(target_os = "linux")]
mod guard {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;

    // Each fake records its call, and keeps its state as files.
    const NMCLI: &str = r#"#!/bin/sh
echo "nmcli $*" >>"$FAKE/calls"
case "$*" in
*"connection add"*"band a"*) [ -e "$FAKE/no-5ghz" ] && exit 2 ;;
*"connection add"*channel-width*) [ -e "$FAKE/no-width" ] && exit 2 ;;
*"connection show --active"*) [ -e "$FAKE/nm-down" ] && exit 8; [ -e "$FAKE/active" ] && echo boxcar-hotspot ;;
*"connection up"*) cat >"$FAKE/secret"; [ -e "$FAKE/fail-up" ] && exit 4; : >"$FAKE/active" ;;
*"connection down"*) [ -e "$FAKE/stuck" ] || rm -f "$FAKE/active" ;;
*IP4.ADDRESS*) echo 10.42.0.1/24 ;;
esac
exit 0
"#;
    const NFT: &str = r#"#!/bin/sh
echo "nft $*" >>"$FAKE/calls"
case "$1" in
-f) [ -e "$FAKE/fail-nft" ] && exit 1; cat >"$FAKE/rules" ;;
list) cat "$FAKE/rules" 2>/dev/null ;;
delete) rm "$FAKE/rules" 2>/dev/null ;;
esac
"#;

    struct Rig {
        dir: PathBuf,
        helper: Process,
    }

    impl Rig {
        fn new(name: &str, flags: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("boxcar-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            for (tool, text) in [("nmcli", NMCLI), ("nft", NFT)] {
                fs::write(dir.join(tool), text).unwrap();
                fs::set_permissions(dir.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
            }
            for flag in flags {
                fs::write(dir.join(flag), "").unwrap();
            }
            let path = format!("{}:/usr/bin:/bin", dir.display());
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", GUARD])
                .env("PATH", path)
                .env("FAKE", &dir)
                .env("BOXCAR_LOCK", dir.join("lock"))
                .env("BOXCAR_WATCH", "0.1");
            let helper = Process::spawn(command).unwrap();
            Self { dir, helper }
        }

        fn ask(&mut self, text: &str) -> Reply {
            self.helper.send(text).unwrap();
            self.helper.receive(Duration::from_secs(20))
        }

        fn start(&mut self) -> Reply {
            self.ask("start\nwlan0\nBoxcar-test\nsecretpassphrase\n")
        }

        fn has(&self, file: &str) -> bool {
            self.dir.join(file).exists()
        }

        fn calls(&self) -> String {
            fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
        }
    }

    fn wait_until(mut done: impl FnMut() -> bool) {
        for _ in 0..200 {
            if done() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out");
    }

    fn position(calls: &str, needle: &str) -> usize {
        calls.find(needle).unwrap_or_else(|| panic!("no {needle}"))
    }

    #[test]
    fn blocks_first_then_starts_and_removes_in_reverse() {
        let mut rig = Rig::new("order", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        let calls = rig.calls();
        assert!(position(&calls, "nft -f") < position(&calls, "connection up"));
        assert!(!calls.contains("secretpassphrase"));
        let secret = fs::read_to_string(rig.dir.join("secret")).unwrap();
        assert_eq!(secret, "802-11-wireless-security.psk:secretpassphrase\n");
        let rules = fs::read_to_string(rig.dir.join("rules")).unwrap();
        assert!(rules.contains("iifname \"wlan0\" drop"));
        assert!(rules.contains("oifname \"wlan0\" drop"));
        assert_eq!(rig.ask("stop\n"), line("stopped"));
        assert!(!rig.has("active") && !rig.has("rules"));
    }

    #[test]
    fn takes_everything_down_when_the_app_dies() {
        let mut rig = Rig::new("crash", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        let Rig { dir, helper } = rig;
        drop(helper); // closes both pipes, as a crash would
        wait_until(|| !dir.join("active").exists() && !dir.join("rules").exists());
    }

    #[test]
    fn refuses_to_start_if_it_cannot_block() {
        let mut rig = Rig::new("nft", &["fail-nft"]);
        assert_eq!(rig.start(), line("fail firewall"));
        assert!(!rig.calls().contains("connection up"));
    }

    #[test]
    fn a_failed_start_leaves_nothing_behind() {
        let mut rig = Rig::new("up", &["fail-up"]);
        assert_eq!(rig.start(), line("fail start"));
        assert!(!rig.has("rules"));
        assert!(rig.calls().contains("band bg"));
    }

    #[test]
    fn uses_5_ghz_and_falls_back_to_2_4() {
        let mut wide = Rig::new("wide", &[]);
        assert_eq!(wide.start(), line("ready 10.42.0.1 5"));
        assert!(wide
            .calls()
            .contains("channel 36 802-11-wireless.channel-width 80"));

        // An older NetworkManager does not know the width.
        let mut old = Rig::new("old", &["no-width"]);
        assert_eq!(old.start(), line("ready 10.42.0.1 5"));

        let mut slow = Rig::new("slow", &["no-5ghz"]);
        assert_eq!(slow.start(), line("ready 10.42.0.1 2.4"));
        assert!(slow.calls().contains("channel 149"));
        assert!(slow.calls().contains("band bg"));
    }

    #[test]
    fn keeps_blocking_if_the_network_will_not_stop() {
        let mut rig = Rig::new("stuck", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        fs::write(rig.dir.join("stuck"), "").unwrap();
        assert_eq!(rig.ask("stop\n"), line("fail stop"));
        assert!(rig.has("rules"));
        fs::write(rig.dir.join("nm-down"), "").unwrap();
        assert_eq!(rig.ask("stop\n"), line("fail stop"));
        assert!(rig.has("rules"));
    }

    #[test]
    fn takes_the_network_down_if_the_rules_vanish() {
        let mut rig = Rig::new("flush", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        fs::remove_file(rig.dir.join("rules")).unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(!rig.has("active"));
    }

    #[test]
    fn closes_and_reports_when_the_access_point_goes_down() {
        let mut rig = Rig::new("down", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        // What suspend, Wi-Fi off or choosing another network leave behind.
        fs::remove_file(rig.dir.join("active")).unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(!rig.has("rules"));
        assert!(rig.calls().contains("connection delete"));
        // The same helper starts it again.
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        assert!(rig.has("rules"));
    }

    #[test]
    fn reports_but_keeps_blocking_while_networkmanager_is_silent() {
        let mut rig = Rig::new("silent", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 5"));
        fs::write(rig.dir.join("nm-down"), "").unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(rig.has("rules"));
        fs::remove_file(rig.dir.join("nm-down")).unwrap();
        wait_until(|| !rig.has("rules") && !rig.has("active"));
    }

    #[test]
    fn only_one_at_a_time_and_bad_names_are_refused() {
        let mut first = Rig::new("lock", &[]);
        assert_eq!(first.start(), line("ready 10.42.0.1 5"));
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", GUARD])
            .env("BOXCAR_LOCK", first.dir.join("lock"));
        let mut second = Process::spawn(command).unwrap();
        assert_eq!(second.receive(Duration::from_secs(20)), line("fail busy"));
        assert_eq!(
            first.ask("start\nwlan0\" drop; x\nn\np\n"),
            line("fail start")
        );
    }
}

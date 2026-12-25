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
    iwd: bool,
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
    fn iwd_running(&self) -> bool {
        self.iwd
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
        line("ready 10.42.0.1 5 36 80"),
        line("stopped"),
        line("ready 10.42.0.1"),
    ]);
    let network = hotspot.start().unwrap();
    assert_eq!(network.address, Ipv4Addr::new(10, 42, 0, 1));
    let radio = network.radio.unwrap();
    assert_eq!(radio.band, Band::Ghz5);
    assert_eq!((radio.channel, radio.width_mhz), (Some(36), Some(80)));
    assert_eq!(
        log.lock().unwrap().sent[0],
        format!(
            "start\nwlan0\n{}\n{}\nnm\n",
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
fn a_radio_that_says_little_or_nothing() {
    let (mut hotspot, _) = hotspot(&[line("ready 10.42.0.1 2.4 0 0")]);
    let radio = hotspot.start().unwrap().radio.unwrap();
    assert_eq!(radio.describe(), "2.4 GHz");
    assert!(radio.warning().is_some());
}

#[test]
fn with_iwd_the_helper_runs_the_access_point_itself() {
    let (mut hotspot, log) = hotspot(&[line("ready 10.77.0.1 5 36 80")]);
    hotspot.system.iwd = true;
    hotspot.start().unwrap();
    assert!(log.lock().unwrap().sent[0].ends_with("\nown\n"));
}

#[test]
fn with_iwd_a_missing_program_is_named() {
    for tool in ["hostapd", "iw", "ip"] {
        let (mut hotspot, log) = hotspot(&[]);
        hotspot.system.iwd = true;
        hotspot.system.missing = Some(tool);
        assert_eq!(hotspot.start(), Err(Error::MissingTool(tool)));
        assert_eq!(log.lock().unwrap().spawned, 0);
    }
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
    use std::{fs, os::unix::fs::PermissionsExt, sync::OnceLock};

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
*"device set"*"managed yes"*) [ -e "$FAKE/nm-down" ] && exit 8 ;;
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

    const IW: &str = r#"#!/bin/sh
case "$*" in
*"interface add"*)
    echo "iw $*" >>"$FAKE/calls"
    [ -e "$FAKE/no-vif" ] && exit 1
    : >"$FAKE/vif" ;;
*" del") echo "iw $*" >>"$FAKE/calls"; rm -f "$FAKE/vif" ;;
*info)
    if [ -e "$FAKE/ap" ]; then
        width=20
        grep -q 'HT40' "$FAKE/conf" && width=40
        grep -q 'vht_oper_chwidth=1' "$FAKE/conf" && width=80
        channel=$(sed -n 's/^channel=//p' "$FAKE/conf")
        printf '\tssid %s\n\ttype AP\n\tchannel %s (1 MHz), width: %s MHz, center1: 1 MHz\n' \
            "$(sed -n 's/^ssid=//p' "$FAKE/conf")" "$channel" "$width"
    elif [ -e "$FAKE/active" ]; then
        printf '\ttype AP\n\tchannel 6 (2437 MHz), width: 40 MHz, center1: 2427 MHz\n'
    fi
    ;;
esac
exit 0
"#;
    const IP: &str = r#"#!/bin/sh
echo "ip $*" >>"$FAKE/calls"
case "$*" in
"link show dev boxcar0") [ -e "$FAKE/vif" ] ;;
esac
"#;
    const HOSTAPD: &str = r#"#!/bin/sh
echo "hostapd $*" >>"$FAKE/calls"
cat "$1" >"$FAKE/conf"
[ -e "$FAKE/no-hostapd" ] && exit 1
[ -e "$FAKE/no-exp7" ] && grep -q MAX-A-MPDU "$FAKE/conf" && exit 1
[ -e "$FAKE/no-ax" ] && grep -q ieee80211ax "$FAKE/conf" && exit 1
[ -e "$FAKE/no-5ghz" ] && grep -q hw_mode=a "$FAKE/conf" && exit 1
[ -e "$FAKE/flaky" ] && rm "$FAKE/flaky" && exit 1
trap 'rm -f "$FAKE/ap"; exit 0' TERM
echo $$ >"$FAKE/ap"
while :; do sleep 0.05; done
"#;
    const DNSMASQ: &str = r#"#!/bin/sh
echo "dnsmasq $*" >>"$FAKE/calls"
trap 'exit 0' TERM
while :; do sleep 0.05; done
"#;
    // A ufw and a firewalld that are on only when the test says so.
    const IPTABLES: &str = r#"#!/bin/sh
[ -e "$FAKE/ufw" ] || exit 1
shift 2
action=$1
case $action in -n) exit 0 ;; esac
# -C/-I/-D ufw-user-input -i <link> -p <protocol> --dport <port> ...
rule="$FAKE/ufw-$4-$8"
case $action in
-C) [ -e "$rule" ] ;;
-I) echo "iptables $*" >>"$FAKE/calls"; : >"$rule" ;;
-D) echo "iptables $*" >>"$FAKE/calls"; rm "$rule" ;;
esac
"#;
    const FIREWALL_CMD: &str = r#"#!/bin/sh
[ -e "$FAKE/firewalld" ] || exit 252
port() { printf '%s' "$FAKE/fw-${1#*=}-${2#*=}" | sed 's,\([0-9]\)/,\1-,'; }
case "$*" in
--state) ;;
--get-zone-of-interface=*) echo "no zone"; exit 2 ;;
--get-default-zone) echo public ;;
*--add-interface=*) [ -e "$FAKE/no-nm-shared" ] && exit 112; : >"$FAKE/zoned" ;;
*--remove-interface=*) rm "$FAKE/zoned" ;;
*--query-port=*) [ -e "$(port "$@")" ] ;;
*--add-port=*) : >"$(port "$@")" ;;
*--remove-port=*) rm "$(port "$@")" ;;
esac
"#;
    const IPV6: &str = "net/ipv6/conf/boxcar0";

    /// The fake programs, written once: writing a program while another test
    /// is starting one can make it fail with "text file busy".
    fn tools() -> &'static PathBuf {
        static TOOLS: OnceLock<PathBuf> = OnceLock::new();
        TOOLS.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("boxcar-{}-tools", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            for (tool, text) in [
                ("nmcli", NMCLI),
                ("nft", NFT),
                ("iw", IW),
                ("ip", IP),
                ("hostapd", HOSTAPD),
                ("dnsmasq", DNSMASQ),
                ("iptables", IPTABLES),
                ("firewall-cmd", FIREWALL_CMD),
            ] {
                fs::write(dir.join(tool), text).unwrap();
                fs::set_permissions(dir.join(tool), fs::Permissions::from_mode(0o755)).unwrap();
            }
            dir
        })
    }

    struct Rig {
        dir: PathBuf,
        helper: Process,
    }

    impl Rig {
        fn new(name: &str, flags: &[&str]) -> Self {
            tools();
            let dir = std::env::temp_dir().join(format!("boxcar-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            fs::create_dir_all(dir.join(IPV6)).unwrap();
            fs::write(dir.join(IPV6).join("disable_ipv6"), "0\n").unwrap();
            for flag in flags {
                fs::write(dir.join(flag), "").unwrap();
            }
            let path = format!("{}:/usr/bin:/bin", tools().display());
            let mut command = Command::new("/bin/sh");
            command
                .args(["-c", GUARD])
                .env("PATH", path)
                .env("FAKE", &dir)
                .env("BOXCAR_LOCK", dir.join("lock"))
                .env("BOXCAR_STATE", dir.join("state"))
                .env("BOXCAR_SYS", &dir)
                .env("BOXCAR_FIREWALL", dir.join("firewall"))
                .env("BOXCAR_WAIT", "30")
                .env("BOXCAR_WATCH", "0.1");
            let helper = Process::spawn(command).unwrap();
            Self { dir, helper }
        }

        fn ask(&mut self, text: &str) -> Reply {
            self.helper.send(text).unwrap();
            self.helper.receive(Duration::from_secs(20))
        }

        fn start(&mut self) -> Reply {
            self.ask("start\nwlan0\nBoxcar-test\nsecretpassphrase\nnm\n")
        }

        fn start_own(&mut self) -> Reply {
            self.ask("start\nwlan0\nBoxcar-test\nsecretpassphrase\nown\n")
        }

        fn read(&self, file: &str) -> String {
            fs::read_to_string(self.dir.join(file)).unwrap_or_default()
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
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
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
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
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
        assert_eq!(wide.start(), line("ready 10.42.0.1 2.4 6 40"));
        assert!(wide
            .calls()
            .contains("channel 36 802-11-wireless.channel-width 80"));

        // An older NetworkManager does not know the width.
        let mut old = Rig::new("old", &["no-width"]);
        assert_eq!(old.start(), line("ready 10.42.0.1 2.4 6 40"));

        let mut slow = Rig::new("slow", &["no-5ghz"]);
        assert_eq!(slow.start(), line("ready 10.42.0.1 2.4 6 40"));
        assert!(slow.calls().contains("channel 44"));
        assert!(!slow.calls().contains("channel 149"));
        assert!(slow.calls().contains("band bg"));
    }

    #[test]
    fn keeps_blocking_if_the_network_will_not_stop() {
        let mut rig = Rig::new("stuck", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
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
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
        fs::remove_file(rig.dir.join("rules")).unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(!rig.has("active"));
    }

    #[test]
    fn closes_and_reports_when_the_access_point_goes_down() {
        let mut rig = Rig::new("down", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
        // What suspend, Wi-Fi off or choosing another network leave behind.
        fs::remove_file(rig.dir.join("active")).unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(!rig.has("rules"));
        assert!(rig.calls().contains("connection delete"));
        // The same helper starts it again.
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
        assert!(rig.has("rules"));
    }

    #[test]
    fn reports_but_keeps_blocking_while_networkmanager_is_silent() {
        let mut rig = Rig::new("silent", &[]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
        fs::write(rig.dir.join("nm-down"), "").unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        assert!(rig.has("rules"));
        fs::remove_file(rig.dir.join("nm-down")).unwrap();
        wait_until(|| !rig.has("rules") && !rig.has("active"));
    }

    #[test]
    fn only_one_at_a_time_and_bad_names_are_refused() {
        let mut first = Rig::new("lock", &[]);
        assert_eq!(first.start(), line("ready 10.42.0.1 2.4 6 40"));
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", GUARD])
            .env("BOXCAR_LOCK", first.dir.join("lock"));
        let mut second = Process::spawn(command).unwrap();
        assert_eq!(second.receive(Duration::from_secs(20)), line("fail busy"));
        assert_eq!(
            first.ask("start\nwlan0\" drop; x\nn\np\nnm\n"),
            line("fail start")
        );
    }

    /// Everything the access point took has been given back.
    fn given_back(dir: &std::path::Path) -> bool {
        let calls = fs::read_to_string(dir.join("calls")).unwrap_or_default();
        !dir.join("state").exists()
            && !dir.join("ap").exists()
            && !dir.join("rules").exists()
            && !dir.join("vif").exists()
            && calls.contains("ip link set wlan0 up")
            && calls.contains("device set wlan0 managed yes")
    }

    #[test]
    fn runs_its_own_access_point_and_gives_the_card_back() {
        let mut rig = Rig::new("own", &[]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        let calls = rig.calls();
        let order = [
            "nft -f",
            "device set wlan0 managed no",
            "ip link set wlan0 down",
            "ip addr flush dev wlan0",
            "iw dev wlan0 interface add boxcar0 type __ap",
            "hostapd /dev/stdin",
            "ip addr add 10.77.0.1/24 dev boxcar0",
            "dnsmasq ",
        ]
        .map(|step| position(&calls, step));
        assert!(order.is_sorted(), "{calls}");
        assert!(!calls.contains("connection up"));
        assert!(!calls.contains("secretpassphrase"));
        assert!(calls.contains("--port=0") && calls.contains("--conf-file=/dev/null"));
        let conf = rig.read("conf");
        assert!(conf.contains("wpa_passphrase=secretpassphrase\n"));
        assert!(conf.contains("interface=boxcar0\n"));
        let rules = rig.read("rules");
        assert!(rules.contains("iifname \"boxcar0\" drop"));
        assert!(rules.contains("oifname \"boxcar0\" drop"));
        assert!(conf.contains("ieee80211ax=1") && !conf.contains("country_code"));
        assert_eq!(rig.read(&format!("{IPV6}/disable_ipv6")), "1\n");
        assert_eq!(rig.ask("stop\n"), line("stopped"));
        assert!(given_back(&rig.dir));
    }

    #[test]
    fn steps_down_until_the_card_accepts() {
        let mut rig = Rig::new("no-ax", &["no-ax"]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        assert!(!rig.read("conf").contains("ieee80211ax"));

        // A card that refuses the long bursts keeps 802.11ax and 80 MHz.
        let mut short = Rig::new("no-exp7", &["no-exp7"]);
        assert_eq!(short.start_own(), line("ready 10.77.0.1 5 36 80"));
        let conf = short.read("conf");
        assert!(conf.contains("ieee80211ax=1") && !conf.contains("MAX-A-MPDU"));

        // A first try that fails for no lasting reason costs no speed.
        let mut flaky = Rig::new("flaky", &["flaky"]);
        assert_eq!(flaky.start_own(), line("ready 10.77.0.1 5 36 80"));
        assert!(flaky.read("conf").contains("ieee80211ax=1"));
        assert!(flaky.read("conf").contains("[MAX-A-MPDU-LEN-EXP7]"));

        let mut slow = Rig::new("own-slow", &["no-5ghz"]);
        assert_eq!(slow.start_own(), line("ready 10.77.0.1 2.4 6 20"));
    }

    #[test]
    fn falls_back_to_networkmanager_if_the_access_point_will_not_run() {
        let mut no_vif = Rig::new("no-vif", &["no-vif"]);
        assert_eq!(no_vif.start_own(), line("ready 10.42.0.1 2.4 6 40"));

        let mut rig = Rig::new("fallback", &["no-hostapd"]);
        assert_eq!(rig.start_own(), line("ready 10.42.0.1 2.4 6 40"));
        assert!(rig.has("rules") && !rig.has("state") && !rig.has("vif"));
        assert!(rig.read("rules").contains("iifname \"wlan0\" drop"));
        let calls = rig.calls();
        assert!(position(&calls, "managed yes") < position(&calls, "connection up"));
    }

    #[test]
    fn gives_the_card_back_when_the_app_dies() {
        let mut rig = Rig::new("own-crash", &[]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        let Rig { dir, helper } = rig;
        drop(helper);
        wait_until(|| given_back(&dir));
    }

    #[test]
    fn gives_the_card_back_when_the_helper_is_killed() {
        let mut rig = Rig::new("own-killed", &[]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        rig.helper.child.kill().unwrap();
        wait_until(|| given_back(&rig.dir));
    }

    #[test]
    fn closes_and_reports_when_hostapd_ends() {
        let mut rig = Rig::new("own-down", &[]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        let pid = rig.read("ap");
        assert!(Command::new("kill")
            .args(["-9", pid.trim()])
            .status()
            .unwrap()
            .success());
        fs::remove_file(rig.dir.join("ap")).unwrap();
        assert_eq!(rig.helper.receive(Duration::from_secs(20)), line("lost"));
        wait_until(|| given_back(&rig.dir));
    }

    fn open(dir: &std::path::Path) -> Vec<String> {
        let mut found: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.unwrap().file_name().into_string().ok())
            .filter(|n| n.starts_with("ufw-") || n.starts_with("fw-") || n == "zoned")
            .collect();
        found.sort();
        found
    }

    #[test]
    fn opens_ufw_only_while_the_network_is_up() {
        let mut rig = Rig::new("ufw", &["ufw"]);
        assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
        assert_eq!(open(&rig.dir), ["ufw-wlan0-47800", "ufw-wlan0-67"]);
        // A reload of the firewall drops the rules; they come back.
        fs::remove_file(rig.dir.join("ufw-wlan0-47800")).unwrap();
        wait_until(|| rig.has("ufw-wlan0-47800"));
        assert_eq!(rig.ask("stop\n"), line("stopped"));
        assert!(open(&rig.dir).is_empty() && !rig.has("firewall"));
    }

    #[test]
    fn opens_firewalld_in_a_zone_of_the_network_and_closes_it() {
        let mut own = Rig::new("fw-own", &["firewalld"]);
        assert_eq!(own.start_own(), line("ready 10.77.0.1 5 36 80"));
        assert_eq!(
            open(&own.dir),
            ["fw-nm-shared-47800-tcp", "fw-nm-shared-67-udp", "zoned"]
        );
        assert_eq!(own.ask("stop\n"), line("stopped"));
        assert!(open(&own.dir).is_empty());

        let mut old = Rig::new("fw-default", &["firewalld", "no-nm-shared"]);
        // Open before, so it is not Boxcar's to close.
        fs::write(old.dir.join("fw-public-67-udp"), "").unwrap();
        assert_eq!(old.start(), line("ready 10.42.0.1 2.4 6 40"));
        assert_eq!(open(&old.dir), ["fw-public-47800-tcp", "fw-public-67-udp"]);
        assert_eq!(old.ask("stop\n"), line("stopped"));
        assert_eq!(open(&old.dir), ["fw-public-67-udp"]);
    }

    #[test]
    fn closes_the_ports_after_a_crash() {
        for (name, kill) in [("fw-crash", false), ("fw-killed", true)] {
            let mut rig = Rig::new(name, &["ufw", "firewalld"]);
            assert_eq!(rig.start(), line("ready 10.42.0.1 2.4 6 40"));
            assert!(!open(&rig.dir).is_empty());
            if kill {
                rig.helper.child.kill().unwrap();
            }
            let Rig { dir, helper } = rig;
            drop(helper);
            wait_until(|| open(&dir).is_empty() && !dir.join("firewall").exists());
        }
    }

    #[test]
    fn keeps_blocking_until_the_card_is_given_back() {
        let mut rig = Rig::new("own-stuck", &[]);
        assert_eq!(rig.start_own(), line("ready 10.77.0.1 5 36 80"));
        fs::write(rig.dir.join("nm-down"), "").unwrap();
        assert_eq!(rig.ask("stop\n"), line("fail stop"));
        assert!(rig.has("rules") && rig.has("state"));
        fs::remove_file(rig.dir.join("nm-down")).unwrap();
        assert_eq!(rig.ask("stop\n"), line("stopped"));
        assert!(given_back(&rig.dir));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_port_the_script_opens_is_the_apps() {
    assert!(GUARD.contains(&format!("\nPORT={}\n", crate::PORT)));
}

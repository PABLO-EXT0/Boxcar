use std::sync::{Arc, Mutex};

use super::*;

const PASSWORD: &str = r" pa ss\word ";

/// A pretend NetworkManager.
struct State {
    calls: Vec<Vec<String>>,
    inputs: Vec<String>,
    devices: &'static str,
    radio: &'static str,
    seen: Vec<&'static str>,
    scan_fails: bool,
    add_error: Option<(i32, &'static str)>,
    up_error: Option<(i32, &'static str)>,
    address: &'static str,
    profile: bool,
    up: bool,
    status_code: i32,
    pauses: usize,
    forgotten: Vec<String>,
}

#[derive(Clone)]
struct Fake(Arc<Mutex<State>>);

fn output(code: i32, out: &str, err: &str) -> Option<Output> {
    Some(Output {
        code: Some(code),
        out: out.to_owned(),
        err: err.to_owned(),
    })
}

impl System for Fake {
    fn has(&self, _: &str) -> bool {
        true
    }

    fn pause(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).pauses += 1;
    }

    fn run(&self, program: &str, args: &[&str], input: Option<&str>) -> Option<Output> {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if program == "id" {
            return output(0, "sam\n", "");
        }
        if program == "iwctl" {
            state.forgotten.push(args.join(" "));
            return output(0, "", "");
        }
        state
            .calls
            .push(args.iter().map(|a| a.to_string()).collect());
        state.inputs.extend(input.map(str::to_owned));
        match args {
            ["-t", "-f", "DEVICE,TYPE,STATE", ..] => output(0, state.devices, ""),
            ["radio", ..] => output(0, state.radio, ""),
            ["-t", "-f", "UUID,DEVICE", ..] => output(0, "u-home:wlan0\nu-lan:eth0\n", ""),
            ["-t", "-f", "SSID", ..] if state.scan_fails => output(1, "", "not allowed"),
            ["-t", "-f", "SSID", ..] => output(0, &state.seen.join("\n"), ""),
            ["connection", "add", ..] => match state.add_error {
                Some((code, err)) => output(code, "", err),
                None => {
                    state.profile = true;
                    output(0, "", "")
                }
            },
            ["connection", "delete", ..] => {
                let code = if state.profile { 0 } else { 10 };
                (state.profile, state.up) = (false, false);
                output(code, "", "")
            }
            ["--wait", "30", ..] => match state.up_error {
                Some((code, err)) => output(code, "", err),
                None => {
                    state.up = true;
                    output(0, "", "")
                }
            },
            ["--wait", "0", ..] => output(0, "", ""),
            ["-g", "IP4.ADDRESS", ..] => output(0, state.address, ""),
            ["-g", "IP4.GATEWAY", ..] => output(0, "\n", ""),
            ["-t", "-f", "DHCP4", ..] => output(
                0,
                "DHCP4.OPTION[1]:dhcp_lease_time = 600\n\
                 DHCP4.OPTION[2]:dhcp_server_identifier = 192.168.49.1\n",
                "",
            ),
            ["-t", "-f", "GENERAL.STATE,GENERAL.CONNECTION", ..] => {
                let status = if state.up {
                    "GENERAL.STATE:100 (connected)\nGENERAL.CONNECTION:boxcar-join\n"
                } else {
                    "GENERAL.STATE:100 (connected)\nGENERAL.CONNECTION:Home\n"
                };
                output(state.status_code, status, "")
            }
            _ => panic!("unexpected nmcli {args:?}"),
        }
    }
}

fn joiner() -> (Linux<Fake>, Arc<Mutex<State>>) {
    let state = Arc::new(Mutex::new(State {
        calls: Vec::new(),
        inputs: Vec::new(),
        devices: "eth0:ethernet:connected\nwlan0:wifi:connected\n",
        radio: "enabled\n",
        seen: vec!["Home", "DIRECT-bx-ab3k", r"a\:b\\c"],
        scan_fails: false,
        add_error: None,
        up_error: None,
        address: "192.168.49.57/24\n",
        profile: false,
        up: false,
        status_code: 0,
        pauses: 0,
        forgotten: Vec::new(),
    }));
    let system = Fake(state.clone());
    (Linux { system, link: None }, state)
}

fn calls(state: &Arc<Mutex<State>>, start: &[&str]) -> Vec<Vec<String>> {
    let state = state.lock().unwrap();
    let matching = state
        .calls
        .iter()
        .filter(|c| c.len() >= start.len() && c.iter().zip(start).all(|(a, b)| a == b));
    matching.cloned().collect()
}

#[test]
fn joins_and_keeps_the_password_out_of_every_argument() {
    let (mut joiner, state) = joiner();
    let joined = joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    assert_eq!(joined.local, Ipv4Addr::new(192, 168, 49, 57));
    assert_eq!(joined.host, Ipv4Addr::new(192, 168, 49, 1));
    assert!(joiner.is_joined());
    let state_now = state.lock().unwrap();
    assert!(state_now
        .calls
        .iter()
        .flatten()
        .all(|a| !a.contains("pa ss") && !a.contains("word ")));
    assert_eq!(
        state_now.inputs,
        ["802-11-wireless-security.psk:\\040pa\\040ss\\\\word\\040\n"]
    );
    drop(state_now);
    let add = calls(&state, &["connection", "add", "save", "no"]).remove(0);
    for pair in [
        ["con-name", "boxcar-join"],
        ["autoconnect", "no"],
        ["ssid", "DIRECT-bx-ab3k"],
        ["ipv4.never-default", "yes"],
        ["ipv4.ignore-auto-dns", "yes"],
        ["ipv4.ignore-auto-routes", "yes"],
        ["ipv6.never-default", "yes"],
        ["wifi-sec.psk-flags", "2"],
        ["connection.permissions", "user:sam"],
    ] {
        assert!(add.windows(2).any(|w| w == pair), "{pair:?}");
    }
}

#[test]
fn leaving_deletes_the_profile_and_goes_back() {
    let (mut joiner, state) = joiner();
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    joiner.leave();
    assert!(!joiner.is_joined());
    assert!(!state.lock().unwrap().profile);
    let back = calls(&state, &["--wait", "0"]);
    assert_eq!(back.len(), 1);
    assert!(back[0].contains(&"u-home".to_owned()));
    let before = state.lock().unwrap().calls.len();
    joiner.leave();
    assert_eq!(state.lock().unwrap().calls.len(), before);
}

#[test]
fn dropping_it_leaves() {
    let (mut joiner, state) = joiner();
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    drop(joiner);
    assert!(!state.lock().unwrap().profile);
}

#[test]
fn a_network_the_user_left_is_not_taken_back() {
    let (mut joiner, state) = joiner();
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    state.lock().unwrap().up = false;
    joiner.leave();
    assert!(calls(&state, &["--wait", "0"]).is_empty());
}

#[test]
fn a_lost_link_is_reported_once() {
    let (mut joiner, state) = joiner();
    assert!(!joiner.lost());
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    assert!(!joiner.lost());
    // A question that fails is not a lost link.
    state.lock().unwrap().status_code = 1;
    assert!(!joiner.lost());
    state.lock().unwrap().status_code = 0;
    state.lock().unwrap().up = false;
    assert!(joiner.lost());
    assert!(!joiner.lost());
    assert!(!state.lock().unwrap().profile);
}

#[test]
fn a_stale_profile_goes_before_the_next_join() {
    let (mut joiner, state) = joiner();
    state.lock().unwrap().profile = true;
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    let state = state.lock().unwrap();
    let at = |word| {
        state
            .calls
            .iter()
            .position(|c| c.contains(&String::from(word)))
    };
    assert!(at("delete").unwrap() < at("add").unwrap());
}

#[test]
fn escaped_names_are_found() {
    let (mut joiner, _) = joiner();
    assert!(joiner.join(r"a:b\c", PASSWORD).is_ok());
}

#[test]
fn a_network_that_is_not_there_is_not_tried() {
    let (mut joiner, state) = joiner();
    assert_eq!(joiner.join("Nowhere", PASSWORD), Err(Error::NoSuchNetwork));
    assert_eq!(state.lock().unwrap().pauses, SCANS - 1);
    assert!(calls(&state, &["connection", "add"]).is_empty());
    state.lock().unwrap().scan_fails = true;
    assert!(joiner.join("Nowhere", PASSWORD).is_ok());
}

#[test]
fn failures_have_their_own_reason_and_leave_no_profile() {
    let cases = [
        (
            (
                4,
                "Error: Connection activation failed: Secrets were required, but not provided",
            ),
            Error::WrongPassword,
        ),
        (
            (
                4,
                "Error: Connection activation failed: The Wi-Fi network could not be found",
            ),
            Error::NoSuchNetwork,
        ),
        (
            (4, "Error: Not authorized to control networking."),
            Error::JoinNotAllowed,
        ),
        (
            (
                4,
                "Error: Connection activation failed: IP configuration could not be reserved",
            ),
            Error::NoJoinAddress,
        ),
        (
            (3, "Error: Timeout expired (30 seconds)"),
            Error::JoinFailed,
        ),
        (
            (8, "Error: NetworkManager is not running."),
            Error::NoNetworkManager,
        ),
    ];
    for (failure, error) in cases {
        let (mut joiner, state) = joiner();
        state.lock().unwrap().up_error = Some(failure);
        assert_eq!(joiner.join("DIRECT-bx-ab3k", PASSWORD), Err(error));
        assert!(!joiner.is_joined());
        assert!(!state.lock().unwrap().profile);
        assert_eq!(calls(&state, &["--wait", "0"]).len(), 1);
    }
    let (mut joiner, state) = joiner();
    state.lock().unwrap().add_error = Some((1, "Error: Insufficient privileges"));
    assert_eq!(
        joiner.join("DIRECT-bx-ab3k", PASSWORD),
        Err(Error::JoinNotAllowed)
    );
}

#[test]
fn no_address_means_not_joined() {
    let (mut joiner, state) = joiner();
    state.lock().unwrap().address = "\n";
    assert_eq!(
        joiner.join("DIRECT-bx-ab3k", PASSWORD),
        Err(Error::NoJoinAddress)
    );
    assert!(!state.lock().unwrap().profile);
}

#[test]
fn the_card_is_checked_first_and_an_idle_one_is_preferred() {
    for (devices, radio, error) in [
        ("eth0:ethernet:connected\n", "enabled", Error::NoWifi),
        ("wlan0:wifi:unmanaged\n", "enabled", Error::NoWifi),
        ("wlan0:wifi:unavailable\n", "disabled", Error::WifiOff),
    ] {
        let (mut joiner, state) = joiner();
        (state.lock().unwrap().devices, state.lock().unwrap().radio) = (devices, radio);
        assert_eq!(joiner.join("DIRECT-bx-ab3k", PASSWORD), Err(error));
    }
    let (mut joiner, state) = joiner();
    state.lock().unwrap().devices = "wlan0:wifi:connected\nwlan1:wifi:disconnected\n";
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    assert!(calls(&state, &["connection", "add"])[0].contains(&"wlan1".to_owned()));
}

#[test]
fn what_iwd_remembers_of_a_boxcar_network_is_forgotten() {
    let (mut joiner, state) = joiner();
    joiner.join("DIRECT-bx-ab3k", PASSWORD).unwrap();
    joiner.leave();
    assert_eq!(
        state.lock().unwrap().forgotten,
        ["known-networks DIRECT-bx-ab3k forget"]
    );
    // Any other network the person knows is not ours to forget.
    joiner.join(r"a:b\c", PASSWORD).unwrap();
    joiner.leave();
    assert_eq!(state.lock().unwrap().forgotten.len(), 1);
}

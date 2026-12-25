# Runs as root (through pkexec) for as long as the app is open, so the password
# is asked once. It owns the whole network: the firewall rules go in before the
# network comes up and come out only after it is down. If the app dies, its end
# of the pipe closes and this takes everything down.
#
# Commands on stdin: "start" followed by four lines (interface, network name,
# passphrase, "nm" or "own"), or "stop". Answers on stdout:
# "ready <ip> <5|2.4> <channel> <width in MHz>" (0 where not known), "stopped",
# "fail <reason>"; and "lost", unasked, if the network goes down by itself.
# A ufw or firewalld firewall on this computer is opened for the phone (its
# address request and the app's port) only while the network is up. What was
# opened is noted in /run, and every rule is one a restart forgets.
#
# Nothing from stdin is ever run as code, and the passphrase is never an
# argument of a program.
#
# "nm" asks NetworkManager for the hotspot. "own" is for NetworkManager with
# iwd, which can only make a slow one: the card is taken from NetworkManager
# for as long as the network is up, and hostapd and dnsmasq run an added
# interface on it. Nothing permanent is changed and no file is kept; what to
# give back is noted in /run.
export LC_ALL=C
trap '' PIPE

NAME=boxcar-hotspot
TABLE=boxcar_hotspot
LOCK=${BOXCAR_LOCK:-/run/boxcar-hotspot.lock}
STATE=${BOXCAR_STATE:-/run/boxcar-hotspot.state}
FIREWALL=${BOXCAR_FIREWALL:-/run/boxcar-hotspot.firewall}
# The app's port; the crate's PORT.
PORT=47800
SYS=${BOXCAR_SYS:-/proc/sys}
# The added interface. iwd leaves alone what appears after it has started.
OWN_LINK=boxcar0
OWN_ADDRESS=10.77.0.1
IFACE=
# The interface that carries the network.
LINK=
WATCH=
MODE=
AP=
DHCP=

say() { printf '%s\n' "$1" 2>/dev/null; }

# KILL, because TERM is lost if it arrives while the shell is still setting the
# watch up.
stop_watch() {
    if [ -n "$WATCH" ]; then
        kill -9 "$WATCH" 2>/dev/null
        wait "$WATCH" 2>/dev/null
    fi
    WATCH=
}

# True only if both directions are dropped for the interface.
blocked() {
    rules=$(nft list table inet "$TABLE" 2>/dev/null) || return 1
    case $rules in *"iifname \"$LINK\" drop"*) ;; *) return 1 ;; esac
    case $rules in *"oifname \"$LINK\" drop"*) return 0 ;; esac
    return 1
}

valid_interface() {
    case $1 in '' | . | .. | *[!A-Za-z0-9_.-]*) return 1 ;; esac
}

# True while process $1 is the program $2 and has not ended.
alive() {
    case $1 in '' | *[!0-9]*) return 1 ;; esac
    [ "$(cat "/proc/$1/comm" 2>/dev/null)" = "$2" ] || return 1
    case $(cat "/proc/$1/stat" 2>/dev/null) in *') Z '*) return 1 ;; esac
}

end_process() {
    alive "$1" "$2" || return 0
    kill "$1" 2>/dev/null
    tries=0
    while alive "$1" "$2"; do
        tries=$((tries + 1))
        [ "$tries" -eq 30 ] && kill -9 "$1" 2>/dev/null
        [ "$tries" -ge 50 ] && return 1
        sleep 0.1
    done
}

# What restore needs, should this process be killed.
note() {
    (umask 077 && printf '%s\n%s\n%s\n' "$IFACE" "$AP" "$DHCP" >"$STATE")
}

exists() {
    ip link show dev "$1" >/dev/null 2>&1
}

# Takes the card from NetworkManager, at run time only, and adds the interface
# for the access point. The card itself stays down, so that iwd neither scans
# nor connects with it meanwhile.
release() {
    AP=
    DHCP=
    note || return 1
    nmcli device set "$IFACE" managed no >/dev/null 2>&1 || return 1
    ip link set "$IFACE" down >/dev/null 2>&1 || return 1
    # NetworkManager leaves the old network's address and routes behind.
    ip addr flush dev "$IFACE" >/dev/null 2>&1
    iw dev "$OWN_LINK" del >/dev/null 2>&1
    iw dev "$IFACE" interface add "$OWN_LINK" type __ap >/dev/null 2>&1 || return 1
    nmcli device set "$OWN_LINK" managed no >/dev/null 2>&1
    # The phone needs IPv4 only.
    echo 1 2>/dev/null >"$SYS/net/ipv6/conf/$OWN_LINK/disable_ipv6"
    return 0
}

# Ends the two programs and gives the card back. Does nothing if it was not
# taken. False if it could not all be done; the note stays for another try.
restore() {
    [ -f "$STATE" ] || return 0
    dev= ap= dhcp=
    { IFS= read -r dev; IFS= read -r ap; IFS= read -r dhcp; } <"$STATE"
    end_process "$ap" hostapd || return 1
    end_process "$dhcp" dnsmasq || return 1
    iw dev "$OWN_LINK" del >/dev/null 2>&1
    exists "$OWN_LINK" && return 1
    # A card that has been unplugged has nothing to give back.
    if valid_interface "$dev" && exists "$dev"; then
        ip link set "$dev" up >/dev/null 2>&1
        nmcli device set "$dev" managed yes >/dev/null 2>&1 || return 1
    fi
    rm -f "$STATE"
}

# $1 ssid, $2 passphrase, $3 hw_mode, $4 channel, $5 further hostapd lines.
# hostapd reads its settings from a pipe, so no file holds the passphrase. No
# country is set: the system's own rules say which channels may be used.
run_hostapd() {
    hostapd /dev/stdin >/dev/null 2>&1 9>&- <<CONF &
interface=$LINK
driver=nl80211
ssid=$1
wpa=2
wpa_key_mgmt=WPA-PSK
rsn_pairwise=CCMP
wpa_passphrase=$2
hw_mode=$3
channel=$4
wmm_enabled=1
ieee80211n=1
$5
CONF
    AP=$!
    note
    tries=0
    while [ "$tries" -lt "${BOXCAR_WAIT:-150}" ]; do
        case $(iw dev "$LINK" info 2>/dev/null) in
        *"ssid $1"*"type AP"*"channel "*) return 0 ;;
        esac
        # Gone, or not yet started under its own name.
        [ "$tries" -gt 5 ] && ! alive "$AP" hostapd && break
        tries=$((tries + 1))
        sleep 0.1
    done
    end_process "$AP" hostapd
    return 1
}

# Channels 36 to 48 are the 5 GHz ones that nearly every country allows indoors
# with no radar check. Widest first; hostapd refuses what the card or the
# country setting does not allow, and then the next is tried.
# MAX-A-MPDU-LEN-EXP7: hostapd announces only the extras listed here. Without
# this one the phone may pack no more than 8 KB into each burst it sends.
start_hostapd() {
    ht='ht_capab=[HT40+]'
    short='ht_capab=[HT40+][SHORT-GI-20][SHORT-GI-40]
vht_capab=[SHORT-GI-80][MAX-A-MPDU-LEN-EXP7]'
    ac='ieee80211ac=1
vht_oper_chwidth=1
vht_oper_centr_freq_seg0_idx=42'
    ax='ieee80211ax=1
he_oper_chwidth=1
he_oper_centr_freq_seg0_idx=42'
    # The best is tried twice: a first try can fail for no lasting reason.
    for again in 1 2; do
        run_hostapd "$1" "$2" a 36 "$short
$ac
$ax" && return
    done
    run_hostapd "$1" "$2" a 36 "$short
$ac" && return
    # A card that refuses one of the extras still gets 802.11ax without them.
    run_hostapd "$1" "$2" a 36 "$ht
$ac
$ax" && return
    run_hostapd "$1" "$2" a 36 "$ht
$ac" && return
    run_hostapd "$1" "$2" a 36 "$ht" && return
    run_hostapd "$1" "$2" a 36 "" && return
    for channel in 6 1 11; do
        run_hostapd "$1" "$2" g "$channel" "" && return
    done
    return 1
}

# The network run by this script itself. The phone gets an address and nothing
# else: no name server answers and nothing is forwarded.
start_own() {
    release || return 1
    start_hostapd "$1" "$2" || return 1
    ip addr add "$OWN_ADDRESS/24" dev "$LINK" >/dev/null 2>&1 || return 1
    dnsmasq --keep-in-foreground --conf-file=/dev/null --pid-file= --port=0 \
        --interface="$LINK" --bind-interfaces --except-interface=lo \
        --dhcp-authoritative --leasefile-ro \
        --dhcp-range=10.77.0.10,10.77.0.99,255.255.255.0,12h \
        --dhcp-option=3,"$OWN_ADDRESS" --dhcp-option=6,"$OWN_ADDRESS" \
        </dev/null >/dev/null 2>&1 9>&- &
    DHCP=$!
    note
    sleep 0.5
    alive "$DHCP" dnsmasq
}

# Notes one thing opened, before it is opened.
note_firewall() {
    grep -qxF "$1" "$FIREWALL" 2>/dev/null && return 0
    (umask 077 && printf '%s\n' "$1" >>"$FIREWALL")
}

# $1 -C, -I or -D, $2 interface, $3 protocol, $4 port. The chain exists only
# while ufw is on; the rule is not saved by ufw, so a restart forgets it.
ufw_rule() {
    iptables -w 5 "$1" ufw-user-input -i "$2" -p "$3" --dport "$4" \
        -m comment --comment "$NAME" -j ACCEPT >/dev/null 2>&1
}

# Run-time (not permanent) rules only. Safe to repeat: a firewall that was
# reloaded gets them again, and what was already open is left as the person's.
open_ports() {
    if iptables -w 5 -n -L ufw-user-input >/dev/null 2>&1; then
        note_firewall "ufw $LINK" || return 0
        for rule in "udp 67" "tcp $PORT"; do
            # shellcheck disable=SC2086
            ufw_rule -C "$LINK" $rule || ufw_rule -I "$LINK" $rule
        done
    fi
    firewall-cmd --state >/dev/null 2>&1 || return 0
    zone=$(firewall-cmd --get-zone-of-interface="$LINK" 2>/dev/null) || zone=
    if [ -z "$zone" ]; then
        # The zone NetworkManager uses for shared networks, so that nothing
        # opens on the computer's other networks.
        if firewall-cmd --zone=nm-shared --add-interface="$LINK" >/dev/null 2>&1; then
            zone=nm-shared
            note_firewall "link $zone $LINK"
        else
            zone=$(firewall-cmd --get-default-zone 2>/dev/null) || return 0
        fi
    fi
    for port in 67/udp "$PORT/tcp"; do
        firewall-cmd --zone="$zone" --query-port="$port" >/dev/null 2>&1 && continue
        note_firewall "port $zone $port" || continue
        firewall-cmd --zone="$zone" --add-port="$port" >/dev/null 2>&1
    done
}

# Removes exactly what open_ports noted.
close_ports() {
    [ -f "$FIREWALL" ] || return 0
    while read -r kind first second; do
        case $kind in
        ufw)
            ufw_rule -D "$first" udp 67
            ufw_rule -D "$first" tcp "$PORT"
            ;;
        port) firewall-cmd --zone="$first" --remove-port="$second" >/dev/null 2>&1 ;;
        link) firewall-cmd --zone="$first" --remove-interface="$second" >/dev/null 2>&1 ;;
        esac
    done <"$FIREWALL"
    rm -f "$FIREWALL"
}

# Takes the network down, then the rules. The rules stay if the network might
# still be up.
close_network() {
    stop_watch
    close_ports
    restore || return 1
    nmcli connection down id "$NAME" >/dev/null 2>&1
    nmcli connection delete id "$NAME" >/dev/null 2>&1
    active=$(nmcli -t -f NAME connection show --active 2>/dev/null) || return 1
    printf '%s\n' "$active" | grep -qx "$NAME" && return 1
    nft delete table inet "$TABLE" >/dev/null 2>&1
    return 0
}

block() {
    nft -f - >/dev/null 2>&1 <<RULES
table inet $TABLE
delete table inet $TABLE
table inet $TABLE {
    chain forward {
        type filter hook forward priority -100; policy accept;
        iifname "$LINK" drop
        oifname "$LINK" drop
    }
    chain input {
        type filter hook input priority -100; policy accept;
        iifname "$LINK" udp dport 53 drop
        iifname "$LINK" tcp dport 53 drop
    }
}
RULES
}

# False only if NetworkManager answers and the network is not among the active
# ones, or if it has not answered for several looks in a row.
still_up() {
    if active=$(nmcli -t -f NAME connection show --active 2>/dev/null); then
        unanswered=0
        printf '%s\n' "$active" | grep -qx "$NAME"
    else
        unanswered=$((unanswered + 1))
        [ "$unanswered" -lt 5 ]
    fi
}

# The same question for the network this script runs.
own_still_up() {
    alive "$AP" hostapd && alive "$DHCP" dnsmasq || return 1
    case $(iw dev "$LINK" info 2>/dev/null) in
    *"type AP"*"channel "*) unanswered=0 ;;
    *) unanswered=$((unanswered + 1)) ;;
    esac
    [ "$unanswered" -lt 3 ]
}

network_up() {
    if [ "$MODE" = own ]; then own_still_up; else still_up; fi
}

# Not "kill -0", which still answers for a killed helper that nobody has
# collected yet. ($$ is the helper, also inside the watch.)
helper_alive() {
    case $(cat "/proc/$$/stat" 2>/dev/null) in '' | *') Z '*) return 1 ;; esac
}

# Suspend, Wi-Fi switched off or another network chosen take the access point
# down; a firewall service restarting can flush the rules. Either way the
# network is closed, the rules come out once it is down, and the app is told.
watch() {
    unanswered=0
    ticks=0
    while sleep "${BOXCAR_WATCH:-1}"; do
        # If the helper was killed, take everything down in its place. The
        # lock shows that no newer helper has taken over.
        if ! helper_alive; then
            exec >/dev/null
            exec 9>"$LOCK" && flock -n 9 || break
            until close_network; do sleep "${BOXCAR_WATCH:-1}"; done
            break
        fi
        if network_up && blocked; then
            ticks=$((ticks + 1))
            [ $((ticks % 5)) -eq 0 ] && open_ports
            continue
        fi
        close_network
        closed=$?
        say "lost"
        # The network may still be up: keep the rules and keep trying.
        while [ "$closed" -ne 0 ] && sleep "${BOXCAR_WATCH:-1}" && helper_alive; do
            close_network
            closed=$?
        done
        break
    done
}

# 5 GHz is much faster than 2.4 GHz, but not every card or country allows
# hosting there. Channel 36 (and 44 beside it) needs no radar check and is
# allowed indoors nearly everywhere; 80 MHz is tried first. Sets BAND to what
# was asked for.
start_radio() {
    if [ "$(nmcli -g WIFI-PROPERTIES.5GHZ device show "$IFACE" 2>/dev/null)" != no ]; then
        BAND=5
        for channel in 36 44; do
            bring_up "$1" "$2" a "$channel" 80 15 && return
            bring_up "$1" "$2" a "$channel" "" 15 && return
        done
    fi
    BAND=2.4
    bring_up "$1" "$2" bg "" "" 30
}

# $1 ssid, $2 passphrase, $3 band, $4 channel or empty, $5 width or empty,
# $6 seconds to wait
bring_up() {
    nmcli connection delete id "$NAME" >/dev/null 2>&1
    radio="802-11-wireless.band $3"
    [ -n "$4" ] && radio="$radio 802-11-wireless.channel $4"
    # NetworkManager 1.50 and later; an older one refuses the whole profile.
    [ -n "$5" ] && radio="$radio 802-11-wireless.channel-width $5"
    # $radio is made of fixed strings only, split on purpose. Power saving
    # (2 is off) slows transfers on some cards.
    nmcli connection add save no type wifi ifname "$IFACE" con-name "$NAME" \
        autoconnect no ssid "$1" \
        802-11-wireless.mode ap $radio 802-11-wireless.powersave 2 \
        ipv4.method shared ipv6.method disabled \
        wifi-sec.key-mgmt wpa-psk wifi-sec.proto rsn \
        wifi-sec.pairwise ccmp wifi-sec.group ccmp \
        wifi-sec.psk-flags 2 >/dev/null 2>&1 || return 1
    printf '802-11-wireless-security.psk:%s\n' "$2" |
        nmcli --wait "$6" connection up id "$NAME" passwd-file /dev/stdin >/dev/null 2>&1
}

# Asks the card what it is really doing, and corrects BAND if it can tell.
read_radio() {
    CHANNEL=0
    WIDTH=0
    line=$(iw dev "$LINK" info 2>/dev/null | grep 'channel ' | head -n 1)
    case $line in *width:*) ;; *) return ;; esac
    number=${line#*channel }
    number=${number%% *}
    wide=${line#*width: }
    wide=${wide%% *}
    case $number in '' | *[!0-9]*) return ;; esac
    case $wide in '' | *[!0-9]*) return ;; esac
    CHANNEL=$number
    WIDTH=$wide
    if [ "$CHANNEL" -le 14 ]; then BAND=2.4; else BAND=5; fi
}

# Puts the rules in, or says why nothing was started.
guard_up() {
    { block && blocked; } && return
    close_network
    say "fail firewall"
    return 1
}

open_network() {
    valid_interface "$IFACE" || { say "fail start"; return; }
    close_network || { say "fail stop"; return; }
    LINK=$IFACE
    [ "$MODE" = own ] && LINK=$OWN_LINK
    guard_up || return
    if [ "$MODE" = own ] && start_own "$1" "$2"; then
        address=$OWN_ADDRESS
        BAND=2.4
    else
        if [ "$MODE" = own ]; then
            # NetworkManager's slow network is better than none.
            close_network || { say "fail stop"; return; }
            MODE=nm
            LINK=$IFACE
            guard_up || return
        fi
        if ! start_radio "$1" "$2"; then
            close_network
            say "fail start"
            return
        fi
        address=$(nmcli -g IP4.ADDRESS device show "$IFACE" 2>/dev/null | head -n 1)
        address=${address%%/*}
    fi
    read_radio
    if ! blocked; then
        close_network
        say "fail firewall"
    elif [ -z "$address" ]; then
        close_network
        say "fail address"
    else
        open_ports
        # Keeps stdout, to say "lost". Started before the answer, so that the
        # network is never up without it.
        # "exec" really closes the lock; a redirection would keep a copy open.
        { exec 9>&-; watch; } </dev/null 2>/dev/null &
        WATCH=$!
        say "ready $address $BAND $CHANNEL $WIDTH"
    fi
}

exec 9>"$LOCK" || { say "fail start"; exit 1; }
flock -n 9 || { say "fail busy"; exit 1; }

trap 'close_network' EXIT
trap 'exit 1' HUP INT TERM

while IFS= read -r command; do
    case $command in
    start)
        IFS= read -r IFACE && IFS= read -r ssid && IFS= read -r passphrase &&
            IFS= read -r MODE || break
        open_network "$ssid" "$passphrase"
        ;;
    stop)
        if close_network; then say "stopped"; else say "fail stop"; fi
        ;;
    esac
done

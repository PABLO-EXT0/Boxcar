# Runs as root (through pkexec) for as long as the app is open, so the password
# is asked once. It owns the whole network: the firewall rules go in before the
# network comes up and come out only after it is down. If the app dies, its end
# of the pipe closes and this takes everything down.
#
# Commands on stdin: "start" followed by three lines (interface, network name,
# passphrase), or "stop". Answers on stdout: "ready <ip> <5|2.4>", "stopped",
# "fail <reason>"; and "lost", unasked, if the network goes down by itself. Nothing from stdin is ever run as code, and the passphrase is
# never an argument of a program.
export LC_ALL=C
trap '' PIPE

NAME=boxcar-hotspot
TABLE=boxcar_hotspot
LOCK=${BOXCAR_LOCK:-/run/boxcar-hotspot.lock}
IFACE=
WATCH=

say() { printf '%s\n' "$1" 2>/dev/null; }

stop_watch() {
    [ -n "$WATCH" ] && kill "$WATCH" 2>/dev/null
    WATCH=
}

# True only if both directions are dropped for the interface.
blocked() {
    rules=$(nft list table inet "$TABLE" 2>/dev/null) || return 1
    case $rules in *"iifname \"$IFACE\" drop"*) ;; *) return 1 ;; esac
    case $rules in *"oifname \"$IFACE\" drop"*) return 0 ;; esac
    return 1
}

# Takes the network down, then the rules. The rules stay if the network might
# still be up.
close_network() {
    stop_watch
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
        iifname "$IFACE" drop
        oifname "$IFACE" drop
    }
    chain input {
        type filter hook input priority -100; policy accept;
        iifname "$IFACE" udp dport 53 drop
        iifname "$IFACE" tcp dport 53 drop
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

# Suspend, Wi-Fi switched off or another network chosen take the access point
# down; a firewall service restarting can flush the rules. Either way the
# network is closed, the rules come out once it is down, and the app is told.
watch() {
    unanswered=0
    while sleep "${BOXCAR_WATCH:-1}"; do
        # If the helper was killed, only keep internet blocked: cleaning up
        # could now take apart a newer helper's network.
        if ! kill -0 "$$" 2>/dev/null; then
            exec >/dev/null
            blocked && continue
            nmcli connection down id "$NAME" >/dev/null 2>&1
            break
        fi
        still_up && blocked && continue
        close_network
        closed=$?
        say "lost"
        # The network may still be up: keep the rules and keep trying.
        while [ "$closed" -ne 0 ] && sleep "${BOXCAR_WATCH:-1}" && kill -0 "$$" 2>/dev/null; do
            close_network
            closed=$?
        done
        break
    done
}

# 5 GHz is much faster than 2.4 GHz, but not every card or country allows
# hosting there. Channels 36 and 149 need no radar checks; 80 MHz is tried
# first. Sets BAND to what came up.
start_radio() {
    if [ "$(nmcli -g WIFI-PROPERTIES.5GHZ device show "$IFACE" 2>/dev/null)" != no ]; then
        BAND=5
        for channel in 36 149; do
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

open_network() {
    case $IFACE in
    '' | *[!A-Za-z0-9_.-]*) say "fail start"; return ;;
    esac
    close_network || { say "fail stop"; return; }
    if ! { block && blocked; }; then
        close_network
        say "fail firewall"
        return
    fi
    if ! start_radio "$1" "$2"; then
        close_network
        say "fail start"
        return
    fi
    address=$(nmcli -g IP4.ADDRESS device show "$IFACE" 2>/dev/null | head -n 1)
    address=${address%%/*}
    if ! blocked; then
        close_network
        say "fail firewall"
    elif [ -z "$address" ]; then
        close_network
        say "fail address"
    else
        say "ready $address $BAND"
        # Keeps stdout, to say "lost".
        watch </dev/null 2>/dev/null 9>&- &
        WATCH=$!
    fi
}

exec 9>"$LOCK" || { say "fail start"; exit 1; }
flock -n 9 || { say "fail busy"; exit 1; }

trap 'close_network' EXIT
trap 'exit 1' HUP INT TERM

while IFS= read -r command; do
    case $command in
    start)
        IFS= read -r IFACE && IFS= read -r ssid && IFS= read -r passphrase || break
        open_network "$ssid" "$passphrase"
        ;;
    stop)
        if close_network; then say "stopped"; else say "fail stop"; fi
        ;;
    esac
done

#!/usr/bin/env bash
set -euo pipefail
# ddi-lab-host.sh — rebuild the host half of the DDI TLS lab after tmp/ was emptied (bench/runbook/ddi-tls.md)
# Usage: scripts/ddi-lab-host.sh <ca|vars|listeners> [--force]
#
# Commands:
#   ca [--force]   write the lab CA and its leaves (scripts/ddi-lab-ca.sh) for the name and the address the boards
#                  reach this machine under; --force replaces an existing set
#   vars           write tmp/ddi-tls-<board>-vars.sh (DDI_CONTROLLER_ID and a new random DDI_TOKEN, mode 600) for
#                  c3, c6 and s3; an existing file is kept, so its target and published updates stay valid
#   listeners      check that the TLS lab proxy and the broker's TLS listener answer at the address in the
#                  valid-ip leaf
#
# Environment:
#   LAB_IPV4             (ca, default: the address of the default route) the IPv4 the boards reach this machine on
#   LAB_DNS              (ca, default: <local host name>.local) the DNS name of the valid-dns leaves
#   DDI_LAB_CA_DIR       (default tmp/ddi-lab-ca) where the lab CA and its leaves live
#   DDI_LAB_PROXY_PORT   (listeners, default 8443) the port of the TLS lab proxy
#   LOCAL_MQTTS_PORT     (listeners, default 8448) the broker's accepted TLS listener
#   OPENSSL              (default openssl) the openssl binary
# No token is printed.

die() {
    printf 'Error: %s\n' "$1" >&2
    exit 1
}

usage() {
    sed -n '3,/^$/p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

[ $# -ge 1 ] || usage
command="$1"
shift

script_dir="$(cd "$(dirname "$0")" && pwd)"
workspace_root="$(cd "$script_dir/.." && pwd)"
openssl="${OPENSSL:-openssl}"
ca_dir="${DDI_LAB_CA_DIR:-tmp/ddi-lab-ca}"
case "$ca_dir" in /*) ;; *) ca_dir="$workspace_root/$ca_dir" ;; esac

# shellcheck source=/dev/null
source "$script_dir/lib.sh"

# host_holds <ipv4>: this machine has an interface with that address.
host_holds() {
    if command -v ifconfig >/dev/null; then
        ifconfig | grep -q "inet $1 "
    else
        ip -4 addr | grep -q "inet $1/"
    fi
}

# answers <host> <port>: a TCP connect succeeds within 2 s.
answers() {
    if [ "$(uname)" = "Darwin" ]; then
        nc -z -G 2 "$1" "$2" >/dev/null 2>&1
    else
        nc -z -w 2 "$1" "$2" >/dev/null 2>&1
    fi
}

cmd_ca() {
    local ipv4="${LAB_IPV4:-}" dns="${LAB_DNS:-}" name
    if [ -z "$ipv4" ]; then
        ipv4=$(detect_lan_ip) || die "no address on the default route; set LAB_IPV4 to the IPv4 the boards reach this machine on"
    fi
    host_holds "$ipv4" || die "this machine does not hold $ipv4; set LAB_IPV4 to one of its addresses"
    if [ -z "$dns" ]; then
        if command -v scutil >/dev/null; then
            name=$(scutil --get LocalHostName)
        else
            name=$(hostname -s)
        fi
        dns="$(printf '%s' "$name" | tr '[:upper:]' '[:lower:]').local"
    fi
    "$script_dir/ddi-lab-ca.sh" "$dns" "$ipv4" "$@"
    echo
    echo "ddi-lab-host ca: lab CA written for $dns and $ipv4"
}

cmd_vars() {
    local board file written=0 kept=0
    mkdir -p "$workspace_root/tmp"
    for board in c3 c6 s3; do
        file="$workspace_root/tmp/ddi-tls-$board-vars.sh"
        if [ -f "$file" ]; then
            echo "tmp/ddi-tls-$board-vars.sh kept"
            kept=$((kept + 1))
        else
            (
                umask 077
                printf 'export DDI_CONTROLLER_ID=%s-ddi-tls\nexport DDI_TOKEN=%s\n' "$board" "$("$openssl" rand -hex 16)" > "$file"
            )
            echo "tmp/ddi-tls-$board-vars.sh written (new token)"
            written=$((written + 1))
        fi
    done
    echo "ddi-lab-host vars: $written written, $kept kept"
}

cmd_listeners() {
    local leaf="$ca_dir/valid-ip.pem" ipv4 failed=0 port what
    [ -f "$leaf" ] || die "no valid-ip leaf in $ca_dir; run: just ddi-lab-host ca"
    ipv4=$("$openssl" x509 -in "$leaf" -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p' | head -1)
    [ -n "$ipv4" ] || die "the valid-ip leaf in $ca_dir names no IP address; run: just ddi-lab-host ca --force"
    if ! host_holds "$ipv4"; then
        echo "FAIL this machine does not hold $ipv4, the address in the valid-ip leaf"
        failed=1
    fi
    for what in "proxy:${DDI_LAB_PROXY_PORT:-8443}" "broker:${LOCAL_MQTTS_PORT:-8448}"; do
        port="${what#*:}"
        if answers "$ipv4" "$port"; then
            echo "${what%%:*} answers on $ipv4:$port"
        else
            echo "FAIL ${what%%:*} does not answer on $ipv4:$port"
            failed=1
        fi
    done
    [ "$failed" -eq 0 ] || exit 1
    echo "ddi-lab-host listeners: ok"
}

case "$command" in
    ca) cmd_ca "$@" ;;
    vars) [ $# -eq 0 ] || usage; cmd_vars ;;
    listeners) [ $# -eq 0 ] || usage; cmd_listeners ;;
    -h|--help|help) usage ;;
    *)
        printf 'Error: unknown command "%s"\n' "$command" >&2
        usage
        ;;
esac

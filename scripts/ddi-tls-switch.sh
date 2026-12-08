#!/usr/bin/env bash
set -euo pipefail
# ddi-tls-switch.sh — one step of the DDI tier-switch bench checks, with the board's lab variables set (bench/runbook/ddi-tls.md)
# Usage: scripts/ddi-tls-switch.sh <c3|c6> <step> <version>
#
# Steps (<version> is the update's version V, above 1.0.0, the same for every step of one run):
#   publish     bundle and publish the esp-hal and the ESP-IDF image at V; prints the commit and the bundle sha256
#   leg-hal     reset the target and submit `ddi-tls-switch`: the ESP-IDF image 1.0.0, to be updated to esp-hal V
#   assign-hal  assign the esp-hal image V (run once the first leg shows `[app] nudge topic … registered`)
#   leg-idf     reset the target and submit `ddi-tls-switch-mirror`: the esp-hal image 1.0.0, to be updated to ESP-IDF V
#   assign-idf  assign the ESP-IDF image V (run once the second leg shows `[app] nudge topic … registered`)
#   action      the state of the target's newest action
#
# Every step sources tmp/ddi-tls-<board>-vars.sh (DDI_CONTROLLER_ID, DDI_TOKEN), reads the lab address from the
# valid-ip leaf in DDI_LAB_CA_DIR (default tmp/ddi-lab-ca) and sets DDI_BASE_URL, DDI_CA_CERT, MQTT_HOST and
# MQTTS_PORT from it, so no step depends on the shell it runs in. No token is printed.
# The ports are those `just ddi-lab-host listeners` checks: DDI_LAB_PROXY_PORT (default 8443) and
# LOCAL_MQTTS_PORT (default 8448).

die() {
    printf 'Error: %s\n' "$1" >&2
    exit 1
}

usage() {
    sed -n '3,/^$/p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

[ $# -eq 3 ] || usage
board="$1"
step="$2"
version="$3"

case "$board" in
    c3|c6) ;;
    *) die "the board is c3 or c6, got \"$board\"" ;;
esac
[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || die "<version> must be MAJOR.MINOR.PATCH, got \"$version\""
case "$version" in
    0.*|1.0.0) die "<version> must be above 1.0.0, the version both legs start from, got \"$version\"" ;;
esac

workspace_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$workspace_root"
idf="idf_${board}_ddi_tls"
hal="hal_${board}_ddi_tls"

vars="tmp/ddi-tls-$board-vars.sh"
[ -f "$vars" ] || die "$vars is missing; run: just ddi-lab-host vars"
# shellcheck source=/dev/null
source "$vars"

ca_dir="${DDI_LAB_CA_DIR:-tmp/ddi-lab-ca}"
leaf="$ca_dir/valid-ip.pem"
[ -f "$leaf" ] || die "no valid-ip leaf in $ca_dir; run: just ddi-lab-host ca"
lab_ip=$("${OPENSSL:-openssl}" x509 -in "$leaf" -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p' | head -1)
[ -n "$lab_ip" ] || die "the valid-ip leaf in $ca_dir names no IP address"

export MQTT_HOST="$lab_ip" MQTTS_PORT="${LOCAL_MQTTS_PORT:-8448}"
export DDI_BASE_URL="https://$lab_ip:${DDI_LAB_PROXY_PORT:-8443}/DEFAULT" DDI_CA_CERT="$ca_dir/ca.pem"
unset NTP_SERVER DDI_DEMO_UNHEALTHY FIRMWARE_VERSION DDI_WALL_CLOCK_SECS

case "$step" in
    publish)
        just ddi-bundle "$hal" "$version"
        just ddi-publish "$hal" "$version"
        just ddi-bundle "$idf" "$version"
        just ddi-publish "$idf" "$version"
        echo "commit $(git rev-parse --short HEAD)"
        shasum -a 256 tmp/ddi-bundle/"$hal"-*-v"$version".bin tmp/ddi-bundle/"$idf"-*-v"$version".bin
        echo "ddi-tls-switch publish: ok ($board, $version)"
        ;;
    leg-hal)
        just ddi-target-reset
        FIRMWARE_VERSION=1.0.0 just pi-submit "$board" "$idf" --check ddi-tls-switch --wait
        ;;
    assign-hal)
        just ddi-assign "$hal" "$version"
        ;;
    leg-idf)
        just ddi-target-reset
        FIRMWARE_VERSION=1.0.0 just pi-submit "$board" "$hal" --check ddi-tls-switch-mirror --wait
        ;;
    assign-idf)
        just ddi-assign "$idf" "$version"
        ;;
    action)
        just ddi-action
        ;;
    *)
        printf 'Error: unknown step "%s"\n' "$step" >&2
        usage
        ;;
esac

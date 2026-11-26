#!/usr/bin/env bash
set -euo pipefail
# ddi-lab-tls-check.sh — loopback check of the lab proxy's TLS listener (scripts/ddi-lab-proxy.py), no device involved
# Usage: scripts/ddi-lab-tls-check.sh
#
# Writes its own throwaway CA for `localhost` and 127.0.0.1 into tmp/ddi-lab-tls-check/ (the set of
# `just ddi-lab-ca` in tmp/ddi-lab-ca/ is not touched), starts the proxy once per leaf through
# `scripts/ddi-lab.sh proxy-tls` and asks it with `curl --cacert <that CA>`:
#   - valid-dns, valid-ip and cn-only are accepted, and the health path answers its fixed body;
#   - wrong-ca, wrong-host, expired and not-yet-valid are refused by curl with a TLS error (exit 35 or 60);
#   - cn-only-ip is reported only: Mbed TLS matches a Common Name as text, curl refuses an address without a SAN;
#   - with the valid leaf, TLS 1.1 is refused by the proxy (its log gains a failed handshake; a curl that cannot
#     offer TLS 1.1 makes this row NOT RUN), plain HTTP is refused, and a non-DDI path is answered 403 as on plain HTTP;
#   - a DDI poll through the proxy returns only https links to the proxy (needs the local lab server of
#     `just hawkbit up`: DDI_MGMT_URL on loopback, DDI_MGMT_USER and DDI_MGMT_PASS; otherwise, or with the server
#     down, this row is reported as NOT RUN).
# curl here stands in for the device: it shows what the listener presents, not what Mbed TLS on a chip decides.
# The poll row sets the tenant keys of `just ddi-tenant-init` and creates the target `tls-check-lab` with a random
# token, which stays on the server; that is why it runs against a loopback server only, never a shared one.
#
# Environment:
#   DDI_LAB_TLS_CHECK_PORT   (default 18490) the loopback port the proxy listens on during the check
#   DDI_MGMT_URL, DDI_MGMT_USER, DDI_MGMT_PASS   (poll row) the lab server, as for the ddi-* recipes
#   DDI_LAB_UPSTREAM         (default: the origin of DDI_MGMT_URL) where the proxy forwards to
# Exit status: 0 when no row failed (a row that was not run is named in the summary), 1 otherwise.

workspace_root="$(cd "$(dirname "$0")/.." && pwd)"
port="${DDI_LAB_TLS_CHECK_PORT:-18490}"
[[ "$port" =~ ^[0-9]+$ ]] || { echo "Error: DDI_LAB_TLS_CHECK_PORT must be a port number" >&2; exit 1; }
dir="$workspace_root/tmp/ddi-lab-tls-check"
log="$dir/proxy.log"
lab="$workspace_root/scripts/ddi-lab.sh"
# Only a loopback lab server is used; the certificate rows need no upstream at all.
loopback_re='^http://(127\.0\.0\.1|localhost)(:[0-9]+)?/?$'
upstream="http://127.0.0.1:1"
[[ "${DDI_MGMT_URL:-}" =~ $loopback_re ]] && upstream="$DDI_MGMT_URL"
controller="tls-check-lab"

export DDI_LAB_CA_DIR="$dir/ca"
export DDI_LAB_PROXY_PORT="$port"
# Loopback only: the client below connects to 127.0.0.1, and the forwarding route must not be reachable from the LAN.
export DDI_LAB_PROXY_BIND=127.0.0.1
export DDI_LAB_UPSTREAM="${upstream%/}"
unset DDI_LAB_PROXY_CERT DDI_LAB_PROXY_KEY
export DDI_LAB_PROXY_RATE=0

mkdir -p "$dir"
: > "$log"
"$workspace_root/scripts/ddi-lab-ca.sh" localhost 127.0.0.1 --force > "$dir/ca.txt"
ca="$DDI_LAB_CA_DIR/ca.pem"

passed=0
failed=0
not_run=0
proxy_pid=""

stop_proxy() {
    if [ -n "$proxy_pid" ]; then
        kill "$proxy_pid" 2>/dev/null || true
        wait "$proxy_pid" 2>/dev/null || true
        proxy_pid=""
    fi
}
trap stop_proxy EXIT

# start_proxy <leaf>: the proxy with that leaf, through the same path `just ddi-proxy-tls <leaf>` takes.
# The port must be free first, so the answers come from this proxy and this leaf, never from another listener.
start_proxy() {
    stop_proxy
    local rc=0 tries=0
    while :; do
        rc=0
        curl -s -o /dev/null --max-time 2 "http://127.0.0.1:$port/" 2>/dev/null || rc=$?
        [ "$rc" -eq 7 ] && break
        tries=$((tries + 1))
        [ "$tries" -le 5 ] || { echo "Error: 127.0.0.1:$port is in use; stop that listener or set DDI_LAB_TLS_CHECK_PORT" >&2; exit 1; }
        sleep 1
    done
    echo "--- leaf $1" >> "$log"
    "$lab" proxy-tls "$1" >> "$log" 2>&1 &
    proxy_pid=$!
    if ! DDI_LAB_PROXY_CERT="$DDI_LAB_CA_DIR/$1.pem" "$lab" proxy-wait > /dev/null 2>&1 || ! kill -0 "$proxy_pid" 2>/dev/null; then
        echo "Error: the proxy did not start with leaf $1 (see tmp/ddi-lab-tls-check/proxy.log)" >&2
        exit 1
    fi
}

pass() {
    passed=$((passed + 1))
    printf 'PASS     %-34s %s\n' "$1" "$2"
}

fail() {
    failed=$((failed + 1))
    printf 'FAIL     %-34s %s\n' "$1" "$2"
}

# probe <curl args...>: one request; sets body, and err to curl's exit status and message ("0" when it succeeded).
body=""
err=""
rc=0
probe() {
    rc=0
    body="$(curl -sS --max-time 10 "$@" 2>"$dir/curl.err")" || rc=$?
    err="$rc"
    [ "$rc" -eq 0 ] || err="curl exit $rc: $(sed 's/^curl: ([0-9]*) //' "$dir/curl.err" | head -1)"
}

# expect_accept <row> <host>: the health path answers over a verified TLS session.
expect_accept() {
    probe --cacert "$ca" "https://$2:$port/ddi-lab-proxy/health"
    if [ "$err" = "0" ] && [ "$body" = "ddi-lab-proxy" ]; then
        pass "$1" "accepted by curl --cacert, https://$2"
    else
        fail "$1" "expected accepted, got: $err"
    fi
}

# expect_refuse <row> <host>: curl must refuse the certificate, exit 60 (verification) or 35 (handshake).
expect_refuse() {
    probe --cacert "$ca" "https://$2:$port/ddi-lab-proxy/health"
    if [ "$rc" -eq 60 ] || [ "$rc" -eq 35 ]; then
        pass "$1" "refused ($err)"
    else
        fail "$1" "expected a TLS refusal, got: $err"
    fi
}

handshake_failures() {
    grep -c 'TLS handshake failed' "$log" || true
}

start_proxy valid-dns
expect_accept "valid-dns" localhost
expect_refuse "valid-dns, other name (127.0.0.1)" 127.0.0.1
# TLS 1.1: the refusal must come from the proxy, so its log must gain a failed handshake.
before="$(handshake_failures)"
probe --cacert "$ca" --tls-max 1.1 "https://localhost:$port/ddi-lab-proxy/health"
sleep 1
if [ "$rc" -eq 0 ]; then
    fail "valid-dns, TLS 1.1 only" "expected refused, but the request succeeded"
elif [ "$(handshake_failures)" -gt "$before" ]; then
    pass "valid-dns, TLS 1.1 only" "refused by the proxy ($err)"
else
    not_run=$((not_run + 1))
    printf 'NOT RUN  %-34s %s\n' "valid-dns, TLS 1.1 only" "this curl did not offer TLS 1.1 to the proxy ($err)"
fi
probe "http://localhost:$port/ddi-lab-proxy/health"
if [ "$rc" -eq 52 ] || [ "$rc" -eq 56 ]; then
    pass "valid-dns, plain http" "refused ($err)"
else
    fail "valid-dns, plain http" "expected the connection to be dropped, got: $err"
fi
probe --cacert "$ca" -o /dev/null -w '%{http_code}' "https://localhost:$port/rest/v1/targets"
if [ "$err" = "0" ] && [ "$body" = "403" ]; then
    pass "valid-dns, non-DDI path" "answered 403"
else
    fail "valid-dns, non-DDI path" "expected 403, got: ${body:-none} ($err)"
fi

# The DDI poll: a fresh target is answered with a configData link, which hawkBit builds from the forwarded scheme.
poll_row="valid-dns, DDI poll https links"
poll_not_run() {
    not_run=$((not_run + 1))
    printf 'NOT RUN  %-34s %s\n' "$poll_row" "$1"
}
if [ -z "${DDI_MGMT_URL:-}" ] || [ -z "${DDI_MGMT_USER:-}" ] || [ -z "${DDI_MGMT_PASS:-}" ]; then
    poll_not_run "DDI_MGMT_URL, DDI_MGMT_USER and DDI_MGMT_PASS are not all set"
elif ! [[ "$DDI_MGMT_URL" =~ $loopback_re ]]; then
    poll_not_run "DDI_MGMT_URL is not a loopback server (just hawkbit up); a shared server is left alone"
else
    token="$(openssl rand -hex 16)"
    if ! { DDI_CONTROLLER_ID="$controller" DDI_TOKEN="$token" "$lab" tenant-init \
        && DDI_CONTROLLER_ID="$controller" DDI_TOKEN="$token" "$lab" ensure-target; } > "$dir/lab.log" 2>&1; then
        poll_not_run "the lab server did not take the target: $(tail -1 "$dir/lab.log")"
    else
        # The token goes to curl on stdin, never on argv.
        rc=0
        poll="$(curl -sS --max-time 10 --cacert "$ca" --config - "https://localhost:$port/DEFAULT/controller/v1/$controller" 2>"$dir/curl.err" <<CURLCONFIG
header = "Authorization: TargetToken $token"
CURLCONFIG
)" || rc=$?
        links="$(printf '%s' "$poll" | jq -r '[.. | objects | .href? // empty] | .[]' 2>/dev/null || true)"
        other="$(printf '%s\n' "$links" | grep -v "^https://localhost:$port/" || true)"
        if [ "$rc" -ne 0 ]; then
            fail "$poll_row" "curl exit $rc: $(head -1 "$dir/curl.err")"
        elif [ -z "$links" ]; then
            fail "$poll_row" "the poll answer carries no link: $(printf '%s' "$poll" | head -c 200)"
        elif [ -n "$other" ]; then
            fail "$poll_row" "a link is not https to the proxy: $other"
        else
            pass "$poll_row" "$(printf '%s\n' "$links" | wc -l | tr -d ' ') link(s), all https://localhost:$port/"
            printf '%s\n' "$links" | sed 's/^/           /'
        fi
    fi
fi

start_proxy valid-ip
expect_accept "valid-ip" 127.0.0.1
expect_refuse "valid-ip, other name (localhost)" localhost

start_proxy cn-only
expect_accept "cn-only" localhost

for leaf in wrong-ca wrong-host expired not-yet-valid; do
    start_proxy "$leaf"
    expect_refuse "$leaf" localhost
done

start_proxy cn-only-ip
probe --cacert "$ca" "https://127.0.0.1:$port/ddi-lab-proxy/health"
if [ "$err" = "0" ]; then
    printf 'INFO     %-34s %s\n' "cn-only-ip" "curl accepts it (Mbed TLS is expected to accept it too)"
else
    printf 'INFO     %-34s %s\n' "cn-only-ip" "curl refuses it ($err); Mbed TLS is expected to accept it, not checked here"
fi
stop_proxy

echo
echo "Failed handshakes in the proxy log (tmp/ddi-lab-tls-check/proxy.log); a name mismatch leaves none, curl ends it after the handshake:"
grep -E '^--- leaf|TLS handshake failed' "$log" | sed 's/^/  /'
echo
echo "$passed passed, $failed failed, $not_run not run. Nothing here ran against a device."
[ "$failed" -eq 0 ]

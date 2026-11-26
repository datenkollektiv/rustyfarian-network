#!/usr/bin/env bash
set -euo pipefail
# ddi-lab-ca.sh — write a throwaway lab CA and the server leaves of the TLS acceptance run into tmp/ (never tracked)
# Usage: scripts/ddi-lab-ca.sh <dns-name> <ipv4> [--force]
#
# <dns-name> and <ipv4> are the name and the address under which the device reaches the lab proxy
# (`just ddi-proxy-tls <leaf>`); the device's DDI_BASE_URL uses one of them. Every key is ECDSA P-256 and every
# certificate is signed with SHA-256, which is what the fleet is asked for. Nothing here is a secret worth keeping:
# the set is for a lab run, the fleet-issued bench CA and leaf replace it.
#
# Files, in DDI_LAB_CA_DIR (default tmp/ddi-lab-ca), each leaf as <leaf>.pem and <leaf>.key:
#   ca.pem             the lab CA; the firmware compiles this file in as its trust anchor
#   valid-dns          accepted for https://<dns-name>: SAN dNSName <dns-name>, Common Name names no host
#   valid-ip           accepted for https://<ipv4>: SAN iPAddress <ipv4>, Common Name names no host
#   cn-only            accepted for https://<dns-name>: no SAN extension, Common Name <dns-name>
#   cn-only-ip         no SAN extension, Common Name <ipv4> (Mbed TLS compares the text; other clients may refuse)
#   wrong-ca           refused: SAN names both, but issued by a second CA (other-ca.pem) the firmware does not trust
#   wrong-host         refused: SAN dNSName other-host.invalid only, although the Common Name is <dns-name>
#   expired            refused: SAN names both, validity ended one day ago
#   not-yet-valid      refused: SAN names both, validity starts in 365 days
# The leaves that are not date cases are valid from one hour ago for 90 days, the CAs from one hour ago for 365 days.
# The script prints each window, so a clock test can pick a time before or after it.
#
# A second run would replace the CA a firmware image already carries, so it is refused unless --force is given.
#
# Environment:
#   DDI_LAB_CA_DIR   (default tmp/ddi-lab-ca) the output directory, under the repository's tmp/
#   OPENSSL          (default openssl) the openssl binary; OpenSSL 3 or newer and LibreSSL both work

die() {
    printf 'Error: %s\n' "$1" >&2
    exit 1
}

usage() {
    sed -n '3,/^$/p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

dns_name=""
ipv4=""
force=""
for arg in "$@"; do
    case "$arg" in
        --force) force=1 ;;
        -h | --help) usage ;;
        -*) die "unknown option \"$arg\"" ;;
        *)
            if [ -z "$dns_name" ]; then
                dns_name="$arg"
            elif [ -z "$ipv4" ]; then
                ipv4="$arg"
            else
                usage
            fi
            ;;
    esac
done
[ -n "$dns_name" ] && [ -n "$ipv4" ] || usage

# Both values go into an openssl config file, so they are checked against a narrow shape first.
dns_re='^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$'
octet='(25[0-5]|2[0-4][0-9]|1[0-9][0-9]|[1-9]?[0-9])'
ipv4_re="^$octet\.$octet\.$octet\.$octet$"
[[ "$dns_name" =~ $dns_re ]] && [ "${#dns_name}" -le 64 ] || die "<dns-name> must be a lower-case DNS name of at most 64 characters, got \"$dns_name\""
[[ "$dns_name" =~ [a-z] ]] || die "<dns-name> must be a name, not an address; the address is the second argument"
[[ "$ipv4" =~ $ipv4_re ]] || die "<ipv4> must be a dotted IPv4 address, got \"$ipv4\""

openssl="${OPENSSL:-openssl}"
command -v "$openssl" >/dev/null || die "$openssl is required"
command -v python3 >/dev/null || die "python3 is required (for the validity dates)"

workspace_root="$(cd "$(dirname "$0")/.." && pwd)"
out="${DDI_LAB_CA_DIR:-$workspace_root/tmp/ddi-lab-ca}"
case "$out" in
    /*) ;;
    *) out="$workspace_root/$out" ;;
esac
case "$out" in
    "$workspace_root"/tmp/?*) ;;
    *) die "DDI_LAB_CA_DIR must be a directory under the repository's tmp/, got \"$out\"" ;;
esac
# The directory is removed on --force, so its path is plain segments only (no `.`, `..`, empty segment or trailing
# slash), it is no symlink, and its parent resolves to a place under the real tmp/.
sub="${out#"$workspace_root"/tmp/}"
[[ "$sub" =~ ^[A-Za-z0-9_-][A-Za-z0-9._-]*(/[A-Za-z0-9_-][A-Za-z0-9._-]*)*$ ]] || die "DDI_LAB_CA_DIR must be plain path segments under tmp/, got \"$out\""
[ ! -L "$out" ] || die "DDI_LAB_CA_DIR must not be a symlink"
umask 077
mkdir -p "$(dirname "$out")"
real_tmp="$(cd "$workspace_root/tmp" && pwd -P)"
real_parent="$(cd "$(dirname "$out")" && pwd -P)"
case "$real_parent/" in
    "$real_tmp"/*) ;;
    *) die "DDI_LAB_CA_DIR resolves outside the repository's tmp/" ;;
esac

if [ -e "$out/ca.pem" ]; then
    [ -n "$force" ] || die "$out already holds a lab CA; a firmware built with it stops trusting the proxy when it is replaced. Pass --force to replace it"
    rm -rf "$out"
fi
mkdir -p "$out/work"
work="$out/work"

# utc <offset-days> <offset-hours>: a UTCTime (YYMMDDHHMMSSZ) relative to now.
utc() {
    python3 -I -c 'import sys, datetime as d; print((d.datetime.now(d.timezone.utc) + d.timedelta(days=int(sys.argv[1]), hours=int(sys.argv[2]))).strftime("%y%m%d%H%M%SZ"))' "$1" "$2"
}

new_key() {
    "$openssl" ecparam -name prime256v1 -genkey -noout -out "$1" 2>/dev/null
}

# new_ca <name> <common name> <from> <until>: a self-signed CA, <name>.pem and <name>.key, with its own `openssl ca`
# database. It is signed through `openssl ca -selfsign` so its validity can start before now, like the leaves': a
# verifier checks the dates of the trust anchor too, and a device clock a little behind must not refuse it.
new_ca() {
    local name="$1" cn="$2" from="$3" until="$4"
    new_key "$out/$name.key"
    "$openssl" req -new -sha256 -key "$out/$name.key" -subj "/CN=$cn" -out "$work/$name.csr"
    mkdir -p "$work/$name-db"
    : > "$work/$name-db/index.txt"
    echo 1000 > "$work/$name-db/serial"
    cat > "$work/$name-ca.cnf" <<CNF
[ca]
default_ca = lab
[lab]
database = $work/$name-db/index.txt
serial = $work/$name-db/serial
new_certs_dir = $work/$name-db
certificate = $out/$name.pem
private_key = $out/$name.key
default_md = sha256
policy = any
unique_subject = no
[any]
commonName = supplied
[v3_ca]
basicConstraints = critical, CA:TRUE
keyUsage = critical, keyCertSign, cRLSign
subjectKeyIdentifier = hash
CNF
    "$openssl" ca -batch -notext -selfsign -keyfile "$out/$name.key" -config "$work/$name-ca.cnf" -extensions v3_ca \
        -startdate "$from" -enddate "$until" -in "$work/$name.csr" -out "$out/$name.pem" 2>"$work/$name-ca.log" \
        || { cat "$work/$name-ca.log" >&2; die "signing $name failed"; }
}

# new_leaf <leaf> <ca> <common name> <san or ""> <from> <until>: <leaf>.pem and <leaf>.key signed by <ca>.
new_leaf() {
    local leaf="$1" ca="$2" cn="$3" san="$4" from="$5" until="$6"
    new_key "$out/$leaf.key"
    "$openssl" req -new -sha256 -key "$out/$leaf.key" -subj "/CN=$cn" -out "$work/$leaf.csr"
    {
        echo "[leaf]"
        echo "basicConstraints = critical, CA:FALSE"
        echo "keyUsage = critical, digitalSignature"
        echo "extendedKeyUsage = serverAuth"
        echo "subjectKeyIdentifier = hash"
        echo "authorityKeyIdentifier = keyid"
        [ -z "$san" ] || echo "subjectAltName = $san"
    } > "$work/$leaf-ext.cnf"
    "$openssl" ca -batch -notext -config "$work/$ca-ca.cnf" -extfile "$work/$leaf-ext.cnf" -extensions leaf \
        -startdate "$from" -enddate "$until" -in "$work/$leaf.csr" -out "$out/$leaf.pem" 2>"$work/$leaf-ca.log" \
        || { cat "$work/$leaf-ca.log" >&2; die "signing $leaf failed"; }
}

now="$(utc 0 -1)"
new_ca ca "DDI lab throwaway CA" "$now" "$(utc 365 0)"
new_ca other-ca "DDI lab throwaway CA (untrusted)" "$now" "$(utc 365 0)"

valid_until="$(utc 90 0)"
both="DNS:$dns_name, IP:$ipv4"
new_leaf valid-dns ca "ddi-lab valid-dns" "DNS:$dns_name" "$now" "$valid_until"
new_leaf valid-ip ca "ddi-lab valid-ip" "IP:$ipv4" "$now" "$valid_until"
new_leaf cn-only ca "$dns_name" "" "$now" "$valid_until"
new_leaf cn-only-ip ca "$ipv4" "" "$now" "$valid_until"
new_leaf wrong-ca other-ca "ddi-lab wrong-ca" "$both" "$now" "$valid_until"
new_leaf wrong-host ca "$dns_name" "DNS:other-host.invalid" "$now" "$valid_until"
new_leaf expired ca "ddi-lab expired" "$both" "$(utc -31 0)" "$(utc -1 0)"
new_leaf not-yet-valid ca "ddi-lab not-yet-valid" "$both" "$(utc 365 0)" "$(utc 455 0)"
rm -rf "$work"

# window <file>: "notBefore .. notAfter" as openssl prints them.
window() {
    "$openssl" x509 -in "$1" -noout -dates | sed 's/^not[A-Za-z]*=//' | paste -sd'|' - | sed 's/|/  ..  /'
}

row() {
    printf '  %-14s %-9s %-52s %s\n' "$1" "$2" "$3" "$(window "$out/$1.pem")"
}

rel="${out#"$workspace_root"/}"
echo "Lab CA and leaves in $rel/ (ECDSA P-256, SHA-256), for $dns_name and $ipv4."
echo "Each leaf is <leaf>.pem with its key <leaf>.key; start the proxy with one: just ddi-proxy-tls <leaf>"
echo
printf '  %-14s %-9s %-52s %s\n' "leaf" "expected" "why" "valid (UTC)"
row valid-dns accepted "SAN dNSName $dns_name"
row valid-ip accepted "SAN iPAddress $ipv4"
row cn-only accepted "no SAN, Common Name $dns_name"
row cn-only-ip accepted "no SAN, Common Name $ipv4 (Mbed TLS: text match)"
row wrong-ca refused "issued by other-ca.pem, SAN names both"
row wrong-host refused "SAN other-host.invalid only, CN $dns_name"
row expired refused "validity ended, SAN names both"
row not-yet-valid refused "validity not begun, SAN names both"
echo
echo "CA window: $(window "$out/ca.pem")"
echo "Trust anchor the firmware compiles in: $out/ca.pem"

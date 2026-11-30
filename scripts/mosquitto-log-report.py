#!/usr/bin/env python3
"""Summarise the local mosquitto log since a time, optionally for one client id or IP (read-only).

Usage: scripts/mosquitto-log-report.py SINCE [FILTER] [--log PATH]
  SINCE   unix epoch seconds, HH:MM (today, local time), or YYYY-MM-DD HH:MM[:SS] (local time)
  FILTER  substring of a client id or IP; matches the connection lines that carry it and their follow-up lines
Exit status: 1 if the filtered traffic (all traffic without FILTER) has an MQTT protocol error or a malformed
packet; TLS handshake failures (OpenSSL errors, e.g. the wrong-CA listener) are reported but do not fail.
"""

import argparse
import collections
import datetime
import os
import re
import sys

CAP = 20
LINE_RE = re.compile(r"^(\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}): (.*)$")
NEW_CONN_RE = re.compile(r"^New connection from (\S+):(\d+) on port (\d+)\.$")
NEW_CLIENT_RE = re.compile(r"^New client connected from (\S+):(\d+) as (\S+) \(")
DISCONNECT_RE = re.compile(r"^Client (\S+) \[([^\]]+):(\d+)\] disconnected(?:: ?(.*?))?\.?$")
PROTO_FROM_RE = re.compile(r"^Protocol error from (\S+?):")
STARTING_RE = re.compile(r"^mosquitto version \S+ starting$")
DEFAULT_LOG = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "target", "mosquitto", "mosquitto.log")


def parse_since(text, now):
    if re.fullmatch(r"\d+", text):
        return datetime.datetime.fromtimestamp(int(text))
    if re.fullmatch(r"\d{1,2}:\d{2}", text):
        hour, minute = (int(part) for part in text.split(":"))
        return now.replace(hour=hour, minute=minute, second=0, microsecond=0)
    for fmt in ("%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"):
        try:
            return datetime.datetime.strptime(text, fmt)
        except ValueError:
            pass
    raise argparse.ArgumentTypeError("SINCE must be unix epoch seconds, HH:MM, or YYYY-MM-DD HH:MM[:SS]")


def analyse(lines, since, flt):
    """Walk the log in order; return the summary as a dict (pure, so it can be exercised without a file)."""
    summary = {
        "lines": 0,
        "starts": 0,
        "connections": [],
        "disconnects": collections.Counter(),
        "tls_failures": [],
        "protocol_errors": [],
        "malformed": [],
    }
    conn_match = {}  # "addr:port" -> bool, for connections seen in the window
    tls_keys = set()
    last_conn_key = None

    def matches(text, *refs):
        if flt is None:
            return True
        if flt in text:
            return True
        return any(conn_match.get(ref, False) for ref in refs)

    for raw in lines:
        found = LINE_RE.match(raw.rstrip("\n"))
        if not found:
            continue
        stamp = datetime.datetime.strptime(found.group(1), "%Y-%m-%d %H:%M:%S")
        if stamp < since:
            # keep the connection map current even before the window so disconnects inside it match
            text = found.group(2)
            match = NEW_CLIENT_RE.match(text) or NEW_CONN_RE.match(text)
            if match:
                key = f"{match.group(1)}:{match.group(2)}"
                last_conn_key = key
                conn_match[key] = flt is None or flt in text
            continue
        summary["lines"] += 1
        text = found.group(2)
        shown = f"{found.group(1)} {text}"

        if STARTING_RE.match(text):
            summary["starts"] += 1
            continue

        m = NEW_CONN_RE.match(text)
        if m:
            key = f"{m.group(1)}:{m.group(2)}"
            last_conn_key = key
            conn_match[key] = matches(text)
            continue

        m = NEW_CLIENT_RE.match(text)
        if m:
            key = f"{m.group(1)}:{m.group(2)}"
            last_conn_key = key
            hit = flt is None or flt in m.group(1) or flt in m.group(3)
            conn_match[key] = hit
            if hit:
                summary["connections"].append((m.group(3), m.group(1), found.group(1)))
            continue

        m = DISCONNECT_RE.match(text)
        if m:
            key = f"{m.group(2)}:{m.group(3)}"
            if conn_match.get(key, matches(text, m.group(1), m.group(2))):
                reason = (m.group(4) or "(no reason)").strip()
                summary["disconnects"][reason] += 1
                if "protocol error" in reason.lower() and key not in tls_keys:
                    summary["protocol_errors"].append(shown)
            continue

        if text.startswith("OpenSSL Error"):
            if last_conn_key is not None and conn_match.get(last_conn_key, flt is None):
                tls_keys.add(last_conn_key)
                summary["tls_failures"].append(shown)
            continue

        m = PROTO_FROM_RE.match(text)
        if m:
            if matches(text, m.group(1)):
                summary["protocol_errors"].append(shown)
            continue

        if "malformed" in text.lower() and matches(text):
            summary["malformed"].append(shown)

    return summary


def show(title, items):
    print(f"{title}: {len(items)}")
    for item in items[:CAP]:
        print(f"  {item}")
    if len(items) > CAP:
        print(f"  ... {len(items) - CAP} more")


def main(argv=None):
    parser = argparse.ArgumentParser(description="Summarise the local mosquitto log since a time.")
    parser.add_argument("since", help="unix epoch seconds, HH:MM (today), or YYYY-MM-DD HH:MM[:SS]")
    parser.add_argument("filter", nargs="?", default=None, help="client id or IP substring")
    parser.add_argument("--log", default=DEFAULT_LOG, help="mosquitto log (default target/mosquitto/mosquitto.log)")
    args = parser.parse_args(argv)

    try:
        since = parse_since(args.since, datetime.datetime.now())
    except argparse.ArgumentTypeError as err:
        parser.error(str(err))
    if not os.path.isfile(args.log):
        print(f"no broker log at {args.log} (start the broker with: just mosquitto up)", file=sys.stderr)
        return 2

    with open(args.log, encoding="utf-8", errors="replace") as handle:
        summary = analyse(handle, since, args.filter)

    scope = f"filter {args.filter!r}" if args.filter else "all clients"
    print(f"window: since {since:%Y-%m-%d %H:%M:%S} (local) to end of log, {scope}")
    print(f"log lines in window: {summary['lines']}, broker starts in window: {summary['starts']}")
    ids = [f"{cid} from {ip} at {when}" for cid, ip, when in summary["connections"]]
    show("new connections", ids)
    print(f"disconnect reasons: {sum(summary['disconnects'].values())}")
    for reason, count in summary["disconnects"].most_common():
        print(f"  {count:6d}  {reason}")
    show("TLS handshake failures (OpenSSL)", summary["tls_failures"])
    show("MQTT protocol errors", summary["protocol_errors"])
    show("malformed packets", summary["malformed"])

    failed = bool(summary["protocol_errors"] or summary["malformed"])
    print(f"result: {'FAIL' if failed else 'ok'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Check the measure MQTT sequence stream: received, duplicates, gaps, out-of-order and corrupt payloads.

A payload is `measure boot=<8 lowercase hex> seq=<n> len=160 <filler>`, where `len` is the filler's length (160 bytes,
as `FILLER_LEN` in examples/common/measure.rs) and filler byte i is 'a' + ((n + i) % 26). Epochs are keyed by (topic, boot).
Gaps are counted only between the lowest and highest seq seen per epoch, so a subscriber that joined late
does not report the start of the run as lost. The stream is QoS 0: gaps are expected when the session drops and
are informative only; duplicates and out-of-order arrivals should not happen at QoS 0, so they are reported as a
warning. Corrupt payloads are always fatal.

Usage:
  scripts/mqtt-seq-check.py [--host H] [--port P] [--topic T] [--duration S] [--strict]   (runs mosquitto_sub -v)
  scripts/mqtt-seq-check.py --stdin [--strict] < captured.txt                            (lines: topic payload)
  scripts/mqtt-seq-check.py --self-test
Exit status: 0 clean, 1 corrupt payload (or any gap, duplicate or out-of-order payload with --strict),
2 usage or environment error.
"""

import argparse
import os
import re
import subprocess
import sys

FILLER_LEN = 160
HEADER_RE = re.compile(r"^measure boot=([0-9a-f]{8}) seq=(0|[1-9][0-9]*) len=(\d+) ")
CAP = 10  # cap on printed gap ranges, corrupt examples and per-epoch lines


def expected_payload(boot, seq):
    header = f"measure boot={boot} seq={seq} len={FILLER_LEN} "
    filler = "".join(chr(ord("a") + (seq + i) % 26) for i in range(FILLER_LEN))
    return header + filler


class Epoch:
    def __init__(self, topic, boot):
        self.topic = topic
        self.boot = boot
        self.received = 0
        self.duplicates = 0
        self.out_of_order = 0
        self.seen = set()
        self.highest = -1

    def feed(self, seq):
        self.received += 1
        if seq in self.seen:
            self.duplicates += 1
            return
        if seq < self.highest:
            self.out_of_order += 1
        self.highest = max(self.highest, seq)
        self.seen.add(seq)

    def gaps(self):
        """Missing seq ranges between the lowest and highest seq seen, as inclusive (first, last) pairs."""
        ranges = []
        if not self.seen:
            return ranges
        ordered = sorted(self.seen)
        for prev, cur in zip(ordered, ordered[1:]):
            if cur - prev > 1:
                ranges.append((prev + 1, cur - 1))
        return ranges


class Analyzer:
    def __init__(self):
        self.epochs = {}
        self.corrupt = []
        self.corrupt_total = 0
        self.lines = 0

    def feed(self, topic, payload):
        self.lines += 1
        match = HEADER_RE.match(payload)
        reason = None
        if not match:
            reason = "header does not match measure boot=<hex8> seq=<n> len=<L>"
        elif int(match.group(3)) != FILLER_LEN:
            reason = f"len field {match.group(3)} is not {FILLER_LEN}"
        if reason is None:
            boot, seq = match.group(1), int(match.group(2))
            if payload != expected_payload(boot, seq):
                reason = "length or filler differs from the expected payload"
        if reason is not None:
            self.corrupt_total += 1
            if len(self.corrupt) < CAP:
                self.corrupt.append((topic, payload, reason))
            return
        key = (topic, boot)
        epoch = self.epochs.setdefault(key, Epoch(topic, boot))
        epoch.feed(seq)

    def totals(self):
        received = sum(e.received for e in self.epochs.values())
        duplicates = sum(e.duplicates for e in self.epochs.values())
        out_of_order = sum(e.out_of_order for e in self.epochs.values())
        gap_count = sum(sum(b - a + 1 for a, b in e.gaps()) for e in self.epochs.values())
        return {
            "received": received,
            "duplicates": duplicates,
            "out_of_order": out_of_order,
            "missing": gap_count,
            "corrupt": self.corrupt_total,
        }

    def report(self, strict):
        print(f"lines read {self.lines}, epochs {len(self.epochs)}")
        for key in sorted(self.epochs):
            e = self.epochs[key]
            gaps = e.gaps()
            missing = sum(b - a + 1 for a, b in gaps)
            lo = min(e.seen) if e.seen else "-"
            print(
                f"epoch {e.topic} boot={e.boot}: received {e.received}, unique {len(e.seen)}, "
                f"duplicates {e.duplicates}, out-of-order {e.out_of_order}, seq {lo}..{e.highest}, "
                f"missing {missing} in {len(gaps)} range(s) (informative at QoS 0)"
            )
            for first, last in gaps[:CAP]:
                span = f"seq {first}" if first == last else f"seq {first}..{last}"
                print(f"  gap {span}")
            if len(gaps) > CAP:
                print(f"  ... {len(gaps) - CAP} more gap range(s)")
        totals = self.totals()
        print(
            f"overall: received {totals['received']}, duplicates {totals['duplicates']}, "
            f"out-of-order {totals['out_of_order']}, missing {totals['missing']}, corrupt {totals['corrupt']}"
        )
        for topic, payload, reason in self.corrupt:
            print(f"corrupt ({reason}): {topic} {payload!r}")
        if self.corrupt_total > len(self.corrupt):
            print(f"... {self.corrupt_total - len(self.corrupt)} more corrupt payload(s)")
        if totals["duplicates"] or totals["out_of_order"]:
            print(
                f"WARNING: {totals['duplicates']} duplicate and {totals['out_of_order']} out-of-order payload(s); "
                "QoS 0 should deliver neither"
            )
        if self.corrupt_total:
            return 1
        if strict and (totals["missing"] or totals["duplicates"] or totals["out_of_order"]):
            return 1
        return 0


def split_line(line):
    line = line.rstrip("\r\n")
    topic, sep, payload = line.partition(" ")
    if not topic:
        return None
    return topic, payload if sep else ""


def run_stdin(analyzer):
    for line in sys.stdin:
        parsed = split_line(line)
        if parsed is not None:
            analyzer.feed(*parsed)


def run_subscribe(analyzer, args):
    cmd = ["mosquitto_sub", "-h", args.host, "-p", str(args.port), "-t", args.topic, "-v"]
    if args.duration:
        cmd += ["-W", str(args.duration)]
    try:
        proc = subprocess.Popen(cmd, stdout=subprocess.PIPE, text=True, bufsize=1)
    except FileNotFoundError:
        print("mosquitto_sub not found (brew install mosquitto)", file=sys.stderr)
        raise SystemExit(2)
    try:
        for line in proc.stdout:
            parsed = split_line(line)
            if parsed is not None:
                analyzer.feed(*parsed)
    except KeyboardInterrupt:
        pass
    finally:
        if proc.poll() is None:
            proc.terminate()
        proc.wait()
    # mosquitto_sub -W exits with 27 when the time is up; that is the expected end of a timed run.
    if proc.returncode not in (0, 27, -15, -2):
        print(f"mosquitto_sub exited with {proc.returncode}", file=sys.stderr)
        raise SystemExit(2)


def self_test():
    failures = []

    def check(name, got, want):
        if got != want:
            failures.append(f"{name}: got {got!r}, want {want!r}")

    boot_a, boot_b = "0a1b2c3d", "ffee0011"
    topic = "bench-measure/c3-1/seq"
    analyzer = Analyzer()
    # Epoch A: seq 0-4 good, seq 2 again (duplicate), seq 7 after 4 (5 missing), seq 6 late (out-of-order, seq 5 still missing).
    for seq in [0, 1, 2, 3, 4, 2, 7, 6]:
        analyzer.feed(topic, expected_payload(boot_a, seq))
    # Epoch B: seq 0, 1, 2, 3 arrive in order with no faults; a late joiner starts at 40 (no leading gap counted).
    for seq in [0, 1, 2, 3]:
        analyzer.feed(topic, expected_payload(boot_b, 40 + seq))
    # Corrupt: wrong filler byte, wrong length, uppercase hex, missing payload.
    analyzer.feed(topic, expected_payload(boot_b, 44)[:-1] + "z")
    analyzer.feed(topic, expected_payload(boot_b, 45)[:-1])
    analyzer.feed(topic, expected_payload(boot_b, 46).replace(boot_b, boot_b.upper()))
    analyzer.feed(topic, "")

    a = analyzer.epochs[(topic, boot_a)]
    b = analyzer.epochs[(topic, boot_b)]
    check("A received", a.received, 8)
    check("A unique", len(a.seen), 7)
    check("A duplicates", a.duplicates, 1)
    check("A out-of-order", a.out_of_order, 1)
    check("A gaps", a.gaps(), [(5, 5)])
    check("A highest", a.highest, 7)
    check("B received", b.received, 4)
    check("B duplicates", b.duplicates, 0)
    check("B gaps", b.gaps(), [])
    check("corrupt total", analyzer.corrupt_total, 4)

    # A payload as the measurement image sends it (2026-12-01, S3): the filler alone is 160 bytes.
    device = (
        "measure boot=f648fb8c seq=552 len=160 "
        + "ghijklmnopqrstuvwxyzabcdef" * 6
        + "ghij"
    )
    check("device payload", expected_payload("f648fb8c", 552), device)

    gap_only = Analyzer()
    for seq in [0, 1, 2, 5, 6, 9]:
        gap_only.feed(topic, expected_payload(boot_a, seq))
    check("gap ranges", gap_only.epochs[(topic, boot_a)].gaps(), [(3, 4), (7, 8)])
    check("missing total", gap_only.totals()["missing"], 4)

    check("strict gap exit", _exit_for(gap_only, strict=True), 1)
    dup_only = Analyzer()
    for seq in [0, 1, 1, 2]:
        dup_only.feed(topic, expected_payload(boot_a, seq))
    check("duplicate lenient exit", _exit_for(dup_only, strict=False), 0)
    check("duplicate strict exit", _exit_for(dup_only, strict=True), 1)
    check("lenient gap exit", _exit_for(gap_only, strict=False), 0)
    check("corrupt exit", _exit_for(analyzer, strict=False), 1)
    clean = Analyzer()
    clean.feed(topic, expected_payload(boot_a, 0))
    check("clean exit", _exit_for(clean, strict=True), 0)

    if failures:
        for line in failures:
            print(f"self-test FAIL: {line}", file=sys.stderr)
        return 1
    print("self-test ok: counts, gaps, duplicates, out-of-order, corrupt and exit codes")
    return 0


def _exit_for(analyzer, strict):
    saved = sys.stdout
    try:
        with open(os.devnull, "w") as sink:
            sys.stdout = sink
            return analyzer.report(strict)
    finally:
        sys.stdout = saved


def main(argv=None):
    parser = argparse.ArgumentParser(description="Check the measure MQTT sequence stream.")
    parser.add_argument("--stdin", action="store_true", help="read 'topic payload' lines from stdin")
    parser.add_argument("--host", default=os.environ.get("MQTT_HOST", "127.0.0.1"))
    parser.add_argument("--port", type=int, default=1883)
    parser.add_argument("--topic", default="bench-measure/#")
    parser.add_argument("--duration", type=int, default=0, metavar="SECS", help="stop after SECS (0 = until Ctrl-C)")
    parser.add_argument(
        "--strict",
        action="store_true",
        help="also exit 1 on any missing seq, duplicate or out-of-order payload (corrupt is always fatal)",
    )
    parser.add_argument("--self-test", action="store_true", help="run the built-in checks and exit")
    args = parser.parse_args(argv)

    if args.self_test:
        return self_test()

    analyzer = Analyzer()
    if args.stdin:
        run_stdin(analyzer)
    else:
        run_subscribe(analyzer, args)
    return analyzer.report(args.strict)


if __name__ == "__main__":
    sys.exit(main())

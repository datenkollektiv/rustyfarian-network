#!/usr/bin/env python3
"""TCP pass-through relay that squeezes the device's upload window (MQTT TLS heap and stack measurement, ADR 028; lab use only).

The relay never decrypts: TLS stays end to end between the device and the broker.
Device -> upstream reads can be paced (--rate) and stalled (--stall-every / --stall-for), so the
advertised receive window of the relay closes and the device's send buffer fills.
Upstream -> device is never throttled.

Raw non-blocking sockets are used on purpose: each device read is one recv of at most --read-chunk bytes,
so nothing is read ahead of the pacing or the stall. (asyncio streams read the kernel socket into a
user-space buffer of up to about 128 KiB whether or not the code reads, which would hide the squeeze.)

Limit (measured on macOS 27, loopback, 2026-12-01, receiver side via FIONREAD): macOS ignores SO_RCVBUF for the
advertised window. With SO_RCVBUF 1024, 2048 or 4096 set on the listener, on the accepted socket or on both, a
receiver that never reads still queues about 100-120 KB before the sender blocks (default: about 400 KB; earlier runs
up to about 520 KB). So the squeeze works through stall length against a fast sender, not through the buffer size:
the window fills after roughly one backlog of data, then the device's send buffer fills. --rcvbuf therefore defaults
to 0 (kernel default, no setsockopt); a non-zero value is still applied for experiments.

Usage: scripts/tcp-squeeze-relay.py LISTEN_PORT UPSTREAM_HOST:PORT [options]; see --help.
"""

import argparse
import asyncio
import datetime
import socket
import sys
import time


class Stats:
    def __init__(self):
        self.connections = 0
        self.closed = 0
        self.bytes_up = 0
        self.bytes_down = 0
        self.stalls = 0
        self.stall_seconds = 0.0


def log(message):
    stamp = datetime.datetime.now().strftime("%H:%M:%S.%f")[:-3]
    print(f"{stamp} {message}", flush=True)


def rcvbuf_of(sock):
    return sock.getsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF)


async def pump_device_to_upstream(loop, dev, up, conn_id, args, stats, moved, started):
    next_stall = started + args.stall_every if args.stall_every else None
    next_allowed = time.monotonic()
    while True:
        now = time.monotonic()
        if next_stall is not None and now >= next_stall:
            log(f"conn {conn_id} stall start ({args.stall_for:g} s, no reads from device)")
            begun = time.monotonic()
            await asyncio.sleep(args.stall_for)
            took = time.monotonic() - begun
            stats.stalls += 1
            stats.stall_seconds += took
            log(f"conn {conn_id} stall end after {took:.2f} s")
            next_stall += args.stall_every
            continue
        if args.rate:
            wait = next_allowed - now
            if wait > 0:
                await asyncio.sleep(wait)
        data = await loop.sock_recv(dev, args.read_chunk)
        if not data:
            break
        moved["up"] += len(data)
        stats.bytes_up += len(data)
        if args.rate:
            next_allowed = max(time.monotonic(), next_allowed) + len(data) / args.rate
        await loop.sock_sendall(up, data)
    up.shutdown(socket.SHUT_WR)


async def pump_upstream_to_device(loop, dev, up, moved, stats):
    while True:
        data = await loop.sock_recv(up, 65536)
        if not data:
            break
        moved["down"] += len(data)
        stats.bytes_down += len(data)
        await loop.sock_sendall(dev, data)
    dev.shutdown(socket.SHUT_WR)


async def handle(loop, dev, peer, conn_id, args, stats, upstream):
    stats.connections += 1
    started = time.monotonic()
    if args.rcvbuf:
        # macOS does not carry the listener's SO_RCVBUF over to accepted sockets (measured: 2048 on the
        # listener, about 326 KB on the accepted socket), so the small buffer is set on each connection too.
        dev.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, args.rcvbuf)
    log(f"conn {conn_id} open from {peer[0]}:{peer[1]} SO_RCVBUF={rcvbuf_of(dev)}")

    up = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    up.setblocking(False)
    moved = {"up": 0, "down": 0}
    errors = []
    pumps = []
    try:
        await loop.sock_connect(up, upstream)
        pumps = [
            asyncio.ensure_future(pump_device_to_upstream(loop, dev, up, conn_id, args, stats, moved, started)),
            asyncio.ensure_future(pump_upstream_to_device(loop, dev, up, moved, stats)),
        ]
        await asyncio.gather(*pumps)
    except Exception as err:  # one connection's error must not stop the relay
        errors.append(repr(err))
        for task in pumps:
            task.cancel()
    finally:
        dev.close()
        up.close()
        stats.closed += 1
        reason = "; ".join(errors) if errors else "eof"
        log(
            f"conn {conn_id} closed after {time.monotonic() - started:.1f} s, up {moved['up']} B, "
            f"down {moved['down']} B, {reason}"
        )


async def accept_loop(loop, lsock, args, stats, upstream):
    conn_id = 0
    handlers = set()
    while True:
        dev, peer = await loop.sock_accept(lsock)
        dev.setblocking(False)
        conn_id += 1
        task = asyncio.ensure_future(handle(loop, dev, peer, conn_id, args, stats, upstream))
        handlers.add(task)
        task.add_done_callback(handlers.discard)


def parse_upstream(text):
    host, sep, port = text.rpartition(":")
    if not sep or not host or not port.isdigit():
        raise argparse.ArgumentTypeError("UPSTREAM must be HOST:PORT")
    return host, int(port)


def parse_args(argv):
    parser = argparse.ArgumentParser(
        description="Squeeze the device-to-broker direction of a TCP connection (pass-through, no TLS termination).",
    )
    parser.add_argument("listen_port", type=int, help="port the device connects to")
    parser.add_argument("upstream", type=parse_upstream, help="broker HOST:PORT")
    parser.add_argument("--bind", default="0.0.0.0", help="listen address (default 0.0.0.0)")
    parser.add_argument(
        "--rcvbuf",
        type=int,
        default=0,
        metavar="BYTES",
        help="SO_RCVBUF on the listening socket and on each accepted socket; macOS ignores it for the window (see the docstring), so 0 = kernel default",
    )
    parser.add_argument(
        "--rate",
        type=float,
        default=0,
        metavar="BYTES_PER_SEC",
        help="pace device->upstream reads to this rate (0 = unpaced)",
    )
    parser.add_argument(
        "--stall-every",
        type=float,
        default=0,
        metavar="SECS",
        help="stop reading from the device every SECS seconds per connection (0 = never)",
    )
    parser.add_argument(
        "--stall-for",
        type=float,
        default=0,
        metavar="SECS",
        help="length of each stall (must be below --stall-every)",
    )
    parser.add_argument(
        "--read-chunk",
        type=int,
        default=256,
        metavar="BYTES",
        help="device->upstream read size (default 256)",
    )
    args = parser.parse_args(argv)
    if not 0 < args.listen_port < 65536:
        parser.error("LISTEN_PORT must be 1-65535")
    if args.rcvbuf < 0 or args.rate < 0 or args.stall_every < 0 or args.stall_for < 0:
        parser.error("--rcvbuf, --rate, --stall-every and --stall-for must not be negative")
    if args.stall_every and not 0 < args.stall_for < args.stall_every:
        parser.error("--stall-for must be above 0 and below --stall-every")
    if args.stall_for and not args.stall_every:
        parser.error("--stall-for needs --stall-every")
    if args.read_chunk <= 0:
        parser.error("--read-chunk must be above 0")
    return args


def main(argv=None):
    args = parse_args(sys.argv[1:] if argv is None else argv)
    stats = Stats()

    lsock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    lsock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if args.rcvbuf:
        lsock.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, args.rcvbuf)
    lsock.bind((args.bind, args.listen_port))
    lsock.listen(16)
    lsock.setblocking(False)
    applied = rcvbuf_of(lsock)
    log(
        f"listening on {args.bind}:{args.listen_port} -> {args.upstream[0]}:{args.upstream[1]} "
        f"SO_RCVBUF requested={args.rcvbuf} applied={applied} rate={args.rate:g} B/s "
        f"stall-every={args.stall_every:g} s stall-for={args.stall_for:g} s read-chunk={args.read_chunk}"
    )

    async def serve():
        loop = asyncio.get_running_loop()
        upstream = (await loop.getaddrinfo(args.upstream[0], args.upstream[1], family=socket.AF_INET))[0][4]
        await accept_loop(loop, lsock, args, stats, upstream)

    try:
        asyncio.run(serve())
    except KeyboardInterrupt:
        pass
    finally:
        lsock.close()
        log(
            f"summary: connections {stats.connections} (closed {stats.closed}), "
            f"bytes device->upstream {stats.bytes_up}, upstream->device {stats.bytes_down}, "
            f"stalls {stats.stalls} ({stats.stall_seconds:.1f} s stalled)"
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())

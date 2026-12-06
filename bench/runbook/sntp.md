# Bench Runbook - SNTP Wall Clock

The esp-hal SNTP wall clock (E3a, review fixes E3b) on the remote bench: `bench/{c3,c6,s3}/sntp.toml`, three submissions in all.
The release images `hal_*_ddi_tls` call the same helper, so pass these checks before `bench/runbook/ddi-tls.md`.
Each check's header is the source of truth for its steps; this page is the order to run them in.

## Pre-requisites

- The boards' network reaches the NTP server on UDP 123 (G13 in `var/critical-path/critical-path.md`).
- The remote bench answers: `just pi-submit` reads its URL, token and CA from the secrets file.
- No lab CA, broker or DDI proxy is needed: the images open no TLS session and no MQTT session.

The server is the build-time `NTP_SERVER`, `host` or `host:port` (port 123 by default), and defaults to `pool.ntp.org`, the ESP-IDF SNTP default.
An IPv4 literal skips the DNS lookup; IPv6 is refused at the start.

This machine can ask the server first; macOS ships `sntp`, and `-t 2` waits 2 s for the answer:

```bash
sntp -t 2 "${NTP_SERVER:-pool.ntp.org}"
```

- An answer here proves the server works, not that the boards' network reaches it.
- No answer here means the boards will fail too: pick another server, or open UDP 123 on the boards' network.

## Build variables reach the build only from the same shell

`pi-submit` builds the image on this machine, and the build reads `NTP_SERVER` from its environment, or from the dotenv file when the shell does not set it.

- Run each block below in one terminal session, top to bottom.
- From Claude Code, every `!` command is a new shell, so an `export` in one `!` line is gone in the next: use the one-line form below.
- A shell export wins over the dotenv file; keep `NTP_SERVER` in one place.
- A board that logs `[app] refusing to start: …` was built with an invalid `NTP_SERVER` or without `WIFI_SSID`; fix it and rerun.
- `build.rs` declares `NTP_SERVER`, so a changed value rebuilds the image.

## Run, with the default server

```bash
unset NTP_SERVER
just pi-submit c3 hal_c3_sntp --check sntp --wait
just pi-submit c6 hal_c6_sntp --check sntp --wait
just pi-submit s3 hal_esp32s3_sntp --check sntp --wait
```

## Run, with another server

```bash
export NTP_SERVER=<host[:port]>
just pi-submit c3 hal_c3_sntp --check sntp --wait
just pi-submit c6 hal_c6_sntp --check sntp --wait
just pi-submit s3 hal_esp32s3_sntp --check sntp --wait
```

One submission as a single line, for example the first:

```bash
NTP_SERVER=<host[:port]> just pi-submit c3 hal_c3_sntp --check sntp --wait
```

## Reading a failure

- `[sntp] DNS lookup of <name> failed`: the board's network gives it no DNS answer for the name; try an IPv4 literal to separate DNS from NTP.
- `[sntp] attempt N/3 to <server> (<address>) failed: …` three times, then `[sntp] wall clock not set`: no NTP answer within 4 s per attempt, most often UDP 123 blocked on the boards' network (G13).
- The helper looks a name up once and asks the next of up to four addresses on each retry, so three failures on three different addresses point at the network, not at one pool server.
- `… outside [1704067200, 2085978496) s`: the server answered a date before 2024 or from 2036-02-07 on, and the clock stays unset; pick another server.
- `[sntp] attempt N/3: <server> (<address>) sent a kiss-of-death, moving on to the next address`: that address refused this client (deny, restrict or rate); the helper never asks it again in this call and asks the next one.
- `[sntp] <server> (<address>) sent a kiss-of-death and no other address is left`: every address refused, or the server is an IPv4 literal; pick another server.
- `[app] refusing to start: Wi-Fi did not come up within …`: a Wi-Fi problem, not an SNTP one; rerun `<board>/connect` first.

## After the run

- Each submission ends with a verdict and a log under `bench/<board>/logs/` (git-ignored, it records board MACs).
- Record pass or fail per board, with the date, the tested git revision, the server and the log name, under the E3a and E3b entries of `docs/features/ddi-client-v1.md`; a pass on HEAD closes the rerun E3b owes.
- A pass with the server the release images will use also confirms G13 in `var/critical-path/critical-path.md` for that server.

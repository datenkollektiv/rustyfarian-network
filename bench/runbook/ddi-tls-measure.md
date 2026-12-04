# Bench Runbook - TLS heap and stack measurement

The TLS heap and stack measurement (ADR 028, "Heap for `mqtts://`") answers how much heap and stack the DDI client over `https://` needs while the MQTT session runs `mqtts://` on the same chip.
It has two parts, and each check's header is the source of truth for its steps; this page is the order to run them in and the table to fill in.

- Part (a), the heap and stack runs: `c3/ddi-tls-measure-hal`, `c6/ddi-tls-measure-hal` and `s3/ddi-tls-measure-hal` (the esp-hal measurement images `hal_*_ddi_tls_measure`), and `c3/ddi-tls-measure-idf` and `c6/ddi-tls-measure-idf` (the ESP-IDF release images, which log their own marks).
- Part (b), the integrity run: `c3/mqtts-squeeze-hal` and `s3/mqtts-squeeze-hal`, the MQTT session through a squeezed TCP window with a 10 ms QoS 0 publish stream.

The results so far are in the table at the end.

## Pre-requisites

- The lab CA exists in `tmp/ddi-lab-ca` (`just ddi-lab-ca <dns-name> <ipv4>`); its `valid-ip` leaf names the IPv4 the boards reach this machine on.
- The dotenv file holds `DDI_MGMT_URL`, `DDI_MGMT_USER` and `DDI_MGMT_PASS` of the lab server, and `just ddi-tenant-init` ran once against it.
- The boards' network reaches `pool.ntp.org` on UDP 123: `bench/runbook/sntp.md` shows how to check it.
- The remote bench answers: `just pi-submit` reads its URL, token and CA from the secrets file.
- The remote bench reaches this machine on TCP 8443 to 8449 only, so the DDI proxy listens on `8443`, the broker's TLS listener on `8448` and the squeeze relay on `8445`.

The broker runs with its TLS listeners, plain `1883` and `8448` (`valid-ip`, accepted); part (b) also needs the plain listener for `just mqtt-seq-check`:

```bash
LOCAL_MQTT_TLS=1 just mosquitto up
```

The DDI lab proxy runs over TLS with the `valid-ip` leaf in a terminal of its own, forwarding to `DDI_MGMT_URL` at 200 KiB/s:

```bash
DDI_LAB_PROXY_PORT=8443 DDI_LAB_PROXY_RATE=204800 just ddi-proxy-tls valid-ip
```

`MQTT_HOST` is read from the `valid-ip` leaf, so it always matches the certificate the boards verify, and the DDI base URL uses the same address:

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
echo "MQTT_HOST=$MQTT_HOST"
ifconfig | grep -q "inet $MQTT_HOST " && echo "host holds $MQTT_HOST" || echo "host does NOT hold $MQTT_HOST"
nc -z -G 2 "$MQTT_HOST" 8443 && nc -z -G 2 "$MQTT_HOST" 8448 && echo "proxy and broker answer"
```

- An empty `MQTT_HOST` means the leaf is missing or has no IP address: rerun `just ddi-lab-ca <dns-name> <ipv4>`.
- `does NOT hold`: the interface on the boards' network is down or unplugged; reconnect it, or reissue the lab CA for the current address.

## Build variables reach the build only from the same shell

Two builds read the shell: `just ddi-bundle` builds the update, and `just pi-submit` builds the 1.0.0 image it flashes.
Both carry the controller id, the token, `DDI_BASE_URL`, `DDI_CA_CERT`, `MQTT_HOST` and `MQTTS_PORT`, so both must run in the same shell.

- Run each block below in one terminal session, top to bottom.
- From Claude Code, every `!` command is a new shell, so an `export` in one `!` line is gone in the next; run these blocks in a terminal.
- A shell export wins over the dotenv file; leave `NTP_SERVER` unset, so the esp-hal images ask `pool.ntp.org` like the ESP-IDF ones.
- Part (a) builds with the default `MEASURE_PUBLISH_MS`, and part (b) builds with `MEASURE_PUBLISH_MS=10` and `MQTTS_PORT=8445`; the check cannot set them, so each block sets them in its own shell.
- Each board's controller id and lab token live in `tmp/ddi-tls-<board>-vars.sh` (git-ignored, mode 600), which each board block sources; the dotenv file holds neither.
- `just ddi-target-reset` creates the target with that token, so a fresh random token per board is fine.
- `just ddi-target-reset` recreates the target, so the server forgets the update the last run installed.
- `V` is the update's version: any version above 1.0.0 never published for this example and controller id; when `just ddi-publish` says `a rebuilt image needs a new version`, raise it and rerun the block.

## NVS survives a remote job

The esp-hal measurement images read the same `nvs` as the release images, so the rule of [NVS survives a remote job](ddi-tls.md#nvs-survives-a-remote-job) applies here unchanged.
After an ESP-IDF job, wait until `just ddi-action` shows `code=1005 detail=records_unreadable` before the esp-hal half of a board block, and rerun that block's lines for the example.
Before the bug 024 fix, each such boot cleared at most one foreign `nvs` sector, so the 1005 could come back on the next boot: on 2026-12-01 the C6 needed five 1005 boots and the S3 one, so repeat the delivery wait and the rerun until a boot logs no `a damaged record may have been newer` line (bug 024, `docs/bugs/archive/024-flash-kv-loss-finding-per-foreign-sector-2026-12-03.md`).

## Common setup

Once, the per-board files; an existing file is kept, so its target and published updates stay valid:

```bash
for b in c3 c6 s3; do f=tmp/ddi-tls-$b-vars.sh; [ -f "$f" ] || (umask 077; printf 'export DDI_CONTROLLER_ID=%s-ddi-tls\nexport DDI_TOKEN=%s\n' "$b" "$(openssl rand -hex 16)" > "$f"); done
```

In every terminal that runs a board block:

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
export DDI_BASE_URL=https://$MQTT_HOST:8443/DEFAULT DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem MQTTS_PORT=8448
unset NTP_SERVER DDI_DEMO_UNHEALTHY FIRMWARE_VERSION DDI_WALL_CLOCK_SECS MEASURE_PUBLISH_MS
export V=1.2.0
```

`V=1.2.0` is for part (a); part (b) uses `V=1.3.0`, because its images are rebuilt with other build variables.

## Assign only once the new image is up

After a job the board keeps running its image, and a DDI image keeps polling the lab server under its controller id.
An assignment made before the next job is flashed therefore goes to the old image, so each block below resets the target before it submits.

- Part (a), ESP-IDF: assign from a second terminal once the first shows `[app] nudge topic … registered`, as in `ddi-tls.md`.
- Part (a), esp-hal: assign only once the first shows a `[measure] phase=mqtts-up` line, so the idle heap with `mqtts://` up is sampled before the admission.
- Part (b): assign only after the admission step has started, that is once the submission's output shows the `▶` line of the step `The pre-assigned update is admitted …`.
  The 180 s window of the check rejects a reboot, and the update reboots about a minute after its admission, so an assignment made during the window fails the window.
  The DDI polls still reach the lab server every 30 s inside the window, so the window carries DDI traffic without the update.

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.2.0
just ddi-assign hal_c3_ddi_tls_measure "$V"
```

Use the board file, `V` and example of the submission that is running; the check waits 600 s for the admission.

## Part (a): the heap and stack runs

Each block runs the esp-hal measurement image and then the ESP-IDF release image of the same chip, and each submission ends with its verdict and log.
The esp-hal image logs its marks as `[measure]` lines; the ESP-IDF image logs its marks on its own status lines and its restart line.

### C3, both tiers

```bash
source tmp/ddi-tls-c3-vars.sh
just ddi-bundle hal_c3_ddi_tls_measure "$V"
just ddi-publish hal_c3_ddi_tls_measure "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 hal_c3_ddi_tls_measure --check ddi-tls-measure-hal --wait
```

From a second terminal, once the start line of that submission is up:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.2.0
just ddi-assign hal_c3_ddi_tls_measure "$V"
```

```bash
source tmp/ddi-tls-c3-vars.sh
just ddi-bundle idf_c3_ddi_tls "$V"
just ddi-publish idf_c3_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 idf_c3_ddi_tls --check ddi-tls-measure-idf --wait
```

From a second terminal, once the start line of that submission is up:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.2.0
just ddi-assign idf_c3_ddi_tls "$V"
```

### C6, both tiers

```bash
source tmp/ddi-tls-c6-vars.sh
just ddi-bundle hal_c6_ddi_tls_measure "$V"
just ddi-publish hal_c6_ddi_tls_measure "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c6 hal_c6_ddi_tls_measure --check ddi-tls-measure-hal --wait
```

From a second terminal, once the start line of that submission is up:

```bash
source tmp/ddi-tls-c6-vars.sh
export V=1.2.0
just ddi-assign hal_c6_ddi_tls_measure "$V"
```

```bash
source tmp/ddi-tls-c6-vars.sh
just ddi-bundle idf_c6_ddi_tls "$V"
just ddi-publish idf_c6_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c6 idf_c6_ddi_tls --check ddi-tls-measure-idf --wait
```

From a second terminal, once the start line of that submission is up:

```bash
source tmp/ddi-tls-c6-vars.sh
export V=1.2.0
just ddi-assign idf_c6_ddi_tls "$V"
```

### S3, esp-hal only

The ESP-IDF tier has no S3 image.

```bash
source tmp/ddi-tls-s3-vars.sh
just ddi-bundle hal_esp32s3_ddi_tls_measure "$V"
just ddi-publish hal_esp32s3_ddi_tls_measure "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit s3 hal_esp32s3_ddi_tls_measure --check ddi-tls-measure-hal --wait
```

From a second terminal, once the start line of that submission is up:

```bash
source tmp/ddi-tls-s3-vars.sh
export V=1.2.0
just ddi-assign hal_esp32s3_ddi_tls_measure "$V"
```

### Reading the numbers of part (a)

- `[measure] phase=boot` is the first line of the esp-hal image after `[app] start`, before Wi-Fi, and the heap there is the heap of the image with nothing connected.
- `[measure] phase=mqtts-up` lines come every 5 s once MQTT connected, and the first one before the update is the idle heap with `mqtts://` up; its `heap_min` already holds the handshake peak, because nothing before the update drew more.
- `[measure] summary` comes right before the restart of the update; its `heap_min` is the peak since boot, the authoritative number, and `stack_min` the main stack's least free bytes.
- The phase label of the sampler reads `download` during the library's download; the summary's minimum is the figure to record, the label is only a guide.
- The ESP-IDF status line appears every 30 s, and the 2026-12-01 release run logged none before the update, so its heap and stack readings come from the restart line and the status line after the update.
- `[app] restart: caller stack min free N B` is the `ota-download` thread's mark on a successful update.
- The handshake durations are `[mqtt] TLS handshake with … done … in N ms` and `[ota] DDI TLS: handshake with … done … in N ms` on the esp-hal tier; the ESP-IDF tier logs none, so its MQTT figure is the difference between the `[mqtt] connecting to` and `[mqtt] connected` timestamps of its log, which includes the TCP connect and the CONNACK.

## Part (b): the integrity run

The integrity run puts the device's `mqtts://` session through a squeezed TCP window while it publishes a QoS 0 stream every 10 ms, and checks on the broker that every payload arrived intact and in order.
It needs three terminals on this machine and one submission per board; run it for C3 first, then S3.

Terminal 1 starts the relay, which stalls the device's reads for 8 s every 30 s (arguments: port, rcvbuf, stall every, stall for):

```bash
just mqtts-squeeze 8445 0 30 8
```

Terminal 2 starts the broker-side checker before the submission, so it covers the whole job:

```bash
MQTT_HOST=127.0.0.1 just mqtt-seq-check --duration 600
```

Note the clock time at which terminal 3 submits, in `HH:MM`, because the broker report needs it.

Terminal 3 builds the update and the image with the integrity variables, then submits the C3 check:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.3.0 MEASURE_PUBLISH_MS=10 MQTTS_PORT=8445
just ddi-bundle hal_c3_ddi_tls_measure "$V"
just ddi-publish hal_c3_ddi_tls_measure "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 hal_c3_ddi_tls_measure --check mqtts-squeeze-hal --wait
```

When the submission prints the `▶` line of the admission step, the 180 s window has ended; from a second terminal, assign the update:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.3.0
just ddi-assign hal_c3_ddi_tls_measure "$V"
```

After the run:

```bash
just mosquitto-report 14:05 c3-ddi-tls
```

- Replace `14:05` with the submission time from above, and `c3-ddi-tls` with the controller id of the board (`client_id=` on its `[mqtt] configured broker` line).
- `just mosquitto-report` exits 1 on an MQTT protocol error or a malformed packet of that client; any such line goes into the table.
- The checker's `--duration` ends the run on its own; Ctrl-C ends it earlier and prints the same summary.

For S3, use `source tmp/ddi-tls-s3-vars.sh`, the example `hal_esp32s3_ddi_tls_measure`, the check `mqtts-squeeze-hal` on the `s3` board, and the same three terminals; the relay and the checker are the same.

In the submission's log, open the file its summary names under `bench/<board>/logs/` and look for these lines by eye:

- `[mqtt] connected` and `[mqtt] disconnected`: the reconnects of the window; the count of `connected` minus one is the reconnects.
- `tls write interrupted`: expected none; the window rejects it, so a pass means none happened.
- `[measure] publish seq=` with `failed`: the refused publishes, the last one carries the count since its previous line.
- `[measure] summary`: its `published` and `publish_failed` are the device's counts for the boot before the update.
- `[measure] publish stream on … every 10 ms`: confirms the build of the integrity run.

The checker reports, per boot: `received`, `unique`, `duplicates`, `out-of-order`, the `seq` range and the `missing` count, and in total `corrupt`.
`corrupt` must be 0; `missing` is informative at QoS 0 and counts the drops of the session, and duplicates or out-of-order arrivals are a warning that should not happen.
The payloads of the first boot carry that boot's id, and the update's image has its own boot id, so the update's epoch is reported apart.

## Reading a failure

- `[sntp] wall clock not set` (esp-hal) or `SNTP started, clock not set after 20 s` (ESP-IDF): no NTP answer; run `bench/runbook/sntp.md` before anything else.
- `DDI poll answered: Unauthorized` or `NotFound`: the image carries another token or id than the target; rerun the whole block, from `source`, in one shell.
- `DDI_CONTROLLER_ID must be set`: the block ran without its `source` line.
- No `deployment … admitted` within the step: the update was not assigned, or the target was reset after the assignment.
- `refused: Policy up_to_date`: `V` is not above 1.0.0.
- `TLS handshake with … failed` or `mbedtls_ssl_handshake returned`: the board does not accept the proxy's or the broker's leaf; check the `ifconfig` line above and that both builds took `DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem`.
- `MbedtlsError(-32512` or `DDI TLS not started`: Mbed TLS could not allocate a session; keep the log and record the `heap_min` of the last `phase=` line as the figure.
- `the OTA records are unreadable`, `a damaged record may have been newer` or `reported 1005`: the board's `nvs` held another tier's data or an older job's records; rerun as in [NVS survives a remote job](#nvs-survives-a-remote-job).
- `ESP-ROM:` or `rst:0x` inside the window of part (b): the device rebooted; a reboot before the update is a failure of the integrity run, and the log's last `[measure] phase=` line shows the heap at that moment.
- `TRANSPORT_STALLED` or `transport stalled` in the window: the runner ended the session after the stalls outlasted its limit; shorten `stall_for` or rerun the relay with a shorter stall.
- `tls write interrupted` in the window: the write latch of the record-fits writer tore a session down; it is a regression of the fix in `docs/project-lore.md` ("esp-hal Bare-Metal Stack"), so keep the log and report it.
- A part (b) window that fails with `ESP-ROM:` right after the `▶` line of the admission step means the assignment was made inside the window; assign after the window next time.
- `[measure] publish stream on … every 10 ms` absent from the clock-and-nudge step of part (b): the build did not take `MEASURE_PUBLISH_MS=10`; rebuild in the shell that exports it.
- `[mqtt] disconnected` during part (b) is recorded, not a failure; read the reconnect count from the log as described above.
- `rolling back`: the update never turned healthy, most often because `mqtts://` never connected; check the `8448` or `8445` listener and the router rule.
- No admission and `just ddi-action` shows `code=1007 detail=previously_rolled_back`: raise `V` and rerun as in the same section; an action that went to the image left running by the last job looks the same in the check.
- `DDI request to … deferred: the download holds the TLS session` (ESP-IDF) or the same line on esp-hal: normal; the refused poll backs off and is retried after the download, so it is not a failure.
- `mbedtls_ssl_handshake returned -0x2700` during a download on ESP-IDF: a second DDI TLS session was open, which the 2026-12-01 serialisation prevents, so keep the log and the `heap_min` figure and report it; an image built before that fix can show it.

## After the run

- Each submission ends with a verdict and a log under `bench/<board>/logs/` (git-ignored, it records board MACs).
- Fill in the table below with the figures of each run, the date, the tested git revision and the log names.
- Record the table's results in two places: the TLS heap and stack measurement item under the State section of `docs/features/ddi-client-v1.md`, and the "Heap for `mqtts://`" item of [ADR 028](../../docs/adr/028-esp-hal-ddi-tls-stack.md).
- Stop the relay with Ctrl-C in terminal 1, the checker in terminal 2 and the proxy in its own terminal, and the TLS listeners with `just mosquitto restart` (plain only) when the run is over.

## Results

Part (a), per board and tier; the figures are bytes unless stated, and `—` means the release image does not log the figure.

### esp-hal tier

| Figure | C3 esp-hal | C6 esp-hal | S3 esp-hal |
|:-------|:-----------|:-----------|:-----------|
| Heap free at boot (`phase=boot heap_free`) | 139,264 | 139,264 | 139,264 |
| Idle heap free with `mqtts://` up, before the update (`idle_heap_free`) | 56,856 | 54,536 | 56,796 |
| Handshake peak, the heap minimum before the update (`idle_heap_min`) | 19,684 | 16,904 | 20,300 |
| Heap minimum during the update, since boot (summary `heap_min`) | 19,684 | 16,904 | 19,860 |
| Heap free with `mqtts://` up after the update (`after_heap_free`) | 56,712 | 54,516 | 56,652 |
| Main stack minimum free (summary `stack_min`) | 116,116 of 137,336 | 217,116 of 238,352 | 131,432 of 153,096 |
| MQTT TLS handshake, ms (`mqtt_handshake_ms`) | 1,104 | 1,878 | 2,478 |
| DDI poll TLS handshake, ms (note 1) | 2,100 to 2,200 first after boot, about 1,100 later | about 1,070 first after boot, about 980 later | about 1,410 first after boot, about 1,300 later |
| DDI download TLS handshake, ms (`download_handshake_ms`) | 1,099 | 977 | 1,294 |
| C3 only: MQTT handshake below the 5 s `connection_timeout` | yes | — | — |
| Verdict and log name, date, revision, `V` | PASS 9/9 (note 2) | PASS 9/9 (note 3) | PASS 9/9 (note 4) |

1. First `[ota] DDI TLS: handshake … in N ms` line in the job log.
2. C3 esp-hal verdicts:
   - PASS 9/9 on 2026-12-01, `f963de0`, `V=1.2.0`, `measure-ddi-tls-measure-hal-c3-20261201-093343.log`.
   - Repeated PASS 9/9 on the uncommitted fixes, `V=1.3.0`, `measure-ddi-tls-measure-hal-c3-20261201-225822.log` (heap minimum 19,664).
3. C6 esp-hal verdicts:
   - PASS 9/9 on 2026-12-01 (uncommitted on `f963de0`), `V=1.3.0`, `measure-ddi-tls-measure-hal-c6-20261201-223345.log`.
   - Five earlier boots reported 1005 for the ESP-IDF NVS pages left in `nvs`.
4. S3 esp-hal verdicts:
   - PASS 9/9 on 2026-12-01 (uncommitted on `f963de0`, with the summary drain fix), `V=1.3.1`, `measure-ddi-tls-measure-hal-s3-20261201-225416.log`.
   - One earlier boot reported 1005.
   - The 1.3.0 run timed out because the reset cut the summary line.

### ESP-IDF tier

| Figure | C3 ESP-IDF | C6 ESP-IDF |
|:-------|:-----------|:-----------|
| Heap minimum during the update, since boot (`[app] restart` `heap min free`) | 32,160 | 137,360 |
| Heap free with `mqtts://` up after the update (status `heap free`) | 93,664 | 199,052 |
| Main stack minimum free (status `main stack min free` after the update) | 27,928 | 28,016 |
| Worker stack minimum free (ESP-IDF status `worker stack min free`) | 10,268 | 9,984 |
| Download stack minimum free (ESP-IDF restart line `caller stack min free`) | 6,752 | 6,624 |
| MQTT TLS handshake, ms (connected minus connecting timestamp) | 1,560 | 660 |
| C3 only: MQTT handshake below the 5 s `connection_timeout` | yes | — |
| Verdict and log name, date, revision, `V` | PASS 7/7 (note 5) | PASS 7/7 (note 6) |

5. C3 ESP-IDF verdict:
   - PASS 7/7 on 2026-12-01 after the ESP-IDF slot fix and the slot growth (uncommitted on `f963de0`), `V=1.3.0`, `measure-ddi-tls-measure-idf-c3-20261201-222454.log`.
   - The poll during the download was deferred.
6. C6 ESP-IDF verdict:
   - PASS 7/7 on 2026-12-01 (uncommitted on `f963de0`), `V=1.3.0`, `measure-ddi-tls-measure-idf-c6-20261201-223728.log`.
   - The poll during the download was deferred.

Part (b), per board; each run is one submission and one checker epoch per boot.

| Figure | C3 esp-hal | S3 esp-hal |
|:-------|:-----------|:-----------|
| Published before the update (summary `published`) | 13,592 | 14,848 |
| Refused publishes before the update (summary `publish_failed`) | 1,891 | 1,440 |
| Received by the checker for that boot (`received`) | 13,538 (seq 0 to 13,537; note 7) | 14,847 (seq 0 to 14,846; note 8) |
| Unique, missing in ranges (`unique`, `missing`) | 13,538, 0 | 14,847, 0 |
| Duplicates and out-of-order (expected 0) | 0, 0 | 0, 0 |
| Corrupt payloads (`corrupt`, must be 0) | 0 | 0 |
| Broker protocol errors for the client (`just mosquitto-report`, must be 0) | 0 | 0 |
| Reconnects in the window (`[mqtt] connected` lines minus one) | 0 | 0 |
| `tls write interrupted` lines (expected 0) | 0 | 0 |
| Update healthy with `mqtts://` up after the reboot (yes or no) | yes | yes |
| Verdict, date, revision, `V` and log name | PASS 6/6 (note 9) | PASS 6/6 (note 10) |

7. C3 esp-hal received: the last 54 accepted publishes were still queued at the update's reset.
8. S3 esp-hal received: the last accepted publish was still queued at the reset.
9. C3 esp-hal squeeze verdict:
   - PASS 6/6 on 2026-12-01 (uncommitted on `f963de0`), `V=1.3.1`, `measure-mqtts-squeeze-hal-c3-20261201-230923.log`.
   - The relay stalled reads for 8 s 18 times over both boots.
10. S3 esp-hal squeeze verdict:
   - PASS 6/6 on 2026-12-01 (uncommitted on `f963de0`), `V=1.3.3`, `measure-mqtts-squeeze-hal-s3-20261201-231526.log`.
   - The 1.3.2 run at 23:01 also passed.
   - Its broker counts were lost to a checker bug fixed the same night.

## Open risks

- The ESP-IDF OTA slots grew on 2026-12-01 to 1.9375 MiB (2,031,616 B, `ota_1` at `0x210000`); with the bench inputs `idf_c6_ddi_tls` is 1,972,096 B (59,520 B spare) and `idf_c3_ddi_tls` 1,887,760 B.
  A partition table cannot change over OTA, so a local board needs one serial flash of the new layout (`just flash <example>`) before its next OTA; the remote bench writes the table with each job.
- The esp-hal measurement images are bench-only (feature `bench-heap-stats`); a release bundle is `hal_*_ddi_tls`, never a measurement image.

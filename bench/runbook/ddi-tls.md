# Bench Runbook - DDI over HTTPS

The release images of the DDI client over `https://` with the `mqtts://` nudge, on the remote bench: `bench/{c3,c6,s3}/ddi-tls-hal.toml` and `bench/{c3,c6}/ddi-tls-idf.toml`, five submissions in all.
Each check's header is the source of truth for its steps; this page is the order to run them in.

Each run flashes version 1.0.0, which sets its wall clock, takes an update the lab server already holds for it, installs that update over `https://`, and turns healthy only with `mqtts://` connected.
The esp-hal runs are E3 (B6 on the S3), the ESP-IDF runs cover S1a (HTTPS) and the ESP-IDF `mqtts://` nudge, and the C3 and C6 runs of both tiers feed B4.

## Pre-requisites

- The lab CA exists in `tmp/ddi-lab-ca` (`just ddi-lab-ca <dns-name> <ipv4>`); its `valid-ip` leaf names the IPv4 the boards reach this machine on.
- The dotenv file holds `DDI_MGMT_URL`, `DDI_MGMT_USER` and `DDI_MGMT_PASS` of the lab server, and `just ddi-tenant-init` ran once against it.
- A local lab server runs: `just hawkbit up` starts it on loopback, and its in-memory state is lost on `down`, so `just ddi-tenant-init` and every publish are repeated after a restart.
- The boards' network reaches `pool.ntp.org` on UDP 123: `bench/runbook/sntp.md` shows how to check it, and its `c3/sntp` run proves it from the bench.
- The remote bench answers: `just pi-submit` reads its URL, token and CA from the secrets file.
- The remote bench reaches this machine on TCP 8443 to 8449 only, so the DDI proxy listens on `8443` and the broker's TLS listener on `8448`.

The broker runs with its TLS listeners, plain `1883` and `8448` (`valid-ip`, accepted):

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
- Each board's controller id and lab token live in `tmp/ddi-tls-<board>-vars.sh` (git-ignored, mode 600), which each board block sources; the dotenv file holds neither.
- `just ddi-target-reset` creates the target with that token, so a fresh random token per board is fine; never paste a placeholder in angle brackets, zsh reads `<…>` as a redirection.
- `just ddi-target-reset` recreates the target, so the server forgets the update the last run installed.
- `V` is the update's version: any version above 1.0.0 never published for this example and controller id; when `just ddi-publish` says `a rebuilt image needs a new version`, raise it (`export V=1.1.1`) and rerun the block.

## NVS survives a remote job

The remote bench writes an image by its partition table: bootloader, table and `app` partitions are written, `otadata` is erased, and `nvs` keeps what the board's last job left there.

- An ESP-IDF job leaves NVS pages that the esp-hal record store cannot read, so the first esp-hal DDI image after it logs `[ota] the OTA records are unreadable; repairing` or `[ota] records: a damaged record may have been newer than the ones in use`, and reports the first offered action 1005 `records_unreadable` (`… is reported 1005 without being retrieved`); the `ddi-tls-hal` check fails on that line.
- The finding clears only when that 1005 reaches the server: the board keeps running after the failed job and delivers it within a minute or two.
- Before the rerun, wait until `just ddi-action` shows `code=1005 detail=records_unreadable`; `just ddi-target-reset` before that deletes the action, the report is never delivered, and every later boot reports 1005 again.
- Then rerun the esp-hal half; the published set is reused when `V` stays the same.
- The reverse needs nothing: an ESP-IDF image erases an `nvs` partition it cannot use and starts with fresh records.
- The `app` partitions are written without their trailing `0xFF`, so the slot the image leaves empty keeps the image of an older job.
- A version the board once refused `previously_rolled_back` stays refused on that board until another version passes its health check: raise `V`, then bundle and publish again.
- To rerun, repeat the board block's lines for that example; `just ddi-bundle` and `just ddi-publish` are skipped when `V` stays the same.

A bench option to erase `nvs` and the empty slot before a check is requested (rustyfarian-bench review queue, `network-bench-erase-partitions.md`); with it, the rerun goes away.

## Common setup

Once, the per-board files; an existing file is kept, so its target and published updates stay valid:

```bash
for b in c3 c6 s3; do f=tmp/ddi-tls-$b-vars.sh; [ -f "$f" ] || (umask 077; printf 'export DDI_CONTROLLER_ID=%s-ddi-tls\nexport DDI_TOKEN=%s\n' "$b" "$(openssl rand -hex 16)" > "$f"); done
```

In every terminal that runs a board block:

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
export DDI_BASE_URL=https://$MQTT_HOST:8443/DEFAULT DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem MQTTS_PORT=8448
unset NTP_SERVER DDI_DEMO_UNHEALTHY FIRMWARE_VERSION DDI_WALL_CLOCK_SECS
export V=1.1.0
```

## Assign only once the new image is up

After a job the board keeps running its image, and a DDI image keeps polling the lab server under its controller id.
An assignment made before the next job is flashed therefore goes to the old image, which installs or refuses it outside the check.
So each block below resets the target before it submits, and the assignment is made from a second terminal once the first shows `[app] nudge topic … registered` (both tiers print it):

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.1.0
just ddi-assign hal_c3_ddi_tls "$V"
```

Use the board file, `V` and example of the submission that is running; the check waits 600 s for the admission.

## C3, both tiers

```bash
source tmp/ddi-tls-c3-vars.sh
just ddi-bundle hal_c3_ddi_tls "$V"
just ddi-publish hal_c3_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 hal_c3_ddi_tls --check ddi-tls-hal --wait
just ddi-bundle idf_c3_ddi_tls "$V"
just ddi-publish idf_c3_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 idf_c3_ddi_tls --check ddi-tls-idf --wait
```

## C6, both tiers

```bash
source tmp/ddi-tls-c6-vars.sh
just ddi-bundle hal_c6_ddi_tls "$V"
just ddi-publish hal_c6_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c6 hal_c6_ddi_tls --check ddi-tls-hal --wait
just ddi-bundle idf_c6_ddi_tls "$V"
just ddi-publish idf_c6_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c6 idf_c6_ddi_tls --check ddi-tls-idf --wait
```

## S3, esp-hal only

The ESP-IDF tier has no S3 image.

```bash
source tmp/ddi-tls-s3-vars.sh
just ddi-bundle hal_esp32s3_ddi_tls "$V"
just ddi-publish hal_esp32s3_ddi_tls "$V"
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit s3 hal_esp32s3_ddi_tls --check ddi-tls-hal --wait
```

## Switch between the tiers

The `ddi-tls-switch` checks move one board between the tiers by DDI, one leg per submission.
`c3/ddi-tls-switch` and `c6/ddi-tls-switch` start on the ESP-IDF image at 1.0.0 and take the esp-hal image at `V`.
`c3/ddi-tls-switch-mirror` and `c6/ddi-tls-switch-mirror` start on the esp-hal image at 1.0.0 and take the ESP-IDF image at `V`.
Each board therefore needs two submissions, run back to back on the same board, without erasing `nvs` in between.
They are the 0.10.0 gate for the shared `nvs` store (`docs/features/tier-neutral-stores-v1.md`).

Use one version `V` above 1.0.0 that the board never ran before, and use it for both legs.
A version the board refused before stays refused.

Run the lab setup of the [pre-requisites](#pre-requisites) first.
Run the block below in one terminal session, top to bottom.
It publishes both examples at `V`, because each leg installs the other tier's image.

```bash
source tmp/ddi-tls-c3-vars.sh
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
export DDI_BASE_URL=https://$MQTT_HOST:8443/DEFAULT DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem MQTTS_PORT=8448
unset NTP_SERVER DDI_DEMO_UNHEALTHY FIRMWARE_VERSION DDI_WALL_CLOCK_SECS
export V=1.2.0
just ddi-bundle hal_c3_ddi_tls "$V"
just ddi-publish hal_c3_ddi_tls "$V"
just ddi-bundle idf_c3_ddi_tls "$V"
just ddi-publish idf_c3_ddi_tls "$V"
```

Record the commit with `git rev-parse --short HEAD` and the sha256 of both bundles (`shasum -a 256 tmp/ddi-bundle/*.bin`) in the verdict, so the run can be reproduced.

The first submission starts on ESP-IDF and takes the esp-hal image:

```bash
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 idf_c3_ddi_tls --check ddi-tls-switch --wait
```

When the log shows `[app] nudge topic … registered`, assign the esp-hal image from a second terminal:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.2.0
just ddi-assign hal_c3_ddi_tls "$V"
```

Once that check passes, the second submission starts on esp-hal and takes the ESP-IDF image.
Reset the target first, so the server forgets the installed set:

```bash
just ddi-target-reset
FIRMWARE_VERSION=1.0.0 just pi-submit c3 hal_c3_ddi_tls --check ddi-tls-switch-mirror --wait
```

When the log shows `[app] nudge topic … registered`, assign the ESP-IDF image from a second terminal:

```bash
source tmp/ddi-tls-c3-vars.sh
export V=1.2.0
just ddi-assign idf_c3_ddi_tls "$V"
```

The C6 checks use `tmp/ddi-tls-c6-vars.sh` and the `c6` board, with `idf_c6_ddi_tls` and `hal_c6_ddi_tls` in the same order.
The S3 has no ESP-IDF DDI image, so it has no switch check.

- Run the switch checks after the `ddi-tls-idf` and `ddi-tls-hal` checks of the same board, once their verdicts are delivered.
- `just ddi-action` shows `status=finished` for a successful action and `status=error` for a failed one.
- A `[nvs] erased N sectors of the old esp-hal record log` line on the first 0.10.0 boot of a board that ran a pre-0.10.0 esp-hal image fails the first step once.
- The sweep runs only once, so a rerun of the same submission passes that step.
- A reject of `refused: another verdict` or `is already closed` means the board offered a second verdict for an action.
- Check the action with `just ddi-action` before the rerun.
- The checks do not cover the provisioning record, because the DDI images never open the provisioning store; `c3/nvs-store` covers that store.
- After the run, paste back the verdict of each submission, the log name under `bench/<board>/logs/`, the output of `just ddi-action`, the recorded commit and bundle sha256 values, and the excerpt below with addresses replaced by placeholders.
- Replace `LOG_NAME` with the log's file name before running it.

```bash
grep -E 'DDI example|boot slot noted|nvs at 0x9000|is healthy|delivered|admitted|unreadable|1005|refus|heap free' bench/c3/logs/LOG_NAME
```

## Rebuild the lab setup after `tmp/` was emptied

The lab CA and the per-board files live in `tmp/`, so an emptied `tmp/` takes both with it.
The first sign is the proxy refusing to start with `no leaf "valid-ip" in …/tmp/ddi-lab-ca`.
Each block below is one step, run from the repository root.

### 1. Reissue the lab CA

- [ ] The lab CA and its leaves exist again, for the address the boards reach this machine on.

```bash
(just ddi-lab-host ca)
```

Expect `Lab CA and leaves in tmp/ddi-lab-ca/ (ECDSA P-256, SHA-256), for <name>.local and <ipv4>.` first and `ddi-lab-host ca: lab CA written for <name>.local and <ipv4>` as the last line.

- The address defaults to the one of the default route; when the boards' network is another one, export `LAB_IPV4` first.
- `Error: this machine does not hold …` means `LAB_IPV4` names no address of this machine.
- `Error: … already holds a lab CA` means the set survived; skip this step.

### 2. Recreate the per-board files

- [ ] Each board has its controller id and a token again.

```bash
(just ddi-lab-host vars)
```

Expect one line per board, `tmp/ddi-tls-c3-vars.sh written (new token)` or `… kept`, and `ddi-lab-host vars: 3 written, 0 kept` as the last line.

### 3. Restart the broker with the new leaf

- [ ] The broker serves the reissued `valid-ip` leaf on `8448`.

```bash
(just mosquitto down)
```

Expect `[mosquitto] stopped`, or `[mosquitto] not running`.

```bash
(LOCAL_MQTT_TLS=1 just mosquitto up)
```

Expect `[mosquitto] listening on 0.0.0.0:1883` and `[mosquitto] mqtts listening on 0.0.0.0:8448 (valid-ip.pem)`.

### 4. Start the proxy

- [ ] The TLS lab proxy listens on `8443` with the `valid-ip` leaf.

In a terminal of its own, left open for the whole run:

```bash
(DDI_LAB_PROXY_PORT=8443 DDI_LAB_PROXY_RATE=204800 just ddi-proxy-tls valid-ip)
```

Expect `[ddi-proxy] listening on 0.0.0.0:8443 (TLS 1.2 or newer, certificate …/tmp/ddi-lab-ca/valid-ip.pem), forwarding to …`.

### 5. Check both listeners

- [ ] The proxy and the broker answer at the address in the `valid-ip` leaf.

```bash
(just ddi-lab-host listeners)
```

Expect `proxy answers on <ipv4>:8443`, `broker answers on <ipv4>:8448` and `ddi-lab-host listeners: ok` as the last line; any `FAIL` line names the listener to restart.

### What changes for the board blocks

- The new files carry new tokens; `just ddi-target-reset` in each board block sets the new token on the lab target.
- The CA is compiled into the images, so every image and bundle must be built after the reissue; do not reuse a saved image or an old bundle.
- Versions published on the lab server before the loss still count as used, so pick a `V` not yet published for the example.
- Nothing needs rolling back: the steps only recreate files under `tmp/` and restart the lab's own listeners.

## Reading a failure

- `Failed to connect to 127.0.0.1 port 18090` and `is DDI_MGMT_URL reachable?` from a `just ddi-*` recipe: the local lab server is down; run `just hawkbit up`, then `just ddi-tenant-init`, publish the bundles again and resubmit.
- `[ddi-proxy] TLS handshake failed: SSLEOFError: UNEXPECTED_EOF_WHILE_READING`: a plain TCP probe such as `just ddi-lab-host listeners` connected and closed; harmless.
- `no leaf "valid-ip" in …/tmp/ddi-lab-ca` from `just ddi-proxy-tls`: `tmp/` was emptied; follow [Rebuild the lab setup](#rebuild-the-lab-setup-after-tmp-was-emptied).
- `[sntp] wall clock not set` (esp-hal) or `SNTP started, clock not set after 20 s` (ESP-IDF): no NTP answer; run `bench/runbook/sntp.md` before anything else.
- `[mqtt] mqtts:// attempt skipped: the wall clock is not set` in the clock step: the esp-hal image opened MQTT before its clock, which the image order rules out; report it as a bug.
- `DDI poll answered: Unauthorized` or `NotFound`: the image carries another token or id than the target; rerun the whole block, from `source`, in one shell.
- `DDI_CONTROLLER_ID must be set`: the block ran without its `source` line.
- No `deployment … admitted` within the step: the update was not assigned, or the target was reset after the assignment.
- `refused: Policy up_to_date`: `V` is not above 1.0.0.
- `TLS handshake with … failed` or `mbedtls_ssl_handshake returned`: the board does not accept the proxy's or the broker's leaf; check that `MQTT_HOST` still matches the `valid-ip` leaf and this machine (the `ifconfig` line above) and that both builds took `DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem`.
- `MbedtlsError(-32512` or `DDI TLS not started`: Mbed TLS could not allocate a session, most likely the heap of two TLS sessions on the C3 or S3; keep the log, its `heap free` lines are the S4 reading.
- `the OTA records are unreadable`, `a damaged record may have been newer` or `reported 1005`: the board's `nvs` held another tier's data or an older job's records; rerun as in [NVS survives a remote job](#nvs-survives-a-remote-job).
- No admission and `just ddi-action` shows `code=1007 detail=previously_rolled_back`: raise `V` and rerun as in the same section; an action that went to the image left running by the last job looks the same in the check.
- `[nvs] partition table probe: flash capacity 0 B` on an esp-hal image, followed by a rollback: `esp-storage` does not know the board's flash ID; the DDI example images do not enable `flash-size-fallback`, so such a board cannot run the esp-hal legs.
- `rolling back`: the update never turned healthy, most often because `mqtts://` never connected; check the `8448` listener and the router rule.

## After the run

- Each submission ends with a verdict and a log under `bench/<board>/logs/` (git-ignored, it records board MACs).
- Record pass or fail per board and tier, with the date, the tested git revision, `V`, the log name and the `heap free` value of the last step, under the TLS round items of the State section in `docs/features/ddi-client-v1.md`.
- Stop the proxy with Ctrl-C and the TLS listeners with `just mosquitto restart` (plain only) when the run is over.

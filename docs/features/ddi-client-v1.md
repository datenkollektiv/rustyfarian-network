# Feature: DDI OTA client v1

- The fleet backend chose a profile of the Eclipse hawkBit DDI API v1 as its device-facing OTA wire.
- The device polls over HTTP with a per-device `Authorization: TargetToken <token>` header, and an optional MQTT nudge wakes it early.
- The profile is fleet DDI profile 0.4.0, frozen on 2026-11-21.
- A change to its hashed region (§1 to §6, the §7 pass criteria and the declared divergences) is a MINOR bump, and the fleet relays every bump here.
- Status: the ESP-IDF client serves HTTPS with one compiled-in trust anchor (an update over `https://` passed on C3 and C6 on 2026-12-01).
- Status: the esp-hal client serves HTTPS too, since its TLS session passed the acceptance on 2026-11-29 ([ADR 028](../adr/028-esp-hal-ddi-tls-stack.md)).
- Status: this transient doc is archived when the feature closes.
- On 2026-11-28 the maintainer decided that esp-hal HTTPS and the `mqtts://` nudge with the compiled-in CA both ship in 0.9.0 on both tiers, so 0.9.0 ships DDI over HTTPS on both tiers.
- Both items are in scope for 0.9.0.
  - The `ddi-tls` bench checks passed an update over `https://` with the `mqtts://` nudge on both tiers (esp-hal on C3, C6 and S3, ESP-IDF on C3 and C6, 2026-12-01).
  - The SNTP example helper (E3a) passed on C3, C6 and S3 (2026-11-30).
  - The full operator chain over HTTPS (B4) and the stack and heap measurements (S4) were done on 2026-12-01 ([runbook Results](../../bench/runbook/ddi-tls-measure.md#results)).
  - The full operator chain over HTTPS (B4) is still open.

2026-11-29, decided by the maintainer:

- D8: the `mqtts://` CA is set with `MqttBuilder::with_trust_anchor` on both tiers, behind a new `mqtt-tls` feature ([ADR 028](../adr/028-esp-hal-ddi-tls-stack.md)).
- D9: the esp-hal TLS RNG stays detect-and-gate, so a dropped Wi-Fi controller ends TLS until the reset ([ADR 028](../adr/028-esp-hal-ddi-tls-stack.md)).
- R1: the 0.9.0 bench uses its own bench CA from `just ddi-lab-ca`, never committed; the fleet brief is held as a fallback.

## Problem

Until 2026-11-24 the OTA runtime spoke the MQTT wire (ADR 018), and both tiers downloaded with internal HTTP GET clients that are not a public API.
The fleet needs a device-facing HTTP polling client with TLS, origin-bound credentials and fail-closed update rules.
Neither tier had that: the ESP-IDF tier had a downloader but no DDI transport, and the esp-hal tier had no TLS, no DNS on the OTA path and no OTA runtime.
The ESP-IDF tier came first; the esp-hal round followed on 2026-11-24.

## How it works

### Update sequence

```mermaid
sequenceDiagram
    participant D as Device
    participant S as Server
    participant B as Broker
    B->>D: MQTT nudge on the device topic
    D->>S: GET poll with TargetToken header
    S-->>D: 200 poll links
    D->>S: PUT configData once per boot
    D->>S: GET deploymentBase
    S-->>D: 200 document one chunk one artifact
    D->>S: feedback proceeding before download
    D->>S: GET artifact
    S-->>D: image bytes checked by sha256
    D->>S: feedback proceeding before reboot
    Note over D: write image and reboot
    D->>S: feedback proceeding after boot
    Note over D: health check and mark image valid
    alt image passes health check
        D->>S: feedback closed success
    else image rolled back
        Note over D: old image boots and polls
        D->>S: feedback closed failure 1004 rolled_back
    end
```

- The diagram shows one update; the `configData` PUT happens at the first poll of each boot that returns 200, whether or not that poll carried a link.
- A poll without a `deploymentBase` link sends no GET.
- The post-boot `proceeding` is a profile SHOULD that resets the server's silent timeout during the longest gap.
- A nudge polls no sooner than 10 s after the last poll started, and never during a poll in flight.

### Offer evaluation order

```mermaid
graph TB
    A["Poll link origin check"] --> B["cancelAction precedence"]
    A -->|"foreign or refused link"| A1["No request no feedback keep polling"]
    B --> C["Blocked offer check"]
    C -->|"blocked"| C1["Not retrieved no deploymentBase GET"]
    C --> D["Document validity"]
    D -->|"invalid"| D1["1006 manifest_invalid"]
    D --> E["Skip deferral valid documents only"]
    E -->|"skip"| E1["Poll again no feedback"]
    E --> F["Chip gate"]
    F -->|"differs"| F1["1007 target_mismatch"]
    F -->|"malformed or missing entry"| F2["1006 manifest_invalid"]
    F --> G["Version gate"]
    G -->|"below floor"| G1["1007 below_floor"]
    G --> H["Remembered rollback check"]
    H -->|"remembered version"| H1["1007 previously_rolled_back"]
    H --> I["Downgrade or equal version check"]
    I -->|"refused"| I1["1007 downgrade or up_to_date"]
    I --> J["Download"]
```

- The early image-header chip check is not in this chart; it reads the first bytes received and refuses a mismatch as 1007 before any flash write.
- The fixed order means an invalid, mislabelled document gets 1006 on both sides.
- The downgrade marker and refusal precedence are under Update behaviour.

## Decisions

The maintainer decided each decision on 2026-11-20, and rows that cite profile 0.4.0 were aligned on 2026-11-22.

### Scope and ownership

| Decision | Reason | Rejected Alternative |
|:--|:--|:--|
| Sans-IO DDI state machine in `juggler`; credential-bound transport per tier | Host-tested; time and random values are inputs, as in `DownloadMachine` | Generic GET, POST, PUT primitives |
| No generic HTTP API is exported | `README.md:35-37` keeps general HTTP clients out of scope | Exporting a reusable HTTP client |
| ESP-IDF first; esp-hal followed 2026-11-24, [gaps](#esp-hal-tier-gaps-adr-022) | Fleet devices run ESP-IDF; juggler machines are tier-neutral | Both tiers in the first release |
| MQTT OTA wire and runtime (ADR 018) removed, unreleased | Deprecated 0.8.0, removed 2026-11-24; no build accepts an MQTT OTA command | Keep the MQTT wire long term |
| DDI client in 0.8.0 under the plain-HTTP lab opt-in; TLS later | Fleet starts before TLS lands; not documented as ready outside a lab before TLS | 0.8.0 waits for TLS |

### esp-hal tier gaps (ADR 022)

The esp-hal round keeps the ESP-IDF names as `async fn`, but these differences go beyond the error type.
Consumer code that targets both tiers must allow for them.

- `DdiRuntime::start(records, stack)` also takes the station `Stack` and returns `(DdiHandle, DdiRunner)`; the firmware spawns `DdiRunner::run`.
- ESP-IDF `start(records)` returns `DdiHandle` and starts its own threads.
- `RestartFn` is a plain `fn()`, where ESP-IDF takes `Arc<dyn Fn() + Send + Sync>`, so a capturing closure does not compile on esp-hal.
- Since 0.10.0 `open_records(&nvs)` takes the `NvsPartition` on both tiers, and the records sit in NVS namespace `ota` on both (ADR 029); only the `NvsHardware` argument of `NvsPartition::open` differs.
- A repair that dropped records makes the next offered action report `closed` + `failure` + 1005 `records_unreadable` instead of being applied.
- The `FlashKv` lost-record finding of 0.9.x is gone with `FlashKv`.
- The DDI download always checks the image header chip against `TARGET_CHIP`, because bare-metal slot activation does not read the header.
- `EspHalOtaManager` has no `with_expected_chip`; the ESP-IDF `OtaSession` keeps it as an opt-in.
- After a download selected its slot for the next boot, every later download of that boot fails with `FlashBusy` until the reset.
- The partition table needs two OTA slots: a factory image with one OTA slot is refused at `start` with `PartitionNotFound`, before any update.
- No IPv6 server address: a bracketed host is `ServerUnreachable`.
- DNS is A-record only on the DDI path, through `Stack::dns_query`; IPv4 literals are used as is.
- No wall clock of its own: the app sets it with `ota::ddi::set_wall_clock(unix_secs)` once its time source answered, and the TLS clock gate and the Mbed TLS wall clock hook (certificate dates, `None` until set) read it.
- Feedback still carries no timestamp, and a `Retry-After` date is still ignored (a delay in seconds still applies).
- TLS is Mbed TLS (`mbedtls-rs`, ADR 028): `https://` needs a trust anchor (`DdiTransportConfig::with_trust_anchor`, else `NoTrustAnchor`) and a wall clock set by the app before the connect (else `ClockNotSet`).
- `http://` works only under `ota-ddi-insecure-http`, and the `hal_c3_ddi` and `hal_c6_ddi` lab images use it until this tier has a time source (SNTP, E3a).
- The release images `hal_c3_ddi_tls`, `hal_c6_ddi_tls` and `hal_esp32s3_ddi_tls` (E3) passed the bench checks `{c3,c6,s3}/ddi-tls-hal` on 2026-12-01: `https://` only, the `mqtts://` nudge, the wall clock from the SNTP helper, and a 136 KiB heap (64 KiB of it in reclaimed RAM), the ADR 028 estimate until S4.
- 2026-11-28: the esp-hal TLS session is in scope for 0.9.0, and `https://` stays refused until it lands.
- 2026-11-29: the TLS session passed the hardware acceptance on C3, C6 and S3, and `plan::TLS_AVAILABLE` is `true`, so `https://` is no longer refused.
- 2026-11-29 (S4): over `https://` the esp-hal transport runs one TLS session at a time, so a poll that starts while a download holds it fails at once with `ServerUnreachable` and sends nothing.
- 2026-11-29 (S4): a download that waits for its socket buffers or a request's TLS session waits only within its deadline and counts the wait as elapsed time of that call, so one the wait outlasted ends with `DownloadTimeout`, or `Cancelled` after an accepted cancel, before it connects.
- 2026-11-29 (S4): after a failed attempt that turned a request away, the runner rings the nudge bell, so the refused poll is retried in the retry wait, no sooner than 10 s after the last poll started.
- 2026-11-29 (S4): on esp-hal over `https://`, a cancel sent during a download that then succeeds is seen only after the reboot, and the new image rejects it as too late (`rejected`); the ESP-IDF tier acknowledges it during the download.
- 2026-11-29 (S4): a cancel sent during a failed attempt is still acknowledged, by the early poll in the retry wait.
- 2026-12-01: the ESP-IDF tier runs one DDI TLS session at a time too (`ota/ddi/slot.rs`), so the rule above holds on both tiers, and a poll that finds a download holding the session is refused with `ServerUnreachable` and logged `DDI request to … deferred: the download holds the TLS session`.
  The earlier line that the ESP-IDF tier still opens a second session is superseded; a C3 run with `mqtts://` up had failed a poll's handshake with `-0x2700` while three sessions were open.
- 2026-12-01: the ESP-IDF tier matches esp-hal on a cancel during a download, so a cancel sent during a download that then succeeds is seen only after the reboot (`rejected`); the ESP-IDF acknowledgement during the download, noted on 2026-11-29, is superseded.
- Everything before the TLS session is in place: `DdiTransportConfig::with_trust_anchor` is accepted, and every request and download passes the clock gate before its connect.
- `DdiHandle::stack_high_water` always returns `None` for both marks, since the worker and the download share one task.
- `ota-ddi` turns on `embassy-net` DNS and raises `wifi::STA_SOCKET_COUNT`, so firmware that sizes `StackResources` by hand must use the constant.
- `with_deadline` needs `ota-ddi` on `EspHalOtaManager`; on `OtaSession` it is ungated, and it and `with_expected_chip` have no effect without `ota-ddi`.
- 2026-11-30 (S3b): `mqtts://` without OTA sets the wall clock with `rustyfarian_esp_hal_network::tls::set_wall_clock(unix_secs)`, the same function as `ota::ddi::set_wall_clock`; ESP-IDF reads the system clock that SNTP sets, so this path is a named gap, not a parity name.
- 2026-11-30 (S3b): `mqtt-tls` is not supported on the classic ESP32 (`xtensa-esp32-none-elf`) on esp-hal; Mbed TLS is never built or linted there.
- 2026-11-30 (S3b): `MqttConfig::tls_heap_reserve` defaults to 36 KiB on esp-hal, where each `mqtts://` attempt checks the free heap before the TCP connect and right before the session allocates, and to 0 on ESP-IDF, which has no check by default; on both it reads the free heap and reserves nothing.
- 2026-11-30 (S3b): an interrupted TLS write ends the esp-hal `mqtts://` session (logged `tls write interrupted`), and the runner reconnects at the normal pace; this library adds no such latch on ESP-IDF, where esp-mqtt owns the TLS session.
- 2026-11-30 (E3a): the esp-hal tier has an SNTP example helper (`examples/common/sntp.rs`, `sntpc` 0.11 over `sntpc-net-embassy` 0.11) that sets the wall clock with `tls::set_wall_clock` from the build-time `NTP_SERVER` (default `pool.ntp.org`).
- The SNTP helper is an example, not library API, so both tiers keep the app owning SNTP, as the ESP-IDF examples do with esp-idf-svc `EspSntp`; the `hal_*_ddi_tls` images (E3) call it and retry every 60 s in the background until the clock is set.
- 2026-11-30 (E3a, bench): `c3/sntp`, `c6/sntp` and `s3/sntp` (images `hal_c3_sntp`, `hal_c6_sntp` and `hal_esp32s3_sntp`) passed on the remote bench at git revision 2e0569a, with the default server `pool.ntp.org`.
- 2026-11-30 (E3a, bench): the run clears G13 for the default server, because the IoT network reaches `pool.ntp.org` on UDP 123, so the lab NTP server is not needed.
- 2026-11-30 (E3a, after the bench run): a code review changed the helper so that retries rotate through up to four resolved addresses, with `smoltcp` `dns-max-result-count-4` set through a `smoltcp` =0.13.1 dev-dependency of the hal crate (since E3b on the C3, C6 and S3 target triples only, like `sntpc`), and a failed attempt logs the address it asked.
- 2026-11-30 (E3a, after the bench run): `juggler::sntp::WALL_CLOCK_CEILING_SECS` (2_085_978_496, 2036-02-07T06:28:16Z) now bounds `check_ntp_time`, because `sntpc` 0.11 moves a pre-1970 transmit timestamp into the next NTP era; the helper and every `juggler::sntp` client must move the ceiling before 2036, and the rerun of the three SNTP checks on hardware is owed.
- 2026-11-30 (E3b): a kiss-of-death drops that address for the rest of the call and the next attempt asks the next one, and the helper docs name the one panic left, `UdpSocket::new` on a stack with no free socket slot.
- 2026-12-01 (E3c, maintainer): a new image that gets no NTP answer before the health failure deadline stays rolled back on both tiers, because the health predicate needs the `mqtts://` session and a clockless image can do no TLS; the examples document it.
- 2026-12-01 (E3c, maintainer): the esp-hal helper re-syncs hourly like ESP-IDF's `EspSntp` (`set_clock_and_keep_syncing`), retries after 60 s doubling up to an hour, waits the hour after a kiss-of-death, and `NTP_SERVER` is parsed before the boot is recorded.
- 2026-11-30 (S3b): an image that runs `mqtts://` and DDI `https://` together needs a heap for two TLS sessions, planned at about 136 KiB on the C3 and S3; the 104 KiB heap of `hal_c3_ddi` is predicted to fail DDI requests while MQTT is up, and the heap policy is open until S4 ([ADR 028](../adr/028-esp-hal-ddi-tls-stack.md) Blockers).

### Undelivered `rolled_back` report

- A `rolled_back` report that the removed MQTT OTA runtime left undelivered keeps every DDI offer blocked (`unbound_report_blocks`), and the boot warning says so.
- Only `OtaStore::mark_report_delivered` clears it, and its last caller was the MQTT OTA runtime of release 0.8.x, which ran on ESP-IDF only.
- Recovery on ESP-IDF: flash a release 0.8.x MQTT OTA image once so that it delivers the report, or erase the OTA records (the `ota` NVS namespace).
- Recovery on esp-hal: before 0.10.0 the records were a `FlashKv` log that no released MQTT OTA image reads, so erasing is the only option; since 0.10.0 the records are the same NVS namespace as on ESP-IDF.
- `just erase-flash` erases the records on both tiers, together with everything else in flash.

### Transport and security

| Decision | Reason | Rejected Alternative |
|:--|:--|:--|
| HTTPS only in release images; `http://` only behind `ota-ddi-insecure-http` | Release devices must not accept plain HTTP; the opt-in WARNs once per boot | A runtime config flag |
| One trust anchor fixed at image build; clock gate before every TLS connect | The CA must not be portal-writable; certificate validity needs a sane clock | CA in NVS; a public CA bundle |
| Origin binding: transport builds requests, checks each link against base origin | See note below; a foreign poll link is ignored | Following server URLs unchecked |
| Redirects are never followed; `FollowRedirectsPolicy::FollowNone` is set | esp-idf-svc's default follows GET redirects and keeps the token header | Follow redirects |
| Token in redacting `Secret`; release-image settings keep it from logs and dumps | `esp_http_client` logs the `Authorization` header at DEBUG | Plain `String` fields |

- A foreign artifact URL or 3xx gives 1006 `foreign_origin` or `redirect`.

<details><summary>Transport and security details</summary>

**Trust anchor (profile 0.4.0 §1).**

- Exactly one trust anchor is fixed at image build, as one CA certificate or one pinned server key; the compiled-in CA is that choice.
- No provisioning or runtime input can change it.
- Hostname verification and TLS 1.2 or later are required.
- There is never a fallback to plain HTTP.
- `TrustAnchor::from_pem` takes `'static` PEM text with a trailing NUL (`concat!(include_str!("ca.pem"), "\0")`) and refuses anything but exactly one `CERTIFICATE` block, so a bundle, a chain or a private key cannot become the anchor.
- The ESP-IDF examples compile in the PEM file that `DDI_CA_CERT` names at build time, as an absolute path or a path relative to the workspace root (where `.env` lives).
- `DdiTransportConfig::with_trust_anchor` carries it; an `https://` base URL without one is `NoTrustAnchor`.
- `select_security` decides once, when the transport is built, and no input turns an `https://` base URL into plain HTTP, the lab feature included.
- ESP-IDF hands the anchor to `esp_http_client` as its only CA; the global CA store and the certificate bundle stay detached, and the host name check is never skipped.
- The mbedTLS of ESP-IDF v6.1 has no protocol below TLS 1.2; TLS 1.3 needs `CONFIG_MBEDTLS_SSL_PROTO_TLS1_3`.
- ESP-IDF checks certificate dates only with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, which is off by default; an image built without it refuses `https://` with `TlsUnavailable`.
- A failed handshake (wrong CA, wrong host name, expired certificate) is `ServerUnreachable` before the request head, so the token is not sent.

**Wall-clock gate (S2).**

- The clock must be set and at or after `WALL_CLOCK_FLOOR_SECS` (2024-01-01) before every TLS connect.
- Reconnects are included, because the client does no `Range` resumes.
- A failed check fails closed with the library's own error, and that error has no wire code.
- Before an offer is retrieved nothing is sent, and the device polls again once the clock passes.
- Inside an action it is a connection failure that becomes 1001 once the download deadline passes.
- One WARN names the case, at most once per boot until the check passes (profile 0.4.0 §1, §4).
- The app starts SNTP.
- The rule is `tls_clock_gate` in `juggler`, asked through `TransportSecurity::connect_gate` before every connect on both tiers; plain HTTP always passes.
- The errors are `DdiTransportError::ClockNotSet` for a request, which the poll loop takes as an unreachable server, and `OtaError::ClockNotSet` (`clock_not_set`) for a download, which is transient and maps to 1001.
- ESP-IDF reads the system clock; esp-hal reads the clock the app sets with `set_wall_clock`, and an unset clock is refused.
- The WARN is logged once per boot and is not re-armed after the check passed.

**URL grammar (profile 0.4.0 §2, plus two stricter rules).**

- The accepted form is `scheme://host[:port]` followed by `/`, `?` or the end.
- The host is a DNS name of `[A-Za-z0-9-]` labels with a letter in the last label, a canonical IPv4, or a bracketed IPv6.
- `@`, `\`, `%`, whitespace, control characters and non-ASCII are refused anywhere.
- Scheme and host are lower-cased, and the default port is made explicit.
- A last host label that is a number in any base is no DNS name, and a `.` or `..` path segment is refused.
- Requests go only to the `CheckedUrl` rebuilt from the checked parts.
- A refusal is logged as a WARN naming the `UrlRefusal` case (`forbidden_char`, `syntax`, `scheme`, `host`, `port`, `origin`, `length`, `path`), never the URL.
- `DdiEndpoint::check_base_url` is the exposed validator.

**HTTPS acceptance (S1 to S4, profile 0.4.0 §7 HTTPS).**

- The list is checked on the image a device runs, on that chip's hardware.
- Over `https://`, a poll, a deployment, its feedback and the image download succeed.
- The image contains no `http://` opt-in, and the release-image settings are checked on the image.
- A failed clock check, a wrong CA, a wrong hostname, an expired certificate and a foreign-origin link each fail closed with no `http://` connection.
- A trust anchor or `http` opt-in supplied through provisioning is ignored.
- `mqtts://` with CA verification is used for the nudge.
- A change to this list is relayed to the fleet.

**Release-image settings (profile 0.4.0 §2).**

- `CONFIG_LOG_MAXIMUM_LEVEL` stays at INFO or below.
- `CONFIG_MBEDTLS_DEBUG` stays off.
- `CONFIG_MBEDTLS_HAVE_TIME_DATE` is on, and `CONFIG_ESP_TLS_INSECURE` stays off; `sdkconfig.ota.defaults` states all of these for the OTA examples.
- `CONFIG_ESP_COREDUMP_ENABLE_TO_UART` stays off, so no core dump goes to UART.
- `CONFIG_ESP_SYSTEM_PANIC_GDBSTUB` stays off, so there is no panic GDB stub.
- A release image is any build not made solely for the bench, lab-fleet builds included.
- Profile 0.4.0 §2 supersedes the fleet's FR-A and FR-B debug-log promises, which are closed by these settings.

**Limits, nudge and logging.**

- JSON bodies are bounded at 4 KiB request and 8 KiB response, and buffered on the heap.
- `url_for_log` strips userinfo, query and fragment, since the query can carry secrets.
- `mqtts://` with the compiled-in CA is used for the nudge.

</details>

### Provisioning and identity

| Decision | Reason | Rejected Alternative |
|:--|:--|:--|
| Device id (note below), equal to controller id, MQTT username and client id | One identity for all three uses | Separate names per service |
| `IdentityRule::{Open, Ddi}` as a runtime option on both tiers, Wi-Fi+MQTT only | One id, enforced at the portal; the open rule keeps old consumers | Compile-time only |
| Token is the extra `ddi_token` (`x_ddi_token` in NVS), grammar `[0-9a-f]{32,64}` | CR and LF never reach a header; the grammar is shared with `DdiToken::parse` | A dedicated portal field |
| Token storage encrypted in release image; plaintext NVS only in lab-board build | The library store is plaintext NVS unless the image opens it with `NvsProtection::HmacKey` (opt-in since 0.10.0, ADR 029) | Encrypt in this library |
| No provisioned DDI base URL this round; examples keep `DDI_BASE_URL` | `check_base_url` needs alloc, which the no-alloc esp-hal store lacks | A `ddi_base_url` extra, ESP-IDF only |

- Device id grammar: `^[a-z0-9][a-z0-9-]{2,19}$`.

**Identity rule.**

- Defaults: `Ddi` on ESP-IDF when `ota-ddi` is on, `Open` otherwise; esp-hal defaults to `Open`.
- The rule binds the Wi-Fi+MQTT profile only; a LoRaWAN portal and the Wi-Fi-only fallback run as `Open`.
- Under `Ddi`, the device name must be a device id, `mqtt_user` must equal it, and `mqtt_client` must be blank or equal it, checked at submit.
- Under `Ddi`, a bad `MacSuffixed` prefix or `Fixed` name is refused when the portal is planned (`PortalPlanError::InvalidDeviceName`).
- Under `Open`, truncation stays.
- A fresh form pre-fills `mqtt_user` from the device name, with `mqtt_client` blank.

**Token handling.**

- The token is validated whenever the `ddi_token` extra is present, and it is required under `Ddi`.
- It is re-entered on every full submission like the passwords; the Wi-Fi-only fallback form keeps the stored one.
- `ProvisioningConfig::ddi_token()` validates it again before use.
- `EXTRA_VALUE_MAX_LEN` is 64 and is never lowered below 64 within 0.x, so the token fits.
- The input has no value under `Ddi` and nothing under `Open`, and the token is never echoed into HTML, the status JSON or logs.

### Update behaviour

| Decision | Reason | Rejected Alternative |
|:--|:--|:--|
| Offer evaluation order per the flowchart: document rules, skip, chip gate | Both sides report the same code for an invalid, mislabelled document | Check the chip before document validity |
| Downgrade marker, device floor, remembered rollback, refusal precedence | One refusal code per offer, in a fixed order | The server decides any version |
| Blocked offers are not retrieved (note below) | No `deploymentBase` GET, so the silent timeout never starts | Retrieve and queue |
| Poll statuses and download retry (note below) | A poll failure must not end an action, nor one 503 a download | Fail on the first error |
| Cancel is acknowledged until activation, rejected after | An operator emergency stop for the whole download | Reject every cancel while an attempt is open |

- Blocked offers are pending verification, an open attempt, or an undelivered report.
- Transient errors retry; terminal 1001 only after the deadline.

<details><summary>Update behaviour details</summary>

**Document rules (profile §3a).**

- A document must have exactly one chunk with exactly one artifact.
- A chunk with `encrypted: true` is refused.
- A missing or malformed `size` or `hashes.sha256` is refused, and so is a missing `download-http` link.
- A `size` above the update partition is refused with 1006 before download.
- The 8 KiB response cap is part of document validity.

**Chip gate (profile §3b).**

- A missing, duplicate, empty or malformed `chip` entry is 1006 `manifest_invalid`.
- No metadata entry, the downgrade marker included, overrides this gate.
- The `chip` entry matches `[a-z0-9]{1,32}` and must equal `TARGET_CHIP`; differing is 1007 `target_mismatch`.
- The early image-header check refuses a mismatch as 1007 before any flash write; `esp_ota_end` is the backstop, reported as 1003.

**Skip.**

- Skip applies only to an otherwise valid document; an invalid one is 1006 regardless.
- A value outside `skip`, `attempt` or `forced` is 1006 `manifest_invalid`.
- A `skip` retrieval does not start the server's silent timeout.
- The profile says a server MUST NOT send `skip` (§3a, §6).

**Downgrade marker.**

- The marker must be key `downgrade` with value `allowed`, exactly and case-sensitive.
- Any other value, or a second `downgrade` entry, is 1006 `manifest_invalid`.
- The `previously_rolled_back` refusal runs before the downgrade branch, and it lifts when a different version passes its health check, unless the marker is present.
- When both apply, `previously_rolled_back` wins in `details[0]`, including when the offer is newer than the remembered version.
- With the marker, `closed` + `success` carries `downgrade` or `previously_rolled_back` in `details[0]`.

**Version rules.**

- `Version::parse` accepts only plain decimal `MAJOR.MINOR.PATCH`, with no sign, leading zeros or whitespace, and each part at most 65535.
- An older offer needs `downgrade=allowed`, and an equal one without it is 1007 `up_to_date`.
- The device minimum-version floor refuses below it with 1007 `below_floor`, marker or not.
- Refusal precedence is `below_floor`, then `previously_rolled_back`, then `downgrade` or `up_to_date`.

**Poll status handling (profile 0.4.0 §4).**

- `config.polling.sleep` is clamped to [30 s, 24 h], with the same bounds for `Retry-After` and back-off; 24 h is library policy, and the profile sets the 30 s floor.
- 410 stops polling, and 404 re-polls.
- 401 backs off like a transient failure, never with another credential, and still feeds the consecutive-401 rule.
- 413 and 429 honour `Retry-After`.
- 429 without `Retry-After`, 5xx and timeouts back off exponentially from the poll interval up to 24 h, with jitter.

**Download retry.**

- Inside an action, an unreachable server, a timeout, a body cut short, or a status 0, 408, 413, 429 or 5xx is retried.
- The wait is 5 s, doubling to 60 s, or the answer's `Retry-After` if longer; the last wait is clamped to the deadline.
- Each attempt starts a new session (`decide_download_retry`).
- The download deadline default is 300 s (see Open Questions).
- On the esp-hal shared flash a cancel and the deadline are also checked before each erased sector.
- An artifact `size` that differs from `Content-Length` or the bytes written is 1001 `size_mismatch`.
- `OtaError::FlashBusy` (`flash_busy`) retries until the deadline, and still busy then gives `Flash` 1003.

</details>

### Feedback, nudge and conformance

| Decision | Reason | Rejected Alternative |
|:--|:--|:--|
| Persisted loop guard, verdicts (`ddi_act`, `ddi_stage`); pending verdict wins | Closed actions never rerun after reboot (note below) | Keep the action in RAM; newest verdict replaces pending |
| Terminal feedback retried until the server answers 200, 404 or 410 | Only `rolled_back` was persisted before; `applied` is best-effort | Best-effort feedback |
| Feedback sequence per diagram; rollback reported as 1004 `rolled_back` at boot | The old image sends it, which beats the server's silent timeout | A single final report |
| Nudge topic `rustyfarian/ota/<device-id>/nudge`, re-subscribed on every connect | Survives reconnects; at least 10 s after the last poll started, never mid-poll | Subscribe once; trust the server's rate |
| Conformance: the profile §7 device-scenario list is the contract | The shared list is the contract, and this repo catches drift | Fleet-only tests |

- No power loss clears an attempt without its verdict.
- Terminal feedback retries are no faster than 30 s apart.

The harness differences F1 to F7 and the rows that do not run on the host are tabled in the header of `crates/juggler/src/ota/ddi/scenarios.rs`.

<details><summary>Feedback, nudge and conformance details</summary>

**Verdict persistence.**

- Every verdict of an attempt is written inside the store's own sequence before the attempt is cleared, and is sent only once the attempt is gone.
- An attempt cleared without its version having booted (an interrupted download, or a slot marked invalid) writes no verdict, and the action is offered again.
- An attempt that booted with app rollback disabled reports success.
- A `records_unreadable` verdict repairs the corrupt records first.
- Boot repair runs when corruption closes admission, and it reports 1005 only when it dropped records or could not finish.
- A transient read error repairs nothing and reports nothing.
- `ddi_act` holds the action id in canonical `i64` form: 1 to 19 ASCII digits, no leading zero unless the id is `0`, and at most `i64::MAX`.
- A verdict counts as delivered on 200, 404 or 410 only, and another 2xx is retried.
- After a 404 the action is gone.
- Corruption fails closed, and boot repair reports `closed` + `failure` + 1005 `records_unreadable`.
- A pending verdict wins; a verdict for another action gets `StoreError::VerdictPending`.

**Feedback limits.**

- After 3 consecutive 401 answers to feedback, retries stop for that action until a poll is not a 401; the verdict is kept and it logs once.
- The bounded feedback encoder sends at most 10 details of 256 characters.
- `details[0]` carries the `FailReason` string; `version_invalid` is 1005, `download_failed` status 0 is 1001, and `insufficient_space` is 1003.
- Thread stack defaults were chosen after measuring an mbedTLS handshake (`DdiStackMarks`), and `DdiStacks` is 16 KiB each, provisional until S4.

**configData.**

- One PUT is sent at the first poll of the boot that returns 200, whether or not that poll carried a link.
- The URL is built from the configured base, with `mode: merge`.
- The keys are only `chip` (grammar in the chip gate bullets), `board` (`[a-z0-9._-]{1,32}`, fixed when the image is built, never provisioned) and `version` (strict version format).
- No other key is sent (profile §3b).

</details>

## Constraints

- The fleet DDI profile is frozen at 0.4.0 (2026-11-21), the fleet relays every MINOR bump here, and decisions here follow it.
- The profile version bumps MINOR whenever its §1 to §6, its §7 pass criteria or its declared divergences change, and the freeze keeps the number.
- Rollout evidence may claim HTTPS only after every token and MQTT password used over plaintext has been rotated.
- Tier parity (ADR 022): the same API names and arguments on both tiers, with only the error type differing; the esp-hal gaps are under [esp-hal tier gaps](#esp-hal-tier-gaps-adr-022).
- The first round's DDI transport is blocking on ESP-IDF, and the esp-hal round lands the same names as `async fn` and revisits the blocking choice (ADR 027).
- No reusable, exported HTTP client (`README.md:35-37`).
- Image signature verification is out of scope (device-repo work), so sha256 detects corruption only.
- Residual clock risk: the clock floor is the fixed 2024-01-01 constant (`WALL_CLOCK_FLOOR_SECS`), not the build date, and SNTP is unauthenticated.
  Since 2026-12-02 the esp-hal SNTP helper refuses a re-sync that steps the clock back more than 5 s, but the first answer of a boot is unauthenticated (bug 026), and the ESP-IDF tier's re-syncs are not bounded (bug 025).
- Plaintext NVS for the token is a lab-board build only, and a release image keeps it in encrypted storage that the device repo's image provides (profile 0.4.0 §2); since 0.10.0 that can be the library's `NvsProtection::HmacKey` on the ESP32-C3, C6 and S3 (ADR 029), not yet proven with an eFuse key.
- Release images must not raise `CONFIG_LOG_MAXIMUM_LEVEL` above INFO, enable `CONFIG_MBEDTLS_DEBUG`, write a core dump to UART or run a panic GDB stub.

## Open Questions

- [x] esp-hal TLS stack choice: `mbedtls-rs` 0.4.0 pinned, was 0.3.0 ([ADR 028](../adr/028-esp-hal-ddi-tls-stack.md)); `embedded-tls` 0.19.0 lacks `basicConstraints` checks and `rustls` cannot build for the C3.
- [ ] When the esp-hal TLS session starts: the blockers in ADR 028 (libc symbols, heap, RNG adapter, generic socket I/O) need the ESP toolchain, the session code and hardware; the C build of Mbed TLS is closed (2026-11-28).
  - 2026-11-28: in scope for 0.9.0; not implemented yet.
  - 2026-11-29: the libc symbols and the RNG blockers are closed: Mbed TLS links on C3, C6 and S3 without a libc shim, and the link probe (bench check `tls-link`, removed 2026-12-01 in T28) passed on all three chips (ADR 028 "Link check"); the heap, the generic socket I/O, the wall-clock hook and the session remain.
- [ ] Does the profile accept `clock_not_set` as `details[0]` of a 1001 after a download that only ever failed the clock gate, or must it read `server_unreachable`?
  - Not yet relayed to the fleet.
- [x] `mqtts://` with the compiled-in CA for the nudge: done on both tiers, accepted on C3, C6 and S3 (2026-12-01).
  - 2026-11-28: in scope for 0.9.0 on both tiers, through esp-mqtt on ESP-IDF and as a TLS session under `minimq`'s socket on esp-hal, after the esp-hal HTTPS session exists.
  - 2026-11-29 (D8): the CA is set with `MqttBuilder::with_trust_anchor` on both tiers, `mqtts://` only with an anchor set, behind the `mqtt-tls` feature.
  - 2026-11-29 (S3): ESP-IDF implemented, not run on hardware, with `MqttBuilder::with_trust_anchor` behind `mqtt-tls = ["mqtt"]` connecting `mqtts://` only.
  - 2026-11-29 (S3): `idf_c3_ddi_tls` and `idf_c6_ddi_tls` open the nudge with the compiled-in CA on `MQTTS_PORT` (default 8883); the hardware run needs the bench broker's mqtts listener (L5) and the router rule for TCP 8883 (G11).
  - 2026-11-29 (S3): the esp-hal `with_trust_anchor` is a stub that refuses with `MqttError::TlsUnavailable` until S3b, a tier-parity gap under ADR 022.
  - 2026-11-30 (S3b): the esp-hal `with_trust_anchor` is implemented: `mqtt-tls = ["mqtt", "tls"]` opens `mqtts://` only, with one Mbed TLS session per connection, and the stub is gone.
    Not run on hardware; the `hal_*_ddi_tls` images (E3) set `Nudge::Tls`, and their first mqtts run needs an image that does, the broker's mqtts listener (L5), the router rule for TCP 8883 (G11) and a wall clock.
    The unsupported-combination and gap rows are under [esp-hal tier gaps](#esp-hal-tier-gaps-adr-022).
  - 2026-11-30 (hardware acceptance on the remote bench): the dedicated images `{hal,idf}_{c3,c6,esp32s3}_mqtts_acceptance` and the bench checks `mqtts-acceptance` (lab broker TLS listener 8448, `valid-ip` leaf) and `mqtts-refusal` (8449, `wrong-ca` leaf) exist for C3, C6 and S3 on both tiers; run 2026-12-01, below.
    The host preparation (lab CA, `LOCAL_MQTT_TLS=1 just mosquitto up`, build variables) and the `just pi-submit` commands are in the check headers under `bench/<board>/`.
  - 2026-12-01 (B7): all 12 `mqtts-acceptance` and `mqtts-refusal` checks passed on the remote bench at git revision `d53231e` with no modified tracked files, covering C3, C6 and S3 on both tiers.
    The `mqtts-acceptance` check covers the unset-clock gate (`clock-gate`), the verified connect (`mqtts-connect`), 20 QoS 1 round trips, each delivered exactly once and in order (`roundtrip-20`), and a large payload (`large-payload`).
    The `mqtts-refusal` check presents a broker leaf from another CA, which is refused with `not_trusted` on esp-hal or `mbedtls_ssl_handshake returned -0x2700` on ESP-IDF, and the session never connects.
    Reconnects, a constrained TCP send window and concurrent HTTPS OTA stay with slice S4.

    | Board | Tier | Acceptance (`mqtts-acceptance`) | Refusal (`mqtts-refusal`) | Free heap (acceptance idle) |
    |-------|------|---------------------------------|---------------------------|-----------------------------|
    | C3 | esp-hal | 6/6 | 4/4 | 32,700 B |
    | C3 | ESP-IDF | 6/6 | 4/4 | 112,676 B (minimum since boot 88,800 B) |
    | C6 | esp-hal | 6/6 | 4/4 | 59,176 B |
    | C6 | ESP-IDF | 6/6 | 4/4 | 217,932 B (minimum 194,700 B) |
    | S3 | esp-hal | 6/6 | 4/4 | 32,640 B |
    | S3 | ESP-IDF | 6/6 | 4/4 | 184,768 B (minimum 163,988 B) |

    The 12 run logs are under `bench/<board>/logs/` on the operator's machine (git-ignored), named `{hal,idf}_{c3,c6,esp32s3}_mqtts_acceptance-20261201-<HHMMSS>.log`, with the refusal run as the earlier file of each pair.
- [ ] Should the ESP-IDF transport report a failed TLS handshake apart from an unreachable server?
  - `esp_http_client` returns `ESP_ERR_HTTP_CONNECT` for both.
- [x] Heap headroom with one HTTPS and one MQTTS session on C3 and C6 (hardware measurement, done 2026-12-01); over plain HTTP the esp-hal C3 kept about 17 KB of its 72 KiB heap free during downloads.
  - 2026-11-28: still unmeasured; up to three TLS sessions (request, download, MQTT) would share the about 17 KB free of the 72 KiB heap in `hal_c3_ddi` that plain HTTP left, and whether they are serialised is decided with the measurement (slice S4).
  - 2026-11-29 (S4): decided, the esp-hal transport serialises its DDI TLS sessions to one at a time; the rerun on C3, C6 and S3 passed the same day, each with three polls deferred during a slowed download, MQTT connected and about 24 KB heap free on the C3 and S3.
  - 2026-12-01: the ESP-IDF tier serialises its DDI TLS sessions as well, and the heap figures of the TLS round below are the measurement of that rule with `mqtts://` up.
  - 2026-12-01, measured on the remote bench with `mqtts://` up: esp-hal C3 heap minimum 19,684 B (repeat run 19,664 B), C6 16,904 B, of a 139,264 B heap; ESP-IDF C3 32,160 B, C6 137,360 B during the download; the full table is in the [runbook Results](../../bench/runbook/ddi-tls-measure.md#results).
- [x] Worker and download stack defaults under TLS (measured 2026-12-01); `DdiStacks` stays at 16 KiB each, no change needed.
  - 2026-12-01, measured with the real handshake on ESP-IDF C3 and C6: the download stack kept 6,624 to 6,752 B free of 16 KiB and the worker stack 9,984 to 10,268 B free, so the defaults stay.
- [x] esp-hal chip check: slot activation does not check the image header chip, so the DDI download forces `ImageChip::from_target(TARGET_CHIP)` before any flash write.
- [x] Name and wire code of the clock-not-set error: no wire code (profile §1, §4); the name is the library's choice when S2 lands, after T14 makes `OtaError` `#[non_exhaustive]`.
- [x] The fleet operator confirmed the downgrade marker rule (`downgrade=allowed`) in profile draft 0.3.0.
- [ ] Host-binary interface for the conformance harness (stdio or local HTTP) is open on both sides, and no device-conformance tier runs one yet.
- [ ] The download deadline against the fleet's silent timeout T (profile 0.4.0 §6, default 600 s): does the library cap it, or do device repos keep it below T?
  - `DdiSettings::validate` refuses a zero `firmware_deadline` but sets no upper bound; the default is 300 s.
- [ ] Does the profile require a boot-repair marker that survives a restart (harness difference F5)?
  - Asked the fleet on 2026-11-23, no answer recorded.
  - The 1005 report is held in RAM only (`unreported_corruption`, IDF worker) and goes to the first action offered in that boot.
  - Corruption repaired while no rollout is open is therefore never reported.
- [ ] Bug 023: the post-boot `proceeding` is sent once and lost on any failure.
- [ ] Cause of the one-off esp-hal C3 poll stall (2026-11-24, `c3/ddi-hal` step 8).
  - The device logged `[ota] nudge: polling now` and sent no request for over four minutes, with Wi-Fi and MQTT up, then resumed by itself.
  - Log: `bench/c3/logs/hal_c3_ddi-20261124-143202.log`; it did not recur in five further C3 and four C6 runs.
  - A lost timer wake in the embassy/esp-rtos timer queue is the leading, unproven suspicion.
  - The worker machines, runner wake path, record-store lock and transport deadlines were ruled out by code reading only.
  - Four Info diagnostics stay so that a recurrence shows where the request stopped.
- [ ] Does esp-radio touch the `nvs` partition?
  - No corruption was observed in the 2026-11-24 runs.
- [ ] The `hal_c6_ddi` bundle check, named as owed on 2026-11-24, is not recorded as done.
- [ ] The esp-hal runtime logs `[ota] nudge: polling now` for internal wakes without a nudge (cosmetic, no decision recorded).
- [ ] Known limits of the lost-record detection (2026-11-25): accept or close?
  - A commit writes the first word of its snapshot last, so damage anywhere in a committed record is reported; a write cut short is not.
  - A power cut during the write of that one last word is reported without a loss.
  - Foreign data in the region is reported like a lost record, and the first commit erases it.
  - A sector that fails every write blocks all commits, because a retry stays in the same sector so a lost record is always found.
  - The obligation of a boot repair (records dropped, not lost) is still held in RAM only, on both tiers.
  - A power cut between the erase of a damaged next sector and the first recovery commit loses the finding (fourth review, not fixed).
- [ ] After a failed boot of the selected slot the bootloader may keep running the old image while `otadata` still selects the other slot.
  - A download in that state still erases that slot, on purpose: refusing it would block every later update.
  - Only the handoff inside one boot is guarded (a download that selected its slot keeps the flash until the reset).

<details><summary>Code references</summary>

- `crates/juggler/src/ota/download.rs:1-6`: sans-IO pattern the DDI machine follows.
- `crates/juggler/src/ota/download.rs:258-279`: Content-Length enforcement against bytes received.
- `crates/juggler/src/ota/error.rs:14`: `OtaError`, `#[non_exhaustive]` since 0.8.0, so the clock variant is additive.
- `crates/juggler/src/ota/deadline.rs:56`: `Deadline::permit_activation`, where cancel is rejected after activation.
- `crates/juggler/src/ota/persist/store.rs:971`: `OtaStore::repair_corrupt`.
- `crates/juggler/src/mqtt/mod.rs:54`: `format_broker_url`, where the scheme is chosen.
- `crates/juggler/src/provisioning/form.rs:87-94`: `ExtraField` redacting `Debug`, the pattern `Secret` follows.
- `crates/juggler/src/provisioning/config.rs:22-26`: the 13-byte extra-name limit.
- `crates/juggler/src/provisioning/kv_store.rs:11-14`: the plaintext NVS store.
- `crates/juggler/src/ota/ddi/feedback.rs`: `VerdictSender`, the DDI path's own feedback pacing.
- `crates/juggler/src/ota/health.rs`: the pure health policy and record upkeep used by the DDI runtime.
- `crates/juggler/src/ota/ddi/settings.rs`: `DdiSettings`, `DdiStacks` and the nudge topic (the wall-clock floor moved to `crates/juggler/src/tls.rs`).
- `crates/juggler/src/ota/ddi/endpoint.rs`: `DdiEndpoint`, `CheckedUrl`, `UrlRefusal` and `check_base_url`.
- `crates/juggler/src/ota/ddi/tls.rs`: `select_security`, `TransportSecurity` and `tls_clock_gate`; `crates/juggler/src/tls.rs`: `WallClockAnchor`, `TrustAnchor`, `ServerName` and `VerifyResult`.
- `crates/juggler/src/tls.rs`: `TrustAnchor`, `TrustAnchorError`, `ServerName`, `ServerNameError`, `MAX_TRUST_ANCHOR_BYTES`, `MAX_SERVER_NAME_BYTES`, `WALL_CLOCK_FLOOR_SECS` and `clock_is_set`, re-exported from `juggler::ota::ddi`.
- `crates/rustyfarian-esp-hal-network/src/ota/ddi/plan.rs`: `TLS_AVAILABLE`, `accept_with` and `connect_gate`; `clock.rs` next to it holds `set_wall_clock`.
- `crates/juggler/src/ota/ddi/wire/code.rs`: `ProfileCode::for_reason`, the reason-to-code table.
- `crates/rustyfarian-esp-idf-network/src/ota/ddi/`: the DDI runtime (`worker`, `download`, `handle`, `nudge`).
- `crates/rustyfarian-esp-idf-network/src/ota/downloader.rs:63`: `url_for_log`.
- `crates/rustyfarian-esp-hal-network/src/ota/mod.rs`: `TARGET_CHIP` per chip.

</details>

## State

- [x] ADR 027 written
- [x] ADR 018 amendment (feature split and deprecation)
- [x] Feature split: `ota`, and `ota-ddi` for the DDI runtime, which paces its own feedback
- [x] `juggler` DDI state machine
- [x] `Version::parse` tightening
- [x] `url_for_log` change and once-per-boot WARN on the IDF tier
- [x] Portal identity and token provisioning (T10) on both tiers, host tests and checks green
- [ ] Hardware run for portal identity and token provisioning (none recorded)
- [ ] Provisioned DDI base URL (`ddi_base_url` extra checked by `check_base_url`) and examples reading controller id, token and base URL from provisioning
- [x] Cancel input on the download machine
- [x] Persisted terminal verdicts and loop guard
- [x] Early image-header chip check on both tiers (`with_expected_chip`)
- [x] IDF DDI transport
- [x] IDF DDI runtime (`ota::ddi` worker, download thread, health hook, nudge)
- [x] esp-hal DDI client (`ota-ddi`, `hal_c3_ddi`, `hal_c6_ddi`), with the gaps under [esp-hal tier gaps](#esp-hal-tier-gaps-adr-022)
- [x] Post-removal bench 2026-11-24: `c3/ddi-idf`, `c6/ddi-idf`, `c3/ddi-hal` and `c6/ddi-hal` each 20/20 against hawkBit 1.2.0 behind the lab proxy
- [x] Review-fix bench 2026-11-24: `c3/ddi-hal` and `c6/ddi-hal` each 20/20 in two rounds
- [x] Lab DDI server runs: `idf_c3_ddi` and `idf_c6_ddi` each 20/20 on 2026-11-23
- [x] esp-hal DDI poll stall seen once on C3 (2026-11-24): treated as a one-off by maintainer decision, no bug filed, worker sleep unbounded
- [x] TLS round, shared policy in `juggler` (`TrustAnchor`, `select_security`, `tls_clock_gate`, `WallClockAnchor`), host tests green
- [x] TLS round, ESP-IDF tier written: HTTPS with the compiled-in CA (S1), clock gate (S2), sdkconfig defaults, `idf_c3_ddi_tls` and `idf_c6_ddi_tls`
- [x] TLS round, ESP-IDF tier compiled and linted on 2026-11-27 (`just check-ota-ddi-idf`, `just clippy-ota-ddi-idf`, `just clippy-ota-ddi-mqtt-idf` and `just build-example idf_c3_ddi_tls` pass, and the generated sdkconfig has `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`); full `just verify-idf` and the `idf_c6_ddi_tls` build did not run
- [x] ADR 028 written: esp-hal TLS stack is `mbedtls-rs`
- [x] TLS round, esp-hal TLS session (blocked, ADR 028); the trust anchor surface, `set_wall_clock` and the clock gate are wired and compile (`just check-ota-ddi-hal` and `just clippy-ota-ddi-hal` pass on 2026-11-27)
  - 2026-11-28: in scope for 0.9.0; not implemented yet.
  - 2026-11-29 (D9): the esp-hal RNG stays detect-and-gate, so a Wi-Fi controller dropped during a TLS session ends TLS until the reset.
  - 2026-12-04: done; the esp-hal TLS session passed the `tls-acceptance` and `ddi-tls-hal` bench checks on C3, C6 and S3 and ships in 0.9.0.
- [x] TLS round, S5 C toolchain for `mbedtls-rs-sys`: esp-clang, CMake and `make` on the build path; `mbedtls-rs` 0.4.0 builds for C3, C6 and S3 on macOS arm64 (`just check-ota-ddi-hal`, `just clippy-ota-ddi-hal` and `just build-example hal_c3_ddi` pass, 2026-11-28); classic ESP32 not built, CI run on GitHub not yet seen
- [x] TLS round, `mqtts://` nudge with the compiled-in CA
  - 2026-11-28: in scope for 0.9.0 on both tiers; not started.
  - 2026-12-04: done on both tiers; the `ddi-tls` bench checks passed with the `mqtts://` nudge on 2026-12-01 and 2026-12-04.
- [x] TLS round, S4: worker and download stack and heap headroom measured under TLS on C3 and C6 (hardware, done 2026-12-01)
  - 2026-12-01 (E3, B4, B6): `c3/ddi-tls-hal`, `c3/ddi-tls-idf`, `c6/ddi-tls-hal`, `c6/ddi-tls-idf` and `s3/ddi-tls-hal` passed 6/6 on the remote bench (041c37f plus the uncommitted E3 tree, update over `https://`, `mqtts://` nudge, logs `tmp/ddi-tls-*-20261201-*.log` on the operator's machine).
    - Heap free after the update with `mqtts://` up: esp-hal C3 56,748 B, C6 54,552 B, S3 56,688 B (136 KiB heaps); ESP-IDF C3 94,196 B, C6 199,452 B.
    - Lowest status line seen during an esp-hal download: C6 26,560 B, S3 30,344 B; a 30 s sample, not the minimum; the measured minimums of 2026-12-01 are in the part (a) bullet below.
    - ESP-IDF worker stack min free: C3 10,020 B, C6 9,992 B.
    - The ESP-IDF update images leave little of the 1,966,080-byte OTA slot: C3 1,880,624 B, C6 1,964,848 B (1,232 B spare); `just ddi-bundle` refuses an image that no longer fits.
    - 2026-12-01: `partitions.ota.csv` grows both OTA slots to 2,031,616 B (1.9375 MiB; `ota_1` moves to `0x210000`), so with the bench inputs `idf_c6_ddi_tls` is 1,972,096 B (59,520 B spare) and `idf_c3_ddi_tls` 1,887,760 B (143,856 B spare); a partition table cannot change over OTA, so a board needs one serial flash of the new layout before its next OTA.
    - 2026-12-01: the open risk above that the ESP-IDF C6 OTA image barely fits its slot is resolved by the slot growth (`idf_c6_ddi_tls` at 1,972,096 B in 2,031,616 B).
    - Runs lost to leftover bench state (records an earlier job left in `nvs`, which raised one 1005 per foreign sector until the bug 024 fix, a 1005 report deleted with its target before delivery) are not failures of the images; bench runbook `ddi-tls.md` covers them.
    - 2026-12-01 (part a, measure): the measurement ran on esp-hal C3, C6 and S3 (`hal_*_ddi_tls_measure`) and on ESP-IDF C3 and C6 (`idf_*_ddi_tls`), all passing; the full figures are in the Results table of [`bench/runbook/ddi-tls-measure.md`](../../bench/runbook/ddi-tls-measure.md#results), and the key ones are:
      - esp-hal heap 139,264 B; minimum free heap during the update C3 19,684 B (repeat run 19,664 B), C6 16,904 B, S3 19,860 B; idle with `mqtts://` up 54,536 to 56,856 B free.
      - esp-hal main stack minimum free: C3 116,116 of 137,336 B, C6 217,116 of 238,352 B, S3 131,432 of 153,096 B.
      - MQTT TLS handshake: C3 1,104 ms, C6 1,878 ms, S3 2,478 ms (esp-hal); ESP-IDF connect to connected C3 1,560 ms, C6 660 ms; all below the 5 s `connection_timeout`.
      - ESP-IDF after the one-session fix: heap minimum free during the download C3 32,160 B, C6 137,360 B; download stack minimum free C3 6,752 B, C6 6,624 B of 16 KiB; worker stack minimum free C3 10,268 B, C6 9,984 B; main stack about 28 KB free.
      - Every run logged a deferred poll during the download (`deferred: the download holds the TLS session`), and no `-0x2700` recurred.
    - 2026-12-01 (part b, squeeze integrity run, esp-hal C3 and S3): through `just mqtts-squeeze` (8 s read stalls every 30 s) with a 10 ms QoS 0 publish stream, the squeezed boot received 13,538 payloads on C3 and 14,847 on S3, contiguous, with 0 missing, 0 duplicates, 0 out-of-order, 0 corrupt, 0 broker protocol errors, 0 reconnects and 0 `tls write interrupted`; refused publishes during the stalls were 1,891 on C3 and 1,440 on S3, and the updates stayed healthy.
    - 2026-12-01 (measure, C3 ESP-IDF, first run on the old slot layout): `c3/ddi-tls-measure-idf` passed 7/7 with heap minimum 34,332 B during the download; the run on the grown slots is in the figures above.
- [ ] TLS round, HTTPS acceptance list on hardware: wrong CA, wrong host name, expired certificate, failed clock check and foreign-origin link each fail closed with no `http://` connection (not run)
  - 2026-11-29 (R1): the bench uses its own bench CA from `just ddi-lab-ca` with address SANs, kept under `tmp/`, never committed; the fleet brief is a fallback only.
  - 2026-11-29: the esp-hal acceptance images `hal_c3_tls_acceptance`, `hal_c6_tls_acceptance` and `hal_esp32s3_tls_acceptance` (ADR 028, S1d) cover the list except the foreign-origin link; all three passed on the remote bench 2026-11-29 (23 checks each, ADR 028).
- [x] MQTT OTA wire and runtime deprecated in 0.8.0 and removed 2026-11-24, unreleased
- [x] Host tests and the conformance scenario list (T12) in `crates/juggler/src/ota/ddi/scenarios.rs`, run by `just test-ota`
- [ ] Bench reject pattern for the DDI token in the serial capture of `c3/ddi-idf`, `c3/ddi-hal` and `c6/ddi-idf`; no bench step checks it yet
- [ ] esp-hal owned-flash path and ESP-IDF tier erase the image span in one blocking call, so a cancel or deadline is seen only after the erase
- [ ] Hardware row for the blank-`otadata` target choice (`ota_0` running) on esp-hal
- [ ] Hardware for the 2026-11-24 review fixes not yet run: two concurrent downloads, a corrupt record, and a cancel during the erase
- [ ] Hardware for the 2026-11-25 lost-record, busy-lease, second-review and third-review changes (none yet)
- [ ] CHANGELOG entries, including the `url_for_log` and `OtaError` breaking changes and the new `OtaError::FlashBusy` variant
- [ ] Documentation updated

## Session Log

<details><summary>Session log</summary>

- 2026-11-20 — Doc created from the review of profile draft 0.1.0; scope cut to ESP-IDF first; aligned to draft 0.3.0; result: decisions recorded.
- 2026-11-21 — ESP-IDF DDI transport, persisted verdicts and loop guard, `ota-ddi` split, ADR 018 amendment; result: `https://` refused until TLS.
- 2026-11-22 — ESP-IDF DDI runtime, origin check to profile §2, feedback codes to §4, profile 0.4.0 sync; result: host tests green.
- 2026-11-22 — Portal identity and token provisioning (T10) on both tiers; result: host tests and checks green, no hardware run.
- 2026-11-22 — Bench checks `c3/ddi-*` and `c6/ddi-*` with operator recipes; a tampered copy exercises 1002; result: dry run on loopback.
- 2026-11-22 — Device-conformance host tests (T12), one per §7 device row; result: all green.
- 2026-11-23 — Lab hardware: `idf_c3_ddi` 20/20 on C3 and `idf_c6_ddi` 20/20 on C6; result: pass.
- 2026-11-23 — FR-B timing review: the post-boot `proceeding` is lost on any failure (bug 023); result: open.
- 2026-11-24 — esp-hal DDI client implemented (record store in `nvs`, hand-rolled HTTP transport, A-record DNS); result: `https://` still refused.
- 2026-11-24 — esp-hal C3 run: `idf_c3_ddi` and `hal_c3_ddi` each 20/20 behind the lab proxy at 20 KiB/s; result: pass, C6 run owed.
- 2026-11-24 — MQTT OTA wire deprecated in 0.8.0 and removed unreleased; `fetch_and_apply*` removed on both tiers; result: no build accepts an MQTT OTA command.
- 2026-11-24 — esp-hal C3 poll stall at `c3/ddi-hal` step 8 (log `bench/c3/logs/hal_c3_ddi-20261124-143202.log`), four Info diagnostics added; result: cause not found.
- 2026-11-24 — Post-removal bench: `c3/ddi-idf`, `c6/ddi-idf`, `c3/ddi-hal`, `c6/ddi-hal` each 20/20; result: pass in four parallel rounds.
- 2026-11-24 — External review of 9cbd443 and 5b95b3c: five findings fixed (esp-hal target, busy lease, `FlashKv` resync, erase checks, shared proxy); result: verify and lint-docs pass.
- 2026-11-24 — Review-fix bench: `c3/ddi-hal` and `c6/ddi-hal` each 20/20 in two rounds; result: pass.
- 2026-11-25 — Busy lease made transient; lost-record detection (`FlashKv::newer_record_lost`), esp-hal reports 1005; result: four host tests, no hardware run.
- 2026-11-25 — Second external review, four findings fixed: slot kept until reset after activation, header-last commits, `otadata` checked before any erase, bench stops only its own proxy; result: host tests and checks green, no hardware run.
- 2026-11-25 — Third external review, five findings fixed: no sector skipped on a write retry, lost-record finding stored until the 1005 verdict, proxy health path, two OTA slots required, README pin; result: host tests and checks green, no hardware run.
- 2026-11-25 — Fourth external review: a delivered 1005 verdict now also clears the stored finding; three items left as they are (recovery power-cut window, two proxy ports, README git ref); result: host tests and checks green, no hardware run.
- 2026-11-25 — Final review round: the worker drops its owed 1005 when a queued 1005 verdict is delivered; result: host test added, checks green, no hardware run.
- 2026-11-26 — TLS round: shared TLS policy in `juggler`, ESP-IDF HTTPS with the compiled-in CA and the clock gate, ADR 028 (`mbedtls-rs` for esp-hal); result: host tests green; ESP-IDF and esp-hal device code not compiled, no hardware run, esp-hal `https://` still refused.
- 2026-11-27 — TLS round build check: `just check-ota-ddi-idf`, `just clippy-ota-ddi-idf`, `just clippy-ota-ddi-mqtt-idf`, `just build-example idf_c3_ddi_tls`, `just check-ota-ddi-hal` and `just clippy-ota-ddi-hal` run; result: device code compiles on both tiers; `idf_c6_ddi_tls` build and full `just verify-idf` not run, no hardware run, esp-hal `https://` still refused.
- 2026-11-28 — Maintainer decisions: esp-hal HTTPS and the `mqtts://` nudge with the compiled-in CA ship in 0.9.0 on both tiers; result: decisions recorded in this doc and in ADR 027 and ADR 028; nothing implemented, esp-hal still refuses `https://` with `TlsUnavailable`, `mqtts://` not started, no hardware run.
- 2026-11-28 — S5 C toolchain for `mbedtls-rs-sys`: `mbedtls-rs` 0.4.0 pinned (was 0.3.0), esp-clang installer (`just setup clang`), `CLANG_PATH` in the ota-ddi recipes, CI `clippy-hal` step, ADR 028 compile check; result: `just check-ota-ddi-hal`, `just clippy-ota-ddi-hal` and `just build-example hal_c3_ddi` pass on macOS arm64, Mbed TLS built for C3, C6 and S3; no TLS session written, no Mbed TLS object linked yet, no hardware run, classic ESP32 not built, CI run on GitHub not yet seen, esp-hal `https://` still refused.
- 2026-11-29 — Mbed TLS links on the three esp-hal chips without a libc shim, RNG and socket gate for Mbed TLS in place, link probe passed on C3, C6 and S3 on the remote bench; result: no TLS session yet, esp-hal `https://` still refused (commit 3e874ab).
- 2026-11-29 — Maintainer decisions D8 (`mqtts://` CA via `MqttBuilder::with_trust_anchor` and the `mqtt-tls` feature), D9 (esp-hal RNG stays detect-and-gate) and R1 (bench TLS identity is its own bench CA, fleet brief held as fallback); result: decisions recorded in ADR 028, this doc and the fleet brief; nothing implemented, esp-hal `https://` still refused, `mqtts://` not started, no hardware run.
- 2026-11-29 — S3 `mqtts://` nudge on ESP-IDF: the shared `TrustAnchor` and `ServerName` move to `juggler::tls`, `MqttBuilder::with_trust_anchor` and the `mqtt-tls` feature added on both tiers, esp-hal setter a stub; result: implemented on ESP-IDF, esp-hal refuses with `MqttError::TlsUnavailable` until S3b; gates run: `just fmt`, `just verify`, `just verify-idf`, `just clippy-ota-ddi-mqtt-idf`, `just build-example idf_c3_ddi_tls` and `just build-example idf_c6_ddi_tls`; no hardware run, needs L5 and G11.
- 2026-11-30 — S3b esp-hal `mqtts://`: `mqtt-tls = ["mqtt", "tls"]` with `MqttBuilder::with_trust_anchor`, the shared `tls` stack and `tls::set_wall_clock` at crate level, the runner generic over the transport, `MqttTlsStream` with the record-fits writer and write latch, `MqttConfig::tls_heap_reserve` on both tiers, `MqttError::InvalidServerName`, and `Nudge::{Plain, Tls}` in the hal examples; result: implemented in the library, all 27 final gates passed after the room-wait fix; no hardware run; no image builds `Nudge::Tls` yet.

</details>

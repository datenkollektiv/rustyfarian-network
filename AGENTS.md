# AGENTS.md

> Use this file as the fast-path operating guide for AI coding agents.
> Prefer repository truth over assumptions — check the files referenced below.

## Project Overview

`rustyfarian-network` is a Rust workspace providing Wi-Fi, MQTT, LoRa, ESP-NOW, and OTA networking libraries for ESP32 firmware.
Three publishable crates consolidate the workspace: pure-tier `juggler`, ESP-IDF-tier `rustyfarian-esp-idf-network` (std-based), and bare-metal-tier `rustyfarian-esp-hal-network` (no_std).
Both HAL tiers consume `juggler` — a consolidated, no_std-by-default crate with optional `std` feature — that compiles and unit-tests on any host without the ESP toolchain (per ADR 016).

**Primary goal — tier parity:** consumer application code must be exchangeable between the ESP-IDF and bare-metal tiers, so only the dependency and setup code differ (see [ADR 022](docs/adr/022-tier-parity-one-async-api.md)).

## Architecture

The workspace separates pure logic (host-testable) from hardware-specific implementations.
ADRs in `docs/adr/` document each architectural split.

| Pure (no_std + optional `std`)      | ESP-IDF (std)                                          | esp-hal (no_std bare-metal)                            |
|:------------------------------------|:-------------------------------------------------------|:-------------------------------------------------------|
| **`juggler`** (✓ merged)    | **`rustyfarian-esp-idf-network`** (✓ merged) | **`rustyfarian-esp-hal-network`** (✓ merged) |

Domain features are feature-gated per crate:

- `juggler` is the consolidated platform-independent crate with feature-gated domains `wifi`, `mqtt`, `lora`, `espnow`, `ota`, and `provisioning`, plus `mock` and `std`.
- `rustyfarian-esp-idf-network` is the consolidated ESP-IDF crate with feature-gated domains `wifi`, `mqtt`, `lora`, `espnow`, `ota`, and `provisioning`.
- `rustyfarian-esp-hal-network` is the consolidated bare-metal crate with feature-gated domains `wifi`, `mqtt`, `lora`, `espnow`, `ota`, and `provisioning`.
- `rustyfarian-esp-hal-network` also carries chip features: `esp32`, `esp32c3`, `esp32c6`, `esp32s3`.
  The crate depends on neither `esp-println` nor `esp-backtrace`; the firmware adds both and picks exactly one console (`auto`, `jtag-serial`, `uart`, `no-op`) and the panic handler (ADR 021).

### Bare-metal ESP-NOW module map (`espnow` feature, ADR 020)

| Path | Role |
|:-----|:-----|
| `crates/rustyfarian-esp-hal-network/src/espnow/mod.rs` | `EspNowConfig`, `EspHalEspNowError`, `RadioError` |
| `crates/rustyfarian-esp-hal-network/src/espnow/cell.rs` | critical-section take-out cell (`TakeCell`/`Lease`) |
| `crates/rustyfarian-esp-hal-network/src/espnow/driver.rs` | `EspHalEspNow` over `esp-radio` `esp_now` |
| `crates/juggler/src/espnow/scan.rs` | `ScanMachine`, the clock-injected scan state machine shared by both tiers |
| ESP-NOW examples (listed below) | hardware examples (build with `just build-example`) |

- `crates/rustyfarian-esp-hal-network/src/espnow/mod.rs` holds pure validation and frame mapping (host-tested) and re-exports the `juggler::espnow` contract.
- `crates/rustyfarian-esp-hal-network/src/espnow/cell.rs` holds `SharedCopy` and the process-wide `Singleton` (host-tested; the C3 has no atomic CAS).
- `crates/rustyfarian-esp-hal-network/src/espnow/driver.rs` is chip-gated to `esp32c3`/`esp32c6`, with `from_controller` and `new_owned`, async send/recv/`scan_for_peer`, and the sender runner `run_sender`.
- Examples: `crates/rustyfarian-esp-hal-network/examples/hal_c6_espnow_sta_coordinator.rs` and `crates/rustyfarian-esp-hal-network/examples/hal_c3_espnow_peer.rs`.

`esp-radio` ESP-NOW pitfalls to keep in mind when touching this module:

- `SendWaiter::wait` and its `Drop` busy-spin on a flag set by the send callback from an interrupt.
  Never hold a critical section (or any interrupt-masking lock) across a send; the sender is taken out of its cell and returned by a drop guard, and a sync send gets `Busy` while the runner holds it.
  `esp-radio` has one global send-callback flag and no sequence number, so a dropped `SendFuture` lets the next send read a stale completion.
  Spawn `EspHalEspNow::run_sender` once in a task that is never cancelled; a second concurrent runner is rejected (it logs an error and idles).
  Async sends and scan probes queue their frames there, the runner polls every send to completion, and without it they fail with `NoSenderRunner`.
  If the radio never fires the send callback, the runner waits forever, like `esp-radio`'s own send waiter.
- The receive queue is a static of 10 frames that drops the oldest and cannot be resized, and a received frame can be 1470 B (ESP-NOW v2).
  `EspNowEvent` holds 250 B, so oversize frames are dropped and counted (`oversize_dropped`), never truncated.
  Consumers must drain at the rate of the busiest peer.
- The owned radio (`new_owned`) needs no SSID and no `embassy-net`, but does need `esp_rtos::start` and a heap; `WiFiManager::init_async` does the former for the associated brain.
- `esp-radio` starts at 5 dBm; `new_owned` sets the TX power (default 13 dBm = 52 quarter-dBm), while `from_controller` leaves the caller's level unless the config sets one.
- Host tests get `critical-section` from `host_critical_section` in `src/lib.rs` (test-only, `()` restore state), not from `critical-section/std`: that feature selects `restore-state-bool`, which cannot coexist with the `restore-state-none` that `esp-idf-hal/critical-section` selects in a workspace-wide clippy run.

The pure tier (`juggler`) contains validation, types, traits, state machines, and timing math — all host-testable, no hardware dependencies.
The ESP-IDF and esp-hal tiers implement the traits and hardware lifecycle; they remain separate per ADR 005 (HAL tiering is mutually exclusive).

## Development Workflow

All build, test, lint, and flash operations go through `just` recipes — never invoke `cargo` directly for these.

```bash
just setup [esp|tools|clang]     # idempotent: esp = espup toolchain + ldproxy + espflash, tools = cargo-deny + cargo-audit, clang = esp-clang for the bare-metal Mbed TLS build + cmake/make check; then doctor
just fmt                   # cargo fmt — modifies files
just verify                # fmt-check + host lints + guard scripts + all host tests — offline, host-only, non-modifying
just verify-idf            # ESP-IDF tier: workspace check + clippy, per-domain checks and lints (riscv32imac-esp-espidf)
just verify-hal            # bare-metal tier: per-domain cross-checks (incl. check-nvs-hal) and the no_std OTA DDI and NVS checks
just ci                    # verify + deny + verify-idf + verify-hal
just clippy-hal            # clippy the bare-metal crate on its own C3/C6/S3 targets, incl. the two ESP-NOW examples (not in the local gates; CI runs it as ci-clippy-hal)
just clippy-provisioning-tests  # type-check the ESP-IDF provisioning unit tests (in verify-idf; they cannot run on host)
just clippy-provisioning-mqtt-tests  # type-check the ESP-IDF provisioning tests with the mqtt feature (in verify-idf)
just clippy-ota-pure       # lint the juggler ota and ota-ddi code and their host tests (in verify)
just check-ota-ddi-idf     # type-check the ESP-IDF DDI client, alone and with wifi and mqtt (in verify-idf and ci-check)
just clippy-ota-ddi-mqtt-idf  # lint the ESP-IDF DDI runtime with wifi and mqtt (the nudge build); its glue cannot run host tests (in verify-idf)
just clippy-mqtts-acceptance-idf  # lint the ESP-IDF mqtts:// acceptance images with wifi and mqtt-tls (in verify-idf)
just test                  # all platform-independent unit tests (no ESP toolchain needed; in verify)
just test-nvs              # NVS probe, old-log sweep, encryption and ESP-IDF guard host tests (in test)
just clippy-nvs-pure       # lint juggler's NVS module and the shared provisioning store without std (in verify)
just check-nvs-pure        # juggler's nvs, nvs-encryption (core only) and provisioning-kv (core + alloc) on riscv32imc (in verify-hal)
just check-nvs-hal         # the esp-hal NvsPartition on C3, C6, S3 and ESP32, with nvs-encryption where supported (in check-hal); clippy-nvs-hal lints it (in clippy-hal)
just check-nvs-idf         # the ESP-IDF NVS guard alone, with nvs-encryption and with the bench key (in check-idf); clippy-nvs-idf lints it (in verify-idf)
just check-no-bench-key    # fail when a publish configuration enables nvs-encryption-bench-key (in verify and every release recipe)
just nvs-kat               # known-answer check of the NVS encryption against the ESP-IDF v6.1 generator and nvs_tool.py (needs IDF_PYTHON)
just check-idf-nvs-enc-overlay <key_id>  # build idf_c3_nvs_store with the HMAC NVS encryption overlay in a scratch dir and check its sdkconfig; never flashed
just check-nvs-enc-image <name>  # fail when the built ESP-IDF sdkconfig of <name> enables NVS encryption (flash, save-image and pi-submit run it); NVS_KEY_BURNT_BOARD=<chip> allows a key-burnt board
just nvs-bench-keys [dir]  # two throwaway NVS bench keys for one nvs-store-enc check, short hashes only (see bench/c3/nvs-store-enc.toml)
just build-example <name>  # build a hardware example with auto-detected chip + target
just ddi-bundle <example> <version>  # build a DDI example with that FIRMWARE_VERSION and write the fleet release bundle (.bin, .bin.sha256, .bin.version, .bin.chip) to tmp/ddi-bundle/
just build-all-examples [prefix]  # build every tier example (optional name prefix); stops at the first failure unless KEEP_GOING=1
just flash <name>          # build + flash to a connected board
just run <name>            # flash + serial monitor
just save-image <name> <file>  # build + save the merged whole-flash image (repo bootloader at 0x0); the bench `image` command for `rustyfarian-bench submit`
just pi-submit <board> <name> [--wait]  # remote bench check (pinned rustyfarian-bench submit); URL, token and CA from the secrets file
just bench <target>        # guided on-device check via the pinned rustyfarian-bench release (bench/README.md); interactive, the operator runs it
just mqtts-squeeze [port] [rcvbuf] [stall_every] [stall_for] [rate]  # squeeze relay for the TLS heap and stack measurement (ADR 028): listens on port (default 8445), stalls the device's reads and forwards to the broker's TLS listener on 8448
just mqtt-seq-check *args  # check the measure MQTT sequence stream (bench-measure/# on plain 1883) until --duration SECS, e.g. `just mqtt-seq-check --duration 600`
just mosquitto-report since *args  # summarise the local broker log since HH:MM or an epoch, with an optional client-id filter; exits 1 on an MQTT protocol error
just mqtt-watch [target] [seconds]  # timestamped broker watch; target hal (default), idf, all, a client id or a filter; seconds bounds the run
just portal-save <host> <extras> <key_len> <value_len>  # post the provisioning form with x_* extras to a running SoftAP portal (positional args)
just ci-fmt ci-deny ci-test ci-clippy ci-audit  # CI host jobs on stable (RUSTUP_TOOLCHAIN=stable); ci-check, ci-check-sta-only, ci-clippy-idf, ci-clippy-hal, ci-build-examples need the ESP toolchain
```

- Run `just fmt` before `just verify`, because the latter's `fmt-check` rejects unformatted code.
- CI (`.github/workflows`) calls the shared `datenkollektiv/rustyfarian-ci@v1` workflow for host checks.
- CI uses the shared Xtensa/ESP-IDF setup actions for the rest.
- Every CI job runs one `just ci-<job>` recipe (the `ci` group), so a local `just ci-<job>` reproduces it.
- `just act [job]` runs the GitHub Actions jobs locally via act (Docker).
- `RUSTYFARIAN_CI=../rustyfarian-ci just act <job>` tests an unpushed checkout of the shared workflows.
- The ESP-IDF jobs' `IDF_VERSION` must equal `ESP_IDF_VERSION` in `.cargo/config.toml`.
- `just verify` compiles no device target.
- `just verify-idf` compiles the workspace default target (`riscv32imac-esp-espidf`).
- `just verify-hal` runs the bare-metal checks.
- `just build-example <name>` validates Xtensa IDF and bare-metal examples.
- `just verify-idf` also lints only that target; run `just clippy-hal` to lint the bare-metal crate on `riscv32imc`/`riscv32imac`/`xtensa-esp32s3` before committing changes to it.
- The pure tier (`juggler`) iterates fast without the ESP toolchain; see `just test` (all tests), or target specific domains via `-p juggler --features wifi,mock` etc.
- Bare-metal and ESP-IDF builds are isolated into `target/hal` and `target/idf` (host/IDE builds use `target/ide`); this routing is automatic.
- On macOS, `just ramdisk attach` optionally backs those directories with a RAM disk for faster builds.
- On macOS, `just doctor` reports the resolved target dirs and RAM disk status.

## Key Conventions

- **Pure-first rule (ADR 022 decision 10):**
  - Any logic testable without hardware belongs in `juggler`.
  - Tier crates implement narrow port traits (strategy pattern) for generic cores in `juggler`, such as `LinkSupervisor<R: LinkRadio>`.
  - A branch in a tier adapter that is not an error or event mapping is logic and moves into `juggler`.
  - Inject time and wake-ups (clock parameters, `embassy-sync`) so cores run in host tests.
- **Tier parity rule (ADR 022):**
  - Every new or changed public API lands on both tiers.
  - Both tiers use the same name, arguments and return type, and only the error type differs.
  - The API is async-first on both tiers.
  - Shared types live in `juggler`.
  - A gap that cannot close yet is recorded in the feature doc and the capability table, never silently.
  - Check both crates before adding a method to one.
- **Example naming:** `idf_<chip>_<purpose>` for ESP-IDF examples (e.g. `idf_c3_connect`, `idf_esp32s3_join`); `hal_<chip>_<purpose>` for bare-metal examples (e.g. `hal_c6_connect`).
  `scripts/build-example.sh` and `scripts/flash.sh` extract the chip from the prefix and route to the correct target / MCU.
- **One sentence per line in Markdown** for clean diffs.
- **ADRs** in `docs/adr/` use the Michael Nygard format.
  Filename pattern: `NNN-short-description.md`.
  Status is one of Proposed / Accepted / Deprecated / Superseded.
  Record every significant architectural or technology decision there.
- **Feature documents** in `docs/features/` track in-progress work across sessions; start from `docs/features/000-template.md`.
- **Project lore** in `docs/project-lore.md` records non-obvious technical discoveries.
  Those are failures that took >15 min to diagnose, or root causes not obvious from the error message.
  Read it before debugging anything ESP-IDF / `esp-hal` / LoRaWAN.
- **Cross-repo git deps** must be pinned with `tag` or `rev` — the workspace pulls in `links = "..."` crates that fail to resolve if upstream bumps without coordination.
- **Family wave:** the root `Cargo.toml` declares the wave (`[workspace.metadata.rustyfarian] wave`), whose file in rustyfarian-ci owns the stack, family-crate and bench versions; move them only together, and check with `RUSTYFARIAN_CI=../rustyfarian-ci just wave`.
- **Dependency hygiene:** `just deny` (licenses + advisories + bans), `just audit` (RUSTSEC advisories), and `just machete` (unused declared dependencies).
  `just machete` should report nothing.
  Any `[package.metadata.cargo-machete] ignored` entry must carry a justification comment explaining why the dependency is retained.
  Examples: build-only like `embuild`, or reserved for pending wiring like `lorawan-device`.
- **Never commit real credentials — not even in example doc comments.**
  - This is a public repo.
  - Real LoRaWAN keys (`AppKey`), Wi-Fi PSKs, and tokens must live only in the git-ignored `.env`, never in `.rs` / `.md` source.
  - Setup examples must use obvious placeholders (`0123456789ABCDEF`, `00112233445566778899AABBCCDDEEFF`, all-zeros).
  - A realistic-looking key in a doc comment reads as real and gets indexed by secret scanners.
  - A DevEUI/JoinEUI is a device identifier (not secret) but should also be a placeholder so docs do not point at a live device.
  - If a real secret is ever committed, treat it as compromised: rotate it at the source (TTN, AP) first.
  - Scrubbing the file does not un-publish pushed history.
- **License:** dual MIT / Apache-2.0 (see `LICENSE-MIT` / `LICENSE-APACHE`).

## Coding Principles

- **State assumptions** before starting.
  If a task has multiple valid interpretations, present them rather than picking silently.
- **Simplicity first.**
  Minimum code that solves the problem.
  No features beyond what was asked.
  No abstractions for single-use code.
  No error handling for impossible scenarios.
- **Surgical changes.**
  Touch only what the task requires.
  Do not improve adjacent code, comments, or formatting.
  Every changed line should trace directly to the user's request.
- When your changes create orphans (unused imports, variables, functions), remove them.
  Do not remove pre-existing dead code unless asked.

## Important Files

| File                          | Why read it                                                                          |
|:------------------------------|:-------------------------------------------------------------------------------------|
| `README.md`                   | Crate inventory, usage example, hardware example workflow                            |
| `justfile`                    | Authoritative list of build / test / flash / verify recipes                          |
| `Cargo.toml` (workspace root) | Workspace deps (incl. pinned cross-repo `rustyfarian-ws2812` git deps), lints        |
| `docs/project-lore.md`        | Non-obvious failure patterns and root causes                                         |
| `docs/ROADMAP.md`             | Current priorities, blocked items, post-v0.1.0 backlog                               |
| `docs/adr/`                   | ADRs: HAL tiering, ESP-NOW init, Wi-Fi non-blocking connect, etc.                    |
| `VISION.md`                   | North star, long-term goals, non-goals                                               |

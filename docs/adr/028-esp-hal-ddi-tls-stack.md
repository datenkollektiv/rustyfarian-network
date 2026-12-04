# ADR 028: esp-hal DDI TLS Stack

## Status

Accepted (2026-12-01); proposed 2026-11-26.

- Builds on [ADR 027](027-ddi-transport-scope.md) (the TLS requirements of the DDI transport), [ADR 022](022-tier-parity-one-async-api.md) (tier parity) and [ADR 023](023-shared-logic-ladder.md) (shared logic in `juggler`).
- The decision is made; the esp-hal DDI transport refused `https://` with `TlsUnavailable` until 2026-11-29, when `plan::TLS_AVAILABLE` was flipped after the hardware acceptance (see the status lines below).
- 2026-11-28: the maintainer decided that the esp-hal TLS session on this stack ships in 0.9.0, so `https://` is not released as a documented tier gap.
- 2026-11-28: Mbed TLS links into a probe image on the three bare-metal chips, see [Link check (2026-11-28)](#link-check-2026-11-28).
- 2026-11-29: the esp-hal TLS session code (`ota/ddi/session.rs`, `TlsConnection`) is built and linked for the bare-metal targets, has not run on any hardware, and `https://` is still refused with `TlsUnavailable`; the hardware acceptance follows in S1c.
- 2026-11-29 (S1c, after the bench run): `plan::TLS_AVAILABLE` is `true`, the bench feature `ota-ddi-tls-acceptance` is removed, and every `ota-ddi` build serves `https://` with the compiled-in trust anchor and the wall clock set by the app.
- The TLS session passed its hardware acceptance on C3, C6 and S3, so the status stays Proposed only until the release images `hal_*_ddi_tls` (E3) are built.
- 2026-11-29 (S4): the esp-hal transport serialises its TLS sessions to one at a time, a request that finds the session taken is refused at once without a connection, and the rerun on C3, C6 and S3 passed (bench `tls-acceptance`, 2/2 each).
- 2026-11-30 (S3b): the `mqtts://` session is implemented in the library, and the one-at-a-time rule above stays a rule of the DDI transport (`TlsSlot`), because the MQTT session does not take that slot.
- An `mqtts://` session and a DDI `https://` session can therefore run at once, which is the heap question under Blockers.
- 2026-12-01: the ESP-IDF tier follows the same rule (`ota/ddi/slot.rs`), so one DDI TLS session at a time on both tiers and the MQTT session stays outside that slot.
- 2026-11-30 (E3a): the esp-hal wall clock is an SNTP example helper (`examples/common/sntp.rs`) over `sntpc` 0.11 and `sntpc-net-embassy` 0.11, and its pure server and floor rules are in `juggler::sntp`.
- Decision (2026-11-30): `sntpc` 0.11 over a hand-rolled packet codec, enabled by the `embassy-net` 0.9 bump (`embassy-sync` 0.8, `smoltcp` 0.13) that lets it resolve on the pinned wave, kept as an example helper and not library API, so the tiers stay at parity with the app owning SNTP.
- The SNTP helper passed the bench on C3, C6 and S3 (images `hal_c3_sntp`, `hal_c6_sntp` and `hal_esp32s3_sntp`, git revision 2e0569a, default server `pool.ntp.org`), which clears G13 for the default server.
- 2026-11-30 (E3a, after the bench run): a code review changed the helper to retry through up to four resolved addresses and to bound the clock with `juggler::sntp::WALL_CLOCK_CEILING_SECS` (2036-02-07T06:28:16Z, the end of NTP era 0), and these two changes have not yet run on hardware.
- 2026-12-01 (T28): the link probe (`tls_link_probe`, `TlsLinkReport`), the `hal_*_tls_link` examples, the `tls-link` bench checks and `just link-tls-hal` are removed, because the `hal_*_tls_acceptance` and `hal_*_ddi_tls` images link and run Mbed TLS; the link records below stay as history.
- 2026-12-01 (E3): the release images `hal_c3_ddi_tls`, `hal_c6_ddi_tls` and `hal_esp32s3_ddi_tls` are built (ad2674d) and passed `ddi-tls-hal` 6/6 on C3, C6 and S3, which meets the condition the status line of 2026-11-29 set; the ADR is accepted.
- 2026-12-01 (E3): the SNTP review changes of 2026-11-30, including the kiss-of-death address drop of ad2674d (E3b), ran on hardware in those runs, and the bench pass cited at 2e0569a was a pre-commit revision now in 1a73e93.
- 2026-12-02: the esp-hal SNTP helper refuses a re-sync that steps the clock back by more than `juggler::sntp::MAX_NTP_STEP_BACK` (5 s) once an answer has set the clock in this boot, using the pure rule `juggler::sntp::check_ntp_step`; a refusal is `SntpError::SteppedBack` and counts as a failed attempt, forward steps are always taken, and the rule stays in the helper so trusted sources (RTC, GNSS, the TLS acceptance probe) may still set any time through `tls::set_wall_clock`.
- The first answer of a boot is still checked only against the fixed `WALL_CLOCK_FLOOR_SECS` (2024-01-01) and the 2036 ceiling, so an on-path attacker at that moment still chooses the time; closing that needs an authenticated time source (NTS, Roughtime) or a trusted lower bound kept across reboots (bug 026); the ESP-IDF tier has no step-back rule yet (bug 025).

## Context

ADR 027 fixes what a TLS connection of the DDI transport must do on both tiers.

- The server certificate chain is verified against exactly one trust anchor, compiled into the image.
- The certificate is matched against the host of the base URL.
- TLS 1.2 or later is used.
- A wrong CA, a wrong host name and an expired certificate each fail closed, and nothing is retried over plain HTTP.
- Every TLS connect waits for a wall clock at or after `WALL_CLOCK_FLOOR_SECS`.
- No secret reaches a log, and TLS debug output stays off.

The ESP-IDF tier meets this with the mbedTLS that ESP-IDF ships (`esp_http_client` over esp-tls).
The esp-hal tier has no TLS stack: its DDI transport is a hand-rolled HTTP/1.1 client over an `embassy-net` `TcpSocket`.
The feature doc listed "esp-hal TLS stack choice" as an open question.

The stack must fit the pinned bare-metal wave: `esp-hal` =1.2.2, `esp-radio` =1.0.0-beta.1, `esp-rtos` =0.4.0, `embassy-net` =0.9.1 since 2026-11-30, before =0.8.0 (`embedded-io-async` 0.7), `heapless` 0.9.
The ESP32-C3 is the tight target: `riscv32imc` has no atomic compare-and-swap, so `alloc::sync::Arc` does not exist there.
The `hal_c3_ddi` example runs a 72 KiB heap and kept about 17 KB free during plain-HTTP downloads.

### How the options were checked

The versions and dependency lists below come from crates.io on 2026-11-26.
The capabilities come from reading the published sources of `embedded-tls` 0.19.0, `mbedtls-rs` 0.3.0, `mbedtls-rs-sys` 0.3.1 and `rustls` 0.23.46.
None of the candidates was compiled or run for this ADR, so every statement about building and memory is from the sources and READMEs, not from a measurement.
2026-11-29: the `mbedtls-rs` probe ran on the ESP32-C3, ESP32-C6 and ESP32-S3, see [Link check (2026-11-28)](#link-check-2026-11-28).
The 2026-11-28 build of `mbedtls-rs` 0.4.0 is in [Compile check (2026-11-28)](#compile-check-2026-11-28).

### Approaches evaluated

**`embedded-tls` 0.19.0** (pure Rust, `embedded-io-async` 0.7, `heapless` 0.9).

- It speaks TLS 1.3 only, which satisfies "1.2 or later" only if every fleet server offers TLS 1.3.
- Certificate verification is optional: a provider that supplies no verifier makes the handshake skip the certificate and signature checks without an error, and the crate's own example uses `UnsecureProvider`.
- The `webpki` verifier depends on `rustls-webpki` ^0.101.7, which requires `ring` 0.17; `ring` builds C and assembly and is not a target of this workspace's bare-metal builds.
- The `rustpki` verifier (new in 0.19.0, RustCrypto) checks each signature in the chain, the validity dates and the host name, but it does not read `basicConstraints`, `keyUsage`, path length or name constraints.
  Any end-entity certificate issued by the fleet CA, for example a broker or client certificate, can therefore sign a certificate for the DDI host name and be accepted as an intermediate.
- `rustpki` skips the date check when its clock returns `None`, falls back to the common name even when SANs are present, matches DNS names only, and two of its RSA and Ed25519 paths `unwrap` on a malformed server key.
- RSA needs `alloc`; the read buffer must hold a full 16 640 B record unless the server honours `max_fragment_length`.
- The gap could be narrowed by a wrapper verifier that accepts a chain of exactly one certificate, but that puts hand-written X.509 policy into this library.

**`rustls` 0.23.46** (`no_std` + `alloc`).

- Its only bare-metal crypto provider is `rustls-rustcrypto` 0.1.0-pre.0, a pre-release published on 2026-11-09; the `ring` and `aws-lc-rs` providers need C and assembly.
- `rustls` uses `alloc::sync::Arc` throughout (one alias in `src/lib.rs`, which only a fork can swap; no feature does), so it cannot build for `riscv32imc` (ESP32-C3).
- Its heap use per session is well above what the C3 example has free.
- Verification itself (`rustls-webpki` 0.103) is complete, so it is the best option on paper and unusable on the tight target.

**`esp-mbedtls`**.

- No crate of that name is on crates.io; the project continues as `mbedtls-rs` in the `esp-rs` organisation.

**`mbedtls-rs` 0.3.0 with `mbedtls-rs-sys` 0.3.1** (Mbed TLS 3.x, async over `embedded-io-async` 0.7).

2026-11-28: 0.4.0 was chosen later, see [Compile check (2026-11-28)](#compile-check-2026-11-28).

- It is the same TLS and X.509 code base the ESP-IDF tier uses, with full chain validation (`basicConstraints`, key usage, path length), host name verification (`server_name`, `AuthMode::Required` by default on a client) and TLS 1.2 and 1.3 (`min_version`).
- `ClientSessionConfig::ca_chain` takes exactly the one PEM certificate `TrustAnchor` holds.
- Certificate dates are checked only with the `hook-wall-clock` feature and an installed `MbedtlsWallClock`; with the feature on and no clock, or a clock that returns `None`, validation fails closed.
- `mbedtls-rs-sys` optionally depends on `esp-hal` ~1.2.0 for hardware SHA, AES and bignum acceleration, which matches the pin; the chip features are not required.
- It ships prebuilt static libraries for `riscv32imc`, `riscv32imac` and the Xtensa bare-metal targets, valid only for its default feature set.
- The default feature set compiles `MBEDTLS_DEBUG_C` in (`tls-debug`) and leaves the date check out.

## Decision

1. The esp-hal DDI transport uses `mbedtls-rs` (pinned `=0.4.0`, `default-features = false`, features `hook-wall-clock` and `tls-sni`) as its TLS stack; 0.3.0 was the first choice, see [Compile check (2026-11-28)](#compile-check-2026-11-28).
2. It is the only candidate that verifies a chain, a host name and the validity dates in full on all supported chips, and it keeps both tiers on one X.509 implementation, so a certificate that one tier accepts is accepted by the other.
3. The feature set is explicit: `hook-wall-clock` and `tls-sni`, plus the algorithms of the fleet's certificates (ECDSA P-256 is in the crate's base set; an RSA CA adds `alg-rsa`, `alg-rsa-pss` and `kex-ecdhe-rsa`; these names were read on 0.3.0 and are not yet checked on 0.4.0), and never `tls-debug`.
4. `Tls::set_debug` is never called, and the crate's `log` feature stays off.
5. The session is configured with `ca_chain` from the one `TrustAnchor`, `server_name` from the host of the checked base URL, `AuthMode::Required`, `skip_hostname_verification: false` and `min_version: Tls1_2`; none of these is configurable by the app.
   These defaults were read on `mbedtls-rs` 0.3.0 and are read again on 0.4.0 before the session is wired (S1b).
6. The wall clock hook reads the tier's clock cell (`ota::ddi::set_wall_clock`), and returns `None` until the app set it and for a reading below the floor of the gate; the shared clock gate (`juggler::ota::ddi::tls_clock_gate`) still runs first, before any connect.
7. TLS lands inside the existing `ota-ddi` feature, because HTTPS is the default transport (ADR 027); no sub-feature is needed, because one esp-clang serves all three bare-metal chips and `use-gcc` is not used (see [Compile check (2026-11-28)](#compile-check-2026-11-28)).
8. Until the blockers are closed, `plan::TLS_AVAILABLE` stays `false` and `https://` is refused with `DdiTransportError::TlsUnavailable`.
   A weaker stack, a skipped check or a plain-HTTP fallback is never shipped as a stopgap.
   Closed 2026-11-29: the acceptance passed, and `plan::TLS_AVAILABLE` is `true` since then, see the status lines.
9. `embedded-tls` and `rustls` are rejected for the reasons above; the choice is revisited if `embedded-tls` gains `basicConstraints` and key-usage checks, or `rustls` a `portable-atomic` build with a released pure-Rust provider.
10. 2026-11-29 (replaces the 2026-11-28 rule): the TLS generator never holds a `Trng`, not even during a request.
    A read while the entropy source is off sets the latch `tls::entropy_lost()`, and every TLS session runs over `EntropyGate` around its socket.
    The session code takes its `TlsReference` from `tls::reference()` before every connect, and the same holds for the later `mqtts://` session.
    No libc shim is added while `esp-radio` is in the image, so the TLS stack under `ota-ddi` needs `wifi`.

### Implemented up to the boundary (2026-11-26)

- The shared policy in `juggler::ota::ddi` (`select_security`, `TransportSecurity`, `tls_clock_gate`, `WallClockAnchor`) is used by both tiers and host-tested, and `TrustAnchor` lives in `juggler::tls`, re-exported from `juggler::ota::ddi`.
- `DdiTransportConfig::with_trust_anchor` is accepted on this tier, and the transport stores the selected `TransportSecurity`.
- `ota::ddi::set_wall_clock` gives the tier a wall clock, and every request and every download passes the clock gate before its connect.
- The host tests of `plan.rs` cover the `https://` rules for a build with a TLS stack (`accept_with`), so flipping `TLS_AVAILABLE` changes no rule.

### Compile check (2026-11-28)

The candidate was built on macOS arm64 with `mbedtls-rs` `=0.4.0` (`mbedtls-rs-sys` 0.4.0, bundled Mbed TLS 3.6.5).
Every result below comes from a real build on that day; memory and runtime claims are still open.

**Version.** `=0.4.0` is pinned instead of `=0.3.0`; both resolved and compiled.

- 0.4.0 moves the ESP hardware acceleration into the separate `mbedtls-rs-sys-esp` crate (the `esp32*` features are gone), makes the algorithm hooks opt-in, and renames `ClientSessionConfig::creds` to `authentication`.
- No session code exists yet, so nothing is rewritten, and 0.9.0 does not ship an exact pin that is already one breaking release behind.
- 0.4.0 was published 2026-11-27; the verification defaults read from `session.rs` on 0.3.0 must be read again on 0.4.0 before the session is wired (S1b).
- `tls-sni` is new in 0.4.0: SNI was part of the TLS core set in 0.3.x, so a build without default features sends no Server Name Indication unless `tls-sni` is on; `server_name` still sets the name the certificate is verified against.
- `mbedtls-rs-sys` 0.3.0 was yanked; 0.3.1 was the current 0.3 release.

**Proved.**

- The selected features differ from the prebuilt configuration, so `mbedtls-rs-sys` compiles Mbed TLS from source on every target (the build log says "Forcing on-the-fly build ... the selected features/hooks differ from the prebuilt config", with `+MBEDTLS_HAVE_TIME_DATE` and `-MBEDTLS_DEBUG_C` in the difference list).
- Mbed TLS and the Rust side of `mbedtls-rs` build for `riscv32imc-unknown-none-elf` (ESP32-C3), `riscv32imac-unknown-none-elf` (ESP32-C6) and `xtensa-esp32s3-none-elf` (ESP32-S3); the Rust side has no `Arc` problem on `riscv32imc`.
- `just check-ota-ddi-hal` and `just clippy-ota-ddi-hal` pass and build Mbed TLS for C6, C3 and S3.
- `just build-example hal_c3_ddi` builds and links; no Mbed TLS object is linked, because nothing references one yet.
  The probe examples of [Link check (2026-11-28)](#link-check-2026-11-28) did link Mbed TLS.
- `just fmt` and `just verify` pass.
- CMake 3.19 or newer is needed, because the builder uses `cmake_language(DEFER CALL)`; the build used CMake 4.5.1.
- Dependency resolution: one copy each of `esp-hal` 1.2.2, `rand_core` 0.10.1, `embedded-io-async` 0.7.0 and `critical-section` 1.2.0, and no new `embassy-sync` copy.
- `just deny` passes with no `deny.toml` change.
- Tooling: `just setup clang` installs the pinned esp-clang (checked against its sha256 file); the check, clippy and build recipes set `CLANG_PATH` for `ota-ddi` builds; the CI `clippy-hal` job installs the same esp-clang with `scripts/esp-clang.sh`, and it passed locally with `just act clippy-hal` (Linux aarch64 container, Mbed TLS built for C6, C3 and S3); its run on GitHub has not been seen yet.

<details><summary>Lockfile and licence details</summary>

- 18 new lockfile packages: `mbedtls-rs`, `mbedtls-rs-sys`, `bindgen` 0.72.1, `env_logger`, `env_filter`, `anstream`, `anstyle` and its helpers, `colorchoice`, `is_terminal_polyfill`, `once_cell_polyfill`, `utf8parse`, `jiff`, `jiff-core`, `jiff-static` and `fs_extra`; all are build-time dependencies except the two mbedtls crates.
- Shared copies: `rand_core` 0.10.1 is shared with esp-hal's `rand_core-010`, and `embedded-io-async` 0.7.0 is shared with `embassy-net` 0.8.0.
- Licences are inside the existing `deny.toml` allow list: the crates are MIT OR Apache-2.0, `bindgen` is BSD-3-Clause, `jiff` is Unlicense OR MIT and `fs_extra` is MIT.
- The bundled Mbed TLS is Apache-2.0 OR GPL-2.0-or-later; `cargo deny` reads crate metadata only and cannot see this, so the project takes the Apache-2.0 option.

</details>

**Disproved or corrected.**

- ninja is not required: the default Unix Makefiles generator (`make`) works, and ninja is optional with `CMAKE_GENERATOR=Ninja`.
- Every bare-metal target needs a clang with that target's back end, the RISC-V targets too, not only the S3: Apple clang fails with `No available targets are compatible with triple "riscv32-unknown-unknown"`.
- The compiler is `CLANG_PATH`, else `clang` on `PATH`.
- One compiler serves all three chips: Espressif's esp-clang (release `esp-21.1.3_20260408`, the one ESP-IDF v6.1 installs), so `use-gcc` is not used and the sub-feature of Decision item 7 is not needed.
- The `esp` toolchain installed by `espup` ships only `libclang`, with no `clang` binary, unless `espup install --extended-llvm` is used, so it cannot build Mbed TLS by itself.
- Build time: 7 to 12 s per target for the Mbed TLS build on the development Mac; `just check-ota-ddi-hal` took 72 s the first time with the new crates (cold for them, warm for the rest) and 7 s warm; `just clippy-ota-ddi-hal` took 48 s.
  No baseline was measured before the change.
- The RNG entry under Blockers was corrected, and the libc entry gained the symbol list, as noted there.

**Not checked.**

- The classic ESP32 (`xtensa-esp32-none-elf`) is not in the hal ota-ddi checks and was not built.
- Memory, heap, stack and runtime behaviour, and the TLS handshake, were not measured.
- The `esp-hal` RNG adapter was not compile-checked when this section was first written (slice S6).
  2026-11-28: the adapter was done in slice S6 and compiles and links on the three chips, see [Link check (2026-11-28)](#link-check-2026-11-28).
  2026-11-29: the reworked adapter was rebuilt and linked with the probes, see the same section.

### Link check (2026-11-28)

Slice S6 (libc symbols and RNG) was finished on 2026-11-28; the RNG part is in the Blockers list.

**Proved.**

- `just link-tls-hal` built three probe examples, `hal_c3_tls_link`, `hal_c6_tls_link` and `hal_esp32s3_tls_link` (release builds, features `wifi` and `ota-ddi`), on macOS arm64.
- All three link.
- Each ELF holds 417 `mbedtls_*` functions and has no undefined symbol.
- The probe was `ota::ddi::tls_link_probe` (`#[doc(hidden)]`, not API).
  2026-11-29: it returned a `TlsLinkReport` with four flags, `instance`, `drew`, `entropy_lost` and `output_refused`.
  It let Mbed TLS draw 32 bytes through its own generator callback (`psa_crypto_init` and `psa_generate_random`, which reach `mbedtls_psa_external_get_random` and `mbedtls_rng` of `mbedtls-rs`) and writes one byte through an `EntropyGate`.
  It kept the calls of a client session (`Certificate::new`, `Session::new`, `connect`, `tls_verification_details`, `write`, `flush`, `read`, `close`) over an `EntropyGate` around a stream that is never connected, behind a branch that never runs.
  2026-11-29: `tls_verification_details()` was added between `connect` and `write`, so `just link-tls-hal` also linked the verify-result symbol; the `tls-link` bench passes recorded above were taken without that call.
- The acceptance probe is `ota::ddi::tls_acceptance_probe`, with `TlsAcceptanceReport` and `TlsAcceptanceOutcome`; it is `#[doc(hidden)]` and not API.
  It exists on the esp-hal tier only, with no ESP-IDF counterpart, by design.
  It skips the TLS clock gate, so X.509 verification is reached with the wall clock unset.
  It is the entry point of the S1c hardware acceptance run.
- 2026-11-29 (S1d): the esp-hal acceptance images are `hal_c3_tls_acceptance`, `hal_c6_tls_acceptance` and `hal_esp32s3_tls_acceptance`.
  - Their checks live in `examples/common/tls_acceptance.rs`, and their DDI body is the shared `examples/common/ddi_app.rs`.
  - One boot runs the probe cases, then the production path.
  - The probe covers the clock-unset, `notBefore`, `notAfter` and in-window cases.
  - The production poll covers the clock-unset and both date refusals, then a poll, a deployment and a `proceeding` feedback whose body exceeds the 2 KiB outgoing record.
  - Then the DDI runtime downloads, verifies and activates an assigned image over `https://`.
  - Each check logs `[accept] <check>: PASS|FAIL|SKIP` with the free heap, and one summary line `[accept] TLS acceptance: PASS|FAIL|INCOMPLETE` follows.
  - A failed check does not stop the boot.
  - The boot into a downloaded image, whose slot still awaits its health check (`SlotState::PendingVerify` from `ota::read_hardware_facts`), skips the checks and logs `[accept] TLS acceptance: SKIPPED`.
  - The checks are skipped because with several leaves they would outlast the 120 s health failure deadline, and the bootloader would roll the image back.
  - The images enabled the bench-only feature `ota-ddi-tls-acceptance`, which set `plan::TLS_AVAILABLE` to `true` for that build only.
  - Every other build still refused `https://` with `TlsUnavailable` at that point, and S1c removed the feature when it flipped the const on 2026-11-29.
  - The wall clock is the build-time value `DDI_WALL_CLOCK_SECS`, because this tier has no SNTP until E3a.
  - The `notBefore` case sets the gate floor plus one day, and the `notAfter` case sets that build value plus ten years.
  - The leaf cases of `just ddi-lab-ca` run in the same boot against extra `just ddi-proxy-tls` instances on other ports, named in `DDI_TLS_PROBE_LEAVES` as `<port>:<leaf>`.
  - The leaves cover the wrong CA, wrong host, `cn-only`, expired, not yet valid and the IP leaves, and the image knows each leaf's expected verdict for a DNS-name or IPv4 host.
  - With the clock unset, `x509_crt_verify_chain` (Mbed TLS 3.6, `library/x509_crt.c` line 2531) reads the clock once and returns `MBEDTLS_ERR_X509_FATAL_ERROR` (-0x3000) before computing any verify flag, so the handshake fails with that error and no verdict (`verify_result` 0xffffffff).
  - The check expects exactly that; the first run expected both date flags from the `x509.c` helpers, which this path never reaches, and was corrected after the C3 showed -0x3000.
  - Not covered: `DdiTimer` advancing on its own reading after `set_wall_clock` (no observable output), the foreign-origin link, and the heap and stack peaks, which the images only log for the S1c measurement.
  - Both images build and link with `just build-example` (418 `mbedtls_*` functions, no undefined symbol).
- 2026-11-29 (S1c run, remote bench): `c3/tls-acceptance`, `c6/tls-acceptance` and `s3/tls-acceptance` passed 2/2 steps each, with all 23 checks.
  - Lab: the CA and leaves of `just ddi-lab-ca` for the Mac's IoT-facing IPv4, the base proxy on 8443 with `valid-ip`, and six leaf proxies on 8444 to 8449 (`wrong-ca`, `wrong-host`, `expired`, `not-yet-valid`, `cn-only-ip`, `valid-dns`).
  - Every refusal carried the expected verify flag: `not_trusted` for the wrong CA, `name_mismatch` for the wrong host and for `valid-dns` against an IPv4 host, `expired`, and `not_yet_valid`.
  - The CN-only certificate naming the IPv4 host (`cn-only-ip`) was accepted, as Server address decided.
  - The date cases were refused with `not_yet_valid` (clock at the floor plus one day) and `expired` (build clock plus ten years), on the probe and on the production poll.
  - A `proceeding` feedback of 2,508 B (over the 2 KiB outgoing record) answered 200 on all three chips.
  - The DDI runtime downloaded 1.1.0 over `https://`, verified and activated it, the new image skipped the checks, was marked valid and delivered its verdict, on all three chips.
  - The lab proxy negotiated TLS 1.3.
  - ESP32-C3 (104 KiB heap): a poll that a nudge started during the TLS download failed with `MBEDTLS_ERR_SSL_ALLOC_FAILED` (-0x7F00) at 23.8 KB free, backed off, and succeeded after the download; two TLS sessions at once do not fit, which is the open serialisation question of S4.
  - ESP32-C6 (64 KiB reclaimed plus 68 KiB heap): the poll during the download got its own TLS session, with 50 KB free.
  - ESP32-S3 (104 KiB heap, like the C3): the poll that a nudge started during the TLS download did get its session allocated, and the free heap fell to 1,760 B.
  - Its handshake then stalled into a connect timeout, and the MQTT session dropped in the same moment and reconnected 10 s later.
  - The update still completed, but one TLS session on top of another starves the rest of the heap on the S3, which makes serialising the sessions (S4) more pressing than the C3's clean allocation failure suggested.
  - 2026-11-29 (S4): the serialisation of the TLS sessions fixes the second-session failure above, and the rerun passed on C3, C6 and S3: three polls (two of them MQTT nudges) deferred during a 50 s download at 24 KB/s, no allocation failure, MQTT connected, about 24 KB heap free on the C3 and S3.
  - The S3 image needed one new chip entry in `scripts/ddi-bundle.sh` and `scripts/ddi-lab.sh` (hal `esp32s3`, chip id 9) and no code change; it built for `xtensa-esp32s3-none-elf` without a compiler problem.
  - Free heap after the checks with no session open: about 46 KB on the C3, 72 KB on the C6, and 46 KB on the S3.
  - `plan::TLS_AVAILABLE` was not flipped yet at this run, and it was flipped to `true` on 2026-11-29 after it.
  - The ESP32-S3 re-ran `s3/tls-link` at the same tree and passed 2/2.
- Before the flip on 2026-11-29, no TLS session was opened and `plan::TLS_AVAILABLE` was `false`.
- 2026-12-01 (T28): the probe function, the three examples, their lints in `just clippy-ota-ddi-hal` and `just link-tls-hal` were removed after the hardware acceptance of the TLS session (S1c); `just build-example` of a `hal_*_ddi_tls` image is the link check now.
- No libc shim was written, because with `esp-radio` in the image nothing is missing.

<details><summary>Where each symbol resolves</summary>

Read from the three ELFs with `llvm-nm`:

- `calloc`, `free`: `esp-alloc` 0.11.0, its `compat` feature (a default feature; the workspace keeps the defaults).
- `snprintf`, `vsnprintf`: `libprintf.a`, shipped by the Wi-Fi blob crate `esp-wifi-sys-<chip>` 0.3.0 that `esp-radio` links.
  The same archive defines `printf`.
- `puts`, `putchar`: linker `PROVIDE` aliases of `esp-radio` (`ld/<chip>_provides.x`) to `__esp_radio_puts` and `__esp_radio_putchar`.
  `putchar` is not in the ESP32-S3 image.
- `strchr`, `strcmp`, `strncmp`, `strncpy`, `strstr`, `memcmp`, `memcpy`, `memmove`, `memset`, `__udivdi3` (and `memchr` on the ESP32-C3): ROM addresses from the linker scripts of `esp-rom-sys` 0.1.5.
- `strlen`: the weak definition in Rust's `compiler_builtins`.
- `printf` and `rand`: not referenced by the linked code, so not in any of the three images.
- `mbedtls_ms_time`, `mbedtls_sec_time`, `mbedtls_platform_gmtime_r`: the Rust hooks of `mbedtls-rs-sys`.
  `mbedtls_psa_external_get_random` and `mbedtls_platform_zeroize`: `mbedtls-rs`.
  This confirms the "expected, unverified" entries of the Blockers list, and `__udivdi3`.

</details>

**Why no shim is added on top.**

- A strong definition of `snprintf`, `vsnprintf`, `puts` or `putchar` in this crate would replace the one the Wi-Fi blobs of `esp-radio` call, because an archive member and a `PROVIDE` alias both yield to it.
- A second `calloc` or `free` collides with `esp-alloc`.

**Consequence.**

- TLS under `ota-ddi` needs the `wifi` feature in the same image.
- A firmware that enables `ota-ddi` without `wifi` (no `esp-radio`) has no `snprintf`, `vsnprintf` or `puts`, and has `calloc` and `free` only if it uses `esp-alloc` with `compat`.
- Such a firmware has no radio as entropy source, and it must bring its own C library.
- That configuration was not built or linked.

**Image size.**

- `llvm-size`, `text`, 2026-11-29 rebuild: ESP32-C3 962 900 B, ESP32-C6 1 008 818 B, ESP32-S3 592 921 B.
  2026-11-28: ESP32-C3 962 452 B, ESP32-C6 1 008 574 B, ESP32-S3 593 233 B.
- No baseline without Mbed TLS was measured, and the probe is not the DDI example.
- The ESP32-S3 link prints the linker warning "has a LOAD segment with RWX permissions".
  The existing `hal_esp32s3_connect_async` example prints the same warning, so it does not come from Mbed TLS.

**Run on hardware (2026-11-29).**

- The bench checks `c3/tls-link`, `c6/tls-link` and `s3/tls-link` (`bench/<board>/tls-link.toml`, removed 2026-12-01 in T28) ran the probe examples `hal_c3_tls_link`, `hal_c6_tls_link` and `hal_esp32s3_tls_link`.
- The checks need no network and no build variables.
- `just pi-submit c3 hal_c3_tls_link --wait` passed on the remote bench on an ESP32-C3 SuperMini, 2 of 2 steps, built from commit `146a593` plus the uncommitted 2026-11-29 rework.
- With the radio on, the device logged `instance: true, drew: true, entropy_lost: false, output_refused: false`.
- After the Wi-Fi controller was dropped, it logged `instance: false, drew: true, entropy_lost: true, output_refused: true`, and the verdict was PASS.
- There was no panic at the drop and no reboot in the following 15 s.
- On the ESP32-C3, ESP32-C6 and ESP32-S3 this is now observed, not only read from the sources: `esp-radio` raises and lowers esp-hal's entropy source counter, Mbed TLS reaches `RadioTrng` through its own generator callback, a draw without the radio sets the latch, and `EntropyGate` then refuses I/O.
- The first submission of the ESP32-C6 and ESP32-S3 checks found no board, because the remote bench held only the ESP32-C3 that day.
- 2026-11-29, later the same day, with an ESP32-C6 and an ESP32-S3 added to the bench: `just pi-submit c6 hal_c6_tls_link --wait` passed, 2 of 2 steps, and `just pi-submit s3 hal_esp32s3_tls_link --wait` passed, 2 of 2 steps.
- Both logged the same flags as the ESP32-C3: with the radio on `instance: true, drew: true, entropy_lost: false, output_refused: false`; after the Wi-Fi controller drop `instance: false, drew: true, entropy_lost: true, output_refused: true`; verdict PASS, with no panic at the drop and no reboot in the following 15 s.
- So the `c3/tls-link`, `c6/tls-link` and `s3/tls-link` checks have each passed once on the remote bench.

**Not checked.**

- A controller dropped while a draw is running, because the check is sequential.
- A real TLS session.
- The dual-core case; the ESP32-S3 pass runs on one core and does not cover it.
- The classic ESP32 is still not built.
- Memory, heap, stack and the handshake are still not measured.

### Blockers

These are open unless marked closed, and each needs the ESP toolchain, the session code or hardware.

- **Build prerequisites (closed 2026-11-28).** `hook-wall-clock` and the removal of `tls-debug` differ from the prebuilt configuration, so `mbedtls-rs-sys` compiles Mbed TLS from source on every bare-metal target with a clang that has that target's back end (Espressif's esp-clang, found through `CLANG_PATH` or on `PATH`), `cmake` (3.19 or newer) and `make` (ninja is optional).
  `just setup clang` installs esp-clang, `just setup` and `just doctor` check the tools, and the check, clippy, `build-example` and `flash` recipes set `CLANG_PATH` for `ota-ddi` builds; the CI `clippy-hal` job installs the same esp-clang with `scripts/esp-clang.sh`, and it passed locally with `just act clippy-hal` (Linux aarch64 container, Mbed TLS built for C6, C3 and S3); its run on GitHub has not been seen yet.
- **libc symbols (closed 2026-11-28).** No libc shim was needed while `esp-radio` is in the image; each symbol resolves as listed in [Link check (2026-11-28)](#link-check-2026-11-28).
  The TLS stack under `ota-ddi` needs the `wifi` feature in the same image.

<details><summary>Symbol list before the link check (the record)</summary>

- `mbedtls-rs-sys` expects C library functions at link time and does not provide them; which of them `esp-radio` already exports, and which a shim must add, shows only at the first link.
  The built C3 archives leave these symbols undefined (the list for S6):
  - From the C library: `calloc`, `free`, `printf`, `putchar`, `puts`, `snprintf`, `strchr`, `strcmp`, `strlen`, `strncmp`, `strstr`, `memchr`, `memcmp`, `memcpy`, `memmove` and `memset`.
  - From compiler builtins (expected, unverified): `__udivdi3`.
  - From the Rust side of `mbedtls-rs-sys` (expected, unverified until the first real link): `mbedtls_ms_time`, `mbedtls_platform_gmtime_r`, `mbedtls_sec_time` and `mbedtls_psa_external_get_random`.
  Nothing links them yet, because no Mbed TLS object is referenced until the session exists, so no symbol is missing today.

</details>

- **Heap.** Mbed TLS allocates two 16 KiB record buffers per session by default, plus the handshake state, against about 17 KB free on the C3.
  The plan is `ssl-out-content-len-2048` (requests are at most 4 KiB and are fragmented), the full 16 KiB inbound buffer unless the fleet servers honour a smaller maximum fragment length, and a larger example heap; the numbers are slice S4.
- **Two sessions.** The request socket and the download socket can be open at once, so the worst case is two TLS sessions; serialising them, or measuring both, is part of S4.
  2026-11-28: with the `mqtts://` nudge in 0.9.0 the MQTT session is a third TLS session, and S4 covers it too.
  2026-12-01: the ESP-IDF tier now serialises its DDI TLS sessions as well; a C3 run with `mqtts://` up had failed a poll's handshake with `mbedtls_ssl_handshake returned -0x2700` while a download held a second session, which the IDF log cannot separate from heap starvation.
- **Heap for `mqtts://` (S3b, closed for the decision 2026-12-01; S4 measured it on 2026-12-01).** The MQTT session is the third TLS session, and the figures below come from the bench runs of 2026-11-28 and 2026-11-29 and from the S3b planning estimate, not from an S3b measurement.
  - 2026-12-01: the heap policy of 2026-11-30 (concurrent sessions, `MqttConfig::with_tls_heap_reserve`, firmware-sized heaps, 136 KiB release heaps) passed on hardware, with the free heap after an update with `mqtts://` up at 56,748 B on C3, 54,552 B on C6 and 56,688 B on S3, and the lowest esp-hal download status line at 26,560 B on C6 and 30,344 B on S3 (a 30 s sample, not the minimum).
  - 2026-12-01: S4 keeps only the measurement (the minimum free heap, the handshake peak and the main-task stack high-water mark), and the sub-bullets below stay as the record of the runs and the planning estimate.
  - 2026-12-01: the measurement images `hal_*_ddi_tls_measure` and their checks are in place, with the runbook [`bench/runbook/ddi-tls-measure.md`](../../bench/runbook/ddi-tls-measure.md), and the esp-hal tier now logs the TLS handshake durations on its success lines; the runs of 2026-12-01 are in the bullets below.
  - One session takes about 22 to 24 KB (16 KiB inbound and 2 KiB outbound record, state, the parsed anchor), and the handshake takes about 6 KiB more for a moment.
  - Idle, the C3 and S3 (104 KiB heap) keep about 46 KB free and the C6 (64 KiB reclaimed plus 68 KiB) about 72 KB.
    Two sessions failed on the C3 at 23.8 KB free, and on the S3 they left 1,760 B free and dropped the MQTT session.
    The C6 kept 50 KB free with two sessions, which the estimate of about 28 KB does not explain.
  - A 104 KiB C3 with `mqtts://` up is predicted, not measured, to fail every DDI request with `-0x7F00`.
    The S3b planning estimate for an image that combines both is about 136 KiB on the C3 and S3 (72 + 2 × 32 KiB), with the MQTT admission reserve of 36 KiB.
  - The options for the heap policy are (a) concurrent sessions on a heap sized for two, which S3b implements, (b) an exclusive session slot where DDI pre-empts MQTT, which is a documented ADR 022 gap with extra handshakes, (c) `mqtts://` with DDI on the C6 only, which conflicts with the goal of running on C3 and C6, and (d) MQTT holds the slot and DDI defers, which blocks OTA while MQTT is connected.
  - S4 measured per chip, on 2026-12-01, the idle free heap, the free heap with `mqtts://` up, the free heap with a DDI download on top, the handshake peak, and the main-task stack high-water mark during a handshake.
    It also measured the C3 handshake duration against the 5 s `connection_timeout`.
  - 2026-12-01 (C3 esp-hal, first run): `c3/ddi-tls-measure-hal` passed 9/9 with the 136 KiB heap: free heap with `mqtts://` up 56,856 B, heap minimum 19,684 B at the handshakes before the download (27,148 to 30,556 B sampled during it), main stack 116,116 B minimum free of 137,336 B, and the MQTT TLS handshake 1,104 ms against the 5 s `connection_timeout`.
  - 2026-12-01 (C3 ESP-IDF, second run, before the one-session fix): `c3/ddi-tls-measure-idf` passed 7/7 with heap minimum 34,332 B during the download, download thread stack 6,880 B free of 16 KiB, and MQTT connected 1.5 s after connect.
  - 2026-12-01 (ESP-IDF, after the one-session fix and the slot growth): heap minimum during the download C3 32,160 B and C6 137,360 B, download thread stack 6,752 B (C3) and 6,624 B (C6) free of 16 KiB.
  - 2026-12-01 result, esp-hal minimum free heap during an update with `mqtts://` up: 16,904 B (C6) to 19,860 B (S3) of the 139,264 B heap, C3 19,684 B; the full figures are in the [runbook Results](../../bench/runbook/ddi-tls-measure.md#results).
  - 2026-12-01 result, esp-hal MQTT TLS handshake: C3 1,104 ms, C6 1,878 ms, S3 2,478 ms.
  - 2026-12-01 result, esp-hal main stack minimum free: C3 116,116 B of 137,336 B, C6 217,116 B of 238,352 B, S3 131,432 B of 153,096 B.
  - The S3 part of the decision needs a survey of shrinkable static RAM and PSRAM on the S3 boards, because the C3 and C6 have no PSRAM.
- **RNG (closed 2026-11-28, design reworked 2026-11-29).** `Tls::new` takes a `rand_core` 0.10 `CryptoRng`; the adapter over the esp-hal TRNG (valid while the radio runs) was not written at the time of this entry.
  Corrected 2026-11-28, from reading the sources and not compile-checked (S6): esp-hal 1.2.2 `Trng` implements `rand_core` 0.10 `TryRng<Error = Infallible>` and `TryCryptoRng` (behind esp-hal's `unstable` feature), and `rand_core` 0.10.1 implements `CryptoRng` for every such type, so no adapter type should be needed.
  `mbedtls-rs` does not re-export `rand_core`, so naming the trait needs a direct `rand_core` 0.10 dependency in S6.
  2026-11-28, closing the entry: the correction above was wrong in its conclusion.
  An adapter type is needed, for a lifetime reason, not a trait reason.
  - `Tls::new` takes `&'static mut (dyn CryptoRng + Send)`.
    A `Trng` kept in a `static` keeps esp-hal's TRNG user count above zero for the whole run.
    When the last Wi-Fi controller is dropped, `esp-radio` 1.0.0-beta.1 calls `TrngSource::decrease_entropy_source_counter`, and esp-hal 1.2.2 asserts that no `Trng` is alive then, so the firmware would panic with "TRNG cannot be disabled while it's in use" (read from the sources of both crates).
  - 2026-11-28 first version, withdrawn 2026-11-29: each request took `Trng::try_new()` inside one critical section, and a request with the radio off got ordinary `Rng` bytes as a success.
  - 2026-11-29, after review, three findings on that version, all confirmed against the pinned sources:
    - The critical section did not close the race: `esp-radio` 1.0.0-beta.1 runs its Wi-Fi teardown under its own semaphore (`wifi::state::locked`), not a critical section, so on a second core the entropy-source decrement could run while a draw still held a `Trng` and trip esp-hal's assertion.
    - The fallback handed ordinary `Rng` bytes to Mbed TLS as a success: `mbedtls_rng` in `mbedtls-rs` 0.4.0 returns 0 for whatever the generator wrote, and a check before `connect()` plus closing the session afterwards would have let `connect()` send handshake bytes first.
    - A hardware PASS of the 2026-11-28 probe would have covered only the adapter and a sequential teardown: the probe called the generator directly, not through Mbed TLS, and after the teardown it returned before the generator was called, so the Mbed TLS callback and the latch were untested.
  - Current design, 2026-11-29:
    - `RadioTrng` never holds a `Trng`, not even during a request.
      It reads the hardware generator through esp-hal's `Rng` (the same register a `Trng` reads) and checks `TrngSource::is_enabled()` before and after the read.
      If either check is false, it sets the latch `tls::entropy_lost()` before the bytes are handed back.
      There is no critical section, and nothing esp-hal can assert on, on any core.
      Limit, not measured: a radio that stops and starts again inside one read is not seen.
    - `EntropyGate<T>` is a stream wrapper (`embedded-io-async` `Read + Write`) that every TLS session runs over.
      Once the latch is set it refuses every read, write and flush with `GateError::EntropyLost`, without touching the inner stream.
      Mbed TLS draws random bytes before it writes what it made from them, and the latch is set inside the draw, so output made from such bytes does not reach the socket.
    - `tls::reference()` is unchanged: it creates the one `Tls` on the first call, keeps it for the run, and hands out `TlsReference<'static>`.
      It refuses with `NoEntropy` while `TrngSource::is_enabled()` is false or after the latch, and with `InstanceTaken` when the app created a `Tls` of its own.
    - The latch is never cleared; it stays set until the reset.
    - Obligation for the session code (S1b, replacing the 2026-11-28 one): take the `TlsReference` from `tls::reference()` before every connect, and run every session over `EntropyGate` around the socket.
      The same holds for the later `mqtts://` session.
      - Acceptance checks of the S1c hardware run, run before `plan::TLS_AVAILABLE` flipped on 2026-11-29, on the wall clock hook (`WallClockHook` and `TimerHook`, named `DdiWallClock` and `DdiTimer` until S3b, installed by `tls::reference()` on 2026-11-29, S9; host tests cover only the calendar mapping).
      - The same certificate chain is accepted with `set_wall_clock` set inside its validity window.
      - The same chain is refused with the clock unset, in two separate cases, because an unset clock on the normal DDI path exercises only the TLS clock gate (`DdiTransportError::ClockNotSet`).
        The first case is that normal path; the second reaches X.509 verification while `WallClockHook` returns `None`, and shows that Mbed TLS itself fails closed.
      - The same chain is refused with the clock before its `notBefore` and, separately, after its `notAfter`.
        The `notBefore` case uses a clock value at or above `WALL_CLOCK_FLOOR_SECS` and before the certificate's validity window, so the handshake passes the clock gate and reaches the date check.
      - Changing the anchor with `set_wall_clock` leaves `TimerHook` advancing on its own monotonic reading.
      - The field copy from the calendar time into the C `tm` (the Rust side of `mbedtls_platform_gmtime_r`) is checked on the bench, because no host test reaches it.
      - S1c, the hardware acceptance of the production path, not only of the handshake.
        The acceptance probe (`tls_acceptance_probe`) runs the handshake only, so S1c also runs the production path on the ESP32-C3 and the ESP32-C6.
        That covers a JSON exchange, a request body larger than the 2 KiB outgoing TLS record (`ssl-out-content-len-2048`), and an artifact download through verification and activation.
        Peak heap and task stack are measured on the ESP32-C3 under the supported request and download concurrency, the worst case of two TLS sessions (see Blockers).
        The refusal cases are the wrong CA and the wrong host name of the feature doc HTTPS acceptance list, the date refusals above on this path too, and the name-matching policy of Server address.
        A SAN certificate that does not name the host is refused.
        A CN-only certificate that names the host is accepted, as decided.
    - Open for the maintainer, 2026-11-29: the reviewer's remedy for finding 1 was to keep the entropy source alive for the lifetime of any operation that can request random bytes, and it was not done.
      `esp-radio` exposes no way for this library to pin the radio, and the app owns the Wi-Fi controller.
      The loss is detected and kept off the socket instead.
      2026-11-29, examined from the sources and vendor documentation, nothing was run:
      - Holding an own `TrngSource` (the `RNG` and `ADC1` peripherals) while Wi-Fi runs would keep esp-hal's entropy source counter above zero when the Wi-Fi controller is dropped, so esp-hal's assertion could not fire and even a `static` `Trng` would be allowed.
      The fallback, the latch and `EntropyGate` would then not be needed for correctness.
      - It is not safe to rely on: esp-hal 1.2.2 `TrngSource::new` runs `ensure_randomness`, which on the ESP32-C3 is the register sequence of ESP-IDF's `bootloader_random_enable`, with the same SAR ADC pattern table and timer values as `bootloader_random_esp32c3.c`.
      - The ESP-IDF documentation ("Random Number Generation", v5.3.3) says `bootloader_random_disable()` must be called "before RF subsystem features, ADC, or I2S (ESP32 only) are initialized", and warns that `bootloader_random_enable()` "is not safe to use if any other subsystem is accessing the RF subsystem or the ADC at the same time".
      - esp-hal's own documentation of `TrngSource` states no such limit, and its counter is built to count the radio and the ADC source together; neither esp-hal 1.2.2 nor `esp-radio` 1.0.0-beta.1 contains a check or a note about running both at once.
      - So keeping the SAR ADC source on while Wi-Fi runs is outside what the chip vendor documents as supported, and a bench run that works would not show that the radio is unaffected.
      - Further costs: the app must hand its `RNG` and `ADC1` peripherals to the DDI runtime on this tier only (an ADR 022 parity gap), and `ADC1` is then unavailable to the app.
      - Rejected: `TrngSource::increase_entropy_source_counter`, an `unsafe` function meant for code that has enabled a real source, would silence the assertion without a real source, but it would make `Trng::try_new` succeed without entropy and hide the loss from `TrngSource::is_enabled()`.
      - Recommendation (not a decision): stay with detect-and-gate (`RadioTrng` without a `Trng`, the latch, `EntropyGate`), and revisit if esp-hal documents the ADC source as safe next to the radio or `esp-radio` offers a way to hold the radio.
      - Decided 2026-11-29 by the maintainer: detect-and-gate stays, and no own `TrngSource` is held next to the radio.
      - Consequence: a Wi-Fi controller dropped during an active TLS session ends TLS until the reset, while a disconnect or suspend keeps the controller and does not trip the latch.
    - 2026-11-29: the current design ran on the ESP32-C3, ESP32-C6 and ESP32-S3 probes, once with the radio on and once after the Wi-Fi controller was dropped, see [Link check (2026-11-28)](#link-check-2026-11-28).
  - `rand_core` 0.10 is now a direct optional dependency of `rustyfarian-esp-hal-network` under `ota-ddi` (it resolves to the 0.10.1 already in the lockfile).
  - Whether esp-hal's own `Trng` satisfies `CryptoRng` was not compile-checked and no longer matters.
- **Generic I/O (code done 2026-11-29, bench run open).** `send_and_read_head`, the response body loop and `EspHalOtaManager::fetch_ddi` take a concrete `TcpSocket` and must become generic over `embedded-io-async` `Read + Write` so a `Session<TcpSocket>` fits; the plain-HTTP path must stay byte-identical, and that is verified on the bench.
  - `send_and_read_head` and the new `read_body` in `ota/http.rs` (`async_client`) are generic over `embedded-io-async` `Read + Write` (`read_body` over `Read`).
  - The body loop moved there from `ota/ddi/transport.rs`.
  - The request path keeps the TCP connect, close and abort on the `TcpSocket` in `transport.rs`.
  - Everything after the connect runs in the generic `DdiTransport::converse`.
  - `EspHalOtaManager::fetch_ddi` and the download loop under it are generic over a crate-private trait `DdiConnection` (`Read + Write` plus `connect` and `abort`).
  - The reason is that the connect happens inside the `DownloadMachine` loop.
  - `TcpSocket` implements `DdiConnection`.
  - The TLS session implements it in S1b.
  - The response head is now read one byte per read.
  - `TcpSocket::read_with` left the bytes after the head in the socket, and it has no `embedded-io-async` counterpart.
  - A generic stream cannot hand bytes back.
  - 2026-11-29, after review: the request bytes and their order are unchanged.
  - `send_and_read_head` now calls `flush()` once after the last request part and before it reads the head, for JSON requests and the artifact `GET` alike; a failed flush is `HeadError::Io`.
  - Reason, read from the `mbedtls-rs` 0.4.0 sources: when the stream takes only part of a record, the session's send callback keeps one byte back (`write_byte`) and reports it as sent, and that byte leaves only with the next write or with `flush()`; `embedded-io-async` `Write` allows this.
  - Without the flush a TLS request could wait for an answer to a request the server has not received in full; the request socket's transmit buffer is 1 KiB, so a record sent in pieces is expected.
  - Effect on plain HTTP: `TcpSocket::flush` waits until the server acknowledged the request, inside the same timeout as before; the bytes on the wire are unchanged, the timing of the first read is not, and the open bench run covers it.
  - The end of the stream inside the head is still `HeadError::Io`.
  - Host tests with a scripted stream cover both functions (`ota/http/async_client/tests.rs`, 24 tests), one of them with a stream that keeps writes back until the flush.
  - `just verify` and `just clippy-hal` pass.
  - The plain-HTTP bench run (`c3/ddi`, `c6/ddi`) that shows the path is unchanged on hardware is still open.
  - Nothing was flashed for this change.
  - Open for the bench, not measured: the head is read one byte per read, so a valid head near the 8 KiB cap (`HEAD_CAP`) costs about 8000 read calls; the C3 run should include a response head near the cap whose first body bytes arrive in the same packet, on plain HTTP and again over TLS in S1b.
  - The lab proxy (`scripts/ddi-lab-proxy.py`) has no option to pad a response head yet.
- **Server address (decided 2026-11-29, after review).** Until 2026-11-29 the rule read: "A TLS host must be a DNS name with a matching SAN; whether an IPv4 literal with an `iPAddress` SAN is accepted is checked on the bench."
  2026-11-29, after review: the maintainer revised the rule instead of adding code.
  The esp-hal tier keeps the name matching of Mbed TLS itself, which is the matching the ESP-IDF tier gets from its Mbed TLS.
  This library adds no SAN rule of its own.
  - The pinned Mbed TLS (`mbedtls-rs-sys` 0.4.0, `mbedtls/library/x509_crt.c`, `x509_crt_verify_name` and `x509_crt_check_san`) checks the name of the end-entity certificate only.
  - A certificate with a SAN extension is matched against its SANs only.
    `dNSName` entries are tried first, then `iPAddress` entries when the host parses as an IP address, then `uniformResourceIdentifier` entries by exact string.
  - A certificate without a SAN extension is matched against its subject Common Name.
  - An IPv4 literal is passed on like any other host, and an IPv6 literal is refused before the connect (`ServerNameError::Ipv6Literal`).
  - The reason is that the only trust anchor is the compiled-in fleet CA, so only that CA can issue a CN-only certificate or a `dNSName` that spells an address.
  - A SAN certificate that does not name the host is refused, and a CN-only certificate that names the host is accepted, as decided.
  - The behaviour is locked by the S1c acceptance checks in Decision item 10, not by code.
- **TLS session code (S1b, changed after review 2026-11-29).** `https://` is served since the flip of `plan::TLS_AVAILABLE` on 2026-11-29.
  2026-11-29, after review: two changes to `ota/ddi/session.rs` and `ota/ddi/transport.rs`; the S1c bench run on 2026-11-29 is the first hardware run of the session.
  - `TlsConnection::connect` passes the TLS clock gate again right before the TCP connect and, after a second review on 2026-11-29, once more between the TCP connect and the handshake.
    Since that review the wall clock hook yields no date for a reading below the floor either (`juggler::ota::ddi::certificate_time`), so a clock replaced during the handshake fails the certificate check, and that failure is reported as the clock refusal.
    The transport checks the gate before waits (the socket buffers, the name lookup), during which the app can replace the clock.
    A refusal is reported as `ClockNotSet` on both paths: `DdiTransportError::ClockNotSet` for a request and `OtaError::ClockNotSet` for a download.
    Only the acceptance probe switches the gate off, through `without_clock_gate`.
  - After a finished artifact download the transport closes the TCP socket and waits a bounded time for the close to leave, on TLS after the close-notify and on plain HTTP alike.
    Dropping an `embassy-net` socket removes it without sending a FIN.
- **`mqtts://` nudge.** `minimq` owns the MQTT socket, and a TLS session under it is a separate piece of work.
  2026-11-28: the nudge with the compiled-in CA ships in 0.9.0 on both tiers, and on esp-hal it is a TLS session under `minimq`'s socket that comes after the esp-hal HTTPS session exists.
  - 2026-11-29, decided by the maintainer (ESP-IDF implemented, esp-hal stub, see the S3 bullet below): the CA reaches MQTT through `MqttBuilder::with_trust_anchor(TrustAnchor)` on both tiers, and `TrustAnchor`, `TrustAnchorError` and `ServerName` move to the ungated `juggler::tls` module, re-exported from `juggler::ota::ddi`.
  - 2026-11-29 (S3): the move to `juggler::tls` and the ESP-IDF `with_trust_anchor` are implemented, and the clock floor moved too, since the MQTT gate needs it without `ota-ddi`.
  - 2026-11-29 (S3): the esp-hal `mqtt-tls` is a stub that refuses with `MqttError::TlsUnavailable` and stays `["mqtt"]` until S3b adds the shared TLS feature.
  - 2026-11-29: with an anchor set the client connects `mqtts://` only, never falls back to `mqtt://`, passes the TLS clock gate before every connect, and the caller sets the port.
  - 2026-11-29: a new `mqtt-tls` feature enables `mqtt` plus the shared TLS feature on esp-hal (which `ota-ddi` enables too), and `mqtt-tls = ["mqtt"]` on ESP-IDF, so a consumer's `Cargo.toml` is the same on both tiers.
  - 2026-11-29: the one shared `Tls` reference (`tls::reference()`, `RadioTrng`, `EntropyGate`) moves from `ota/ddi/` to the crate level, and plain `mqtt` users need no esp-clang.
  - 2026-11-29: reason, one CA serves DDI and the broker, and a device without OTA must be able to use `mqtts://`; gating on `ota-ddi`, a separate MQTT CA type and `mqtt` always pulling `mbedtls-rs` were rejected.
  - 2026-11-30 (S3b): esp-hal `mqtts://` is implemented in the library and has not run on hardware.
    `mqtt-tls` now enables the shared `tls` feature, the refusal stub is gone, and `MqttBuilder::with_trust_anchor` opens one `mqtts://` session per connection under `minimq`, verified against the one CA.
  - Each connection creates its session after the TCP connect, inside `serve()`, and drops it before `close()` aborts the socket.
  - The handshake is one explicit `connect` with its own `connection_timeout` window (5 s by default, like the DNS lookup, the TCP connect and the MQTT CONNECT, not a total), and no MQTT byte is written before it succeeds.
  - Write safety has two layers in `MqttTlsStream` (`crates/rustyfarian-esp-hal-network/src/mqtt/tls.rs`).
    A write first waits, without handing over a byte, until the TCP send buffer holds a whole record, then hands Mbed TLS at most that record's plaintext (`record_chunk`, 2048 B maximum, 256 B overhead).
    A write cancelled while Mbed TLS holds its bytes sets the write-in-flight latch (`IoGate`), which ends the session instead of sending the bytes again.
  - Each attempt checks `esp_alloc::HEAP.free()` against `MqttConfig::tls_heap_reserve` before the TCP connect and again right before the session allocates, with `DEFAULT_MQTT_TLS_HEAP_RESERVE` (36 KiB) on esp-hal.
    A refusal is logged at most once per minute and retried at the paced interval; the check reads the free heap and reserves nothing, so an allocation after it (the handshake, a DDI session) can still fail and end the attempt.
  - The ESP-IDF runner honours the same field before each `mqtts://` attempt, with a default of 0 (no check), because esp-mqtt allocates its own TLS session, and it logs one WARN per boot.
  - Plain `mqtt://` never checks the heap, and the DDI transport gets no heap guard, so the S4b-accepted DDI behaviour is unchanged.
  - Concurrent sessions follow the ESP-IDF tier: an `mqtts://` session and a DDI `https://` session can run at once, and the firmware sizes its heap (`esp_alloc::heap_allocator!`) for both, since the library does not size it.
  - Pre-emption, where the DDI transport takes the one session slot and the MQTT session disconnects with `minimq`'s `disconnect()`, is the documented fallback; it is not implemented.

## Rationale

The requirement is fail-closed verification, so a stack that cannot check `basicConstraints` is not a smaller version of the right answer: it accepts a certificate chain the fleet never issued for that purpose.
Narrowing `embedded-tls` with a single-certificate rule would work for today's fleet CA, but the rule would live in this library, would differ from the ESP-IDF tier, and would break silently on the day the fleet adds an intermediate CA.

One X.509 implementation on both tiers matters more than a pure-Rust dependency tree.
The acceptance list of the feature doc (wrong CA, wrong host name, expired certificate) is then one behaviour to test, and the bench steps of the two tiers stay comparable.

The cost is a C toolchain in the bare-metal build and a heap budget the C3 example does not have today.
Both are engineering work with a known shape; a verification gap is not.

Shipping the transport with `TlsUnavailable` until that work was done kept the tier honest: a release image for esp-hal could not be built before the TLS session, and it said so at `DdiTransport::new`.

## Consequences

### Positive

- Both tiers verify with Mbed TLS, against the same single trust anchor type.
- Everything except the TLS session itself is already shared and host-tested, so the remaining work is I/O.
- A build of the esp-hal tier cannot talk plain HTTP by accident: `https://` fails closed, and `http://` needs the lab feature.

### Negative

- The esp-hal tier has no production transport until the blockers are closed; this is an ADR 022 parity gap, recorded in the feature doc.
  2026-11-28: 0.9.0 is to ship the esp-hal TLS session rather than carry this gap as a documented tier gap, so the gap is planned to close in 0.9.0 and stays open until it lands.
- The bare-metal build with `ota-ddi` needs a clang with the target's back end, CMake 3.19 or newer and `make` (ninja is optional); one esp-clang serves all three chips, so the S3 needs no separate compiler.
- The C3 example heap must grow, and the stack of the task that runs the handshake must be measured.
- `mbedtls-rs` is young (0.1.0 in June 2026, 0.3.0 in September 2026) and is pinned exactly.
- 2026-11-28: `mbedtls-rs` 0.4.0 (published 2026-11-27) is pinned instead of 0.3.0, see [Compile check (2026-11-28)](#compile-check-2026-11-28).
- The build was compiled on 2026-11-28 (see [Compile check (2026-11-28)](#compile-check-2026-11-28)).
- Mbed TLS links into a probe image on the three chips since 2026-11-28 (see [Link check (2026-11-28)](#link-check-2026-11-28)), while memory, heap, stack, runtime and TLS behaviour are still unmeasured.
- TLS under `ota-ddi` needs `wifi` in the image, because the C library functions and the entropy source come with `esp-radio`.

### Neutral

- `ota::ddi::set_wall_clock` exists on the esp-hal tier only; the ESP-IDF tier reads the system clock that the app's SNTP sets.
- The choice does not touch the plain-HTTP lab path.

## References

- [ADR 027 — DDI Transport Scope](027-ddi-transport-scope.md)
- [ADR 022 — Tier Parity, One Async API](022-tier-parity-one-async-api.md)
- [ADR 023 — Shared Tier Logic Follows a Three-Rung Ladder](023-shared-logic-ladder.md)
- [Feature: DDI OTA client v1](../features/ddi-client-v1.md)
- `crates/juggler/src/ota/ddi/tls.rs` (the shared TLS policy)
- `crates/rustyfarian-esp-hal-network/src/tls/instance.rs` (the Mbed TLS instance and its generator; moved from `ota/ddi/tls.rs` in S3b)
- `crates/rustyfarian-esp-hal-network/src/mqtt/tls.rs` (the `mqtts://` stream and its write rules, S3b)
- `crates/rustyfarian-esp-hal-network/src/ota/ddi/plan.rs` (`TLS_AVAILABLE`, `accept_with`, `connect_gate`)
- `crates/rustyfarian-esp-hal-network/src/tls/clock.rs` (`set_wall_clock`)
- `embedded-tls` 0.19.0 `src/pki.rs` and `src/config.rs`; `mbedtls-rs` 0.3.0 `src/session.rs`; `mbedtls-rs-sys` 0.3.1 `README.md` and `build.rs`; `rustls` 0.23.46 `src/lib.rs`

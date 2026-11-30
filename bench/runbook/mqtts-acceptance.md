# Bench Runbook - MQTT-S Acceptance

The `mqtts://` hardware acceptance of both tiers on the remote bench: `bench/{c3,c6,s3}/mqtts-acceptance.toml` and `mqtts-refusal.toml`, twelve submissions in all.
Each check's header is the source of truth for its steps; this page is the order to run them in.

## Pre-requisites

- The lab CA exists in `tmp/ddi-lab-ca` (`just ddi-lab-ca <dns-name> <ipv4>`); its `valid-ip` leaf names the IPv4 the boards reach this machine on.
- The broker runs with its TLS listeners: plain `1883`, `8448` (`valid-ip`, accepted) and `8449` (`wrong-ca`, refused).
- No DDI lab proxy listens on `8448` or `8449` during the run.
- The remote bench answers: `just pi-submit` reads its URL, token and CA from the secrets file.

```bash
LOCAL_MQTT_TLS=1 just mosquitto up
```

`MQTT_HOST` is read from the `valid-ip` leaf, so it always matches the certificate the boards verify; this line works with the macOS LibreSSL `openssl` and with Homebrew's OpenSSL:

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
echo "MQTT_HOST=$MQTT_HOST"
```

An empty value means the leaf is missing or has no IP address: rerun `just ddi-lab-ca <dns-name> <ipv4>`.

The address in the leaf must still be this machine's, and the listener must answer on it:

```bash
ifconfig | grep -q "inet $MQTT_HOST " && echo "host holds $MQTT_HOST" || echo "host does NOT hold $MQTT_HOST"
nc -z -G 2 "$MQTT_HOST" 8448 && nc -z -G 2 "$MQTT_HOST" 8449 && echo "listeners answer"
```

- `does NOT hold`: the interface on the boards' network is down or unplugged; reconnect it, or reissue the lab CA for the current address.
- A board that logs `[mqtt] tcp connect failed: ConnectionReset` against `MQTT_HOST` hits the same cause: something else answers on that address.

## Build variables reach the build only from the same shell

`pi-submit` builds the image on this machine, and the build reads `MQTT_HOST`, `MQTTS_PORT`, `DDI_CA_CERT`, `DDI_WALL_CLOCK_SECS` and `MQTTS_ACCEPT_REFUSAL` from its environment.

- Run each block below in one terminal session, top to bottom.
- From Claude Code, every `!` command is a new shell, so an `export` in one `!` line is gone in the next: use the one-line form at the end of each section.
- A board that logs `[app] refusing to start: DDI_CA_CERT is not set` was built without the variables; rerun with them.
- `DDI_WALL_CLOCK_SECS` is fixed at build time and the image never syncs its clock, so take a fresh value per block.

## Acceptance, on port `8448`

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
export DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem
export MQTTS_PORT=8448 DDI_WALL_CLOCK_SECS=$(date +%s)
unset MQTTS_ACCEPT_REFUSAL
just pi-submit c3 hal_c3_mqtts_acceptance --check mqtts-acceptance --wait
just pi-submit c3 idf_c3_mqtts_acceptance --check mqtts-acceptance --wait
just pi-submit c6 hal_c6_mqtts_acceptance --check mqtts-acceptance --wait
just pi-submit c6 idf_c6_mqtts_acceptance --check mqtts-acceptance --wait
just pi-submit s3 hal_esp32s3_mqtts_acceptance --check mqtts-acceptance --wait
just pi-submit s3 idf_esp32s3_mqtts_acceptance --check mqtts-acceptance --wait
```

One submission as a single line, for example the first:

```bash
MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p') MQTTS_PORT=8448 DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem DDI_WALL_CLOCK_SECS=$(date +%s) just pi-submit c3 hal_c3_mqtts_acceptance --check mqtts-acceptance --wait
```

## Refusal, on port `8449`

```bash
export MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p')
export DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem
export MQTTS_PORT=8449 MQTTS_ACCEPT_REFUSAL=1 DDI_WALL_CLOCK_SECS=$(date +%s)
just pi-submit c3 hal_c3_mqtts_acceptance --check mqtts-refusal --wait
just pi-submit c3 idf_c3_mqtts_acceptance --check mqtts-refusal --wait
just pi-submit c6 hal_c6_mqtts_acceptance --check mqtts-refusal --wait
just pi-submit c6 idf_c6_mqtts_acceptance --check mqtts-refusal --wait
just pi-submit s3 hal_esp32s3_mqtts_acceptance --check mqtts-refusal --wait
just pi-submit s3 idf_esp32s3_mqtts_acceptance --check mqtts-refusal --wait
```

One submission as a single line, for example the first:

```bash
MQTT_HOST=$(openssl x509 -in tmp/ddi-lab-ca/valid-ip.pem -noout -text | sed -n 's/.*IP Address:\([0-9.]*\).*/\1/p') MQTTS_PORT=8449 MQTTS_ACCEPT_REFUSAL=1 DDI_CA_CERT=tmp/ddi-lab-ca/ca.pem DDI_WALL_CLOCK_SECS=$(date +%s) just pi-submit c3 hal_c3_mqtts_acceptance --check mqtts-refusal --wait
```

## After the run

- Each submission ends with a verdict and a log under `bench/<board>/logs/` (git-ignored, it records board MACs).
- Record pass or fail per board, tier and check, with the date, the tested git revision and the log name, under the `mqtts://` item of the Open Questions in `docs/features/ddi-client-v1.md`.
- Stop the TLS listeners again with `just mosquitto restart` (plain only) when the run is over.

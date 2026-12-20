# goat-processors runner

The runner is a long-running program that applies the goat-processors
functions to live data. It reads shared-model reports from the goat fabric,
runs them through a declared pipeline (filter, then correlate, then fuse,
then quality), and publishes system tracks, quality marks and the trace back
to the fabric. It is built on the Rust engine (`engines/rust`), called
through its public operations only: `load_pack`, `ingest`, `tick` and
`snapshot`.

To install it on a machine, follow [INSTALL.md](INSTALL.md). This page
explains how the runner works, how to configure it, how to operate it, and
how to troubleshoot it.

## Words used here

| Word | Meaning |
|---|---|
| fabric | the goat data network. It runs Zenoh, a publish and subscribe protocol: a program *publishes* a value under a *key* such as `data/entity/track/site-a/radar-1/T1`, and every program *subscribed* to a matching *key expression* such as `data/entity/track/**` receives it (`*` matches one `/`-separated chunk, `**` matches any number of chunks) |
| router | a fabric server that other programs connect to. The runner connects to one router, as a *client* |
| locator | the address of a router: protocol, host and port, for example `tls/router.site-a:7447` |
| mTLS | mutual TLS: the router and the runner each prove who they are with a certificate signed by the site's certificate authority (CA) |
| report | one message from one source about one object, already translated into the shared model by goat-transformers: its time `time_ms`, position `lat` and `lon`, error `ce` and identity keys (`spec/correlate.md`, Reports) |
| function | one of filter, correlate, fuse and quality (the [repository README](../README.md) describes each) |
| pack | a named settings file for one function, a directory `packs/<function>-<name>/` holding a `pack.def` |
| pipeline | the functions the runner runs, in order, each with its pack |
| tick | the moment at which every function produces its output for a given time `now_ms`: system tracks, quality measures, expiries |
| system track | the runner's output for one object: the source tracks judged to describe it and one combined estimate |
| trace | one record for each test a function ran: what it compared, the value, the limit and the result |
| vector | a test case: inputs with the exact events, trace and final state every engine must produce |
| systemd | the Ubuntu service manager; it starts the runner at boot and restarts it if it fails |

## What exists

| Part | Status |
|---|---|
| Runner service: fabric input and output, UDP input, file input, record | Built. Tested: every scenario vector replays exactly; a recorded run replays to the same output; a live fabric test |
| Fabric output (0.6.0): five fixed keys under `volatile/<peer>/stream/processors/<name>`, sent as droppable live data; events limited per source with a summary; the trace limited to listed entities, an end time and a byte ceiling | Built. Tested: a live fabric test reads only the five keys, a joined track, a `suppressed` summary, a trace of the listed entity only, and `status`; the CI install and container proofs read the same keys from a router |
| Volume test (`tests/volume.rs`, budget `volume/budget.json`): fabric values and bytes per key, peak memory and disk, at 50, 200 and 1000 objects ([Output volume](#output-volume)) | Built. Measured; CI runs 50 and 200 objects on every pull request and fails over the budget; 1000 objects runs by hand (`runner-volume` workflow) |
| Config file and `goat-processors config check` | Built. Tested: each kind of mistake is refused with what to fix |
| `goat-processors doctor` | Built |
| `goat-processors selftest` (replays every shipped vector) | Built |
| `.deb` for Ubuntu 22.04 and 24.04, amd64 and arm64 (built on 22.04; `packaging/check-glibc.sh` fails the build if the binary needs a glibc newer than 2.35); systemd unit with its own user and hardening; the config written once from a template, never replaced by an update | Built in CI. Tested: `packaging/ci-upgrade-test.sh` updates a 0.5.0 install with an edited config (apt asks nothing, the config is kept, doctor fails until `install.sh` sets the peer) |
| `install.sh` and [INSTALL.md](INSTALL.md) | Written. CI runs `install.sh` on fresh Ubuntu 22.04 and 24.04 VMs, amd64 and arm64, against a mutual-TLS router |
| Signed release (cosign, keyless) | Written: `.github/workflows/runner-release.yml`, run by a tag `runner-v<version>` |
| HTTP API ([openapi.yaml](openapi.yaml)): local with a root-only token, mesh with mutual TLS and an allow list; audit log | Built. Tested: every route, both roles, refusals audited, mTLS allow list |
| CLI verbs on the API: `status`, `view`, `health`, `pipeline`, `pack use`, `stop`, `start`, `metrics`, `tracks`, `explain`, `replay --api`, `audit` | Built. Tested: each verb against a running service |
| Explain pages: `explain <id> --html`, `replay FILE --html` | Built. Tested: a page per vector step with no network reference; both verbs against a running service |
| Agent interfaces ([docs/design/agentic-ai.md](../docs/design/agentic-ai.md), [examples/README.md](examples/README.md)): MCP server and `goat-processors mcp`; model endpoints with data levels; agent as a source; settings proposals with a site auto-approval policy; the `why` explainer; audit of every agent call | Built. Tests: `tests/agents.rs` |
| Agent as an adjudicator (association and fusion hints) | Designed |
| Operator page, Fieldkit Processors ([below](#the-operator-page-fieldkit-processors), [fieldkit/](fieldkit/README.md)) | Built. Tested: a browser drives all eight actions against a running runner, signed in with a client certificate, and checks each change through the API (`fieldkit/e2e/`); the scope guard checks every action is a CLI verb; `tests/api.rs` checks the page's headers and the cross-site refusals |
| Container image for amd64 and arm64 ([below](#the-container-image), `packaging/container/Containerfile`) | Built. Tested: `packaging/ci-container-test.sh` runs it locked down against a mutual-TLS router with a scenario (CI on amd64 and arm64) |
| Container image published to `ghcr.io/usareur-af/goat-processors` and signed (cosign, keyless) | Written: `runner-release.yml`; first published by the next `runner-v` tag |
| Hardening review ([docs/hardening-review.md](docs/hardening-review.md)) | Written. Six findings fixed with tests (a crash and a stall from one report, API lockout, memory flood, hosted endpoint over plain HTTP, doctor without openssl); file growth, certificate revocation, and key material quoted in a TLS error fixed in 0.6.0; one Open (the engines' unbounded wrap and parser, taken to the next spec round) |

## How the runner works

```
 fabric keys ─┐                                           ┌─> <prefix>/tracks
 UDP port ────┼─> filter ─> correlate ─> fuse ─> quality ─┼─> <prefix>/quality
 file ────────┘        (stages in the config)             ├─> <prefix>/events
                         tick every tick_ms               ├─> <prefix>/status
                                                          └─> <prefix>/trace (when enabled)
```

**Reports.** Each input delivers reports. A fabric sample or a UDP datagram
holds one report as a JSON object, a JSON array of reports, or JSON lines.
Anything else is counted as unreadable and skipped, and so is JSON nested
more than 64 levels deep, and a report no real object could send: a number
that is not finite, `lat` beyond 90, or `lon` beyond 360 (`journalctl` names
the first ones). A report written with
nested objects (`{"track": {"source_id": "r1"}}`, as a JSON encoder that
cannot write a member name holding `.` produces it) is read with dotted keys
(`"track.source_id"`); a dotted key already present wins. Reports are passed to the
pipeline in the order they arrive.

**Stages.** A report goes through the stages in order. A stage passes it on
unless it stops it there:

| Function | Stops a report when it returns |
|---|---|
| filter | `drop` or `reject` |
| correlate | `reject` |
| fuse | `reject` |
| quality | `reject`, or `pass` with `withheld: true` (a `drop` action) |

When correlate runs before fuse, the runner sets each report's `fuse.group`
to the group or system track that holds its entity, as correlate's events
last stated, and removes the key when the entity is in none. Fuse then
combines the members of each system track by its own rules.

**The clock.** The functions read no clock: their only time is the time in
their input. The runner is the one place a clock enters, and the config names
it:

| `clock` | A tick happens | `now_ms` is |
|---|---|---|
| `wall` (default) | when this host's clock (UTC, milliseconds since 1970) passes a multiple of `tick_ms` | that multiple |
| `input` | when a report's `time_ms` passes a multiple of `tick_ms` | that multiple |

With `wall`, a tick that falls more than one interval behind (the host was
suspended, or its clock stepped forward) is made once, at the latest
multiple. A clock that steps back makes no tick until it passes the last
tick again. With `input`, more than 1000 ticks due at once (a gap in the
input) are made as one tick, at the latest multiple. The host clock must be
kept by NTP, as on every goat host.

**Record and replay.** With `record`, the runner writes every report it
ingests and every tick it makes, in order. `goat-processors replay` of that
file, with the same config, gives the same output, line for line: the run is
reproducible.

## Configure

The one config file is `/etc/goat-processors/runner.yaml`. On a first
install the package writes it from the commented starting point
`/usr/share/goat-processors/runner.yaml`; after that the package never
replaces it, and an update asks nothing about it. Check it after every edit:

```sh
sudo goat-processors config check
```

It prints `valid`, or each problem with where it is and what to do, and
exits 1. The service runs the same check before it starts.

| Key | Required | Default | Meaning |
|---|---|---|---|
| `name` | yes | | this runner's name; letters, digits, `-`, `_` |
| `site` | yes | | the site it serves; same characters |
| `packs_dir` | no | `/usr/share/goat-processors/packs` | where pack names are looked up |
| `tick_ms` | no | `1000` | interval between ticks, 10 to 600000 |
| `clock` | no | `wall` | `wall` or `input` (above) |
| `fabric.mode` | no | `client` | `client` (connects to a router) or `peer` |
| `fabric.connect` | in client mode | | router locators, for example `tls/router.site-a:7447` |
| `fabric.listen` | no | none | locators to listen on (peer mode only) |
| `fabric.tls.root_ca` | for `tls/` locators | | the site CA certificate, PEM, absolute path |
| `fabric.tls.certificate` | for `tls/` locators | | this runner's certificate, PEM |
| `fabric.tls.private_key` | for `tls/` locators | | its private key, PEM |
| `inputs.fabric.keys` | one input is required | | key expressions to subscribe to, for example `data/entity/track/**` |
| `inputs.udp[].listen` | | | `<ip>:<port>` to receive reports on. UDP has no sender check: anyone who reaches the port can send reports. Bind it to `127.0.0.1` or to an interface that only trusted senders reach; prefer the fabric (mutual TLS) for reports from other hosts |
| `inputs.file.path` | | | a file to play once at start (replay formats below); needs `clock: input` |
| `inputs.file.speed` | no | `1` | `1` real time, `10` ten times faster, `0` as fast as possible |
| `pipeline[].function` | yes | | `filter`, `correlate`, `fuse` or `quality`; each at most once, in that order |
| `pipeline[].pack` | yes | | a pack name under `packs_dir` (`goat-processors pack ls`), or a path to a pack directory |
| `outputs.fabric.prefix` | no | `volatile/<peer>/stream/processors/<name>` | key prefix of everything the runner publishes. The default is in goat's volatile class: routers pass it on and never store it (goat ADR 1032) |
| `outputs.fabric.peer` | no | the `site` | the `<peer>` of the default prefix: the identity the fabric lets this runner write under, `volatile/<peer>/**`. That is usually the common name (CN) of `fabric.tls.certificate`, because a router drops, without an error, a write it does not allow. `install.sh` sets it from the certificate. When neither `peer` nor `outputs.fabric.prefix` is set and the certificate names another peer, doctor fails; when either is set by hand, it warns |
| `outputs.fabric.heartbeat_ms` | no | `5000` | batch layout only, input-clock milliseconds, 100 to 3600000: the longest time between two publishes of an unchanged set of tracks; how often the quality measures are published when no mark is set or cleared (so a measure on the fabric can be this old); and the time between two `status` values |
| `outputs.fabric.events_per_source_per_s` | no | `20` | batch layout only: the most events published per source in one second; past it they are counted, and one `suppressed` line per source says how many. 1 to 10000 |
| `outputs.fabric.trace` | no | `false` | also publish trace records, bounded by the next three settings |
| `outputs.fabric.trace_entities` | no | every entity | publish only trace records that name one of these source tracks or system tracks, for example `[radar-1/T1, S3]` |
| `outputs.fabric.trace_for_s` | no | `600` | stop publishing the trace this many seconds after the service starts (1 to 86400); restart the service to trace again |
| `outputs.fabric.trace_max_bytes_per_s` | no | `65536` | the most trace bytes in one second; records past it are counted and left out |
| `outputs.fabric.layout` | no | `batch` | `batch`: the five fixed keys (Operate, "What the runner publishes"). `per-entity`: the default layout before 0.6.0, one key per system track, per quality subject and per function; `config check` warns, and 0.7.0 removes it (Operate, "Moving from the layout before 0.6.0") |
| `outputs.file.path` | no | | append one JSON line per stage per step; must be under `/var/lib/goat-processors` |
| `outputs.file.trace` | no | `false` | include the trace in those lines. `config check` warns: correlate's tick returns hundreds of thousands of records from about 200 objects |
| `outputs.file.max_mb` | no | no limit (`config check` warns) | size limit in MiB: past it the file is renamed `<path>.1` (an older `.1` becomes `.2`, and so on) and a new file starts; a line is never split |
| `outputs.file.keep` | no | `1` | how many older copies to keep, 0 to 9; the oldest is removed |
| `record.path` | no | | append every ingest and tick (replay format); under `/var/lib/goat-processors` |
| `record.max_mb`, `record.keep` | no | no limit (`config check` warns), `1` | as for `outputs.file`. A replay of a rotated record starts from that file's first line, so keep enough copies to cover the time you may need to replay |
| `store.max_records` | no | `200000` | the most trace records the decision store behind `explain`, `why` and the operator page holds in memory, 100 to 5 000 000; a step that returns more keeps its first this many |
| `store.max_age_s` | no | off | when set, steps older than this many input-clock seconds behind the latest tick also leave the store (10 to 86 400); off, only `store.max_records` bounds it |
| `store.spill.path`, `store.spill.max_mb` | no | off | a file the steps leaving the store are written to, as the cited lines `explain` returns, by a thread of its own (the service loop hands each step over and goes on; when the writer is behind by 200 000 records a step is dropped and counted in `counters.store_spill_dropped`). `explain` (CLI, API, MCP) then also reads it; `why`, the operator page and `explain --html` do not. `max_mb` (1 to 10 240) is required: a spill is never unbounded. The path must be under `/var/lib/goat-processors`: the service can write nowhere else, and `config check` warns otherwise |
| `store.spill.keep`, `store.spill.max_age_s` | no | `3`, `86400` | older copies of the spill to keep (0 to 9), and the age after which an older copy is removed (60 s to 30 days). Unlike `store.max_age_s` (input clock), this is the host's clock: it is about the disk, not the data. At most `max_mb` × (`keep` + 1) on disk; at large N the size limit is reached long before the age (Output volume) |
| `limits.time_ahead_ms` | no | `5000` | with `clock: wall`: a report whose `time_ms` is further ahead of this host's clock than this takes the time it was received, so its track ends when the reports stop, whatever the source's clock says. 0 to 3 600 000. Counted per source in `reports_time_ahead_total`; a count above 0 means that source's clock needs a look |
| `limits.max_tracks` | no | `10000` | the most source tracks correlate holds; a report of a further one is refused until one ends (`reports_refused_max_tracks_total`). 1 to 1 000 000 |
| `limits.tracks_per_s` | no | `10000` | the most system tracks published to the fabric per second. Above it the whole set is published less often, so no track is left out: 3000 tracks at `1000` go out every third second (`track_sets_held_total`). 1 to 1 000 000 |
| `status_file` | no | `/run/goat-processors/status.json` | the status the service writes after each tick, read by `doctor` |
| `api.enabled` | no | `true` | serve the API |
| `api.listen` | no | `127.0.0.1:8470` | the local listener; a loopback address only (it is plain HTTP) |
| `api.token_file` | no | `/run/goat-processors/api.token` | the token a local caller shows to change anything; the service writes a new one at each start, readable by root only |
| `api.audit_file` | no | `/var/lib/goat-processors/audit.jsonl` | every change and every refused request, one JSON line each |
| `api.audit_max_mb`, `api.audit_keep` | no | no limit, `1`; the shipped config sets `64` and `9` | as for `outputs.file`. With the API on and no `audit_max_mb`, `config check` warns. `goat-processors audit` reads the current file only |
| `api.mesh.listen` | no | | `<ip>:<port>` for callers on other hosts, over mutual TLS |
| `api.rate_per_s`, `api.rate_burst` | no | `20`, `40` | the rate limit of each certificate name on the mesh listener (a token bucket): up to `rate_burst` requests in a quick run after being idle, then `rate_per_s` a second on average. Past it the API answers 429 with `retry_after_ms` and a `Retry-After` header. Callers on the local listener are not limited, nor is the metrics listener (`/v1/metrics/prometheus` on the mesh listener is) |
| `api.metrics_listen` | no | off | `<mesh ip>:<port>` that serves only `GET /metrics` (the Prometheus text), plain HTTP with no caller check, for an obs host's scraper. `config check` refuses an address that listens on every interface |
| `api.mesh.tls` | no | the `fabric.tls` files | `root_ca` (signs callers' certificates), `certificate`, `private_key` |
| `api.mesh.allow[]` | with `api.mesh` | | `{name: <certificate CN>, role: read or operate}`; a CN not listed is refused. Any certificate the site CA signs with that CN gets the role, so the site CA should give each person and program its own name. The list is read at start: to take access away, remove the name and restart the service, or revoke the certificate (`api.mesh.crl`) |
| `api.mesh.crl` | no | | the site CA's certificate revocation list (PEM). A client certificate it lists is refused at the TLS handshake. The service reads the file again when it changes, so a revocation needs no restart; a copy that does not read leaves the previous list in force |
| `agents.mcp` | no | `true` | serve the MCP endpoint, `POST /mcp` (examples/README.md) |
| `agents.data_levels` | no | `[public, site]` | the site's data levels, least sensitive first |
| `agents.local_level` | no | the highest level | the highest level a local caller may receive |
| `agents.clients[]` | no | | `{name: <certificate CN>, data_level}`; a mesh caller not listed receives the lowest level |
| `agents.endpoints[]` | no | | model endpoints the runner may call: `{name, url, kind: local or hosted, data_level, model, key_file, timeout_ms, ca_file}` |
| `agents.actions[]` | no | | `{who, actions: [use_pack, stop, start, approve, reject, revert]}`: which identities may call MCP action tools |
| `agents.sources[]` | no | | `{who, source_id}`: which identity may publish reports as which source |
| `agents.auto_approve[]` | no | | `{who, function, packs, gate, gate_timeout_s}`: proposals applied without a person once `gate` exits 0 |
| `agents.proposals_file` | no | `/var/lib/goat-processors/proposals.json` | pending and decided proposals |

The config check refuses an input key expression that also matches the output
prefix, since the runner would then read what it publishes. It also refuses
any value still set to the placeholder `CHANGE-ME`.

**Choosing packs.** The shipped config runs `correlate-assign-time` and
`quality-feed`. The [repository README](../README.md#methods-and-packs)
compares the correlate packs. Add a filter stage first to restrict the area or
thin a feed, and a fuse stage after correlate to combine attributes such as
identity by source priority.

## Operate

| Task | Command |
|---|---|
| start, and start at boot | `sudo systemctl enable --now goat-processors` |
| stop | `sudo systemctl stop goat-processors` |
| apply an edited config | `sudo goat-processors config check && sudo systemctl restart goat-processors` |
| is it healthy | `goat-processors doctor` (`-o json` for scripts) |
| its log (needs `sudo`) | `sudo journalctl -u goat-processors -f` |
| state, pipeline, counters per source | `goat-processors status` |
| is it running and ticking (exit 0 or 1) | `goat-processors health` |
| reports per second, processing latency | `goat-processors metrics` |
| the same for a Prometheus scraper: reports per source, system tracks, system tracks with members from more than one source, source tracks per source, events per function and event, quality events per source, latency quantiles | `GET /v1/metrics/prometheus` (role read), or `GET /metrics` on `api.metrics_listen` |
| the system tracks now | `goat-processors tracks` |
| what led to one system track | `goat-processors explain <id>` (the id from `tracks`) |
| the same, step by step, as a page to open in a browser | `sudo goat-processors explain <id> --html explain.html` (needs `record.path`) |
| list packs | `goat-processors pack ls` |
| run another pack for one function, now | `sudo goat-processors pack use <function> <pack>` |
| pause, and resume, processing | `sudo goat-processors stop`, `sudo goat-processors start` |
| who changed what | `sudo goat-processors audit` |
| explain one track in plain words, from a model | `goat-processors why <id>` (needs `agents.endpoints`) |
| settings proposals | `goat-processors proposals`; `goat-processors propose <function> <pack> --reason TEXT`; `sudo goat-processors proposal approve|reject|revert <id>` |
| connect an agent on this host | `goat-processors mcp` (an MCP server on stdin and stdout) |
| check the program against its test cases | `goat-processors selftest` |
| run a file through a pipeline, offline | `goat-processors replay FILE -c /etc/goat-processors/runner.yaml` |
| a file's run as a step-by-step page | `goat-processors replay FILE -c /etc/goat-processors/runner.yaml --html run.html` |

**What the runner publishes**, under the prefix (default
`volatile/<peer>/stream/processors/<name>`): five keys, the same five however
many tracks there are. Each value is JSON lines, one object per line, each
with `now_ms` (the tick that published it). An empty value means an empty set.

| Key | Value | When |
|---|---|---|
| `<prefix>/tracks` | one system track per line: `system` (or `group`), `members`, `lat`, `lon`, `course`, `speed_ms`, `hae` when known, `mono` (1 when its members come from one source, 0 when from more than one; ASTERIX I062/080 MON), and `track_number`: a number 1 to 65535 that the track keeps while it lives, for formats whose track identifier is a number (ASTERIX I062/040). A new track takes the next free number, wrapping after 65535. When a member's reports carry `radar.rcs_m2` (radar cross section, square meters): `rcs`, one entry per such member (`member`, `source`, `rcs_m2`, `time_ms` of the report that stated it), and `rcs_m2`, the value of the member that reported most recently; see "Radar cross section" below. From fuse when the pipeline has it, otherwise from correlate. A source track that correlate put in no group is a track of its own from fuse, and its `group` is its one member (`radar-1/T2`); when it joins a group, the group's name and number take its place | on a tick, when the set differs from the last one published, or `heartbeat_ms` after it |
| `<prefix>/quality` | the quality picture, one quality event per line (`scope` is `entity` or `source`): each subject's latest measures (event `quality`), every mark in force (its `action-start`), and each mark cleared since the last value (its `action-end`). A subject leaves the picture when quality returns `forget` for it: quality-feed forgets a source track after 5 minutes without a report (`forget_ms=300000` in its pack) | on a tick, when a mark was set or cleared since the last value, else every `heartbeat_ms` |
| `<prefix>/events` | the events since the last tick, one per line, each with `stage` (the function that returned it). Left out: track and quality events (they have their own keys), and `keep` and `pass`, which repeat each report that went through. At most `events_per_source_per_s` per source; past it, a line `{"ev":"suppressed","source":..., "count":...}` | on a tick, when there are any |
| `<prefix>/status` | batch layout only. One line: `name`, `site`, `version`, `tracks`, `published`, `output_errors`, `events_suppressed`, `trace_on`, `trace_suppressed` | every `heartbeat_ms` |
| `<prefix>/trace` | trace records since the last tick, each with `stage`, within the trace bounds; a line with `"stage":"runner"` and `suppressed` counts records left out by the byte ceiling | with `outputs.fabric.trace: true`, on a tick, until `trace_for_s` has passed |

**Radar cross section.** A report may carry `radar.rcs_m2`, the radar cross
section in square meters as that radar measured it. The value depends on the
radar (its frequency and polarization) and on the aspect from which it sees
the object, so two radars that track one object report different values and
both are right. The runner therefore never averages or combines it. A system
track lists each member's last value beside the member and its source, with
the time of the report that stated it (`rcs`), and gives one top-level value,
`rcs_m2`, for a reader that can show only one: the value of the member that
reported most recently. Correlate, fuse and filter do not read the key; a
report that passes a filter keeps it. A member's value is dropped 10 minutes
after the last report that stated it.

Every value is sent as live data: when a link is congested it is dropped, not
waited for, so the runner never backs up the fabric. JSON lines let a reader
split a value with newline framing (for example `goat-xf-pipe-zenoh
--in-frame newline`), and the runner's own fabric input reads it as a list of
reports. A fabric tool at the site sees everything the runner publishes with
the key expression `volatile/<peer>/stream/processors/**`.

**Moving from the layout before 0.6.0.** A config kept from 0.5.0 or earlier
has no `prefix`, so after the update the runner publishes on the five keys
above, under the new default prefix. Anything reading the old keys gets
nothing, and no error appears anywhere. Before updating, find which of the
two cases below the site is in (its config has `layout: batch`, or no
`layout` line), and decide with whoever reads the runner's output.

*Case 1: no `layout` line (the default up to 0.5.0, now called per-entity).*
The runner published under `data/processed/<site>/<name>`: one key per
system track (`tracks/<id>`), per quality subject
(`quality/<scope>/<subject>`), per function for events (`events/<function>`)
and, when enabled, for the trace (`trace/<function>`). Each value was one
JSON object. Either move the readers to the five keys above, splitting each
value into lines; or keep the old keys for 0.6 with these two lines, with
the site's own site and name written out (`prefix` is used as written,
nothing in it is filled in):

```yaml
outputs:
  fabric:
    layout: per-entity
    prefix: data/processed/site-a/processors-1
```

`config check` then prints two warnings, `layout: per-entity` and a prefix
not under `volatile/`. Both are expected for this release. `layout:
per-entity` gives back the 0.5.0 keys and values exactly: every event of
every call (with `keep` and `pass`), tracks and quality on every tick, and no
`status` key. `heartbeat_ms` and `events_per_source_per_s` do not apply to
it; the trace bounds do.

*Case 2: `layout: batch` was set on 0.5.0.* `tracks` and `quality` are
unchanged apart from the prefix. `events/<function>` and `trace/<function>`,
each value `{stage, now_ms, events}`, become the single keys `events` and
`trace`, one event or record per line with `stage` on each; `events` leaves
out `keep` and `pass` and is limited by `events_per_source_per_s`. `status`
is new. The per-function event keys cannot be kept: move their readers to
`events`. To keep the old prefix, set only `prefix` (as above, without
`layout`). Do not set `layout: per-entity`: that brings back the key per
track, not the 0.5.0 batch keys.

*In both cases*, check the name in the runner's certificate (INSTALL.md,
step 6). When it is not the site name, the runner needs `peer:` with that
name, or the fabric drops everything it publishes. `install.sh` adds it, on
a first install and on an update; doctor fails with `output prefix` until it
is right. A fabric that has no `volatile/` write grant for this runner yet
needs `prefix` set to a key the runner may write.

**0.7.0 removes `layout: per-entity`**: `config check` then refuses a config
that still has it. Move the readers during 0.6.

The events are described in each function's specification under `spec/`.

**Replay files.** `goat-processors replay` and `inputs.file` read any of:

| Form | Read as |
|---|---|
| a vector (`packs/*/vectors/*.json`) | its steps, exactly; the pipeline is the vector's own pack unless `-c` or `--pack` gives one |
| JSON lines of `{"ingest": <report>}` and `{"tick": <now_ms>}` | these steps, in order (what `record` writes) |
| JSON lines of reports | each report, with ticks from the input clock; nested objects read as dotted keys, as on the fabric |

`replay` prints one JSON line per stage per step, `{step, call, now_ms, stage,
events}`, with `trace` when given `--trace`. `--pack correlate=correlate-gnn`
(repeatable) sets the pipeline on the command line.

**Files the runner uses**

| Path | What |
|---|---|
| `/usr/bin/goat-processors` | the program |
| `/etc/goat-processors/runner.yaml` | the config (root writes, the service reads); written once from `/usr/share/goat-processors/runner.yaml`, never replaced by an update, removed by `apt purge` |
| `/etc/goat-processors/tls/` | the fabric certificates |
| `/usr/share/goat-processors/packs/` | every pack, with its vectors |
| `/run/goat-processors/status.json` | the service's status, rewritten each tick |
| `/var/lib/goat-processors/` | the only directory the service may write |
| `/usr/lib/systemd/system/goat-processors.service` | the systemd unit |

**Hardening.** The service runs as its own user `goat-processors`, with no
login, no capabilities and no new privileges. It sees the file system read
only except `/var/lib/goat-processors` and `/run/goat-processors`, has no
access to home directories or devices, and may open only network sockets.
`systemd-analyze security goat-processors` lists every setting.

## Output volume

The runner follows one rule for what it sends and keeps: **the whole decision
record exists, but it is pulled on demand from a bounded local store, never
pushed by default.** Live data goes to the fabric as a fixed set of keys; the
trace stays in memory for `explain`, `why` and the operator page, and reaches
the fabric or a file only when a setting asks for it, within bounds.

**Every output, its default and its bound.**

| Output | Default | Bound |
|---|---|---|
| Fabric: `tracks` | on; a value when the set of system tracks changed, or every `heartbeat_ms` | one key; one value per tick at most |
| Fabric: `quality` | on; a value when a mark is set or cleared, else every `heartbeat_ms` (5 s) | one key; at most one value per tick, one per `heartbeat_ms` while no mark changes. A value holds one line per subject (source track or source), so its size grows with the source tracks (measured below) |
| Fabric: `events` | on; the events of each tick, without track and quality events and the per-report `keep` and `pass` | one key; `events_per_source_per_s` (20) per source, then one `suppressed` line |
| Fabric: `status` | on; every `heartbeat_ms` | one key, one small value |
| Fabric: `trace` | **off** | when on: `trace_for_s` (600 s, then off), `trace_entities`, `trace_max_bytes_per_s` (64 KiB/s) |
| Local store for `explain`, `why`, the page | on, in memory | `store.max_records` (200 000), and `store.max_age_s` when set. A step that returns more than `max_records` keeps its first that many and the rest are counted in `counters.trace_not_kept` (below: what that means for `explain` at large N) |
| Store spill | off | when on (`store.spill`): the steps leaving the store, at most `max_mb` × (`keep` + 1) on disk; older copies removed after `max_age_s` (host clock). Written by its own thread; `explain` (CLI, API, MCP) reads at most 256 MiB of it per call. Measured below. It holds what the store held, so a step cut to `max_records` is cut in the spill too |
| `outputs.file` | off in the shipped config; when on, events only | `max_mb` and `keep` (rotation); no limit unless set, and `config check` warns |
| `record` | off in the shipped config | `max_mb` and `keep`; a rotated record replays from its own first line; `config check` warns without `max_mb` |
| Audit log | on | `api.audit_max_mb`, `api.audit_keep`: 64 MiB and 9 older copies in the shipped config; `config check` warns without a limit |
| API and MCP replies | on request; on the mesh, each certificate name at most `api.rate_per_s` requests per second (20) after a quick run of `api.rate_burst` (40) | `tracks`: pages of one tick, at most `limit` (1000, at most 10 000), with `next`; `view`: at most 10 000 tracks; `proposals`: the newest `limit`; `explain`: one track, at most 1000 events and 1000 trace records; `why`: 200 records to the model; `audit`: `limit` (100, at most 10 000); request bodies 16 MiB; 16 connections at once on the local listener, 32 on the mesh, 4 on metrics |
| Log | the journal | one line per change, refusal or input problem (unreadable input: the first 10, then every 1000th), never one per report |

**Measured.** The volume test plays N objects seen by a radar and a beacon
for 120 s of input through the shipped pipeline (correlate-assign-time, then
quality-feed) at the shipped defaults, and counts what reaches a fabric peer.
Rates are per second of input, not of wall time. "Disk" is `outputs.file`
and `record` both turned on at their defaults. Sizes are decimal (1 MB =
1 000 000 bytes). The figures are from `volume/budget.json`, the run that set
the budget, on a 16-core x86-64 host:

<!-- volume table: written by runner/volume/budget.py from volume/budget.json -->
| Objects | Reports | Fabric values per input second | Fabric bytes per input report | Fabric bytes per input second | Bytes per `quality` value | Trace records, largest step | Peak memory | Disk per input hour | Time for 120 s of input |
|---|---|---|---|---|---|---|---|---|---|
| 50 | 7 265 | 2.4 | 441 | 27 KB | 59 KB | 12 361 | 227 MB | 388 MB | 1 s |
| 200 | 29 132 | 2.5 | 452 | 110 KB | 235 KB | 365 673 | 515 MB | 1.5 GB | 11 s |
| 1000 (falls behind) | 145 608 | 2.6 | 618 | 750 KB | 1.2 MB | 11 124 081 | 9.4 GB | 7.8 GB | 298 s |
<!-- end of volume table -->

What the figures say:

- **1000 objects falls behind.** Its 120 s of input took 298 s, so a live
  runner at 1000 objects with this pack does not keep up with a 1 s tick, and
  the rates in its row are what it would send if it did (next bullet).
- **The fabric grows slowly with the objects.** Values per input second stay
  at 2.4 to 2.6 (five keys at most, one value per tick each), and the bytes
  per input report rise from 441 to 618, from `quality`'s one line per source
  track: at 1000 objects `quality` carries 61 MB of the 90 MB, in values of
  about 1.2 MB, and `tracks` 28 MB. Each value is one droppable message.
- **Memory and time grow faster than the square of the objects, in the
  correlate engine.** On each tick correlate-assign-time tests pairs of tracks
  and returns a trace record for each test. The largest tick returns 12 361
  records at 50 objects, 365 673 at 200 and 11 124 081 at 1000 (4 and 5 times
  the objects, 30 times the records each). The engine builds them whether or
  not anything reads them, so at 1000 objects the process peaks at 9.4 GB and
  a tick takes about 2.5 s. The runner keeps at most 200 000 of them
  afterwards; the peak is the engine's. A trace level in the engines' API,
  for the owner of the engines, is what would remove it.
- **What `explain`, `why` and the page show at that size.** From somewhere
  between 50 and 200 objects with correlate-assign-time, one tick returns more
  than the 200 000 records the store keeps. The store then holds only the
  first 200 000 records of the latest tick and none older, so `explain` for a
  track whose tests come later in that tick shows its events but no tests,
  and `counters.trace_not_kept` grows. The decisions themselves (the events)
  are always there. There is no setting that shows every test at that size
  today; the engine trace level above is what would.
- **`outputs.file` is the largest disk user:** 7.4 to 7.5 times the size of
  the input (`outputs_file_per_input` in `volume/budget.json`), because it
  writes each stage's events for every report. Set `max_mb` and `keep` on it,
  and on `record`, whenever you turn them on.

**The store spill, measured.** The volume test with the spill on
(`GP_VOLUME_SPILL=1`, same input) at 50 and 200 objects:

| Objects | Spill per second of input | Reach of 1 GiB | Time for 120 s of input | Peak memory | One `explain` over the spill |
|---|---|---|---|---|---|
| 50 | about 1.0 MB | about 18 minutes | 1.1 s (1.0 s without) | 378 MB (217 MB without) | 0.3 s, reading the whole 81 MB |
| 200 | about 5.8 MB | about 3 minutes | 14.6 s (10.8 s without) | 562 MB (492 MB without) | 1.3 s, stopped at its 256 MiB budget |

So the spill reaches back `max_mb` × (`keep` + 1) divided by those rates:
4 GiB (`max_mb: 1024`, `keep: 3`) is about 70 minutes of input at 50
objects and 12 at 200, and the one-day `max_age_s` never applies there. The
test plays its input as fast as it can (about 110 and 8 times real time),
so the writer fell behind and dropped steps (946 and 78,
`counters.store_spill_dropped`); at a live site's pace it has that much more
time per step. The rates in the table count every step that left the store,
dropped ones included (bytes per written step times the steps). An
`explain` reads the newest spill file first and stops after
256 MiB (`spill_read_stopped` in its reply); a track whose records are older
than that is not found.

**For a program that uses the engines directly.** `ingest` and `tick` return
the trace with every call; a library cannot know what the caller keeps. Keep
it bounded the way the runner does: drop it after reading what you need;
keep only records that name the entities you follow; put a ceiling on what
one step may add to any store; and never forward it whole to a network.

**Against goat's fabric rules.**

| Rule | How the runner meets it |
|---|---|
| Live data in the volatile class, routed and never stored (goat ADR 1032) | the default prefix is `volatile/<peer>/stream/processors/<name>`, and every value is sent with congestion control drop |
| A small, stable set of keys; entity ids in the payload, not the key (goat's fabric cardinality budget) | five fixed keys whatever the number of tracks; the volume test fails on any other key |
| No subscription to the whole keyspace | `config check` refuses an input key such as `**` |
| Client demand must not amplify into fabric load (goat ADR 1123) | every API, MCP, CLI and page read is served from the runner's own memory, never by a fabric query; each listener has a fixed number of connections and a request size limit; each certificate name on the mesh has a rate limit (`api.rate_per_s`, 429 past it), and list replies come in pages. Local callers are not limited (they run on the runner's host) |

**Run the volume test.** In `runner/`: `cargo test --release --test volume
-- --ignored --nocapture` (needs `python3`; 50 and 200 objects, about a
minute; `GP_VOLUME_SIZES=50,200,1000` for more; `GP_VOLUME_SPILL=1` turns the store
spill on and prints its figures without comparing them). It writes
`target/volume/results.json` and fails when a figure is over
`volume/budget.json`. **To raise the budget:** run
`python3 -I volume/budget.py target/volume/results.json`, which rewrites
`volume/budget.json` (measured figures and ceilings, by the rules in its
docstring) and the table above, and say in the commit message which figure
rose and why. CI checks that the table and the budget agree
(`budget.py --check`).

## The API, and who may use it

Every verb in the table above that reads or changes the running service is
one route of the runner's HTTP API ([openapi.yaml](openapi.yaml) documents
each). Programs call the API; people use the verbs, which print the same
answer as a table, or as the API's JSON with `-o json`.

| Caller | How it is identified | Role |
|---|---|---|
| a command on this host, run with `sudo` | it shows the token in `api.token_file`, which only root can read | `operate`: every route |
| a command on this host, without `sudo` | no token | `read`: every route that changes nothing |
| a program on another host | its client certificate, over mutual TLS on `api.mesh.listen` | the role `api.mesh.allow` gives its certificate's name; a name not listed is refused |

`operate` adds `pack use`, `stop`, `start` and `audit`. Each change, and each
refused request, is written to `api.audit_file` with who made it.
Each listener handles a fixed number of connections at once (local 16, mesh
32, metrics 4), and a request must arrive whole within 30 s, so slow or many
callers on the mesh or metrics port cannot shut out the local API.
On the mesh listener each certificate name has a rate limit, a token
bucket: up to `api.rate_burst` requests in a quick run after being idle
(default 40), then `api.rate_per_s` a second on average (default 20). Past
it every route answers 429 with `retry_after_ms` in the body and a
`Retry-After` header (whole seconds); the first refusal of each second for
each certificate is audited, and every refusal is counted in
`counters.api_rate_limited`. Everyone who holds one certificate shares its
limit, so give each program on the mesh its own certificate. The operator
page reads `/v1/view` every 2 seconds, well inside the limit. A tool an MCP
call runs counts once, as the `/mcp` request. Callers on the local listener
are not limited: they run on the runner's own host, and every local request
without the token is the same caller, so a limit there would let one busy
script lock out the operator's own commands.

**Lists come in pages.** `GET /v1/tracks` returns at most `limit` tracks
(default 1000, at most 10 000) of the latest tick, in byte order of the id
(`S10` before `S2`), with `now_ms`, `total` and `next`. Ask for the next
page with `after=<next>&at=<now_ms of the first page>` until `next` is
null. Every page then comes from the same tick: when a newer tick has
replaced it, the page is refused with 409, and you start again from the
first page. `after` need not be a current track id, so a track that ended
does not break paging. Check that you received `total` tracks.
`goat-processors tracks` does all this for you, and the MCP tool `tracks`
takes `limit`, `after` and `at`. `GET /v1/proposals` returns the newest
`limit`; older ones are in `agents.proposals_file`. `GET /v1/view` holds at
most 10 000 tracks, and `tracks_total` says how many there are.
`pack use` takes effect at once and is written to the record file, so a
replay of the record makes the same change at the same step. It lasts until
the service restarts; to keep it, write the pack in the config file.

## The operator page (Fieldkit Processors)

A web page, served by the runner at `/ui` on each API listener, for a person
who would rather not type commands. It is one file built into the program: it
loads nothing from anywhere else and works with no internet. It is built with
goat's Fieldkit design system, Bleating Edge (large text and buttons, a
sunlight and a dark screen).

The page has exactly eight actions. Each is one CLI verb and one API route,
and shows the command it equals ("Same as"), so anything done on the page can
be done, scripted or checked from the command line:

| On the page | Same as | Who may |
|---|---|---|
| Now: the plan view of system tracks with their sources, the track list, quality per source, the pipeline, proposals waiting. It refreshes every 2 seconds | `goat-processors view` | read |
| Pick packs | `goat-processors pack use FUNCTION PACK` | operate |
| Pause | `goat-processors stop` | operate |
| Resume | `goat-processors start` | operate |
| Replay a file (on a copy of the pipeline; the live runner does not change) | `goat-processors replay FILE --api` | read |
| Explain a track (its events and trace records) | `goat-processors explain TRACK` | read |
| Approve, on a waiting proposal | `goat-processors proposal approve ID` | operate |
| Reject, on a waiting proposal | `goat-processors proposal reject ID` | operate |

Every change asks first, in plain words, then shows what happened. `revert`
stays a command only.

**Who you are on the page** is decided by the API, as for any caller (the
table above). The page holds no authority of its own:

| How you open it | You are | You may |
|---|---|---|
| `http://127.0.0.1:8470/ui` on the machine, or through an SSH tunnel (INSTALL.md, step 10) | `local` | look; the change buttons are off. A browser cannot show the root-only token |
| `https://<mesh address>:<port>/ui` (`api.mesh.listen`), with your client certificate installed in the browser | your certificate's name | what `api.mesh.allow` gives that name. `operate` turns the change buttons on |

To let a person change the runner from a browser, give the API a mesh
listener and allow their certificate (the keys are in Configure, above).
Replace the shipped `api:` section with this block, which keeps its two audit
lines. A second `api:` line is refused by `config check` (`duplicate field`):

```yaml
api:
  audit_max_mb: 64
  audit_keep: 9
  listen: "127.0.0.1:8470"
  mesh:
    listen: "<this host's mesh address>:8471"
    allow:
      - {name: <their certificate's common name>, role: operate}
```

Then `sudo goat-processors config check && sudo systemctl restart
goat-processors`. They install their client certificate and key in their
browser (the site CA signed it; their goat administrator gives it to them),
add the site CA to the browser's trusted authorities so it trusts the
runner's own certificate, and open `https://<this host's mesh address>:8471/ui`. The browser asks which
certificate to use; "Signed in as" on the page shows the name the runner read.

The runner refuses a request that a page from another site starts in your
browser (by its `Sec-Fetch-Site` or `Origin`), so a page elsewhere cannot use
your certificate to change the runner. The page itself is sent with a policy
that lets it load nothing and call only the runner that served it.

The page's Explain shows the recent steps the runner keeps in memory. For
the full step-by-step view of a run, write an explain page (next section).

## Explain pages: a run, step by step, in one HTML file

An explain page is one HTML file that shows a run step by step: a plan of the
reports and the stage's estimates with a slider over the steps, and for each
step its input, the events and trace records it produced, and the stage's whole
state after it. It is the viewer of `tools/explain` (`../tools/explain/README.md`),
built into the binary and filled by the runner's own pipeline. The page loads
nothing from anywhere, so it can be copied off the machine and opened offline.

| You want | Type |
|---|---|
| one track of the running service | `sudo goat-processors explain <id> --html explain.html` |
| any recorded or scenario file | `goat-processors replay FILE -c /etc/goat-processors/runner.yaml --html run.html` |
| another stage than correlate | add `--stage quality` (or `filter`, `fuse`); without it the page shows correlate if the pipeline has it, else the first stage |

`explain --html` replays the service's record file (`record.path`; reading it
needs `sudo`) through the configured pipeline, and asks the running service
which source tracks make up the track, so the page's note names them. Without
a record file it says so. It reads only the current record file from its first
line: after a rotation (`record.max_mb`) a track that formed before it shows
from the rotation on. A page holds at most the last 3000 steps of a run; its
note says when steps were left out.

## The container image

The image holds the same files as the `.deb`, in the same places: the binary
`/usr/bin/goat-processors` (with the operator page built in), every pack and its
vectors, the example config, and the docs, NOTICE and LICENSE. It is built on a
distroless base image (Debian 13, glibc), runs as user 65532, and has no shell
and no package manager. Both base images are pinned by digest in the
Containerfile.

Each release from the next `runner-v` tag on publishes the image for amd64 and
arm64 as one tag, `ghcr.io/usareur-af/goat-processors:<version>`, signed with
cosign (keyless). The release notes name its digest. Check the signature
before you run it:

```sh
cosign verify ghcr.io/usareur-af/goat-processors:<version> \
  --certificate-identity-regexp '^https://github.com/USAREUR-AF/goat-processors/.github/workflows/runner-release.yml@refs/tags/runner-v' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

Until then, build it from the repository root:
`docker build -f runner/packaging/container/Containerfile -t goat-processors .`

**What to mount.** The image's example config says CHANGE-ME, so the container
refuses to start until you mount your own. Put `runner.yaml` and its `tls/`
directory in one directory on the host, readable by user 65532 and nobody else:

```sh
sudo chown -R root:65532 /srv/goat-processors/etc
sudo chmod 0750 /srv/goat-processors/etc /srv/goat-processors/etc/tls
sudo chmod 0640 /srv/goat-processors/etc/runner.yaml /srv/goat-processors/etc/tls/*
```

**Set the peer in that config.** The image has no `install.sh`, so nothing
sets `peer` for you. The runner publishes under
`volatile/<peer>/stream/processors/<name>/`, and the fabric lets it write
only under the name in its certificate. Read that name, and write it under
`outputs:` / `  fabric:` unless it is already the site name:

```sh
openssl x509 -in /srv/goat-processors/etc/tls/runner.pem -noout -subject   # subject=CN = site-a-processors-1
```

```yaml
outputs:
  fabric:
    peer: site-a-processors-1
```

Without it, a certificate named otherwise publishes where the fabric drops
everything: `docker logs goat-processors` shows an `ERROR: publishes under
...` line at start, and `docker exec goat-processors goat-processors doctor`
fails `output prefix`.

**Run it locked down.** These are the flags the container proof uses: a
read-only root file system, no Linux capabilities, no new privileges, and
limits on memory and processes. The runner writes only to
`/run/goat-processors` (a tmpfs: its status and API token) and
`/var/lib/goat-processors` (a volume: `outputs.file`, `record`, the audit log
and proposals).

```sh
docker run -d --name goat-processors --restart unless-stopped --net host \
  --read-only --cap-drop ALL --security-opt no-new-privileges \
  --memory 512m --pids-limit 256 \
  --tmpfs /run/goat-processors:rw,noexec,nosuid,nodev,size=1m,uid=65532,gid=65532,mode=0750 \
  -v goat-processors-state:/var/lib/goat-processors \
  -v /srv/goat-processors/etc:/etc/goat-processors:ro \
  ghcr.io/usareur-af/goat-processors:<version>
```

`--net host` gives the runner the host's network, as the `.deb` has: it
reaches the router, receives UDP, and its local API answers on the host's
`127.0.0.1:8470`. To keep it in its own network instead, leave out `--net host`
and publish only what other hosts use: the mesh listener (`api.mesh.listen`,
mutual TLS, for example `-p 8471:8471`) and any UDP input port
(`-p 5000:5000/udp`). Inside the container, set those listeners to
`0.0.0.0:<port>`. The local API stays on the container's own loopback (`config
check` refuses any other address), so you reach it with `docker exec` only. The metrics port (`api.metrics_listen`) has no
caller check and `config check` refuses it on every address, so a metrics port needs `--net host` and this host's mesh address.

**Operate it.** Every verb runs inside the container:
`docker exec goat-processors goat-processors status`, and the same for
`doctor`, `tracks`, `stop`, `start`, `audit` and the rest. The API token is in
the container's tmpfs, readable only by its user, so `docker exec` can change
things and a host user without access to Docker can only read. Anyone who can
run `docker exec` can operate the runner: give Docker access as you would give
`sudo`. The image's health check runs `goat-processors health`, so
`docker ps` shows `healthy` while the runner runs and ticks. Logs:
`docker logs goat-processors`.

**Upgrade** by pulling the next tag, checking its signature, and starting a new
container with the same mounts; the state volume keeps the audit log,
proposals and recorded files.

## Troubleshoot

Run `sudo goat-processors doctor` first (`sudo`, so that it can read the config and the certificates). Each line is `ok`, `warn` or `FAIL`, and
each FAIL is followed by its fix. Doctor changes nothing.

| Doctor says | Meaning | Fix |
|---|---|---|
| `config` FAIL | the config file has a problem; the line says which | edit the file as it says, then `sudo goat-processors config check` |
| `config` FAIL: cannot read the file (permission denied) | doctor ran as a user who cannot read the config | `sudo goat-processors doctor` |
| `certificates: …` FAIL: cannot be read, or is not PEM | the file is missing or is not in PEM form | place the files the site CA issued (INSTALL.md, step 5) |
| `certificates: …` FAIL: the service user cannot read | the file or its directory has the wrong group or mode, for example after a purge and reinstall | `sudo install -m 0640 -g goat-processors <file> /etc/goat-processors/tls/<name>` (INSTALL.md, step 5), or run `install.sh` again |
| `certificates: …` FAIL: does not parse, or has expired | the file is damaged, or its validity has ended | ask the site's CA for the file again |
| `fabric` FAIL: does not resolve | the router's name is unknown on this host | correct `fabric.connect`; check DNS or `/etc/hosts` |
| `fabric` FAIL: no TCP connection | nothing answers at the router's port | check the router runs, the mesh is up, and no firewall blocks the port |
| `fabric` FAIL: connected to no router | TCP works but the TLS handshake fails. The journal then says `Unable to connect to any of [tls/…]`, which can also mean the service cannot read its own key | check the certificate lines of doctor; check that the certificate is signed by the router's CA; `sudo journalctl -u goat-processors -n 50` shows the TLS error |
| `service` FAIL: systemd reports the service failed | it stopped | `sudo journalctl -u goat-processors -n 50` says why; a config problem is printed there by the check that runs before start |
| `service` FAIL: systemd reports the service activating | it failed and systemd is restarting it every 5 s | `sudo journalctl -u goat-processors -n 50` says why |
| `service` FAIL: no status at /run/goat-processors/status.json | the service has not completed a tick since it started: it is not running, or is failing at start | `sudo journalctl -u goat-processors -n 50`; then `sudo systemctl restart goat-processors` |
| `service` FAIL: the status is old | the service is not ticking | `sudo systemctl restart goat-processors` |
| `input` warn: no report read yet | nothing arrives on the input keys | compare `inputs.fabric.keys` with the keys the translators publish |
| `service` warn: unreadable inputs | samples on the input keys are not reports, or hold a value out of range | see the first ones with `sudo journalctl -u goat-processors`; correct the key expression or the publisher |
| `service` warn: reports dropped because the service was behind its inputs | reports arrived faster than the pipeline ran, and more than 65536 waited; the fabric and UDP inputs dropped the rest (`counters.dropped_backlog`) | check the host's load (`top`) and each source's rate (`goat-processors metrics`); a source that floods the input is the usual cause |
| `service` warn: the running pipeline differs | the config was edited but not applied, or an operator ran `pack use` | to keep the running packs, write them in the config; to return to the config, `sudo systemctl restart goat-processors` |
| `certificates: api.mesh.crl` FAIL: does not read | the file is missing or is not a PEM revocation list; the service keeps the list it last read (at start, it does not start) | copy the CA's current list there |
| `certificates: api.mesh.crl` warn: past its next update | the list still applies, but the CA has likely issued a newer one | copy the CA's current list there |
| `output prefix` FAIL or warn: the certificate's name is ... | the runner publishes under `volatile/<peer>/...`, but its certificate names another peer; a router that grants writes only under `volatile/<certificate name>/**` drops the runner's output without an error, and readers see nothing | FAIL when neither `peer` nor `prefix` is set (typically a config kept from 0.5.0), warn when either is set by hand. Add `peer: <certificate name>` under `outputs:` / `  fabric:` (or the identity the fabric grants), then `sudo systemctl restart goat-processors`. The service writes the same line to its log at start |
| `config` warn: layout per-entity, a prefix not under volatile/, the whole trace, a file with no `max_mb` (`outputs.file`, `record`, the audit log), or `outputs.file.trace` | a valid setting that breaks goat's fabric rules, publishes much more than needed, or lets a file grow until the disk is full; the line says which | as the line says; README.md, Configure |
| a program on the mesh gets HTTP 429, "over the rate limit" | its certificate name made more than `api.rate_per_s` requests per second on average after a quick run of `api.rate_burst`; everyone using that certificate shares the limit; `counters.api_rate_limited` counts the refusals | wait `Retry-After` (or `retry_after_ms`); read less often, page with `limit`, `after` and `at`, or read `/v1/view` once; give each program its own certificate. To allow more, raise `api.rate_per_s` and `api.rate_burst` and `sudo systemctl restart goat-processors` |
| `files` warn: a file has no size limit | an output, record or audit file without `max_mb` has passed 1 GiB (`config check` already warns about such a file; this line says it has now passed 1 GiB) | set its `max_mb` and `keep` in the config, then `sudo systemctl restart goat-processors` |
| `files` warn: the disk is 90% full or more | the disk holding a file the service writes is nearly full; when it is full, writes fail (`output_errors`) | free space there, or set `max_mb` on the files |
| `api` FAIL: the API does not answer | the service is not running, or failed to open its API port | `sudo journalctl -u goat-processors -n 50`; another program may hold port 8470 (`api.listen`) |
| `api` FAIL: not healthy: paused | an operator ran `goat-processors stop` | `sudo goat-processors start` |

## Build from source

```sh
cd runner
cargo build --release --locked     # target/release/goat-processors
cargo test --locked                 # every vector, config, doctor, service and fabric tests
cd .. && runner/packaging/build-deb.sh amd64 runner/target/release/goat-processors dist
docker build -f runner/packaging/container/Containerfile -t goat-processors .   # the image
runner/packaging/ci-container-test.sh goat-processors                          # its proof
```

Every third-party crate the runner uses is pinned in `runner/Cargo.lock` and
listed with its license in [THIRD-PARTY.md](THIRD-PARTY.md)
(`runner/packaging/third-party.py` writes it). CI runs `cargo audit` and
`cargo deny check` on them. The engines use none of them.

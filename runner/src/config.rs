//! The runner's one config file, `/etc/goat-processors/runner.yaml`.
//!
//! Reading has two passes. The first is the schema: every key is known, every
//! value has its type (`deny_unknown_fields`). The second checks meaning: the
//! pipeline order, pack names, key expressions, file paths, addresses. Every
//! problem is reported as `<where>: <what is wrong>. <what to do>`, and all of
//! them are reported at once.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const DEFAULT_PATH: &str = "/etc/goat-processors/runner.yaml";
pub const DEFAULT_PACKS_DIR: &str = "/usr/share/goat-processors/packs";
/// The marker in the shipped config for a value each site must set.
pub const PLACEHOLDER: &str = "CHANGE-ME";
pub const DEFAULT_STATUS_FILE: &str = "/run/goat-processors/status.json";

/// The four functions, in the order the brief states them.
pub const FUNCTIONS: [&str; 4] = ["filter", "correlate", "fuse", "quality"];

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Names this runner in its output keys. Letters, digits, `-` and `_`.
    pub name: String,
    /// The site this runner serves. Same characters as `name`.
    pub site: String,
    #[serde(default = "default_packs_dir")]
    pub packs_dir: PathBuf,
    /// Interval between ticks, milliseconds.
    #[serde(default = "default_tick_ms")]
    pub tick_ms: i64,
    /// `wall`: ticks follow this host's clock. `input`: ticks follow the
    /// latest `time_ms` the runner has read (for replaying old data).
    #[serde(default)]
    pub clock: Clock,
    #[serde(default)]
    pub fabric: Option<Fabric>,
    #[serde(default)]
    pub inputs: Inputs,
    pub pipeline: Vec<Stage>,
    #[serde(default)]
    pub outputs: Outputs,
    #[serde(default)]
    pub record: Option<Record>,
    /// The decision store behind explain, why and the operator page.
    #[serde(default)]
    pub store: Store,
    /// The ceilings that keep a bad input from growing the output.
    #[serde(default)]
    pub limits: Limits,
    #[serde(default = "default_status_file")]
    pub status_file: PathBuf,
    #[serde(default)]
    pub api: Api,
    #[serde(default)]
    pub agents: Agents,
}

/// The agent interfaces (docs/design/agentic-ai.md). Every part is optional;
/// with all of them on and no agent connected the runner's output is the same.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agents {
    /// Serve the MCP endpoint (`POST /mcp`) on the API listeners.
    #[serde(default = "default_true")]
    pub mcp: bool,
    /// The site's data levels, from the least to the most sensitive.
    #[serde(default = "default_levels")]
    pub data_levels: Vec<String>,
    /// The highest level a local caller may receive. Default: the highest level.
    #[serde(default)]
    pub local_level: Option<String>,
    /// The highest level each mesh identity may receive. An identity not
    /// listed receives the lowest level only.
    #[serde(default)]
    pub clients: Vec<ClientLevel>,
    /// The model endpoints the runner's own agent features may call.
    #[serde(default)]
    pub endpoints: Vec<Endpoint>,
    /// Which identities may call which MCP action tools.
    #[serde(default)]
    pub actions: Vec<ActionGrant>,
    /// Proposals an identity may have applied without a person, within bounds,
    /// once a gate passes.
    #[serde(default)]
    pub auto_approve: Vec<AutoApprove>,
    /// Which identity may publish reports as which source (`POST /v1/source`).
    #[serde(default)]
    pub sources: Vec<AgentSource>,
    /// Where pending and decided proposals are kept.
    #[serde(default = "default_proposals_file")]
    pub proposals_file: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentSource {
    /// The publishing identity: `local-admin`, `local`, or a mesh certificate name.
    pub who: String,
    /// The `track.source_id` its reports must carry, for example `agent-vision`.
    pub source_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoApprove {
    /// The proposing identity.
    pub who: String,
    /// The function whose pack it may change.
    pub function: String,
    /// The packs it may select: the bounds.
    pub packs: Vec<String>,
    /// A command that must exit 0 before the change applies, for example
    /// `[goat-processors, selftest]` or the site's benchmark gate. It runs
    /// with the proposal in GOAT_PROPOSAL_FUNCTION and GOAT_PROPOSAL_PACK.
    pub gate: Vec<String>,
    /// Seconds the gate may run.
    #[serde(default = "default_gate_s")]
    pub gate_timeout_s: u64,
}

impl Default for Agents {
    fn default() -> Self {
        Agents {
            mcp: true,
            data_levels: default_levels(),
            local_level: None,
            clients: vec![],
            endpoints: vec![],
            actions: vec![],
            auto_approve: vec![],
            sources: vec![],
            proposals_file: default_proposals_file(),
        }
    }
}

impl Agents {
    /// The rank of a level on the site's scale.
    pub fn rank(&self, level: &str) -> Option<usize> {
        self.data_levels.iter().position(|l| l == level)
    }
    pub fn lowest(&self) -> &str {
        self.data_levels.first().map(String::as_str).unwrap_or("public")
    }
    pub fn highest(&self) -> &str {
        self.data_levels.last().map(String::as_str).unwrap_or("site")
    }
    /// The highest level an identity may receive.
    pub fn level_of(&self, who: &str, via: &str) -> String {
        if via == "local" {
            return self.local_level.clone().unwrap_or_else(|| self.highest().to_string());
        }
        self.clients.iter().find(|c| c.name == who).map(|c| c.data_level.clone()).unwrap_or_else(|| self.lowest().to_string())
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientLevel {
    pub name: String,
    pub data_level: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Endpoint {
    pub name: String,
    /// An OpenAI-compatible chat completions URL, for example
    /// `http://127.0.0.1:8080/v1/chat/completions`.
    pub url: String,
    /// `local` (on machines the site controls) or `hosted` (run by a provider).
    pub kind: String,
    /// The highest data level this endpoint may receive.
    pub data_level: String,
    #[serde(default)]
    pub model: Option<String>,
    /// A file holding the API key the endpoint expects, if any.
    #[serde(default)]
    pub key_file: Option<PathBuf>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
    /// For https: a CA certificate (PEM) to trust besides the public ones.
    #[serde(default)]
    pub ca_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionGrant {
    /// An identity: `local-admin`, or a mesh certificate name.
    pub who: String,
    /// Action tools it may call: `use_pack`, `stop`, `start`, `approve`.
    pub actions: Vec<String>,
}

/// The HTTP API (runner/openapi.yaml). The local listener is plain HTTP on
/// the loopback interface; the mesh listener requires mutual TLS.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Api {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Loopback address and port of the local listener.
    #[serde(default = "default_api_listen")]
    pub listen: String,
    /// The file holding the token a local caller shows to change anything.
    /// The service writes it at start, readable by root only.
    #[serde(default = "default_token_file")]
    pub token_file: PathBuf,
    /// Every request that changes something, and every refused request, is
    /// appended here as one JSON line.
    #[serde(default = "default_audit_file")]
    pub audit_file: PathBuf,
    /// Size limit of the audit file in MiB, as for `outputs.file`. No limit
    /// when absent.
    #[serde(default)]
    pub audit_max_mb: Option<u64>,
    #[serde(default = "default_keep")]
    pub audit_keep: u32,
    #[serde(default)]
    pub mesh: Option<ApiMesh>,
    /// An address and port that serves only `GET /metrics` (the Prometheus
    /// text of `/v1/metrics/prometheus`), plain HTTP and with no caller check,
    /// for an obs host's scraper. Bind it to the host's mesh address, never
    /// to every address. Off when absent.
    #[serde(default)]
    pub metrics_listen: Option<String>,
    /// Requests per second one caller (one identity: `local`, `local-admin`,
    /// or a mesh certificate's name) may make, on average; past it the API
    /// answers 429. The metrics listener is not limited (it has 4
    /// connections). Default 20.
    #[serde(default = "default_rate_per_s")]
    pub rate_per_s: f64,
    /// How many requests one caller may make at once before the average
    /// applies. Default 40.
    #[serde(default = "default_rate_burst")]
    pub rate_burst: u32,
}

fn default_rate_per_s() -> f64 {
    20.0
}
fn default_rate_burst() -> u32 {
    40
}

impl Default for Api {
    fn default() -> Self {
        Api {
            enabled: true,
            listen: default_api_listen(),
            token_file: default_token_file(),
            audit_file: default_audit_file(),
            audit_max_mb: None,
            audit_keep: default_keep(),
            mesh: None,
            metrics_listen: None,
            rate_per_s: default_rate_per_s(),
            rate_burst: default_rate_burst(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiMesh {
    /// Address and port to listen on, for example `0.0.0.0:8471`.
    pub listen: String,
    /// The server certificate and the CA that signs client certificates.
    /// Default: the fabric's `tls` section.
    #[serde(default)]
    pub tls: Option<Tls>,
    /// Who may call: the common name (CN) of a client certificate, and its role.
    pub allow: Vec<Allow>,
    /// A certificate revocation list (PEM) from the CA that signs client
    /// certificates. A client certificate it lists is refused. Read again
    /// when the file changes, so a revocation needs no restart. Off when
    /// absent.
    #[serde(default)]
    pub crl: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allow {
    pub name: String,
    pub role: Role,
}

/// What a caller may do. `read`: every GET route and replay. `operate`: also
/// select packs, stop and start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Read,
    Operate,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Read => "read",
            Role::Operate => "operate",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Clock {
    #[default]
    Wall,
    Input,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fabric {
    /// `client` (connects to routers; the usual case) or `peer`.
    #[serde(default = "default_mode")]
    pub mode: String,
    /// Locators to connect to, for example `tls/router.site-a:7447`.
    #[serde(default)]
    pub connect: Vec<String>,
    /// Locators to listen on (peer mode). Usually empty.
    #[serde(default)]
    pub listen: Vec<String>,
    #[serde(default)]
    pub tls: Option<Tls>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    /// The certificate authority that signed the routers' certificates (PEM).
    pub root_ca: PathBuf,
    /// This runner's client certificate (PEM), for mutual TLS.
    pub certificate: PathBuf,
    /// The private key of `certificate` (PEM).
    pub private_key: PathBuf,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inputs {
    #[serde(default)]
    pub fabric: Option<FabricInput>,
    #[serde(default)]
    pub udp: Vec<UdpInput>,
    #[serde(default)]
    pub file: Option<FileInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FabricInput {
    /// Key expressions to subscribe to.
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UdpInput {
    /// Address and port to listen on, for example `0.0.0.0:6000`.
    pub listen: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileInput {
    pub path: PathBuf,
    /// 1 plays the file at the pace its report times give; 10 plays it ten
    /// times faster; 0 reads it as fast as possible.
    #[serde(default = "default_speed")]
    pub speed: f64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stage {
    pub function: String,
    /// A pack directory name under `packs_dir`, for example
    /// `correlate-assign-time`, or a path to a pack directory.
    pub pack: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Outputs {
    #[serde(default)]
    pub fabric: Option<FabricOutput>,
    #[serde(default)]
    pub file: Option<FileOutput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FabricOutput {
    /// Key prefix for everything the runner publishes. Default
    /// `volatile/<peer>/stream/processors/<name>`: goat's class for live data
    /// that routers route and never store (ADR 1032).
    #[serde(default)]
    pub prefix: Option<String>,
    /// The `<peer>` of the default prefix: the identity the fabric lets this
    /// runner write under (`volatile/<peer>/**`), usually its certificate's
    /// common name. Default: `site`.
    #[serde(default)]
    pub peer: Option<String>,
    /// Also publish trace records, bounded by the three `trace_` settings.
    /// Off by default: the trace is large.
    #[serde(default)]
    pub trace: bool,
    /// With `trace`, publish only records that name one of these entities or
    /// system tracks. Empty: every record (still bounded by time and rate).
    #[serde(default)]
    pub trace_entities: Vec<String>,
    /// With `trace`, stop publishing it this many seconds after the service
    /// starts. Default 600, at most 86400.
    #[serde(default = "default_trace_for_s")]
    pub trace_for_s: u64,
    /// With `trace`, the most trace bytes published in one second of the
    /// input clock; records past it are counted and left out. Default 65536.
    #[serde(default = "default_trace_bytes")]
    pub trace_max_bytes_per_s: u64,
    /// How tracks and quality reach the fabric. `batch` (default): a fixed
    /// set of keys under the prefix (`tracks`, `quality`, `events`, `trace`,
    /// `status`), each carrying one batch, published on a tick. `per-entity`:
    /// the layout before 0.6.0, one key per system track and per quality
    /// subject; it breaks goat's stable-key rule and is kept for one release.
    #[serde(default)]
    pub layout: Layout,
    /// With `layout: batch`, the longest time between two publishes of an
    /// unchanged set, in input-clock milliseconds. Default 5000.
    #[serde(default = "default_heartbeat_ms")]
    pub heartbeat_ms: u64,
    /// With `layout: batch`, the most events published per source in one
    /// second of the input clock; past it they are counted and one
    /// `suppressed` line says how many. Default 20.
    #[serde(default = "default_events_per_source")]
    pub events_per_source_per_s: u32,
}

fn default_heartbeat_ms() -> u64 {
    5000
}
fn default_trace_for_s() -> u64 {
    600
}
fn default_trace_bytes() -> u64 {
    65536
}
fn default_events_per_source() -> u32 {
    20
}

impl Default for FabricOutput {
    fn default() -> Self {
        FabricOutput {
            prefix: None,
            peer: None,
            trace: false,
            trace_entities: vec![],
            trace_for_s: default_trace_for_s(),
            trace_max_bytes_per_s: default_trace_bytes(),
            layout: Layout::Batch,
            heartbeat_ms: default_heartbeat_ms(),
            events_per_source_per_s: default_events_per_source(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Layout {
    PerEntity,
    #[default]
    Batch,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileOutput {
    /// Appends one JSON line per stage per step.
    pub path: PathBuf,
    #[serde(default)]
    pub trace: bool,
    /// Size limit in MiB: past it the file becomes `<path>.1` and a new one
    /// starts. No limit when absent.
    #[serde(default)]
    pub max_mb: Option<u64>,
    /// How many older copies to keep (`<path>.1` to `<path>.<keep>`), 0 to 9.
    #[serde(default = "default_keep")]
    pub keep: u32,
}

/// The decision store: the latest steps' events and trace records, in memory,
/// for explain, why and the operator page.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Store {
    /// The most trace records held in memory (a step that returns more keeps
    /// its first this many). Default 200 000.
    #[serde(default = "default_store_records")]
    pub max_records: usize,
    /// Steps older than this, in input-clock seconds behind the latest tick,
    /// leave memory. Off unless set: only max_records bounds the store.
    #[serde(default)]
    pub max_age_s: Option<u64>,
    /// Off unless set: steps leaving memory are written to a file, and
    /// explain also reads it.
    #[serde(default)]
    pub spill: Option<Spill>,
}

impl Default for Store {
    fn default() -> Self {
        Store { max_records: default_store_records(), max_age_s: None, spill: None }
    }
}

fn default_store_records() -> usize {
    200_000
}

/// The ceilings of `guard.rs`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// With `clock: wall`, a report whose `time_ms` is further ahead of this
    /// host's clock than this takes the time it was received. Default 5000.
    #[serde(default = "default_time_ahead_ms")]
    pub time_ahead_ms: i64,
    /// The most source tracks correlate holds; past it a new one is refused.
    /// Default 10 000.
    #[serde(default = "default_max_tracks")]
    pub max_tracks: usize,
    /// The most system tracks published to the fabric per second; past it the
    /// whole set is published less often. Default 10 000.
    #[serde(default = "default_tracks_per_s")]
    pub tracks_per_s: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { time_ahead_ms: default_time_ahead_ms(), max_tracks: default_max_tracks(), tracks_per_s: default_tracks_per_s() }
    }
}

fn default_time_ahead_ms() -> i64 {
    5000
}
fn default_max_tracks() -> usize {
    10_000
}
fn default_tracks_per_s() -> u32 {
    10_000
}

/// The decision store's spill file: the cited events and trace records of
/// the steps that left memory, one JSON line each.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Spill {
    /// Under /var/lib/goat-processors.
    pub path: PathBuf,
    /// Size limit in MiB; past it the file becomes `<path>.1` and a new one
    /// starts. Required: a spill has no unbounded form.
    pub max_mb: u64,
    /// Older copies kept, 0 to 9. Default 3.
    #[serde(default = "default_spill_keep")]
    pub keep: u32,
    /// Older copies whose last write is longer ago than this, in wall-clock
    /// seconds, are removed. Default 86400 (a day).
    #[serde(default = "default_spill_age")]
    pub max_age_s: u64,
}

fn default_spill_keep() -> u32 {
    3
}
fn default_spill_age() -> u64 {
    86_400
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    /// Appends every input and every tick, in the replay format, so that
    /// `goat-processors replay` reproduces the run exactly.
    pub path: PathBuf,
    /// Size limit in MiB, as for `outputs.file`. A replay of a rotated
    /// record starts from that file's first line, not from the start of
    /// the run.
    #[serde(default)]
    pub max_mb: Option<u64>,
    #[serde(default = "default_keep")]
    pub keep: u32,
}

fn default_keep() -> u32 {
    1
}

fn default_packs_dir() -> PathBuf {
    PathBuf::from(DEFAULT_PACKS_DIR)
}
fn default_tick_ms() -> i64 {
    1000
}
fn default_mode() -> String {
    "client".into()
}
fn default_speed() -> f64 {
    1.0
}
fn default_proposals_file() -> PathBuf {
    PathBuf::from("/var/lib/goat-processors/proposals.json")
}
fn default_gate_s() -> u64 {
    600
}
fn default_levels() -> Vec<String> {
    vec!["public".into(), "site".into()]
}
fn default_timeout_ms() -> u64 {
    30_000
}
fn default_true() -> bool {
    true
}
fn default_api_listen() -> String {
    "127.0.0.1:8470".into()
}
fn default_token_file() -> PathBuf {
    PathBuf::from("/run/goat-processors/api.token")
}
fn default_audit_file() -> PathBuf {
    PathBuf::from("/var/lib/goat-processors/audit.jsonl")
}
fn default_status_file() -> PathBuf {
    PathBuf::from(DEFAULT_STATUS_FILE)
}

impl Config {
    /// The output prefix, with its default.
    pub fn output_prefix(&self) -> String {
        self.outputs
            .fabric
            .as_ref()
            .and_then(|f| f.prefix.clone())
            .unwrap_or_else(|| format!("volatile/{}/stream/processors/{}", self.output_peer(), self.name))
    }

    /// The `<peer>` of the default output prefix.
    pub fn output_peer(&self) -> String {
        self.outputs.fabric.as_ref().and_then(|f| f.peer.clone()).unwrap_or_else(|| self.site.clone())
    }

    /// The directory of a stage's pack.
    pub fn pack_dir(&self, stage: &Stage) -> PathBuf {
        if stage.pack.contains('/') {
            PathBuf::from(&stage.pack)
        } else {
            self.packs_dir.join(&stage.pack)
        }
    }
}

/// Reads and checks a config file.
pub fn load(path: &Path) -> Result<Config, Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|e| {
        vec![format!(
            "{}: cannot read the file ({e}). Check the path, and that the runner's user can read it.",
            path.display()
        )]
    })?;
    parse(&text)
}

/// What a valid config may still get wrong: printed by `config check`,
/// which still accepts it.
pub fn warnings(c: &Config) -> Vec<String> {
    let mut w = Vec::new();
    if let Some(f) = &c.outputs.fabric {
        if f.layout == Layout::PerEntity {
            w.push("outputs.fabric.layout: per-entity publishes one key per system track and per quality subject, which goat's fabric rules forbid (stable keys, entity ids in the payload). Remove the line to use batch; per-entity goes away in a later release.".into());
        }
        let prefix = c.output_prefix();
        if !prefix.starts_with("volatile/") {
            w.push(format!("outputs.fabric.prefix: {prefix:?} is not under volatile/, so a router storage may keep every value the runner publishes (ADR 1032). Use volatile/<peer>/stream/... unless this fabric has no volatile/ write grant."));
        }
        if f.trace && f.trace_entities.is_empty() {
            w.push(format!("outputs.fabric.trace: every trace record is published for {} s, up to {} bytes per second. To trace a few tracks, list them in outputs.fabric.trace_entities.", f.trace_for_s, f.trace_max_bytes_per_s));
        }
    }
    // Files the service appends to, with no size limit: they grow until the
    // disk is full, then every write fails (counters.output_errors).
    if let Some(f) = &c.outputs.file {
        if f.max_mb.is_none() {
            w.push("outputs.file: no max_mb, so the file grows without limit (about 7 times the input: README.md, Output volume). Set outputs.file.max_mb and keep.".into());
        }
        if f.trace {
            w.push("outputs.file.trace: true writes every trace record to the file; correlate's tick returns hundreds of thousands of records from about 200 objects (README.md, Output volume). Turn it on only to study a run, with max_mb set.".into());
        }
    }
    if let Some(r) = &c.record {
        if r.max_mb.is_none() {
            w.push("record: no max_mb, so the record grows without limit. Set record.max_mb and keep enough copies to cover the time you may need to replay.".into());
        }
    }
    if c.api.enabled && c.api.audit_max_mb.is_none() {
        w.push("api.audit_max_mb: not set, so the audit log grows without limit. Set api.audit_max_mb and api.audit_keep (the shipped config has 64 and 9).".into());
    }
    if let Some(sp) = &c.store.spill {
        if !sp.path.starts_with("/var/lib/goat-processors") {
            w.push(format!("store.spill.path: {} is not under /var/lib/goat-processors; under systemd the service can write nowhere else, and another path stops it at start.", sp.path.display()));
        }
    }
    w
}

/// Parses and checks config text.
pub fn parse(text: &str) -> Result<Config, Vec<String>> {
    let config: Config = serde_norway::from_str(text).map_err(|e| vec![schema_error(&e)])?;
    let mut problems: Vec<String> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim_start().starts_with('#') && l.contains(PLACEHOLDER))
        .map(|(n, l)| format!("line {}: `{}` still holds the placeholder {PLACEHOLDER}. Replace it with this site's value (INSTALL.md, step 6).", n + 1, l.trim()))
        .collect();
    problems.extend(check(&config));
    if problems.is_empty() {
        Ok(config)
    } else {
        Err(problems)
    }
}

fn schema_error(e: &serde_norway::Error) -> String {
    let at = match e.location() {
        Some(l) => format!("line {}, column {}", l.line(), l.column()),
        None => "the file".into(),
    };
    let msg = e.to_string();
    let fix = if msg.contains("unknown field") {
        "Remove the key or correct its spelling; the keys each section accepts are in runner/README.md, Configure."
    } else if msg.contains("missing field") {
        "Add the key; runner/README.md, Configure, lists the required keys."
    } else if msg.contains("unknown variant") {
        "Use one of the values the message lists."
    } else {
        "Correct the value's type or the YAML syntax at that place."
    };
    format!("{at}: {msg}. {fix}")
}

/// Every meaning check. Returns the problems found, empty when the config is good.
pub fn check(c: &Config) -> Vec<String> {
    let mut p = Vec::new();
    for (key, value) in [("name", &c.name), ("site", &c.site)] {
        if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
            p.push(format!(
                "{key}: {value:?} is not a valid name. Use only letters, digits, `-` and `_`, at least one character."
            ));
        }
    }
    if c.tick_ms < 10 || c.tick_ms > 600_000 {
        p.push(format!("tick_ms: {} is out of range. Use a value from 10 to 600000 (1000 is one tick a second).", c.tick_ms));
    }

    // Pipeline: known functions, each at most once, in the stated order, packs that load.
    if c.pipeline.is_empty() {
        p.push("pipeline: the list is empty. Add at least one stage, for example `- {function: correlate, pack: correlate-assign-time}`.".into());
    }
    let mut last_index: Option<usize> = None;
    for (i, stage) in c.pipeline.iter().enumerate() {
        let at = format!("pipeline[{i}]");
        let Some(index) = FUNCTIONS.iter().position(|f| *f == stage.function) else {
            p.push(format!(
                "{at}.function: {:?} is not a function. Use one of filter, correlate, fuse, quality.",
                stage.function
            ));
            continue;
        };
        if let Some(last) = last_index {
            if index == last {
                p.push(format!("{at}.function: {} appears twice. Keep one stage per function.", stage.function));
            } else if index < last {
                p.push(format!(
                    "{at}.function: {} comes after {}. Stages run in the order filter, correlate, fuse, quality; reorder the list.",
                    stage.function, FUNCTIONS[last]
                ));
            }
        }
        last_index = Some(last_index.map_or(index, |l| l.max(index)));
        let dir = c.pack_dir(stage);
        let base = dir.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if !stage.pack.contains('/') && !base.starts_with(&format!("{}-", stage.function)) {
            p.push(format!(
                "{at}.pack: {:?} is not a {} pack. Name a pack whose directory starts with `{}-`; `goat-processors pack ls` lists them.",
                stage.pack, stage.function, stage.function
            ));
            continue;
        }
        if let Err(e) = crate::pipeline::load_stage(&stage.function, &dir) {
            p.push(format!(
                "{at}.pack: {:?} does not load from {} ({e}). Check the name with `goat-processors pack ls`, or the pack's pack.def.",
                stage.pack,
                dir.display()
            ));
        }
    }

    // Fabric.
    let needs_fabric = c.inputs.fabric.is_some() || c.outputs.fabric.is_some();
    match &c.fabric {
        None if needs_fabric => p.push(
            "fabric: missing, but inputs.fabric or outputs.fabric uses it. Add a fabric section with `connect`, or remove the fabric input and output.".into(),
        ),
        None => {}
        Some(f) => {
            if f.mode != "client" && f.mode != "peer" {
                p.push(format!("fabric.mode: {:?} is not a mode. Use `client` or `peer`.", f.mode));
            }
            if f.mode == "client" && f.connect.is_empty() {
                p.push("fabric.connect: empty in client mode. Add the router locator, for example `tls/router.site-a:7447`.".into());
            }
            for (i, loc) in f.connect.iter().chain(f.listen.iter()).enumerate() {
                if let Err(e) = parse_locator(loc) {
                    p.push(format!("fabric locator {i} ({loc:?}): {e}. Write it as `tls/<host>:<port>` or `tcp/<host>:<port>`."));
                } else if loc.starts_with("tls/") && f.tls.is_none() {
                    p.push(format!("fabric: {loc:?} uses TLS but there is no fabric.tls section. Add root_ca, certificate and private_key."));
                }
            }
            if let Some(t) = &f.tls {
                for (k, path) in [("root_ca", &t.root_ca), ("certificate", &t.certificate), ("private_key", &t.private_key)] {
                    if !path.is_absolute() {
                        p.push(format!("fabric.tls.{k}: {} is not an absolute path. Give the full path, for example /etc/goat-processors/tls/{k}.pem.", path.display()));
                    }
                }
            }
        }
    }

    // The ceilings.
    if !(0..=3_600_000).contains(&c.limits.time_ahead_ms) {
        p.push(format!("limits.time_ahead_ms: {} is not 0 to 3600000 (an hour).", c.limits.time_ahead_ms));
    }
    if !(1..=1_000_000).contains(&c.limits.max_tracks) {
        p.push(format!("limits.max_tracks: {} is not 1 to 1000000.", c.limits.max_tracks));
    }
    if !(1..=1_000_000).contains(&c.limits.tracks_per_s) {
        p.push(format!("limits.tracks_per_s: {} is not 1 to 1000000.", c.limits.tracks_per_s));
    }

    // The decision store.
    if !(100..=5_000_000).contains(&c.store.max_records) {
        p.push(format!("store.max_records: {} is not 100 to 5000000.", c.store.max_records));
    }
    if let Some(a) = c.store.max_age_s {
        if !(10..=86_400).contains(&a) {
            p.push(format!("store.max_age_s: {a} is not 10 to 86400."));
        }
    }
    if let Some(sp) = &c.store.spill {
        if !(1..=10_240).contains(&sp.max_mb) {
            p.push(format!("store.spill.max_mb: {} is not 1 to 10240 (MiB).", sp.max_mb));
        }
        if sp.keep > crate::rotate::MAX_KEEP {
            p.push(format!("store.spill.keep: {}. Keep 0 to {} older copies.", sp.keep, crate::rotate::MAX_KEEP));
        }
        if !(60..=30 * 86_400).contains(&sp.max_age_s) {
            p.push(format!("store.spill.max_age_s: {} is not 60 to 2592000 (30 days).", sp.max_age_s));
        }
    }

    // Size limits of the files the service appends to.
    let mut limits: Vec<(&str, Option<u64>, u32)> = vec![("api.audit_max_mb", c.api.audit_max_mb, c.api.audit_keep)];
    if let Some(f) = &c.outputs.file {
        limits.push(("outputs.file.max_mb", f.max_mb, f.keep));
    }
    if let Some(r) = &c.record {
        limits.push(("record.max_mb", r.max_mb, r.keep));
    }
    for (name, max, keep) in limits {
        if max == Some(0) {
            p.push(format!("{name}: 0. Give the size limit in MiB, 1 or more, or leave it out for no limit."));
        }
        if keep > crate::rotate::MAX_KEEP {
            let k = name.trim_end_matches("max_mb").trim_end_matches('_').trim_end_matches('.');
            let k = if name.starts_with("api.") { "api.audit_keep".to_string() } else { format!("{k}.keep") };
            p.push(format!("{k}: {keep}. Keep 0 to {} older copies.", crate::rotate::MAX_KEEP));
        }
    }

    // API.
    if !(c.api.rate_per_s > 0.0 && c.api.rate_per_s <= 10_000.0) {
        p.push(format!("api.rate_per_s: {} is not above 0 and at most 10000. Say how many requests per second one caller may make.", c.api.rate_per_s));
    }
    if !(1..=100_000).contains(&c.api.rate_burst) {
        p.push(format!("api.rate_burst: {} is not 1 to 100000.", c.api.rate_burst));
    }
    if c.api.enabled {
        match c.api.listen.parse::<SocketAddr>() {
            Err(_) => p.push(format!("api.listen: {:?} is not an address. Write it as `127.0.0.1:8470`.", c.api.listen)),
            Ok(a) if !a.ip().is_loopback() => p.push(format!(
                "api.listen: {} is not a loopback address. The local API is plain HTTP; use 127.0.0.1, and api.mesh for access from other hosts (mutual TLS).",
                c.api.listen
            )),
            Ok(_) => {}
        }
        if let Some(ml) = &c.api.metrics_listen {
            match ml.parse::<SocketAddr>() {
                Err(_) => p.push(format!("api.metrics_listen: {ml:?} is not an address. Write it as `<mesh ip>:9464`.")),
                Ok(a) if a.ip().is_unspecified() => p.push(format!(
                    "api.metrics_listen: {ml} listens on every address. The metrics port has no caller check; bind it to this host's mesh address."
                )),
                Ok(_) => {}
            }
        }
        if let Some(m) = &c.api.mesh {
            if m.listen.parse::<SocketAddr>().is_err() {
                p.push(format!("api.mesh.listen: {:?} is not an address. Write it as `<ip>:<port>`, for example `0.0.0.0:8471`.", m.listen));
            }
            if m.tls.is_none() && c.fabric.as_ref().and_then(|f| f.tls.as_ref()).is_none() {
                p.push("api.mesh: no certificates. Add api.mesh.tls (root_ca, certificate, private_key), or a fabric.tls section it can use.".into());
            }
            if m.allow.is_empty() {
                p.push("api.mesh.allow: empty, so no one could call. Add `- {name: <certificate CN>, role: read}`.".into());
            }
            for (i, a) in m.allow.iter().enumerate() {
                if a.name.is_empty() {
                    p.push(format!("api.mesh.allow[{i}].name: empty. Give the common name (CN) of the caller's certificate."));
                }
            }
        }
    }

    // Agents.
    let ag = &c.agents;
    if ag.data_levels.is_empty() {
        p.push("agents.data_levels: empty. List the site's levels from the least to the most sensitive, for example [public, site].".into());
    }
    let level_ok = |l: &str| ag.rank(l).is_some();
    let levels = ag.data_levels.join(", ");
    if let Some(l) = &ag.local_level {
        if !level_ok(l) {
            p.push(format!("agents.local_level: {l:?} is not one of agents.data_levels ({levels}). Use one of them."));
        }
    }
    for (i, cl) in ag.clients.iter().enumerate() {
        if !level_ok(&cl.data_level) {
            p.push(format!("agents.clients[{i}].data_level: {:?} is not one of agents.data_levels ({levels}). Use one of them.", cl.data_level));
        }
    }
    for (i, e) in ag.endpoints.iter().enumerate() {
        if !level_ok(&e.data_level) {
            p.push(format!("agents.endpoints[{i}].data_level: {:?} is not one of agents.data_levels ({levels}). Use one of them.", e.data_level));
        }
        if e.kind != "local" && e.kind != "hosted" {
            p.push(format!("agents.endpoints[{i}].kind: {:?} is not a kind. Use `local` (a machine the site controls) or `hosted` (a provider).", e.kind));
        }
        if !(e.url.starts_with("http://") || e.url.starts_with("https://")) {
            p.push(format!("agents.endpoints[{i}].url: {:?} is not an http or https URL.", e.url));
        } else if e.kind == "hosted" && !e.url.starts_with("https://") {
            // Plain HTTP would send the tracks and the key in the clear
            // across networks the site does not control.
            p.push(format!("agents.endpoints[{i}].url: {:?} is a hosted endpoint over plain http. Use its https URL.", e.url));
        }
    }
    for (i, r) in ag.auto_approve.iter().enumerate() {
        if !FUNCTIONS.contains(&r.function.as_str()) {
            p.push(format!("agents.auto_approve[{i}].function: {:?} is not a function. Use filter, correlate, fuse or quality.", r.function));
        }
        if r.gate.is_empty() {
            p.push(format!("agents.auto_approve[{i}].gate: empty. Name the command that must pass, for example [goat-processors, selftest]."));
        }
        for pk in &r.packs {
            if !pk.starts_with(&format!("{}-", r.function)) {
                p.push(format!("agents.auto_approve[{i}].packs: {pk:?} is not a {} pack.", r.function));
            }
        }
    }
    for (i, g) in ag.actions.iter().enumerate() {
        for a in &g.actions {
            if !["use_pack", "stop", "start", "approve", "reject", "revert"].contains(&a.as_str()) {
                p.push(format!("agents.actions[{i}].actions: {a:?} is not an action tool. Use use_pack, stop, start, approve, reject or revert."));
            }
        }
    }

    // Inputs.
    let has_input = c.inputs.fabric.is_some() || !c.inputs.udp.is_empty() || c.inputs.file.is_some();
    if !has_input {
        p.push("inputs: none. Add inputs.fabric (keys to subscribe to), inputs.udp or inputs.file.".into());
    }
    let prefix = c.output_prefix();
    if let Err(e) = check_key(&prefix, false) {
        p.push(format!("outputs.fabric.prefix: {prefix:?} {e}. Use `/`-separated words with no wildcards."));
    }
    if let Some(f) = &c.outputs.fabric {
        if let Some(peer) = &f.peer {
            if peer.is_empty() || peer.contains('/') || check_key(peer, false).is_err() {
                p.push(format!("outputs.fabric.peer: {peer:?} is not one key word. Write the identity the fabric grants this runner, for example its certificate's common name, with no `/` or wildcards."));
            }
        }
        if !(1..=86_400).contains(&f.trace_for_s) {
            p.push(format!("outputs.fabric.trace_for_s: {} is not 1 to 86400. Say how many seconds the trace is published for; it is never published without an end.", f.trace_for_s));
        }
        if !(1..=10 * 1024 * 1024).contains(&f.trace_max_bytes_per_s) {
            p.push(format!("outputs.fabric.trace_max_bytes_per_s: {} is not 1 to 10485760.", f.trace_max_bytes_per_s));
        }
        if !(1..=10_000).contains(&f.events_per_source_per_s) {
            p.push(format!("outputs.fabric.events_per_source_per_s: {} is not 1 to 10000.", f.events_per_source_per_s));
        }
        if !(100..=3_600_000).contains(&f.heartbeat_ms) {
            p.push(format!("outputs.fabric.heartbeat_ms: {} is not 100 to 3600000.", f.heartbeat_ms));
        }
    }
    if let Some(fi) = &c.inputs.fabric {
        if fi.keys.is_empty() {
            p.push("inputs.fabric.keys: empty. Add a key expression, for example `data/entity/track/**`.".into());
        }
        for (i, k) in fi.keys.iter().enumerate() {
            if let Err(e) = check_key(k, true) {
                p.push(format!("inputs.fabric.keys[{i}]: {k:?} {e}. Write a key expression such as `data/entity/track/**`."));
            } else if k.split('/').all(|c| c == "**" || c == "*") && k.contains("**") {
                p.push(format!("inputs.fabric.keys[{i}]: {k:?} subscribes to the whole fabric. Name the keys the reports come on, for example `data/entity/track/**`."));
            } else if c.outputs.fabric.is_some() && key_intersects(k, &format!("{prefix}/x")) {
                p.push(format!(
                    "inputs.fabric.keys[{i}]: {k:?} also matches the runner's own output prefix {prefix:?}, so the runner would read what it publishes. Narrow the key, or change outputs.fabric.prefix."
                ));
            }
        }
    }
    for (i, u) in c.inputs.udp.iter().enumerate() {
        if u.listen.parse::<SocketAddr>().is_err() {
            p.push(format!("inputs.udp[{i}].listen: {:?} is not an address. Write it as `<ip>:<port>`, for example `0.0.0.0:6000`.", u.listen));
        }
    }
    if let Some(f) = &c.inputs.file {
        if !(f.speed >= 0.0 && f.speed.is_finite()) {
            p.push(format!("inputs.file.speed: {} is not 0 or above. Use 1 for real time, a larger number to play faster, 0 for as fast as possible.", f.speed));
        }
        if c.clock == Clock::Wall {
            p.push("inputs.file: a file input needs `clock: input`, so that ticks follow the file's report times. Set `clock: input`.".into());
        }
    }
    p
}

/// A fabric locator: `<proto>/<host>:<port>`.
pub fn parse_locator(loc: &str) -> Result<(String, String, u16), String> {
    let (proto, rest) = loc.split_once('/').ok_or("no protocol")?;
    if proto != "tls" && proto != "tcp" && proto != "quic" {
        return Err(format!("protocol {proto:?} is not tls, tcp or quic"));
    }
    let rest = rest.split('#').next().unwrap_or(rest);
    let (host, port) = rest.rsplit_once(':').ok_or("no port")?;
    let port: u16 = port.parse().map_err(|_| format!("port {port:?} is not a number"))?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() {
        return Err("no host".into());
    }
    Ok((proto.to_string(), host.to_string(), port))
}

/// A key or key expression: non-empty `/`-separated chunks; wildcards only
/// when `wild`, and only as a whole chunk (`*` or `**`).
pub fn check_key(k: &str, wild: bool) -> Result<(), String> {
    if k.is_empty() || k.starts_with('/') || k.ends_with('/') {
        return Err("is empty or starts or ends with `/`".into());
    }
    for chunk in k.split('/') {
        if chunk.is_empty() {
            return Err("has an empty chunk (`//`)".into());
        }
        if chunk == "*" || chunk == "**" {
            if !wild {
                return Err("has a wildcard".into());
            }
            continue;
        }
        if chunk.contains(['*', '$', '?', '#']) {
            return Err(format!("has a reserved character in chunk {chunk:?}"));
        }
    }
    Ok(())
}

/// Whether a key expression (with `*` and `**` chunks) matches a plain key.
pub fn key_intersects(expr: &str, key: &str) -> bool {
    fn m(e: &[&str], k: &[&str]) -> bool {
        match (e.first(), k.first()) {
            (None, None) => true,
            (Some(&"**"), _) => m(&e[1..], k) || (!k.is_empty() && m(e, &k[1..])),
            (Some(&"*"), Some(_)) => m(&e[1..], &k[1..]),
            (Some(a), Some(b)) => a == b && m(&e[1..], &k[1..]),
            _ => false,
        }
    }
    let e: Vec<&str> = expr.split('/').collect();
    let k: Vec<&str> = key.split('/').collect();
    m(&e, &k)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_matching() {
        assert!(key_intersects("data/**", "data/processed/a/b/x"));
        assert!(key_intersects("data/*/track/**", "data/entity/track/s/1"));
        assert!(!key_intersects("data/entity/track/**", "data/processed/a/b/x"));
        assert!(key_intersects("**", "a"));
    }

    #[test]
    fn locators() {
        assert_eq!(parse_locator("tls/router:7447").unwrap().2, 7447);
        assert!(parse_locator("router:7447").is_err());
        assert!(parse_locator("tcp/router").is_err());
        assert_eq!(parse_locator("tcp/[::1]:7447").unwrap().1, "::1");
    }
}

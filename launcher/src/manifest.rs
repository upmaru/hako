use serde::Deserialize;
use serde_json::Value;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

pub const DEFAULT_HEALTHCHECK_HOST: &str = "127.0.0.1";
pub const DEFAULT_HEALTHCHECK_PORT: u16 = 4000;
pub const DEFAULT_HEALTHCHECK_PATH: &str = "/";
pub const DEFAULT_HEALTHCHECK_TIMEOUT_MS: u64 = 3000;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct HealthcheckConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_path")]
    pub path: String,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct StrictHealthcheckConfig {
    #[serde(default = "default_host")]
    host: String,
    #[serde(default = "default_port")]
    port: u16,
    #[serde(default = "default_path")]
    path: String,
    #[serde(default = "default_timeout_ms")]
    timeout_ms: u64,
}

impl Default for StrictHealthcheckConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            path: default_path(),
            timeout_ms: default_timeout_ms(),
        }
    }
}

impl From<StrictHealthcheckConfig> for HealthcheckConfig {
    fn from(value: StrictHealthcheckConfig) -> Self {
        Self {
            host: value.host,
            port: value.port,
            path: value.path,
            timeout_ms: value.timeout_ms,
        }
    }
}

impl Default for HealthcheckConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            path: default_path(),
            timeout_ms: default_timeout_ms(),
        }
    }
}

fn default_host() -> String {
    DEFAULT_HEALTHCHECK_HOST.to_string()
}

fn default_port() -> u16 {
    DEFAULT_HEALTHCHECK_PORT
}

fn default_path() -> String {
    DEFAULT_HEALTHCHECK_PATH.to_string()
}

fn default_timeout_ms() -> u64 {
    DEFAULT_HEALTHCHECK_TIMEOUT_MS
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct BeamManifest {
    pub schema_version: u32,
    pub release_name: String,
    pub release_vsn: String,
    pub erts_vsn: String,
    #[serde(default)]
    pub pre_start: Vec<String>,
    #[serde(default)]
    pub healthcheck: HealthcheckConfig,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecManifest {
    pub schema_version: u32,
    pub command: Option<Vec<String>>,
    pub workdir: Option<String>,
    pub pre_start: Vec<Vec<String>>,
    pub healthcheck: HealthcheckConfig,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawExecManifest {
    schema_version: u32,
    #[allow(dead_code)]
    runtime: String,
    #[serde(default)]
    command: Option<Vec<String>>,
    #[serde(default)]
    workdir: Option<String>,
    #[serde(default)]
    pre_start: Vec<Vec<String>>,
    #[serde(default)]
    healthcheck: StrictHealthcheckConfig,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Manifest {
    Beam(BeamManifest),
    Exec(ExecManifest),
}

impl Manifest {
    /// Loads and validates `hako.json`, failing clearly when the file does not
    /// exist or cannot be read, parsed, or validated.
    pub fn load_required(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path)
            .map_err(|err| format!("failed to read {}: {}", path.display(), err))?;

        Self::parse_str(&raw)
            .map_err(|err| format!("invalid manifest at {}: {}", path.display(), err))
    }

    /// Loads and validates `hako.json` if present. Returns `Ok(None)` when the
    /// file does not exist, and `Err(...)` if the file exists but cannot be
    /// read, parsed, or validated.
    pub fn load_optional(path: &Path) -> Result<Option<Self>, String> {
        if !path.exists() {
            return Ok(None);
        }

        Self::load_required(path).map(Some)
    }

    pub fn parse_str(raw: &str) -> Result<Self, String> {
        let value: Value =
            serde_json::from_str(raw).map_err(|err| format!("malformed JSON: {}", err))?;

        let obj = value
            .as_object()
            .ok_or_else(|| "manifest root must be a JSON object".to_string())?;

        let explicit_runtime = match obj.get("runtime") {
            None => None,
            Some(Value::String(rt)) => Some(rt.as_str()),
            Some(other) => {
                return Err(format!(
                    "manifest field \"runtime\" must be \"beam\" or \"exec\", got {}",
                    other
                ));
            }
        };

        match explicit_runtime {
            None | Some("beam") => {
                for field in ["command", "workdir"] {
                    if obj.contains_key(field) {
                        if explicit_runtime.is_none() {
                            return Err(format!(
                                "manifest contains exec-only field {:?} without \"runtime\": \"exec\" (set \"runtime\": \"exec\" for generic exec manifests)",
                                field
                            ));
                        } else {
                            return Err(format!(
                                "beam manifest cannot contain exec-only field {:?}",
                                field
                            ));
                        }
                    }
                }

                let manifest: BeamManifest = serde_json::from_value(value)
                    .map_err(|err| format!("invalid beam manifest: {}", err))?;
                manifest.validate()?;
                Ok(Manifest::Beam(manifest))
            }
            Some("exec") => {
                for field in ["release_name", "release_vsn", "erts_vsn"] {
                    if obj.contains_key(field) {
                        return Err(format!(
                            "exec manifest cannot contain beam-only field {:?}",
                            field
                        ));
                    }
                }

                let raw_exec: RawExecManifest = serde_json::from_value(value)
                    .map_err(|err| format!("invalid exec manifest: {}", err))?;
                let manifest = ExecManifest {
                    schema_version: raw_exec.schema_version,
                    command: raw_exec.command,
                    workdir: raw_exec.workdir,
                    pre_start: raw_exec.pre_start,
                    healthcheck: raw_exec.healthcheck.into(),
                    env: raw_exec.env,
                };
                manifest.validate()?;
                Ok(Manifest::Exec(manifest))
            }
            Some(other) => Err(format!(
                "unsupported manifest runtime {:?} (expected \"beam\" or \"exec\")",
                other
            )),
        }
    }

    pub fn healthcheck(&self) -> &HealthcheckConfig {
        match self {
            Manifest::Beam(m) => &m.healthcheck,
            Manifest::Exec(m) => &m.healthcheck,
        }
    }

    pub fn env(&self) -> &BTreeMap<String, String> {
        match self {
            Manifest::Beam(m) => &m.env,
            Manifest::Exec(m) => &m.env,
        }
    }

    #[allow(dead_code)]
    pub fn runtime_name(&self) -> &'static str {
        match self {
            Manifest::Beam(_) => "beam",
            Manifest::Exec(_) => "exec",
        }
    }
}

impl BeamManifest {
    pub fn validate(&self) -> Result<(), String> {
        validate_schema_version(self.schema_version)?;

        if self.release_name.trim().is_empty() {
            return Err("manifest field release_name must be non-empty".to_string());
        }

        if self.release_vsn.trim().is_empty() {
            return Err("manifest field release_vsn must be non-empty".to_string());
        }

        if self.erts_vsn.trim().is_empty() {
            return Err("manifest field erts_vsn must be non-empty".to_string());
        }

        for (idx, expr) in self.pre_start.iter().enumerate() {
            if expr.trim().is_empty() {
                return Err(format!("manifest pre_start[{}] must be non-empty", idx));
            }
        }

        validate_healthcheck(&self.healthcheck)?;
        validate_env(&self.env)?;

        Ok(())
    }
}

impl ExecManifest {
    pub fn validate(&self) -> Result<(), String> {
        validate_schema_version(self.schema_version)?;

        if let Some(argv) = &self.command {
            validate_argv("command", argv)?;
        }

        if let Some(workdir) = &self.workdir {
            if workdir.trim().is_empty() || !workdir.starts_with('/') || workdir.contains('\0') {
                return Err(format!(
                    "manifest field workdir must be an absolute path: {:?}",
                    workdir
                ));
            }
        }

        for (idx, argv) in self.pre_start.iter().enumerate() {
            validate_argv(&format!("pre_start[{}]", idx), argv)?;
        }

        validate_healthcheck(&self.healthcheck)?;
        validate_env(&self.env)?;

        Ok(())
    }
}

fn validate_schema_version(version: u32) -> Result<(), String> {
    if version != SUPPORTED_SCHEMA_VERSION {
        return Err(format!(
            "unsupported hako.json schema_version {} (supported: {})",
            version, SUPPORTED_SCHEMA_VERSION
        ));
    }
    Ok(())
}

fn validate_argv(field: &str, argv: &[String]) -> Result<(), String> {
    if argv.is_empty() {
        return Err(format!("manifest {} must be a non-empty argv array", field));
    }

    let bin = &argv[0];
    if bin.trim().is_empty() || !bin.starts_with('/') || bin.contains('\0') {
        return Err(format!(
            "manifest {}[0] must be a non-empty absolute executable path, got {:?}",
            field, bin
        ));
    }

    for (arg_idx, arg) in argv.iter().enumerate().skip(1) {
        if arg.contains('\0') {
            return Err(format!(
                "manifest {}[{}] cannot contain NUL bytes",
                field, arg_idx
            ));
        }
    }

    Ok(())
}

fn validate_healthcheck(hc: &HealthcheckConfig) -> Result<(), String> {
    if hc.host.trim().is_empty() || hc.host.contains(['\r', '\n', ' ']) {
        return Err(format!("manifest healthcheck.host is invalid: {:?}", hc.host));
    }

    if hc.port == 0 {
        return Err("manifest healthcheck.port must be in 1..=65535".to_string());
    }

    if !hc.path.starts_with('/') || hc.path.contains(['\r', '\n', ' ']) {
        return Err(format!(
            "manifest healthcheck.path must start with '/' and contain no whitespace: {:?}",
            hc.path
        ));
    }

    if hc.timeout_ms == 0 {
        return Err("manifest healthcheck.timeout_ms must be > 0".to_string());
    }

    Ok(())
}

fn validate_env(env_map: &BTreeMap<String, String>) -> Result<(), String> {
    for (k, v) in env_map {
        if k.is_empty() || k.contains(['=', '\0']) {
            return Err(format!(
                "manifest env key must be non-empty and cannot contain '=' or NUL: {:?}",
                k
            ));
        }
        if v.contains('\0') {
            return Err(format!(
                "manifest env value for {:?} cannot contain NUL bytes",
                k
            ));
        }
    }
    Ok(())
}

/// Inputs for deterministic five-step `hako.json` discovery.
#[derive(Debug, Clone)]
pub struct DiscoveryInputs {
    pub cli_config: Option<PathBuf>,
    pub env_config: Option<PathBuf>,
    pub cli_release_root: Option<PathBuf>,
    pub env_release_root: Option<PathBuf>,
    pub release_vsn_env: Option<String>,
    pub cwd: PathBuf,
    pub app_dir: PathBuf,
}

impl DiscoveryInputs {
    pub fn from_process(
        cli_config: Option<&Path>,
        cli_release_root: Option<&Path>,
    ) -> Self {
        Self {
            cli_config: cli_config.map(Path::to_path_buf),
            env_config: non_empty_env("HAKO_CONFIG").map(PathBuf::from),
            cli_release_root: cli_release_root.map(Path::to_path_buf),
            env_release_root: non_empty_env("RELEASE_ROOT").map(PathBuf::from),
            release_vsn_env: non_empty_env("RELEASE_VSN"),
            cwd: env::current_dir().unwrap_or_else(|_| PathBuf::from("/app")),
            app_dir: PathBuf::from("/app"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveredTarget {
    /// Step 1 (`--config`) or Step 2 (`HAKO_CONFIG`).
    ExplicitConfig {
        path: PathBuf,
        manifest: Manifest,
    },
    /// Step 3 (`--release-root` / `RELEASE_ROOT`) or Step 4 (auto-detected Mix release).
    BeamRelease {
        root: PathBuf,
        explicit_release_root: bool,
        manifest_path: Option<PathBuf>,
        manifest: Option<Manifest>,
    },
    /// Step 5 (generic `hako.json` in cwd or `/app`).
    GenericConfig {
        path: PathBuf,
        manifest: Manifest,
    },
    /// No manifest or Mix release discovered.
    None,
}

impl DiscoveredTarget {
    pub fn manifest(&self) -> Option<&Manifest> {
        match self {
            DiscoveredTarget::ExplicitConfig { manifest, .. } => Some(manifest),
            DiscoveredTarget::BeamRelease { manifest, .. } => manifest.as_ref(),
            DiscoveredTarget::GenericConfig { manifest, .. } => Some(manifest),
            DiscoveredTarget::None => None,
        }
    }
}

/// Resolves the active manifest / runtime target in the five-step order:
/// 1. `--config <PATH>`
/// 2. `HAKO_CONFIG`
/// 3. `--release-root` or `RELEASE_ROOT` (Mix release only; never falls through to 4 or 5)
/// 4. Auto-detected Mix release (`releases/start_erl.data`) in `cwd` or `/app`
/// 5. Generic `hako.json` in `cwd`, then `/app/hako.json`
pub fn discover(inputs: &DiscoveryInputs) -> Result<DiscoveredTarget, String> {
    // Step 1: --config <PATH>
    if let Some(path) = &inputs.cli_config {
        let manifest = Manifest::load_required(path)?;
        return Ok(DiscoveredTarget::ExplicitConfig {
            path: path.clone(),
            manifest,
        });
    }

    // Step 2: HAKO_CONFIG
    if let Some(path) = &inputs.env_config {
        let manifest = Manifest::load_required(path)?;
        return Ok(DiscoveredTarget::ExplicitConfig {
            path: path.clone(),
            manifest,
        });
    }

    // Step 3: --release-root or RELEASE_ROOT (never fall through to steps 4 or 5)
    if let Some(root) = inputs
        .cli_release_root
        .as_ref()
        .or(inputs.env_release_root.as_ref())
    {
        let root = canonicalize_or_keep(root);
        let (manifest_path, manifest) =
            load_release_manifest_optional(&root, inputs.release_vsn_env.as_deref())?;
        return Ok(DiscoveredTarget::BeamRelease {
            root,
            explicit_release_root: true,
            manifest_path,
            manifest,
        });
    }

    // Step 4: Auto-detected Mix release in cwd or /app
    for candidate in [&inputs.cwd, &inputs.app_dir] {
        if candidate.join("releases/start_erl.data").is_file() {
            let root = canonicalize_or_keep(candidate);
            let (manifest_path, manifest) =
                load_release_manifest_optional(&root, inputs.release_vsn_env.as_deref())?;
            return Ok(DiscoveredTarget::BeamRelease {
                root,
                explicit_release_root: false,
                manifest_path,
                manifest,
            });
        }
    }

    // Step 5: Generic hako.json in cwd, then /app/hako.json
    for candidate_dir in [&inputs.cwd, &inputs.app_dir] {
        let path = candidate_dir.join("hako.json");
        if path.exists() {
            let manifest = Manifest::load_required(&path)?;
            return Ok(DiscoveredTarget::GenericConfig { path, manifest });
        }
    }

    Ok(DiscoveredTarget::None)
}

fn load_release_manifest_optional(
    root: &Path,
    release_vsn_env: Option<&str>,
) -> Result<(Option<PathBuf>, Option<Manifest>), String> {
    let start_erl = root.join("releases/start_erl.data");
    if !start_erl.is_file() {
        return Ok((None, None));
    }

    let (_erts_vsn, start_erl_vsn) = crate::release::parse_start_erl_data(&start_erl)?;
    let release_vsn = release_vsn_env
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or(start_erl_vsn);
    let manifest_path = root.join("releases").join(&release_vsn).join("hako.json");
    match Manifest::load_optional(&manifest_path)? {
        Some(manifest) => Ok((Some(manifest_path), Some(manifest))),
        None => Ok((None, None)),
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key).ok().filter(|v| !v.is_empty())
}

fn canonicalize_or_keep(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn unique_tmp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "hako_manifest_test_{}_{}_{}",
            prefix,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_v010_beam_manifest_without_runtime_field() {
        let json = r#"{
            "schema_version": 1,
            "release_name": "my_app",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2.7",
            "pre_start": ["MyApp.Release.migrate()"],
            "healthcheck": { "host": "127.0.0.1", "port": 4000, "path": "/health", "timeout_ms": 2500 },
            "env": { "PHX_SERVER": "true" },
            "future_beam_field": "ignored"
        }"#;

        let manifest = Manifest::parse_str(json).expect("valid v0.1.0 beam manifest");
        match manifest {
            Manifest::Beam(m) => {
                assert_eq!(m.schema_version, 1);
                assert_eq!(m.release_name, "my_app");
                assert_eq!(m.pre_start, vec!["MyApp.Release.migrate()"]);
                assert_eq!(m.healthcheck.path, "/health");
                assert_eq!(m.healthcheck.timeout_ms, 2500);
                assert_eq!(m.env.get("PHX_SERVER").map(String::as_str), Some("true"));
            }
            Manifest::Exec(_) => panic!("expected beam manifest"),
        }
    }

    #[test]
    fn parses_valid_exec_manifest_with_command() {
        let json = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server", "--port", "8080"],
            "workdir": "/app",
            "pre_start": [["/app/bin/migrate", "up"]],
            "healthcheck": { "host": "127.0.0.1", "port": 8080, "path": "/health", "timeout_ms": 3000 },
            "env": { "RUST_LOG": "info" }
        }"#;

        let manifest = Manifest::parse_str(json).expect("valid exec manifest");
        match manifest {
            Manifest::Exec(m) => {
                assert_eq!(
                    m.command,
                    Some(vec![
                        "/app/bin/server".to_string(),
                        "--port".to_string(),
                        "8080".to_string()
                    ])
                );
                assert_eq!(m.workdir.as_deref(), Some("/app"));
                assert_eq!(
                    m.pre_start,
                    vec![vec!["/app/bin/migrate".to_string(), "up".to_string()]]
                );
                assert_eq!(m.healthcheck.port, 8080);
                assert_eq!(m.healthcheck.path, "/health");
                assert_eq!(m.env.get("RUST_LOG").map(String::as_str), Some("info"));
            }
            Manifest::Beam(_) => panic!("expected exec manifest"),
        }
    }

    #[test]
    fn parses_valid_exec_manifest_without_command() {
        let json = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "healthcheck": { "port": 8080, "path": "/health" },
            "env": { "LOG_LEVEL": "info" }
        }"#;

        let manifest = Manifest::parse_str(json).expect("valid exec manifest without command");
        match manifest {
            Manifest::Exec(m) => {
                assert_eq!(m.command, None);
                assert_eq!(m.workdir, None);
                assert!(m.pre_start.is_empty());
                assert_eq!(m.healthcheck.host, "127.0.0.1");
                assert_eq!(m.healthcheck.port, 8080);
                assert_eq!(m.healthcheck.path, "/health");
                assert_eq!(m.healthcheck.timeout_ms, 3000);
                assert_eq!(m.env.get("LOG_LEVEL").map(String::as_str), Some("info"));
            }
            Manifest::Beam(_) => panic!("expected exec manifest"),
        }
    }

    #[test]
    fn rejects_unknown_exec_fields_like_prestart_and_unknown_healthcheck_fields() {
        let json = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "prestart": [["/app/bin/migrate"]]
        }"#;
        let err = Manifest::parse_str(json).unwrap_err();
        assert!(err.contains("prestart"), "unexpected err: {}", err);

        let bad_hc = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "healthcheck": { "port": 8080, "timeout": 1000 }
        }"#;
        let err = Manifest::parse_str(bad_hc).unwrap_err();
        assert!(err.contains("timeout"), "unexpected err: {}", err);
    }

    #[test]
    fn rejects_relative_executable_paths_and_invalid_exec_fields() {
        let rel_cmd = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["python", "-m", "http.server"]
        }"#;
        let err = Manifest::parse_str(rel_cmd).unwrap_err();
        assert!(err.contains("absolute"), "unexpected err: {}", err);

        let empty_cmd = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": []
        }"#;
        let err = Manifest::parse_str(empty_cmd).unwrap_err();
        assert!(err.contains("non-empty"), "unexpected err: {}", err);

        let string_pre_start = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "pre_start": ["/app/bin/migrate"]
        }"#;
        let err = Manifest::parse_str(string_pre_start).unwrap_err();
        assert!(err.contains("invalid exec manifest"), "unexpected err: {}", err);

        let rel_pre_start = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "pre_start": [["migrate", "up"]]
        }"#;
        let err = Manifest::parse_str(rel_pre_start).unwrap_err();
        assert!(err.contains("absolute"), "unexpected err: {}", err);

        let rel_workdir = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "workdir": "relative/dir"
        }"#;
        let err = Manifest::parse_str(rel_workdir).unwrap_err();
        assert!(err.contains("workdir"), "unexpected err: {}", err);

        let bad_env = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "env": { "BAD=KEY": "1" }
        }"#;
        let err = Manifest::parse_str(bad_env).unwrap_err();
        assert!(err.contains("env key"), "unexpected err: {}", err);

        let empty_env = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "env": { "": "1" }
        }"#;
        let err = Manifest::parse_str(empty_env).unwrap_err();
        assert!(err.contains("env key"), "unexpected err: {}", err);
    }

    #[test]
    fn rejects_mixed_runtime_fields_and_missing_runtime_with_command() {
        let missing_rt = r#"{
            "schema_version": 1,
            "command": ["/app/bin/server"]
        }"#;
        let err = Manifest::parse_str(missing_rt).unwrap_err();
        assert!(
            err.contains("\"runtime\": \"exec\""),
            "expected guidance to set runtime=exec, got: {}",
            err
        );

        let beam_with_workdir = r#"{
            "schema_version": 1,
            "runtime": "beam",
            "release_name": "my_app",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2.7",
            "workdir": "/app"
        }"#;
        let err = Manifest::parse_str(beam_with_workdir).unwrap_err();
        assert!(err.contains("workdir"), "unexpected err: {}", err);

        let exec_with_beam = r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "release_name": "my_app"
        }"#;
        let err = Manifest::parse_str(exec_with_beam).unwrap_err();
        assert!(err.contains("release_name"), "unexpected err: {}", err);
    }

    #[test]
    fn rejects_unsupported_schema_version() {
        let json = r#"{
            "schema_version": 99,
            "release_name": "my_app",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2.7"
        }"#;

        let err = Manifest::parse_str(json).unwrap_err();
        assert!(err.contains("schema_version 99"), "unexpected err: {}", err);
    }

    #[test]
    fn rejects_malformed_json() {
        let err = Manifest::parse_str("{not valid json").unwrap_err();
        assert!(err.contains("malformed JSON"), "unexpected err: {}", err);
    }

    #[test]
    fn rejects_invalid_healthcheck_path() {
        let json = r#"{
            "schema_version": 1,
            "release_name": "my_app",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2.7",
            "healthcheck": { "host": "127.0.0.1", "port": 4000, "path": "health", "timeout_ms": 1000 }
        }"#;

        let err = Manifest::parse_str(json).unwrap_err();
        assert!(err.contains("healthcheck.path"), "unexpected err: {}", err);
    }

    #[test]
    fn discovery_follows_five_step_order_and_fails_closed() {
        let base = unique_tmp_dir("discovery");
        let cwd = base.join("cwd");
        let app_dir = base.join("app");
        let rel_dir = base.join("explicit_rel");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&app_dir).unwrap();
        fs::create_dir_all(&rel_dir).unwrap();

        let cli_cfg = base.join("cli.json");
        let env_cfg = base.join("env.json");
        fs::write(
            &cli_cfg,
            r#"{"schema_version": 1, "runtime": "exec", "command": ["/bin/cli"]}"#,
        )
        .unwrap();
        fs::write(
            &env_cfg,
            r#"{"schema_version": 1, "runtime": "exec", "command": ["/bin/env"]}"#,
        )
        .unwrap();
        fs::write(
            cwd.join("hako.json"),
            r#"{"schema_version": 1, "runtime": "exec", "command": ["/bin/cwd"]}"#,
        )
        .unwrap();
        fs::write(
            app_dir.join("hako.json"),
            r#"{"schema_version": 1, "runtime": "exec", "command": ["/bin/app"]}"#,
        )
        .unwrap();

        // Step 1: --config wins over everything
        let found = discover(&DiscoveryInputs {
            cli_config: Some(cli_cfg.clone()),
            env_config: Some(env_cfg.clone()),
            cli_release_root: Some(rel_dir.clone()),
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::ExplicitConfig {
                manifest: Manifest::Exec(ExecManifest { command: Some(ref c), .. }),
                ..
            } if c == &vec!["/bin/cli".to_string()]
        ));

        // Step 1 missing explicit path fails closed without falling back
        let missing = base.join("missing.json");
        let err = discover(&DiscoveryInputs {
            cli_config: Some(missing.clone()),
            env_config: Some(env_cfg.clone()),
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap_err();
        assert!(err.contains("missing.json"), "unexpected err: {}", err);

        // Step 2: HAKO_CONFIG wins over RELEASE_ROOT and generic files
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: Some(env_cfg.clone()),
            cli_release_root: Some(rel_dir.clone()),
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::ExplicitConfig {
                manifest: Manifest::Exec(ExecManifest { command: Some(ref c), .. }),
                ..
            } if c == &vec!["/bin/env".to_string()]
        ));

        // Step 2 missing HAKO_CONFIG fails closed
        let err = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: Some(missing),
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap_err();
        assert!(err.contains("missing.json"), "unexpected err: {}", err);

        // Step 3: RELEASE_ROOT without start_erl.data does NOT fall back to cwd/app hako.json
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: None,
            cli_release_root: None,
            env_release_root: Some(rel_dir.clone()),
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::BeamRelease {
                explicit_release_root: true,
                manifest: None,
                ..
            }
        ));

        // Step 5a: cwd/hako.json wins over app/hako.json when no Mix release exists
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: None,
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::GenericConfig {
                manifest: Manifest::Exec(ExecManifest { command: Some(ref c), .. }),
                ..
            } if c == &vec!["/bin/cwd".to_string()]
        ));

        // Step 5b: app/hako.json when cwd has none
        fs::remove_file(cwd.join("hako.json")).unwrap();
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: None,
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::GenericConfig {
                manifest: Manifest::Exec(ExecManifest { command: Some(ref c), .. }),
                ..
            } if c == &vec!["/bin/app".to_string()]
        ));

        // Step 4: auto-detected Mix release wins over Step 5 /app/hako.json
        fs::create_dir_all(cwd.join("releases/0.1.0")).unwrap();
        fs::write(cwd.join("releases/start_erl.data"), "15.2 0.1.0\n").unwrap();
        fs::write(
            cwd.join("releases/0.1.0/hako.json"),
            r#"{"schema_version": 1, "release_name": "auto_app", "release_vsn": "0.1.0", "erts_vsn": "15.2"}"#,
        )
        .unwrap();
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: None,
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::BeamRelease {
                explicit_release_root: false,
                manifest: Some(Manifest::Beam(BeamManifest { ref release_name, .. })),
                ..
            } if release_name == "auto_app"
        ));

        // Step 1/2 explicit exec manifest overrides an existing Mix release
        let found = discover(&DiscoveryInputs {
            cli_config: Some(cli_cfg),
            env_config: None,
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: cwd.clone(),
            app_dir: app_dir.clone(),
        })
        .unwrap();
        assert!(matches!(
            found,
            DiscoveredTarget::ExplicitConfig {
                manifest: Manifest::Exec(_),
                ..
            }
        ));

        // Empty directories return None
        let empty = base.join("empty");
        fs::create_dir_all(&empty).unwrap();
        let found = discover(&DiscoveryInputs {
            cli_config: None,
            env_config: None,
            cli_release_root: None,
            env_release_root: None,
            release_vsn_env: None,
            cwd: empty.clone(),
            app_dir: empty,
        })
        .unwrap();
        assert_eq!(found, DiscoveredTarget::None);

        let _ = fs::remove_dir_all(&base);
    }
}

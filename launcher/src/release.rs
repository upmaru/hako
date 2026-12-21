use crate::manifest::{BeamManifest, Manifest};
use std::collections::BTreeMap;
use std::env;
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static RUNTIME_CONFIG_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Distribution {
    Sname,
    Name,
    None,
}

impl Distribution {
    fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "sname" => Ok(Self::Sname),
            "name" => Ok(Self::Name),
            "none" => Ok(Self::None),
            other => Err(format!(
                "invalid RELEASE_DISTRIBUTION {:?}: expected \"sname\", \"name\", or \"none\"",
                other
            )),
        }
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::Sname => "sname",
            Self::Name => "name",
            Self::None => "none",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseLayout {
    pub release_root: PathBuf,
    pub release_name: String,
    pub release_vsn: String,
    pub erts_vsn: String,
    pub rel_vsn_dir: PathBuf,
    pub erlexec_path: PathBuf,
    pub release_tmp: PathBuf,
    pub release_cookie: Option<String>,
    pub release_mode: String,
    pub release_distribution: Distribution,
    pub release_node: String,
    pub release_boot_script: String,
    pub release_boot_script_clean: String,
    pub release_vm_args: PathBuf,
    pub release_vm_args_explicit: bool,
    pub release_prog: String,
    pub manifest: Option<BeamManifest>,
}

#[derive(Debug)]
pub struct Invocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub needs_epmd: bool,
    pub epmd_path: PathBuf,
    temp_files: Vec<PathBuf>,
}

impl Drop for Invocation {
    fn drop(&mut self) {
        for path in &self.temp_files {
            let _ = fs::remove_file(path);
        }
    }
}

impl ReleaseLayout {
    /// Discover the release root directory from CLI override, `RELEASE_ROOT`
    /// env var, current working directory, or `/app`.
    pub fn discover_root(cli_override: Option<&Path>) -> PathBuf {
        if let Some(path) = cli_override {
            return canonicalize_or_keep(path);
        }

        if let Some(env_root) = non_empty_env("RELEASE_ROOT") {
            return canonicalize_or_keep(Path::new(&env_root));
        }

        if let Ok(cwd) = env::current_dir() {
            if cwd.join("releases/start_erl.data").is_file() {
                return canonicalize_or_keep(&cwd);
            }
            let app = PathBuf::from("/app");
            if app.join("releases/start_erl.data").is_file() {
                return canonicalize_or_keep(&app);
            }
            return cwd;
        }

        PathBuf::from("/app")
    }

    pub fn load(cli_override: Option<&Path>) -> Result<Self, String> {
        Self::load_with_manifest(cli_override, None)
    }

    pub fn load_with_manifest(
        cli_override: Option<&Path>,
        manifest_override: Option<BeamManifest>,
    ) -> Result<Self, String> {
        let release_root = Self::discover_root(cli_override);
        let start_erl_path = release_root.join("releases/start_erl.data");
        let (erts_vsn, start_erl_vsn) = parse_start_erl_data(&start_erl_path)?;

        let release_vsn = non_empty_env("RELEASE_VSN").unwrap_or(start_erl_vsn);
        let rel_vsn_dir = release_root.join("releases").join(&release_vsn);
        if !rel_vsn_dir.is_dir() {
            return Err(format!(
                "release version directory does not exist: {}",
                rel_vsn_dir.display()
            ));
        }

        let manifest = match manifest_override {
            Some(beam) => Some(beam),
            None => {
                let manifest_path = rel_vsn_dir.join("hako.json");
                match Manifest::load_optional(&manifest_path)? {
                    Some(Manifest::Beam(beam)) => Some(beam),
                    Some(Manifest::Exec(_)) => {
                        return Err(format!(
                            "release manifest at {} specifies runtime \"exec\", expected \"beam\"",
                            manifest_path.display()
                        ));
                    }
                    None => None,
                }
            }
        };

        let erts_bin_dir = release_root.join(format!("erts-{}", erts_vsn)).join("bin");
        let erlexec_path = erts_bin_dir.join("erlexec");
        if !erlexec_path.is_file() {
            return Err(format!(
                "missing ERTS launcher binary at {} (RELEASE_ROOT={})",
                erlexec_path.display(),
                release_root.display()
            ));
        }

        let lookup = |key: &str| -> Option<String> {
            if let Some(val) = non_empty_env(key) {
                return Some(val);
            }
            manifest
                .as_ref()
                .and_then(|m| m.env.get(key))
                .filter(|v| !v.is_empty())
                .cloned()
        };

        let release_name = lookup("RELEASE_NAME")
            .or_else(|| manifest.as_ref().map(|m| m.release_name.clone()))
            .or_else(|| detect_rel_name(&rel_vsn_dir))
            .or_else(|| {
                release_root
                    .file_name()
                    .and_then(|s| s.to_str())
                    .map(ToOwned::to_owned)
            })
            .ok_or_else(|| {
                format!(
                    "could not determine RELEASE_NAME for {}",
                    release_root.display()
                )
            })?;

        let release_cookie = lookup("RELEASE_COOKIE").or_else(|| {
            let cookie_path = release_root.join("releases/COOKIE");
            fs::read_to_string(&cookie_path)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });

        let release_tmp = lookup("RELEASE_TMP")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(format!("/tmp/{}", release_name)));

        let release_mode = lookup("RELEASE_MODE").unwrap_or_else(|| "embedded".to_string());
        let release_distribution = Distribution::parse(
            lookup("RELEASE_DISTRIBUTION")
                .as_deref()
                .unwrap_or("sname"),
        )?;
        let release_node = lookup("RELEASE_NODE").unwrap_or_else(|| release_name.clone());
        let release_boot_script =
            lookup("RELEASE_BOOT_SCRIPT").unwrap_or_else(|| "start".to_string());
        let release_boot_script_clean =
            lookup("RELEASE_BOOT_SCRIPT_CLEAN").unwrap_or_else(|| "start_clean".to_string());

        let (release_vm_args, release_vm_args_explicit) = match lookup("RELEASE_VM_ARGS") {
            Some(path) => (PathBuf::from(path), true),
            None => (rel_vsn_dir.join("vm.args"), false),
        };

        let release_prog = lookup("RELEASE_PROG").unwrap_or_else(|| "hako".to_string());

        Ok(Self {
            release_root,
            release_name,
            release_vsn,
            erts_vsn,
            rel_vsn_dir,
            erlexec_path,
            release_tmp,
            release_cookie,
            release_mode,
            release_distribution,
            release_node,
            release_boot_script,
            release_boot_script_clean,
            release_vm_args,
            release_vm_args_explicit,
            release_prog,
            manifest,
        })
    }

    fn erts_bin_dir(&self) -> PathBuf {
        self.release_root.join(format!("erts-{}", self.erts_vsn)).join("bin")
    }

    pub fn build_start_invocation(&self) -> Result<Invocation, String> {
        let mut temp_files = Vec::new();
        let sys_config = self.prepare_sys_config(&mut temp_files)?;
        let boot_path = self.rel_vsn_dir.join(&self.release_boot_script);
        validate_boot_file(&boot_path)?;

        let mut env_map = self.base_env("start", &sys_config);
        // Best-effort private RELEASE_TMP setup; explicit temp file writes verify ownership/mode strictly.
        let _ = ensure_private_dir(&self.release_tmp);

        let mut args = vec!["-noshell".to_string()];

        let extra_erl_opts = self.lookup_env("ELIXIR_ERL_OPTIONS");
        if let Some(opts) = &extra_erl_opts {
            args.extend(split_erl_options(opts));
        }

        args.extend([
            "-s".to_string(),
            "elixir".to_string(),
            "start_cli".to_string(),
            "-mode".to_string(),
            self.release_mode.clone(),
        ]);

        if let Some(cookie) = &self.release_cookie {
            args.push("-setcookie".to_string());
            args.push(cookie.clone());
        }

        let mut needs_epmd = false;
        match self.release_distribution {
            Distribution::Sname => {
                args.push("-sname".to_string());
                args.push(self.release_node.clone());
                needs_epmd = true;
            }
            Distribution::Name => {
                args.push("-name".to_string());
                args.push(self.release_node.clone());
                needs_epmd = true;
            }
            Distribution::None => {}
        }

        let epmd_path = self.erts_bin_dir().join("epmd");
        if needs_epmd {
            let vm_args_content = fs::read_to_string(&self.release_vm_args).unwrap_or_default();
            let erl_opts_str = extra_erl_opts.as_deref().unwrap_or("");
            let epmd_configured_externally = has_epmd_flag(&vm_args_content)
                || has_epmd_flag(erl_opts_str)
                || !epmd_path.is_file();

            if epmd_configured_externally {
                needs_epmd = false;
            } else {
                // Start epmd directly without /bin/sh and instruct erlexec not to invoke system("/bin/sh -c epmd -daemon").
                args.push("-start_epmd".to_string());
                args.push("false".to_string());
            }
        }

        args.push("-config".to_string());
        args.push(sys_config);

        args.push("-boot".to_string());
        args.push(boot_path.to_string_lossy().into_owned());

        args.push("-boot_var".to_string());
        args.push("RELEASE_LIB".to_string());
        args.push(self.release_root.join("lib").to_string_lossy().into_owned());

        self.append_vm_args(&mut args)?;

        args.push("-extra".to_string());
        args.push("--no-halt".to_string());

        // Populate default manifest env entries without clobbering runtime env.
        self.apply_manifest_env_defaults(&mut env_map);

        Ok(Invocation {
            program: self.erlexec_path.clone(),
            args,
            env: env_map,
            needs_epmd,
            epmd_path,
            temp_files,
        })
    }

    pub fn build_eval_invocation(
        &self,
        expr: &str,
        extra_args: &[String],
    ) -> Result<Invocation, String> {
        if expr.trim().is_empty() {
            return Err("eval expression must be non-empty".to_string());
        }

        let mut temp_files = Vec::new();
        let sys_config = self.prepare_sys_config(&mut temp_files)?;
        let boot_path = self.rel_vsn_dir.join(&self.release_boot_script_clean);
        validate_boot_file(&boot_path)?;

        let mut env_map = self.base_env("eval", &sys_config);
        let _ = ensure_private_dir(&self.release_tmp);

        let mut args = vec!["-noshell".to_string()];

        if let Some(opts) = self.lookup_env("ELIXIR_ERL_OPTIONS") {
            args.extend(split_erl_options(&opts));
        }

        args.extend([
            "-s".to_string(),
            "elixir".to_string(),
            "start_cli".to_string(),
        ]);

        if let Some(cookie) = &self.release_cookie {
            args.push("-setcookie".to_string());
            args.push(cookie.clone());
        }

        args.push("-config".to_string());
        args.push(sys_config);

        args.push("-boot".to_string());
        args.push(boot_path.to_string_lossy().into_owned());

        args.push("-boot_var".to_string());
        args.push("RELEASE_LIB".to_string());
        args.push(self.release_root.join("lib").to_string_lossy().into_owned());

        self.append_eval_vm_args(&mut args, &mut temp_files)?;

        args.push("-extra".to_string());
        args.push("--eval".to_string());
        args.push(expr.to_string());
        args.push("--".to_string());
        args.extend(extra_args.iter().cloned());

        self.apply_manifest_env_defaults(&mut env_map);

        Ok(Invocation {
            program: self.erlexec_path.clone(),
            args,
            env: env_map,
            needs_epmd: false,
            epmd_path: self.erts_bin_dir().join("epmd"),
            temp_files,
        })
    }

    fn append_eval_vm_args(
        &self,
        args: &mut Vec<String>,
        temp_files: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        if let Some(eval_vm_args) = self.lookup_env("RELEASE_EVAL_VM_ARGS") {
            let path = PathBuf::from(&eval_vm_args);
            if !path.is_file() {
                return Err(format!(
                    "RELEASE_EVAL_VM_ARGS file does not exist: {}",
                    path.display()
                ));
            }
            args.push("-args_file".to_string());
            args.push(eval_vm_args);
            return Ok(());
        }

        if !self.release_vm_args.is_file() {
            return if self.release_vm_args_explicit {
                Err(format!(
                    "RELEASE_VM_ARGS file does not exist: {}",
                    self.release_vm_args.display()
                ))
            } else {
                Ok(())
            };
        }

        let raw = fs::read_to_string(&self.release_vm_args).map_err(|err| {
            format!(
                "failed to read vm.args {}: {}",
                self.release_vm_args.display(),
                err
            )
        })?;

        if let Some(sanitized) = strip_vm_args_distribution(&raw) {
            let eval_args_path = write_secure_temp_file(
                &self.release_tmp,
                &format!("{}-eval", self.release_name),
                ".vm.args",
                sanitized.as_bytes(),
            )?;
            args.push("-args_file".to_string());
            args.push(eval_args_path.to_string_lossy().into_owned());
            temp_files.push(eval_args_path);
        } else {
            args.push("-args_file".to_string());
            args.push(self.release_vm_args.to_string_lossy().into_owned());
        }
        Ok(())
    }

    fn append_vm_args(&self, args: &mut Vec<String>) -> Result<(), String> {
        if self.release_vm_args.is_file() {
            args.push("-args_file".to_string());
            args.push(self.release_vm_args.to_string_lossy().into_owned());
            Ok(())
        } else if self.release_vm_args_explicit {
            Err(format!(
                "RELEASE_VM_ARGS file does not exist: {}",
                self.release_vm_args.display()
            ))
        } else {
            Ok(())
        }
    }

    fn prepare_sys_config(&self, temp_files: &mut Vec<PathBuf>) -> Result<String, String> {
        let default_base = self
            .lookup_env("RELEASE_SYS_CONFIG")
            .map(|s| s.strip_suffix(".config").unwrap_or(&s).to_string())
            .unwrap_or_else(|| self.rel_vsn_dir.join("sys").to_string_lossy().into_owned());

        let source_file = format!("{}.config", default_base);
        let content = fs::read_to_string(&source_file)
            .map_err(|err| format!("failed to read release sys.config {}: {}", source_file, err))?;

        if content.contains("RUNTIME_CONFIG=true") {
            let runtime_file = write_secure_temp_file(
                &self.release_tmp,
                &format!("{}-{}-runtime", self.release_name, self.release_vsn),
                ".config",
                content.as_bytes(),
            )?;
            let runtime_base = runtime_file
                .to_string_lossy()
                .strip_suffix(".config")
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| runtime_file.to_string_lossy().into_owned());
            temp_files.push(runtime_file);
            Ok(runtime_base)
        } else {
            Ok(default_base)
        }
    }

    fn base_env(&self, command: &str, sys_config: &str) -> BTreeMap<String, String> {
        let mut env_map = BTreeMap::new();
        env_map.insert(
            "ROOTDIR".to_string(),
            self.release_root.to_string_lossy().into_owned(),
        );
        env_map.insert(
            "BINDIR".to_string(),
            self.erts_bin_dir().to_string_lossy().into_owned(),
        );
        env_map.insert("EMU".to_string(), "beam".to_string());
        env_map.insert("PROGNAME".to_string(), "erl".to_string());
        env_map.insert(
            "RELEASE_ROOT".to_string(),
            self.release_root.to_string_lossy().into_owned(),
        );
        env_map.insert("RELEASE_NAME".to_string(), self.release_name.clone());
        env_map.insert("RELEASE_VSN".to_string(), self.release_vsn.clone());
        env_map.insert("RELEASE_COMMAND".to_string(), command.to_string());
        env_map.insert("RELEASE_PROG".to_string(), self.release_prog.clone());
        env_map.insert(
            "RELEASE_TMP".to_string(),
            self.release_tmp.to_string_lossy().into_owned(),
        );
        env_map.insert("RELEASE_MODE".to_string(), self.release_mode.clone());
        env_map.insert(
            "RELEASE_DISTRIBUTION".to_string(),
            self.release_distribution.as_str().to_string(),
        );
        env_map.insert("RELEASE_NODE".to_string(), self.release_node.clone());
        env_map.insert(
            "RELEASE_BOOT_SCRIPT".to_string(),
            self.release_boot_script.clone(),
        );
        env_map.insert(
            "RELEASE_BOOT_SCRIPT_CLEAN".to_string(),
            self.release_boot_script_clean.clone(),
        );
        env_map.insert(
            "RELEASE_VM_ARGS".to_string(),
            self.release_vm_args.to_string_lossy().into_owned(),
        );
        env_map.insert("RELEASE_SYS_CONFIG".to_string(), sys_config.to_string());
        if let Some(cookie) = &self.release_cookie {
            env_map.insert("RELEASE_COOKIE".to_string(), cookie.clone());
        }
        env_map
    }

    fn apply_manifest_env_defaults(&self, env_map: &mut BTreeMap<String, String>) {
        if let Some(manifest) = &self.manifest {
            for (k, v) in &manifest.env {
                if env::var_os(k).is_none() && !env_map.contains_key(k) {
                    env_map.insert(k.clone(), v.clone());
                }
            }
        }
    }

    fn lookup_env(&self, key: &str) -> Option<String> {
        if let Some(val) = non_empty_env(key) {
            return Some(val);
        }
        self.manifest
            .as_ref()
            .and_then(|m| m.env.get(key))
            .filter(|v| !v.is_empty())
            .cloned()
    }
}

impl Invocation {
    pub fn epmd_port(&self) -> u16 {
        self.env
            .get("ERL_EPMD_PORT")
            .cloned()
            .or_else(|| env::var("ERL_EPMD_PORT").ok())
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|&p| p > 0)
            .unwrap_or(4369)
    }

    /// Starts `epmd -daemon` directly (without `/bin/sh`) when distribution is
    /// enabled and `epmd` is not already listening.
    pub fn ensure_epmd(&self) -> Result<(), String> {
        if !self.needs_epmd {
            return Ok(());
        }

        let port = self.epmd_port();
        let addr = SocketAddr::from(([127, 0, 0, 1], port));

        if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
            return Ok(());
        }

        let mut epmd_cmd = Command::new(&self.epmd_path);
        epmd_cmd
            .arg("-daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit());
        for (k, v) in &self.env {
            epmd_cmd.env(k, v);
        }

        let status = epmd_cmd.status().map_err(|err| {
            format!(
                "failed to start epmd daemon at {}: {}",
                self.epmd_path.display(),
                err
            )
        })?;

        if !status.success() {
            // Another process may have started epmd concurrently.
            if TcpStream::connect_timeout(&addr, Duration::from_millis(50)).is_ok() {
                return Ok(());
            }
            return Err(format!(
                "epmd -daemon ({}) exited with status {}",
                self.epmd_path.display(),
                status
            ));
        }

        // Wait briefly for epmd to bind its listening socket.
        for _ in 0..20 {
            if TcpStream::connect_timeout(&addr, Duration::from_millis(25)).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        Ok(())
    }

    pub fn to_command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args);
        for (k, v) in &self.env {
            cmd.env(k, v);
        }
        cmd
    }
}

pub fn parse_start_erl_data(path: &Path) -> Result<(String, String), String> {
    let raw = fs::read_to_string(path).map_err(|err| {
        format!(
            "failed to read {}: {} (is RELEASE_ROOT pointing to an Elixir Mix release?)",
            path.display(),
            err
        )
    })?;

    let mut parts = raw.split_whitespace();
    let erts_vsn = parts
        .next()
        .ok_or_else(|| format!("malformed {}: missing ERTS version", path.display()))?;
    let release_vsn = parts
        .next()
        .ok_or_else(|| format!("malformed {}: missing release version", path.display()))?;

    Ok((erts_vsn.to_string(), release_vsn.to_string()))
}

fn validate_boot_file(boot_base: &Path) -> Result<(), String> {
    let boot_file = PathBuf::from(format!("{}.boot", boot_base.display()));
    if !boot_file.is_file() {
        return Err(format!(
            "missing release boot script: {}",
            boot_file.display()
        ));
    }
    Ok(())
}

fn detect_rel_name(rel_vsn_dir: &Path) -> Option<String> {
    let entries = fs::read_dir(rel_vsn_dir).ok()?;
    let mut names: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("rel") {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .map(ToOwned::to_owned)
            } else {
                None
            }
        })
        .collect();
    if names.len() == 1 {
        names.pop()
    } else {
        None
    }
}

fn ensure_private_dir(dir: &Path) -> Result<(), String> {
    match DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if let Some(parent) = dir.parent() {
                if !parent.as_os_str().is_empty() && !parent.exists() {
                    ensure_private_dir(parent)?;
                }
            }
            match DirBuilder::new().mode(0o700).create(dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => {
                    return Err(format!(
                        "cannot create private RELEASE_TMP directory {}: {}",
                        dir.display(),
                        e
                    ));
                }
            }
        }
        Err(err) => {
            return Err(format!(
                "cannot create private RELEASE_TMP directory {}: {}",
                dir.display(),
                err
            ));
        }
    }

    let meta = fs::symlink_metadata(dir).map_err(|err| {
        format!(
            "cannot inspect RELEASE_TMP directory {}: {}",
            dir.display(),
            err
        )
    })?;

    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err(format!(
            "refusing to use RELEASE_TMP {}: path must be a real directory, not a symlink",
            dir.display()
        ));
    }

    let euid = unsafe { libc::geteuid() };
    if meta.uid() != euid {
        return Err(format!(
            "refusing to use RELEASE_TMP {}: owned by uid {} (expected uid {})",
            dir.display(),
            meta.uid(),
            euid
        ));
    }

    let mode = meta.mode() & 0o777;
    if (mode & 0o022) != 0 {
        return Err(format!(
            "refusing to use RELEASE_TMP {}: mode {:04o} is group- or world-writable (expected 0700)",
            dir.display(),
            mode
        ));
    }

    Ok(())
}

fn random_hex_token() -> String {
    let mut bytes = [0u8; 16];
    let filled = fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .is_ok();

    if !filled {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let pid = std::process::id() as u64;
        let seq = RUNTIME_CONFIG_SEQ.fetch_add(1, Ordering::Relaxed);
        bytes[0..8].copy_from_slice(&(nanos as u64).to_le_bytes());
        bytes[8..16].copy_from_slice(&(pid ^ seq.rotate_left(17)).to_le_bytes());
    }

    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{:02x}", b);
    }
    hex
}

fn write_secure_temp_file(
    dir: &Path,
    prefix: &str,
    suffix: &str,
    contents: &[u8],
) -> Result<PathBuf, String> {
    ensure_private_dir(dir)?;

    for _ in 0..16 {
        let candidate = dir.join(format!("{}-{}{}", prefix, random_hex_token(), suffix));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&candidate)
        {
            Ok(mut file) => {
                file.write_all(contents).map_err(|err| {
                    let _ = fs::remove_file(&candidate);
                    format!("failed to write {}: {}", candidate.display(), err)
                })?;
                return Ok(candidate);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "failed to securely create {}: {}",
                    candidate.display(),
                    err
                ));
            }
        }
    }

    Err(format!(
        "failed to allocate unique temporary file under {}",
        dir.display()
    ))
}

#[derive(Debug)]
struct VmArgToken {
    start: usize,
    end: usize,
    value: String,
    was_quoted: bool,
}

fn tokenize_vm_args_line(line: &str) -> Vec<VmArgToken> {
    let bytes = line.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut tokens = Vec::new();

    while i < len {
        while i < len && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= len || bytes[i] == b'#' {
            break;
        }

        let start = i;
        let mut value = String::new();
        let mut was_quoted = false;
        let mut quote: Option<u8> = None;

        while i < len {
            let b = bytes[i];
            match quote {
                Some(q) => {
                    if b == b'\\' && q == b'"' && i + 1 < len {
                        i += 1;
                        let ch = line[i..].chars().next().unwrap();
                        value.push(ch);
                        i += ch.len_utf8();
                    } else if b == q {
                        quote = None;
                        i += 1;
                    } else {
                        let ch = line[i..].chars().next().unwrap();
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
                None => {
                    if b.is_ascii_whitespace() || b == b'#' {
                        break;
                    } else if b == b'"' || b == b'\'' {
                        was_quoted = true;
                        quote = Some(b);
                        i += 1;
                    } else if b == b'\\' && i + 1 < len {
                        i += 1;
                        let ch = line[i..].chars().next().unwrap();
                        value.push(ch);
                        i += ch.len_utf8();
                    } else {
                        let ch = line[i..].chars().next().unwrap();
                        value.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
        }

        tokens.push(VmArgToken {
            start,
            end: i,
            value,
            was_quoted,
        });
    }

    tokens
}

fn strip_vm_args_distribution(raw: &str) -> Option<String> {
    let mut modified = false;
    let mut skip_next_node_arg = false;
    let mut env_args_remaining: usize = 0;
    let mut out = String::with_capacity(raw.len());

    for segment in raw.split_inclusive('\n') {
        let (line, ending) = match segment.strip_suffix('\n') {
            Some(l) => match l.strip_suffix('\r') {
                Some(l_cr) => (l_cr, "\r\n"),
                None => (l, "\n"),
            },
            None => (segment, ""),
        };

        let tokens = tokenize_vm_args_line(line);
        let mut remove_spans: Vec<(usize, usize)> = Vec::new();

        for tok in &tokens {
            if skip_next_node_arg {
                remove_spans.push((tok.start, tok.end));
                skip_next_node_arg = false;
                modified = true;
                continue;
            }

            if env_args_remaining > 0 {
                env_args_remaining -= 1;
                continue;
            }

            if !tok.was_quoted && tok.value == "-env" {
                env_args_remaining = 2;
                continue;
            }

            if !tok.was_quoted && (tok.value == "-sname" || tok.value == "-name") {
                remove_spans.push((tok.start, tok.end));
                skip_next_node_arg = true;
                modified = true;
            }
        }

        if remove_spans.is_empty() {
            out.push_str(line);
            out.push_str(ending);
        } else {
            let mut rebuilt = String::with_capacity(line.len());
            let mut cursor = 0;
            for (s, e) in remove_spans {
                let mut trim_start = s;
                // Collapse leading whitespace directly preceding the removed token
                // when there is already text before it, or trailing whitespace when at line start.
                let mut trim_end = e;
                while trim_end < line.len() && line.as_bytes()[trim_end].is_ascii_whitespace() {
                    trim_end += 1;
                }
                if cursor < trim_start {
                    rebuilt.push_str(&line[cursor..trim_start]);
                } else {
                    trim_start = cursor;
                    let _ = trim_start;
                }
                cursor = trim_end;
            }
            if cursor < line.len() {
                rebuilt.push_str(&line[cursor..]);
            }
            let cleaned = rebuilt.trim_end_matches([' ', '\t']);
            if !cleaned.is_empty() {
                out.push_str(cleaned);
                out.push_str(ending);
            }
        }
    }

    if modified {
        Some(out)
    } else {
        None
    }
}

fn has_epmd_flag(text: &str) -> bool {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        for tok in trimmed.split_whitespace() {
            if tok == "-start_epmd" || tok == "-no_epmd" {
                return true;
            }
        }
    }
    false
}

fn split_erl_options(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;

    for ch in raw.chars() {
        if escaped {
            cur.push(ch);
            escaped = false;
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else {
                cur.push(ch);
            }
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '\\' => escaped = true,
                _ => cur.push(ch),
            }
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '\\' => escaped = true,
            c if c.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            c => cur.push(c),
        }
    }

    if !cur.is_empty() {
        out.push(cur);
    }
    out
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
    use std::time::UNIX_EPOCH;

    fn unique_tmp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = env::temp_dir().join(format!(
            "hako_release_test_{}_{}_{}",
            prefix,
            std::process::id(),
            nanos
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_fake_release(root: &Path, runtime_config: bool, hako_json: Option<&str>) {
        let vsn_dir = root.join("releases/0.1.0");
        let erts_bin = root.join("erts-15.2/bin");
        fs::create_dir_all(&vsn_dir).unwrap();
        fs::create_dir_all(&erts_bin).unwrap();
        fs::create_dir_all(root.join("lib")).unwrap();

        fs::write(root.join("releases/start_erl.data"), "15.2 0.1.0\n").unwrap();
        fs::write(root.join("releases/COOKIE"), "testcookie\n").unwrap();
        fs::write(vsn_dir.join("start.boot"), b"").unwrap();
        fs::write(vsn_dir.join("start_clean.boot"), b"").unwrap();
        fs::write(vsn_dir.join("vm.args"), "## empty\n").unwrap();
        fs::write(
            vsn_dir.join("sys.config"),
            format!(
                "%% coding: utf-8\n%% RUNTIME_CONFIG={}\n[].\n",
                runtime_config
            ),
        )
        .unwrap();
        fs::write(erts_bin.join("erlexec"), b"").unwrap();

        if let Some(json) = hako_json {
            fs::write(vsn_dir.join("hako.json"), json).unwrap();
        }
    }

    #[test]
    fn loads_valid_release_and_handles_runtime_config_true() {
        let dir = unique_tmp_dir("runtime_true");
        let priv_tmp = dir.join("rel_tmp");
        let manifest = format!(
            r#"{{
            "schema_version": 1,
            "release_name": "demo",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2",
            "pre_start": ["Demo.Release.migrate()"],
            "healthcheck": {{ "host": "127.0.0.1", "port": 4000, "path": "/health", "timeout_ms": 2000 }},
            "env": {{ "CUSTOM_FROM_MANIFEST": "yes", "RELEASE_TMP": {:?} }}
        }}"#,
            priv_tmp.to_str().unwrap()
        );
        make_fake_release(&dir, true, Some(&manifest));

        let layout = ReleaseLayout::load(Some(&dir)).expect("layout should load");
        assert_eq!(layout.release_name, "demo");
        assert_eq!(layout.release_vsn, "0.1.0");
        assert_eq!(layout.erts_vsn, "15.2");
        assert_eq!(layout.release_cookie.as_deref(), Some("testcookie"));

        let inv = layout
            .build_start_invocation()
            .expect("start invocation should build");
        let sys_cfg = inv.env.get("RELEASE_SYS_CONFIG").unwrap();
        assert!(
            sys_cfg.contains("-runtime-"),
            "expected copied runtime sys.config path, got: {}",
            sys_cfg
        );
        let cfg_file = PathBuf::from(format!("{}.config", sys_cfg));
        assert!(cfg_file.is_file());
        assert_eq!(fs::symlink_metadata(&cfg_file).unwrap().mode() & 0o777, 0o600);
        assert_eq!(
            inv.env.get("CUSTOM_FROM_MANIFEST").map(String::as_str),
            Some("yes")
        );
        assert!(inv.args.contains(&"-boot".to_string()));
        assert!(inv.args.contains(&"--no-halt".to_string()));

        // Dropping Invocation cleans up the generated temporary runtime config file.
        drop(inv);
        assert!(!cfg_file.exists(), "temporary runtime config should be removed on drop");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_missing_start_erl_data() {
        let dir = unique_tmp_dir("missing_start_erl");
        let err = ReleaseLayout::load(Some(&dir)).unwrap_err();
        assert!(err.contains("start_erl.data"), "unexpected err: {}", err);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_missing_erlexec() {
        let dir = unique_tmp_dir("missing_erlexec");
        make_fake_release(&dir, false, None);
        fs::remove_file(dir.join("erts-15.2/bin/erlexec")).unwrap();

        let err = ReleaseLayout::load(Some(&dir)).unwrap_err();
        assert!(err.contains("erlexec"), "unexpected err: {}", err);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_malformed_hako_json() {
        let dir = unique_tmp_dir("malformed_manifest");
        make_fake_release(&dir, false, Some("{bad json"));

        let err = ReleaseLayout::load(Some(&dir)).unwrap_err();
        assert!(err.contains("invalid manifest"), "unexpected err: {}", err);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_elixir_erl_options_with_quotes() {
        let parts = split_erl_options("+sbt db -env FOO \"bar baz\" 'qux quux'");
        assert_eq!(parts, vec!["+sbt", "db", "-env", "FOO", "bar baz", "qux quux"]);
    }

    #[test]
    fn eval_strips_distribution_flags_from_vm_args() {
        let dir = unique_tmp_dir("eval_vm_args");
        let priv_tmp = dir.join("eval_tmp");
        let manifest = format!(
            r#"{{
            "schema_version": 1,
            "release_name": "eval_demo",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2",
            "env": {{ "RELEASE_TMP": {:?} }}
        }}"#,
            priv_tmp.to_str().unwrap()
        );
        make_fake_release(&dir, false, Some(&manifest));
        fs::write(
            dir.join("releases/0.1.0/vm.args"),
            "## comment\n+Q 65536\n-sname my_running_node\n-env FOO bar\n",
        )
        .unwrap();

        let layout = ReleaseLayout::load(Some(&dir)).unwrap();
        let inv = layout.build_eval_invocation("1 + 1", &[]).unwrap();

        let args_file_idx = inv
            .args
            .iter()
            .position(|a| a == "-args_file")
            .expect("eval should still pass -args_file");
        let eval_args_path = PathBuf::from(&inv.args[args_file_idx + 1]);
        assert!(eval_args_path.to_string_lossy().ends_with(".vm.args"));
        let eval_meta = fs::symlink_metadata(&eval_args_path).unwrap();
        assert_eq!(eval_meta.mode() & 0o777, 0o600);

        let sanitized = fs::read_to_string(&eval_args_path).unwrap();
        assert!(sanitized.contains("+Q 65536"));
        assert!(sanitized.contains("-env FOO bar"));
        assert!(!sanitized.contains("-sname"));
        assert!(!sanitized.contains("my_running_node"));

        // Dropping Invocation removes the sanitized eval vm.args file.
        drop(inv);
        assert!(!eval_args_path.exists(), "sanitized eval vm.args should be removed on drop");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strip_vm_args_preserves_quoted_values_comments_and_env_values() {
        let vm_args = "\
## comment -sname ignored
-env NOTE \"use -name here\"
-env SINGLE 'use -sname here'
-env FLAG -name
+Q 65536 # inline -sname comment
";
        assert_eq!(strip_vm_args_distribution(vm_args), None);

        let mixed = "-sname live_node -env NOTE \"use -name here\" # keep -name comment\n";
        let sanitized = strip_vm_args_distribution(mixed).expect("should strip top-level -sname");
        assert_eq!(
            sanitized,
            "-env NOTE \"use -name here\" # keep -name comment\n"
        );
    }

    #[test]
    fn secure_temp_file_rejects_symlink_and_world_writable_dirs() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = unique_tmp_dir("secure_tmp");

        // 1. Symlinked RELEASE_TMP must be rejected
        let real_target = dir.join("real");
        fs::create_dir(&real_target).unwrap();
        fs::set_permissions(&real_target, fs::Permissions::from_mode(0o700)).unwrap();
        let sym_tmp = dir.join("sym_tmp");
        symlink(&real_target, &sym_tmp).unwrap();

        let err = write_secure_temp_file(&sym_tmp, "p", ".cfg", b"hi").unwrap_err();
        assert!(err.contains("symlink"), "unexpected err: {}", err);

        // 2. World-writable RELEASE_TMP must be rejected
        let open_tmp = dir.join("open_tmp");
        fs::create_dir(&open_tmp).unwrap();
        fs::set_permissions(&open_tmp, fs::Permissions::from_mode(0o777)).unwrap();

        let err = write_secure_temp_file(&open_tmp, "p", ".cfg", b"hi").unwrap_err();
        assert!(err.contains("writable"), "unexpected err: {}", err);

        // 3. Fresh RELEASE_TMP is created 0700 with 0600 files
        let priv_tmp = dir.join("priv_tmp");
        let file_path = write_secure_temp_file(&priv_tmp, "p", ".cfg", b"secret").unwrap();
        assert_eq!(fs::symlink_metadata(&priv_tmp).unwrap().mode() & 0o777, 0o700);
        assert_eq!(fs::symlink_metadata(&file_path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&file_path).unwrap(), b"secret");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn epmd_port_resolves_from_manifest_env() {
        let dir = unique_tmp_dir("epmd_manifest_port");
        let manifest = r#"{
            "schema_version": 1,
            "release_name": "demo",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2",
            "env": { "ERL_EPMD_PORT": "4370" }
        }"#;
        make_fake_release(&dir, false, Some(manifest));

        let layout = ReleaseLayout::load(Some(&dir)).unwrap();
        let inv = layout.build_start_invocation().unwrap();
        assert_eq!(inv.epmd_port(), 4370);
        assert_eq!(inv.env.get("ERL_EPMD_PORT").map(String::as_str), Some("4370"));

        let _ = fs::remove_dir_all(&dir);
    }
}

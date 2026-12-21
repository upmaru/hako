use std::env;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn hako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_hako"))
}

fn unique_tmp_dir(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = env::temp_dir().join(format!(
        "hako_exec_int_{}_{}_{}",
        name,
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_executable_script(path: &Path, body: &str) {
    fs::write(path, format!("#!/bin/sh\n{}", body)).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn spawn_one_shot_http(expected_path: &'static str, status_line: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let resp = if req.starts_with(&format!("GET {} HTTP/1.1", expected_path)) {
                format!("{}\r\nContent-Length: 2\r\n\r\nok", status_line)
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_string()
            };
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        }
    });
    port
}

#[test]
fn validate_subcommand_accepts_valid_and_rejects_invalid_manifests() {
    let dir = unique_tmp_dir("validate");

    // 1. Valid exec manifest with command
    let valid_exec = dir.join("exec.json");
    fs::write(
        &valid_exec,
        r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server", "--port", "8080"],
            "workdir": "/app",
            "pre_start": [["/app/bin/migrate", "up"]],
            "healthcheck": { "host": "127.0.0.1", "port": 8080, "path": "/health", "timeout_ms": 3000 },
            "env": { "LOG_LEVEL": "info" }
        }"#,
    )
    .unwrap();
    let out = Command::new(hako_bin())
        .args(["validate", "--config", valid_exec.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "valid exec manifest should pass validate: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 2. Valid exec manifest omitting command
    let no_cmd = dir.join("no_cmd.json");
    fs::write(
        &no_cmd,
        r#"{
            "schema_version": 1,
            "runtime": "exec",
            "healthcheck": { "port": 8080, "path": "/health" },
            "env": { "LOG_LEVEL": "info" }
        }"#,
    )
    .unwrap();
    let out = Command::new(hako_bin())
        .args(["validate", "--config", no_cmd.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "exec manifest without command should pass validate: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // 3. Valid v0.1.0 beam manifest without runtime field
    let valid_beam = dir.join("beam.json");
    fs::write(
        &valid_beam,
        r#"{
            "schema_version": 1,
            "release_name": "my_app",
            "release_vsn": "0.1.0",
            "erts_vsn": "15.2.7"
        }"#,
    )
    .unwrap();
    let out = Command::new(hako_bin())
        .args(["validate", "--config", valid_beam.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());

    // 4. Misspelled field `prestart` fails with diagnostic naming `prestart`
    let bad_typo = dir.join("typo.json");
    fs::write(
        &bad_typo,
        r#"{
            "schema_version": 1,
            "runtime": "exec",
            "command": ["/app/bin/server"],
            "prestart": [["/app/bin/migrate"]]
        }"#,
    )
    .unwrap();
    let out = Command::new(hako_bin())
        .args(["validate", "--config", bad_typo.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("prestart"), "stderr: {}", stderr);

    // 5. Missing explicit --config fails closed naming the path
    let missing = dir.join("missing.json");
    let out = Command::new(hako_bin())
        .args(["validate", "--config", missing.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("missing.json"), "stderr: {}", stderr);

    // 6. Auto-discover ./hako.json via cwd
    fs::copy(&valid_exec, dir.join("hako.json")).unwrap();
    let out = Command::new(hako_bin())
        .arg("validate")
        .current_dir(&dir)
        .env_remove("HAKO_CONFIG")
        .env_remove("RELEASE_ROOT")
        .output()
        .unwrap();
    assert!(out.status.success());

    // 7. RELEASE_ROOT lacking start_erl.data does NOT fall back to ./hako.json
    let bad_rel = dir.join("broken_rel");
    fs::create_dir_all(&bad_rel).unwrap();
    let out = Command::new(hako_bin())
        .arg("start")
        .current_dir(&dir)
        .env_remove("HAKO_CONFIG")
        .env("RELEASE_ROOT", &bad_rel)
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("start_erl.data"), "stderr: {}", stderr);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn healthcheck_loads_exec_manifest_with_full_precedence() {
    let dir = unique_tmp_dir("exec_hc");
    let cfg = dir.join("hako.json");

    // 1. manifest.healthcheck used when no env/CLI overrides
    let p_hc = spawn_one_shot_http("/readyz", "HTTP/1.1 200 OK");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "healthcheck": {{ "host": "127.0.0.1", "port": {}, "path": "/readyz", "timeout_ms": 1500 }}
            }}"#,
            p_hc
        ),
    )
    .unwrap();
    let status = Command::new(hako_bin())
        .args(["healthcheck", "--config", cfg.to_str().unwrap()])
        .env_remove("PORT")
        .env_remove("HAKO_HEALTHCHECK_PORT")
        .env_remove("HAKO_HEALTHCHECK_PATH")
        .env_remove("HAKO_HEALTHCHECK_HOST")
        .env_remove("HAKO_HEALTHCHECK_TIMEOUT_MS")
        .status()
        .unwrap();
    assert!(status.success(), "exec manifest.healthcheck should succeed");

    // 2. manifest.env overrides manifest.healthcheck
    let p_menv = spawn_one_shot_http("/from-manifest-env", "HTTP/1.1 200 OK");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "healthcheck": {{ "host": "127.0.0.1", "port": 1, "path": "/wrong", "timeout_ms": 1500 }},
                "env": {{ "PORT": "{}", "HAKO_HEALTHCHECK_PATH": "/from-manifest-env" }}
            }}"#,
            p_menv
        ),
    )
    .unwrap();
    let status = Command::new(hako_bin())
        .arg("healthcheck")
        .current_dir(&dir)
        .env_remove("HAKO_CONFIG")
        .env_remove("RELEASE_ROOT")
        .env_remove("PORT")
        .env_remove("HAKO_HEALTHCHECK_PORT")
        .env_remove("HAKO_HEALTHCHECK_PATH")
        .status()
        .unwrap();
    assert!(status.success(), "exec manifest.env should override manifest.healthcheck");

    // 3. process env overrides manifest.env
    let p_penv = spawn_one_shot_http("/from-proc-env", "HTTP/1.1 200 OK");
    let status = Command::new(hako_bin())
        .arg("healthcheck")
        .env("HAKO_CONFIG", &cfg)
        .env("PORT", p_penv.to_string())
        .env("HAKO_HEALTHCHECK_PATH", "/from-proc-env")
        .env_remove("HAKO_HEALTHCHECK_PORT")
        .status()
        .unwrap();
    assert!(status.success(), "process env should override manifest.env");

    // 4. CLI flags override process env
    let p_cli = spawn_one_shot_http("/from-cli", "HTTP/1.1 200 OK");
    let status = Command::new(hako_bin())
        .args([
            "healthcheck",
            "--config",
            cfg.to_str().unwrap(),
            "--port",
            &p_cli.to_string(),
            "--path",
            "/from-cli",
        ])
        .env("PORT", "1")
        .env("HAKO_HEALTHCHECK_PATH", "/wrong")
        .status()
        .unwrap();
    assert!(status.success(), "CLI flags should override process env");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn exec_start_runs_pre_start_in_order_applies_env_and_workdir_and_propagates_exit() {
    let dir = unique_tmp_dir("exec_start");
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    let log_file = dir.join("order.log");

    let pre1 = dir.join("pre1");
    let pre2 = dir.join("pre2");
    let server = dir.join("server");

    write_executable_script(
        &pre1,
        &format!(
            "printf 'pre1:%s:%s:%s\\n' \"$PWD\" \"$FROM_MANIFEST\" \"$OVERRIDE_ME\" >> {:?}\nexit 0\n",
            log_file.to_str().unwrap()
        ),
    );
    write_executable_script(
        &pre2,
        &format!(
            "printf 'pre2:%s\\n' \"$1\" >> {:?}\nexit 0\n",
            log_file.to_str().unwrap()
        ),
    );
    write_executable_script(
        &server,
        &format!(
            "printf 'cmd:%s:%s:%s\\n' \"$PWD\" \"$1\" \"$FROM_MANIFEST\" >> {:?}\nexit 27\n",
            log_file.to_str().unwrap()
        ),
    );

    let cfg = dir.join("hako.json");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "workdir": {:?},
                "pre_start": [[{:?}], [{:?}, "step2"]],
                "command": [{:?}, "--serve"],
                "env": {{ "FROM_MANIFEST": "default_val", "OVERRIDE_ME": "manifest_val" }}
            }}"#,
            work.to_str().unwrap(),
            pre1.to_str().unwrap(),
            pre2.to_str().unwrap(),
            server.to_str().unwrap(),
        ),
    )
    .unwrap();

    let out = Command::new(hako_bin())
        .args(["start", "--config", cfg.to_str().unwrap()])
        .env("OVERRIDE_ME", "container_val")
        .env_remove("FROM_MANIFEST")
        .output()
        .unwrap();

    assert_eq!(
        out.status.code(),
        Some(27),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let canonical_work = fs::canonicalize(&work).unwrap();
    let log = fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 3, "log: {}", log);
    assert_eq!(
        lines[0],
        format!("pre1:{}:default_val:container_val", canonical_work.display())
    );
    assert_eq!(lines[1], "pre2:step2");
    assert_eq!(
        lines[2],
        format!("cmd:{}:--serve:default_val", canonical_work.display())
    );

    // --skip-pre-start skips pre_start and runs command directly
    fs::remove_file(&log_file).unwrap();
    let out = Command::new(hako_bin())
        .args(["start", "--config", cfg.to_str().unwrap(), "--skip-pre-start"])
        .env_remove("FROM_MANIFEST")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(27));
    let log = fs::read_to_string(&log_file).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(lines.len(), 1, "expected only command to run, log: {}", log);
    assert!(lines[0].starts_with("cmd:"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn exec_start_aborts_on_failing_pre_start_or_missing_command() {
    let dir = unique_tmp_dir("exec_fail_pre");
    let marker = dir.join("server_ran");
    let failing = dir.join("failing_pre");
    let server = dir.join("server");

    write_executable_script(&failing, "exit 42\n");
    write_executable_script(
        &server,
        &format!("echo ran > {:?}\nexit 0\n", marker.to_str().unwrap()),
    );

    let cfg = dir.join("hako.json");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "pre_start": [[{:?}]],
                "command": [{:?}]
            }}"#,
            failing.to_str().unwrap(),
            server.to_str().unwrap(),
        ),
    )
    .unwrap();

    let out = Command::new(hako_bin())
        .args(["start", "--config", cfg.to_str().unwrap()])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(42));
    assert!(!marker.exists(), "command must not execute when pre_start fails");

    // Exec manifest without command fails start with clear diagnostic
    let no_cmd = dir.join("no_cmd.json");
    fs::write(&no_cmd, r#"{"schema_version": 1, "runtime": "exec"}"#).unwrap();
    let out = Command::new(hako_bin())
        .args(["start", "--config", no_cmd.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("command"), "stderr: {}", stderr);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn exec_start_handles_signals_for_pre_start_and_primary() {
    let dir = unique_tmp_dir("exec_signals");
    let pre_done = dir.join("pre_done");
    let primary_started = dir.join("primary_started");
    let primary_sighup = dir.join("primary_sighup");
    let primary_ran_abort = dir.join("primary_ran_abort");

    // 1. Shutdown (SIGTERM) during pre_start aborts and does not start primary
    let slow_pre_ready = dir.join("slow_pre_ready");
    let slow_pre = dir.join("slow_pre");
    let never_primary = dir.join("never_primary");
    write_executable_script(
        &slow_pre,
        &format!(
            "trap 'exit 19' TERM\necho ready > {:?}\nwhile true; do sleep 0.05; done\n",
            slow_pre_ready.to_str().unwrap()
        ),
    );
    write_executable_script(
        &never_primary,
        &format!("echo ran > {:?}\n", primary_ran_abort.to_str().unwrap()),
    );
    let abort_cfg = dir.join("abort.json");
    fs::write(
        &abort_cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "pre_start": [[{:?}]],
                "command": [{:?}]
            }}"#,
            slow_pre.to_str().unwrap(),
            never_primary.to_str().unwrap(),
        ),
    )
    .unwrap();

    let mut child = Command::new(hako_bin())
        .args(["start", "--config", abort_cfg.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !slow_pre_ready.exists() {
        assert!(Instant::now() < deadline, "slow_pre never became ready");
        thread::sleep(Duration::from_millis(20));
    }
    unsafe {
        libc::kill(child.id() as libc::pid_t, libc::SIGTERM);
    }
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(19));
    assert!(
        !primary_ran_abort.exists(),
        "primary must not run after SIGTERM during pre_start"
    );

    // 2. SIGHUP during pre_start does NOT abort pre_start; SIGHUP during primary IS forwarded
    //    without terminating supervision; SIGTERM triggers graceful primary exit 0.
    let mig_started = dir.join("mig_started");
    let mig = dir.join("mig");
    let srv = dir.join("srv");
    write_executable_script(
        &mig,
        &format!(
            "echo started > {:?}\nsleep 0.35\necho done > {:?}\nexit 0\n",
            mig_started.to_str().unwrap(),
            pre_done.to_str().unwrap()
        ),
    );
    write_executable_script(
        &srv,
        &format!(
            "trap 'echo hup >> {:?}' HUP\ntrap 'exit 0' TERM\necho up > {:?}\nwhile true; do sleep 0.05; done\n",
            primary_sighup.to_str().unwrap(),
            primary_started.to_str().unwrap()
        ),
    );
    let live_cfg = dir.join("live.json");
    fs::write(
        &live_cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "pre_start": [[{:?}]],
                "command": [{:?}]
            }}"#,
            mig.to_str().unwrap(),
            srv.to_str().unwrap(),
        ),
    )
    .unwrap();

    let mut child = Command::new(hako_bin())
        .args(["start", "--config", live_cfg.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let child_pid = child.id() as libc::pid_t;

    // Wait until pre_start is running, then send SIGHUP
    let deadline = Instant::now() + Duration::from_secs(5);
    while !mig_started.exists() {
        assert!(Instant::now() < deadline, "mig never started");
        thread::sleep(Duration::from_millis(20));
    }
    unsafe {
        libc::kill(child_pid, libc::SIGHUP);
    }

    // Wait until primary has started (proves pre_start was not killed by SIGHUP)
    let deadline = Instant::now() + Duration::from_secs(5);
    while !primary_started.exists() {
        assert!(Instant::now() < deadline, "primary never started after SIGHUP during pre_start");
        thread::sleep(Duration::from_millis(30));
    }
    assert!(pre_done.exists(), "pre_start should have completed cleanly");

    // Now send SIGHUP to primary and verify it is received while supervision continues
    unsafe {
        libc::kill(child_pid, libc::SIGHUP);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !primary_sighup.exists() {
        assert!(Instant::now() < deadline, "primary never received forwarded SIGHUP");
        thread::sleep(Duration::from_millis(30));
    }
    assert!(
        child.try_wait().unwrap().is_none(),
        "hako should keep supervising after SIGHUP"
    );

    // Finally send SIGTERM and expect graceful exit 0
    unsafe {
        libc::kill(child_pid, libc::SIGTERM);
    }
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(0));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn exec_mode_rejects_beam_only_flags_and_eval_without_executing_anything() {
    let dir = unique_tmp_dir("exec_beam_reject");
    let marker = dir.join("should_not_exist");
    let bin = dir.join("touch_marker");
    write_executable_script(
        &bin,
        &format!("echo ran > {:?}\nexit 0\n", marker.to_str().unwrap()),
    );

    let cfg = dir.join("hako.json");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "pre_start": [[{:?}]],
                "command": [{:?}]
            }}"#,
            bin.to_str().unwrap(),
            bin.to_str().unwrap(),
        ),
    )
    .unwrap();

    // --pre-start rejected
    let out = Command::new(hako_bin())
        .args([
            "start",
            "--config",
            cfg.to_str().unwrap(),
            "--pre-start",
            "MyApp.Release.migrate()",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("beam"), "stderr: {}", stderr);
    assert!(!marker.exists());

    // --append-pre-start rejected
    let out = Command::new(hako_bin())
        .args([
            "start",
            "--config",
            cfg.to_str().unwrap(),
            "--append-pre-start",
            "MyApp.Release.seed()",
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("beam"), "stderr: {}", stderr);
    assert!(!marker.exists());

    // eval rejected
    let out = Command::new(hako_bin())
        .args(["eval", "--config", cfg.to_str().unwrap(), "1 + 1"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("beam"), "stderr: {}", stderr);
    assert!(!marker.exists());

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn hako_run_supervises_adhoc_binaries_and_never_acts_as_a_shell() {
    let dir = unique_tmp_dir("exec_run");
    let work1 = dir.join("work1");
    let work2 = dir.join("work2");
    fs::create_dir_all(&work1).unwrap();
    fs::create_dir_all(&work2).unwrap();

    let worker = dir.join("worker");
    write_executable_script(
        &worker,
        "printf 'pwd=%s|env=%s|args=%s|%s\\n' \"$PWD\" \"$MY_DEFAULT\" \"$1\" \"$2\"\nexit 13\n",
    );

    // 1. Works without any manifest, passes arguments verbatim (including flags), respects --workdir
    let empty_cwd = dir.join("empty_cwd");
    fs::create_dir_all(&empty_cwd).unwrap();
    let out = Command::new(hako_bin())
        .args([
            "run",
            "--workdir",
            work1.to_str().unwrap(),
            "--",
            worker.to_str().unwrap(),
            "--workdir",
            "literal_arg",
        ])
        .current_dir(&empty_cwd)
        .env_remove("HAKO_CONFIG")
        .env_remove("RELEASE_ROOT")
        .env_remove("MY_DEFAULT")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(13));
    let canonical_work1 = fs::canonicalize(&work1).unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        stdout.trim(),
        format!(
            "pwd={}|env=|args=--workdir|literal_arg",
            canonical_work1.display()
        )
    );

    // 2. With manifest omitting command: applies env & workdir, ignores pre_start/command
    let pre_marker = dir.join("pre_marker");
    let pre_bin = dir.join("pre_bin");
    write_executable_script(
        &pre_bin,
        &format!("echo ran > {:?}\n", pre_marker.to_str().unwrap()),
    );
    let cfg = dir.join("run_cfg.json");
    fs::write(
        &cfg,
        format!(
            r#"{{
                "schema_version": 1,
                "runtime": "exec",
                "workdir": {:?},
                "pre_start": [[{:?}]],
                "env": {{ "MY_DEFAULT": "from_cfg" }}
            }}"#,
            work2.to_str().unwrap(),
            pre_bin.to_str().unwrap(),
        ),
    )
    .unwrap();
    let out = Command::new(hako_bin())
        .args([
            "run",
            "--config",
            cfg.to_str().unwrap(),
            "--",
            worker.to_str().unwrap(),
            "a",
            "b",
        ])
        .env_remove("MY_DEFAULT")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(13));
    assert!(!pre_marker.exists(), "hako run must ignore manifest pre_start");
    let canonical_work2 = fs::canonicalize(&work2).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("pwd={}|env=from_cfg|args=a|b", canonical_work2.display())
    );

    // 3. Invalid manifest causes hako run to fail without running binary
    let bad_cfg = dir.join("bad.json");
    fs::write(&bad_cfg, "{broken").unwrap();
    let out = Command::new(hako_bin())
        .args([
            "run",
            "--config",
            bad_cfg.to_str().unwrap(),
            "--",
            worker.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());

    // 4. Whole command string passed as one argument is NOT split; fails and runs nothing
    let whole_cmd = format!("{} --flag", worker.to_str().unwrap());
    let out = Command::new(hako_bin())
        .args(["run", "--", &whole_cmd])
        .current_dir(&empty_cwd)
        .env_remove("HAKO_CONFIG")
        .env_remove("RELEASE_ROOT")
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());

    // 5. Invoking /bin/hako via a symlink named `sh` gains NO shell behavior
    let sh_link = dir.join("sh");
    symlink(hako_bin(), &sh_link).unwrap();
    let out = Command::new(&sh_link)
        .args(["-c", worker.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());

    // 6. Signals forwarded by hako run (SIGHUP + SIGTERM)
    let sig_ready = dir.join("run_sig_ready");
    let sig_hup = dir.join("run_sig_hup");
    let sig_bin = dir.join("sig_bin");
    write_executable_script(
        &sig_bin,
        &format!(
            "trap 'echo hup > {:?}' HUP\ntrap 'exit 31' TERM\necho ready > {:?}\nwhile true; do sleep 0.05; done\n",
            sig_hup.to_str().unwrap(),
            sig_ready.to_str().unwrap()
        ),
    );
    let mut child = Command::new(hako_bin())
        .args(["run", "--", sig_bin.to_str().unwrap()])
        .current_dir(&empty_cwd)
        .env_remove("HAKO_CONFIG")
        .env_remove("RELEASE_ROOT")
        .spawn()
        .unwrap();
    let pid = child.id() as libc::pid_t;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sig_ready.exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(30));
    }
    unsafe {
        libc::kill(pid, libc::SIGHUP);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while !sig_hup.exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(30));
    }
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(31));

    let _ = fs::remove_dir_all(&dir);
}

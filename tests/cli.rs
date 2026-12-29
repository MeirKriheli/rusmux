#![cfg(unix)]

use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

const STUB_TMUX: &str = r#"#!/bin/sh
printf 'CALL\n' >> "$RUSMUX_TEST_LOG"
for arg in "$@"; do
  printf '%s\n' "$arg" >> "$RUSMUX_TEST_LOG"
done
case "$*" in
  *"show -g base-index"*)
    printf 'base-index %s\npane-base-index %s\n%s\n' "${STUB_BASE_INDEX:-0}" "${STUB_PANE_INDEX:-0}" "${STUB_VERSION:-3.3a}"
    exit 0
    ;;
  *"has-session"*)
    exit "${STUB_SESSION_EXISTS:-1}"
    ;;
esac
exit 0
"#;

struct TestEnv {
    tmp: TempDir,
    bin_dir: PathBuf,
    xdg_config: PathBuf,
    log: PathBuf,
}

impl TestEnv {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let bin_dir = tmp.path().join("bin");
        let xdg_config = tmp.path().join("config");
        let log = tmp.path().join("tmux.log");

        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(xdg_config.join("rusmux")).unwrap();

        let stub = bin_dir.join("tmux");
        fs::write(&stub, STUB_TMUX).unwrap();
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        Self {
            tmp,
            bin_dir,
            xdg_config,
            log,
        }
    }

    fn root(&self) -> &Path {
        self.tmp.path()
    }

    fn write_project(&self, name: &str, yaml: &str) {
        fs::write(
            self.xdg_config.join("rusmux").join(format!("{name}.yml")),
            yaml,
        )
        .unwrap();
    }

    fn command(&self, args: &[&str], envs: &[(&str, &str)]) -> Output {
        let mut path = OsString::from(self.bin_dir.as_os_str());
        path.push(":");
        path.push(std::env::var_os("PATH").unwrap_or_default());

        let mut cmd = Command::new(env!("CARGO_BIN_EXE_rusmux"));
        cmd.args(args)
            .env("PATH", path)
            .env("XDG_CONFIG_HOME", &self.xdg_config)
            .env("RUSMUX_TEST_LOG", &self.log)
            .env("STUB_BASE_INDEX", "0")
            .env("STUB_PANE_INDEX", "0")
            .env("STUB_VERSION", "3.3a")
            .env_remove("TMUX");
        for (key, value) in envs {
            cmd.env(key, value);
        }
        cmd.output().unwrap()
    }

    /// Returns the recorded tmux invocations, excluding the config query.
    fn calls(&self) -> Vec<Vec<String>> {
        let content = fs::read_to_string(&self.log).unwrap_or_default();
        let mut calls: Vec<Vec<String>> = Vec::new();
        for line in content.lines() {
            if line == "CALL" {
                calls.push(Vec::new());
            } else if let Some(call) = calls.last_mut() {
                call.push(line.to_string());
            }
        }
        calls
            .into_iter()
            .filter(|args| !args.iter().any(|arg| arg == "show"))
            .collect()
    }
}

fn assert_contains_call(calls: &[Vec<String>], expected: &[&str]) {
    let expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
    assert!(
        calls.contains(&expected),
        "expected call {expected:?} in:\n{calls:#?}"
    );
}

fn assert_contains_call_owned(calls: &[Vec<String>], expected: &[String]) {
    assert!(
        calls.contains(&expected.to_vec()),
        "expected call {expected:?} in:\n{calls:#?}"
    );
}

fn expected_calls(calls: &[&[&str]]) -> Vec<Vec<String>> {
    calls
        .iter()
        .map(|call| call.iter().map(|arg| arg.to_string()).collect())
        .collect()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "command failed with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn run_creates_expected_tmux_calls() {
    let env = TestEnv::new();
    let root = env.root().join("my project");
    let win_root = env.root().join("win root");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&win_root).unwrap();

    let start_marker = env.root().join("started");
    let exit_marker = env.root().join("exited");
    let stop_marker = env.root().join("stopped");

    let yaml = format!(
        "project_name: demo
project_root: $RUSMUX_TEST_ROOT
on_project_start: touch {}
on_project_exit: touch {}
on_project_stop: touch {}
pre_window: echo pre
windows:
  - editor: vim
  - shells:
      layout: main-vertical
      root: {}
      panes:
        - #
        - grunt serve
",
        start_marker.display(),
        exit_marker.display(),
        stop_marker.display(),
        win_root.display()
    );
    env.write_project("demo", &yaml);

    let root_str = root.to_string_lossy().into_owned();
    let win_root_str = win_root.to_string_lossy().into_owned();
    let output = env.command(&["run", "demo"], &[("RUSMUX_TEST_ROOT", &root_str)]);
    assert_success(&output);

    assert!(start_marker.exists(), "on_project_start did not run");
    assert!(exit_marker.exists(), "on_project_exit did not run");
    assert!(!stop_marker.exists(), "on_project_stop should not run");

    let calls = env.calls();

    assert_contains_call(&calls, &["start-server"]);
    assert_contains_call(&calls, &["new-session", "-d", "-s", "demo", "-n", "editor"]);

    let cd_command = format!("cd '{root_str}'");
    assert_contains_call(&calls, &["send-keys", "-t", "demo:0", &cd_command, "C-m"]);

    assert_contains_call_owned(
        &calls,
        &[
            "new-window".into(),
            "-k".into(),
            "-t".into(),
            "demo:0".into(),
            "-n".into(),
            "editor".into(),
            "-c".into(),
            root_str.clone(),
        ],
    );
    assert_contains_call(&calls, &["send-keys", "-t", "demo:0.0", "vim", "C-m"]);
    assert_contains_call_owned(
        &calls,
        &[
            "new-window".into(),
            "-k".into(),
            "-t".into(),
            "demo:1".into(),
            "-n".into(),
            "shells".into(),
            "-c".into(),
            win_root_str.clone(),
        ],
    );
    assert_contains_call_owned(
        &calls,
        &[
            "splitw".into(),
            "-t".into(),
            "demo:1".into(),
            "-c".into(),
            win_root_str.clone(),
        ],
    );
    assert_contains_call(
        &calls,
        &["send-keys", "-t", "demo:1.1", "grunt serve", "C-m"],
    );
    assert_contains_call(&calls, &["select-pane", "-t", "demo:1.0"]);
    assert_contains_call(&calls, &["select-pane", "-t", "demo:0.0"]);
    assert_contains_call(&calls, &["-u", "attach-session", "-t", "demo"]);

    let pre_window_calls = calls
        .iter()
        .filter(|args| {
            args.first().map(String::as_str) == Some("send-keys")
                && args.get(3).map(String::as_str) == Some("echo pre")
        })
        .count();
    assert_eq!(pre_window_calls, 3, "pre_window should run in every pane");
}

#[test]
fn run_respects_configured_base_indices() {
    let env = TestEnv::new();
    let yaml = "\
project_name: demo
windows:
  - w1: echo one
  - w2:
      panes:
        - echo a
        - echo b
";
    env.write_project("demo", yaml);

    let output = env.command(
        &["run", "demo"],
        &[("STUB_BASE_INDEX", "1"), ("STUB_PANE_INDEX", "1")],
    );
    assert_success(&output);

    let calls = env.calls();
    assert_contains_call(&calls, &["new-session", "-d", "-s", "demo", "-n", "w1"]);
    assert_contains_call(&calls, &["new-window", "-k", "-t", "demo:1", "-n", "w1"]);
    assert_contains_call(&calls, &["new-window", "-k", "-t", "demo:2", "-n", "w2"]);
    assert_contains_call(&calls, &["splitw", "-t", "demo:2"]);
    assert_contains_call(&calls, &["send-keys", "-t", "demo:1.1", "echo one", "C-m"]);
    assert_contains_call(&calls, &["send-keys", "-t", "demo:2.1", "echo a", "C-m"]);
    assert_contains_call(&calls, &["send-keys", "-t", "demo:2.2", "echo b", "C-m"]);
    assert_contains_call(&calls, &["select-window", "-t", "demo:1"]);
    assert_contains_call(&calls, &["select-pane", "-t", "demo:2.1"]);
    assert_contains_call(&calls, &["select-pane", "-t", "demo:1.1"]);
}

#[test]
fn run_attaches_only_when_session_exists() {
    let env = TestEnv::new();
    env.write_project("demo", "project_name: demo\n");

    let output = env.command(&["run", "demo"], &[("STUB_SESSION_EXISTS", "0")]);
    assert_success(&output);
    assert_eq!(
        env.calls(),
        expected_calls(&[
            &["has-session", "-t", "demo"],
            &["-u", "attach-session", "-t", "demo"],
        ])
    );
}

#[test]
fn run_switches_client_when_inside_tmux() {
    let env = TestEnv::new();
    env.write_project("demo", "project_name: demo\n");

    let output = env.command(
        &["run", "demo"],
        &[
            ("STUB_SESSION_EXISTS", "0"),
            ("TMUX", "/tmp/tmux-1000/default,1,0"),
        ],
    );
    assert_success(&output);
    assert_eq!(
        env.calls(),
        expected_calls(&[
            &["has-session", "-t", "demo"],
            &["-u", "switch-client", "-t", "demo"],
        ])
    );
}

#[test]
fn stop_kills_session_and_runs_stop_hook() {
    let env = TestEnv::new();
    let stop_marker = env.root().join("stopped");
    let yaml = format!(
        "project_name: demo\non_project_stop: touch {}\n",
        stop_marker.display()
    );
    env.write_project("demo", &yaml);

    let output = env.command(&["stop", "demo"], &[]);
    assert_success(&output);
    assert!(stop_marker.exists(), "on_project_stop did not run");
    assert_contains_call(&env.calls(), &["kill-session", "-t", "demo"]);
}

#[test]
fn debug_outputs_quoted_expanded_roots_without_running_tmux() {
    let env = TestEnv::new();
    let root = env.root().join("my project");
    let yaml = "\
project_name: demo
project_root: $RUSMUX_TEST_ROOT
windows:
  - editor:
      root: /tmp/some win dir
      panes:
        - vim
";
    env.write_project("demo", yaml);

    let root_str = root.to_string_lossy().into_owned();
    let output = env.command(&["debug", "demo"], &[("RUSMUX_TEST_ROOT", &root_str)]);
    assert_success(&output);

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(&format!("cd '{root_str}'")),
        "missing quoted cd in:\n{stdout}"
    );
    assert!(
        stdout.contains("-c '/tmp/some win dir'"),
        "missing quoted -c flag in:\n{stdout}"
    );
    assert!(
        env.calls().is_empty(),
        "debug should not run mutating tmux commands"
    );
}

#[test]
fn malformed_tmux_output_is_a_clean_error() {
    let env = TestEnv::new();
    env.write_project("demo", "project_name: demo\n");

    let output = env.command(&["debug", "demo"], &[("STUB_BASE_INDEX", "garbage")]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("Cannot parse tmux base-index value 'garbage'"),
        "unexpected stderr:\n{stderr}"
    );
    assert!(!stderr.contains("panicked"), "should not panic:\n{stderr}");
}

#[test]
fn list_prints_projects() {
    let env = TestEnv::new();
    env.write_project("alpha", "project_name: alpha\n");
    env.write_project("beta", "project_name: beta\n");

    let output = env.command(&["list"], &[]);
    assert_success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let names: Vec<&str> = stdout.lines().collect();
    assert!(names.contains(&"alpha"), "missing alpha in:\n{stdout}");
    assert!(names.contains(&"beta"), "missing beta in:\n{stdout}");
}

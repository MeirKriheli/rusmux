//! Maps rusmux's [`ProjectConfig`] to tmux commands and operations.
use super::commands::Commands;
use super::TmuxError;
use super::TmuxVersion;
use crate::project_config::ProjectConfig;
use crate::project_config::Window;
use std::process::Command;

pub const TMUX_BIN: &str = "tmux";
const READ_ERROR: &str = "Cannot get tmux version and config options";

/// Parsed output of querying tmux for its relevant configuration options.
#[derive(Debug, PartialEq, Eq)]
struct TmuxConfigOutput {
    base_index: usize,
    pane_base_index: usize,
    version: Option<String>,
}

/// Stores Tmux configuration information.
///
/// Since user configuration can alter settings, e.g the base index of a
/// window (0, 1).
#[derive(Debug)]
struct Tmux {
    /// Base index for a new window.
    base_index: usize,
    /// Base index for a new pane.
    pane_base_index: usize,
    /// Tmux version
    version: TmuxVersion,
}

impl Tmux {
    /// Create a new `Tmux` instance with the proposed `base-index` and `pane-base-index`.
    fn new(base_index: usize, pane_base_index: usize, version: TmuxVersion) -> Self {
        Self {
            base_index,
            pane_base_index,
            version,
        }
    }

    /// Create a new `Tmux` instance getting the values of `base-index` and `pane-base-index`
    /// from the installed tmux configuration.
    fn new_from_config() -> Result<Self, TmuxError> {
        let output = Command::new(TMUX_BIN)
            .args([
                "start",
                ";",
                "show",
                "-g",
                "base-index",
                ";",
                "show",
                "-g",
                "pane-base-index",
                ";",
                "display-message",
                "-p",
                "#{version}",
            ])
            .output()
            .map_err(|e| TmuxError::Message(format!("{READ_ERROR}: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(TmuxError::Message(format!(
                "{READ_ERROR}: tmux exited with {}: {}",
                output.status,
                stderr.trim()
            )));
        }

        let stdout =
            String::from_utf8(output.stdout).map_err(|_| TmuxError::Message(READ_ERROR.into()))?;
        let parsed = parse_tmux_config_output(&stdout)?;

        Ok(Self::new(
            parsed.base_index,
            parsed.pane_base_index,
            parsed.version.as_deref().into(),
        ))
    }
}

/// Parses the output of the tmux config query.
///
/// Matches lines by key rather than by position/count, so extra or missing
/// lines (e.g. startup messages from an older tmux) don't cause panics.
fn parse_tmux_config_output(stdout: &str) -> Result<TmuxConfigOutput, TmuxError> {
    let mut base_index = None;
    let mut pane_base_index = None;
    let mut version = None;

    for line in stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
    {
        if let Some(value) = strip_key(line, "base-index") {
            base_index = Some(parse_index(value, "base-index")?);
        } else if let Some(value) = strip_key(line, "pane-base-index") {
            pane_base_index = Some(parse_index(value, "pane-base-index")?);
        } else {
            version = Some(line.to_string());
        }
    }

    let base_index = base_index.ok_or_else(|| {
        TmuxError::Message(format!("{READ_ERROR}: missing base-index in tmux output"))
    })?;
    let pane_base_index = pane_base_index.ok_or_else(|| {
        TmuxError::Message(format!(
            "{READ_ERROR}: missing pane-base-index in tmux output"
        ))
    })?;

    Ok(TmuxConfigOutput {
        base_index,
        pane_base_index,
        version,
    })
}

fn strip_key<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)
        .and_then(|rest| rest.strip_prefix(' '))
        .map(str::trim)
}

fn parse_index(value: &str, key: &str) -> Result<usize, TmuxError> {
    value.parse::<usize>().map_err(|_| {
        TmuxError::Message(format!(
            "Cannot parse tmux {key} value '{value}' as a number"
        ))
    })
}

/// The tmux project, generates the required commands based on
/// [ProjectConfig] and [Tmux] settings.
#[derive(Debug)]
pub struct TmuxProject<'a> {
    tmux: Tmux,
    project: &'a ProjectConfig,
}

impl<'a> TmuxProject<'a> {
    /// Creates a new Tmux project from a [`ProjectConfig`].
    pub fn new(project: &'a ProjectConfig) -> Result<Self, TmuxError> {
        let tmux = Tmux::new_from_config()?;
        Ok(TmuxProject { tmux, project })
    }

    /// Gets the list of commands for the project, and runs them:
    ///
    /// - Commands to create the session if not running already.
    /// - Commands to attach to an existing session.
    pub fn run(&self) -> Result<(), TmuxError> {
        let cmds = if self.session_exists()? {
            vec![self.get_attach_session_command()]
        } else {
            self.get_commands()?
        };
        for cmd in cmds {
            cmd.run()?;
        }
        Ok(())
    }

    /// Stops the project's session, and run `on_project_stop`
    /// (if specified).
    pub fn stop(&self) -> Result<(), TmuxError> {
        let cmds = self.get_stop_session_commands();
        for cmd in cmds {
            cmd.run()?;
        }
        Ok(())
    }

    /// Returns the shell script that creates the project's session and
    /// attaches to it. Used by the `debug` CLI command.
    pub fn script(&self) -> Result<String, TmuxError> {
        let commands = self.get_commands()?;
        Ok(commands
            .iter()
            .map(|cmd| format!("{cmd}"))
            .collect::<Vec<String>>()
            .join("\n"))
    }

    /// Helper returning the [`Commands`] for creating the project's session.
    fn get_commands(&self) -> Result<Vec<Commands<'_>>, TmuxError> {
        let project_name = &self.project.project_name;
        let project_root = expand_root_option(&self.project.project_root)?;

        let first_window_name = self
            .project
            .windows
            .as_ref()
            .and_then(|windows| windows.first())
            .map(|w| w.name.as_str());

        let mut commands = vec![
            Commands::Server {
                project_name,
                project_root: project_root.clone(),
            },
            Commands::ProjectEvent {
                event_name: "start",
                on_event: &self.project.on_project_start,
            },
            Commands::Session {
                project_name,
                first_window_name,
            },
        ];

        if let Some(project_root) = &project_root {
            commands.push(Commands::SendKeys {
                command: format!("cd {}", shell_escape::escape(project_root.as_str().into())),
                session_name: project_name,
                window_index: self.tmux.base_index,
                pane_index: None,
                comment: Some(
                    "Manually switch to root directory if required to support tmux < 1.9".into(),
                ),
            });
        }

        if let Some(windows) = self.project.windows.as_ref() {
            for (idx, w) in windows.iter().enumerate() {
                commands.extend(self.get_window_commands(idx, w, &project_root)?);
            }

            // select 1st window and 1st pane
            commands.push(Commands::SelectWindow {
                session_name: project_name,
                window_index: self.tmux.base_index,
            });

            commands.push(Commands::SelectPane {
                session_name: project_name,
                window_index: self.tmux.base_index,
                pane_index: self.tmux.pane_base_index,
            })
        }

        if self.tmux.version >= TmuxVersion::Version(2, 6) {
            let hook_cmd = self.get_layout_hooks_command();

            if let Some(cmd) = hook_cmd {
                commands.push(cmd);
            }
        }

        commands.push(self.get_attach_session_command());

        commands.push(Commands::ProjectEvent {
            event_name: "exit",
            on_event: &self.project.on_project_exit,
        });

        Ok(commands)
    }

    /// Helper returning the [`Commands`] for attaching to an
    /// already running session.
    fn get_attach_session_command(&self) -> Commands<'_> {
        Commands::AttachSession {
            session_name: &self.project.project_name,
        }
    }

    /// Helper returning the [`Commands`] for stopping to an
    /// already running session.
    fn get_stop_session_commands(&self) -> Vec<Commands<'_>> {
        vec![
            Commands::StopSession {
                session_name: &self.project.project_name,
            },
            Commands::ProjectEvent {
                event_name: "stop",
                on_event: &self.project.on_project_stop,
            },
        ]
    }

    /// Helper returning the commands for creating the [`Window`]s
    /// and the panes of the session. Called from
    /// [`get_commands`](`Self::get_commands`).
    ///
    /// The index of the window, `idx`, is `0` based, and is adjusted for
    /// the current tmux configuration for `base-index` and `pane-base-index`.
    fn get_window_commands(
        &'a self,
        idx: usize,
        w: &'a Window,
        project_root: &Option<String>,
    ) -> Result<Vec<Commands<'a>>, TmuxError> {
        let mut commands = Vec::new();
        let project_name = &self.project.project_name;
        let window_root = match w.root.as_deref() {
            Some(root) => Some(expand_root(root)?),
            None => project_root.clone(),
        };

        let window_idx = idx + self.tmux.base_index;
        commands.push(Commands::NewWindow {
            session_name: project_name,
            window_name: w.name.as_ref(),
            window_index: window_idx,
            window_root: window_root.clone(),
        });

        if let Some(options) = &w.options {
            for (option_name, value) in options.iter() {
                commands.push(Commands::SetWindowOption {
                    session_name: project_name,
                    window_index: window_idx,
                    option_name,
                    value,
                });
            }
        }

        w.panes.iter().enumerate().for_each(|(pane_idx, pane)| {
            let pane_with_base_idx = pane_idx + self.tmux.pane_base_index;
            if pane_idx > 0 {
                commands.push(Commands::SplitWindow {
                    session_name: project_name,
                    window_index: window_idx,
                    window_root: window_root.clone(),
                })
            }
            if let Some(pre_window) = &self.project.pre_window {
                pre_window.iter().enumerate().for_each(|(cmd_idx, cmd)| {
                    let comment = if idx == 0 && pane_idx == 0 && cmd_idx == 0 {
                        Some(format!("Continue \"{}\" window", w.name))
                    } else {
                        None
                    };
                    commands.push(Commands::SendKeys {
                        command: cmd.clone(),
                        session_name: project_name,
                        window_index: window_idx,
                        pane_index: Some(pane_with_base_idx),
                        comment,
                    });
                })
            }
            if let Some(pane_commands) = pane {
                for pan_cmd in pane_commands.iter() {
                    commands.push(Commands::SendKeys {
                        command: pan_cmd.clone(),
                        session_name: project_name,
                        window_index: window_idx,
                        pane_index: Some(pane_with_base_idx),
                        comment: None,
                    });
                }
            }

            // apply layout again, to have panes correctly sized
            commands.push(Commands::SelectLayout {
                session_name: project_name,
                window_index: window_idx,
                layout: &w.layout,
            });
        });

        if w.panes.len() > 1 {
            commands.push(Commands::SelectLayout {
                session_name: project_name,
                window_index: window_idx,
                layout: &w.layout,
            });

            commands.push(Commands::SelectPane {
                session_name: project_name,
                window_index: window_idx,
                pane_index: self.tmux.pane_base_index,
            })
        }
        Ok(commands)
    }

    /// Helper checking if the project's session is already running by
    /// utilizing `tmux has-session`.
    fn session_exists(&self) -> Result<bool, TmuxError> {
        let res = Command::new(TMUX_BIN)
            .env_remove("TMUX")
            .arg("has-session")
            .arg("-t")
            .arg(&self.project.project_name)
            .output()?;

        Ok(res.status.success())
    }

    /// Get to hook commands to correctly apply layouts
    fn get_layout_hooks_command(&self) -> Option<Commands<'_>> {
        // No windows? No need to set layouts
        self.project.windows.as_ref()?;

        let windows = self.project.windows.as_ref().unwrap();
        if windows.is_empty() {
            return None;
        }

        let mut hook_commands: Vec<String> = Vec::new();
        windows.iter().enumerate().for_each(|(idx, w)| {
            // Need to select window before applying layout
            hook_commands.push(format!("selectw -t {}", self.tmux.base_index + idx));
            hook_commands.push(format!("selectl {}", w.layout));
            if idx > 0 {
                hook_commands.push("selectw -l".into());
            }
        });

        // Once done, unset the hook
        hook_commands.push(format!(
            "set-hook -u -t {} client-session-changed",
            self.project.project_name
        ));

        let hook_command = hook_commands.join(";");

        Some(Commands::SetHook {
            session_name: &self.project.project_name,
            hook_name: "client-session-changed",
            hook_command,
        })
    }
}

/// Shell-expands a directory path (env vars and `~`).
fn expand_root(root: &str) -> Result<String, TmuxError> {
    Ok(shellexpand::full(root)?.into_owned())
}

/// Shell-expands an optional directory path.
fn expand_root_option(root: &Option<String>) -> Result<Option<String>, TmuxError> {
    root.as_deref().map(expand_root).transpose()
}

#[cfg(test)]
mod tests {
    use super::{parse_tmux_config_output, TmuxConfigOutput};

    #[test]
    fn parses_standard_output() {
        let output = "base-index 0\npane-base-index 1\n3.3a\n";
        assert_eq!(
            parse_tmux_config_output(output).unwrap(),
            TmuxConfigOutput {
                base_index: 0,
                pane_base_index: 1,
                version: Some("3.3a".into()),
            }
        );
    }

    #[test]
    fn parses_custom_base_indices() {
        let output = "base-index 1\npane-base-index 1\n3.0\n";
        let parsed = parse_tmux_config_output(output).unwrap();
        assert_eq!(parsed.base_index, 1);
        assert_eq!(parsed.pane_base_index, 1);
    }

    #[test]
    fn ignores_empty_lines_and_extra_output() {
        let output = "\nwelcome\nbase-index 1\n\npane-base-index 2\ntmux 3.4\n\n";
        let parsed = parse_tmux_config_output(output).unwrap();
        assert_eq!(parsed.base_index, 1);
        assert_eq!(parsed.pane_base_index, 2);
        assert_eq!(parsed.version.as_deref(), Some("tmux 3.4"));
    }

    #[test]
    fn missing_version_is_none() {
        let parsed = parse_tmux_config_output("base-index 0\npane-base-index 0\n").unwrap();
        assert_eq!(parsed.version, None);
    }

    #[test]
    fn missing_keys_are_errors() {
        assert!(parse_tmux_config_output("").is_err());
        assert!(parse_tmux_config_output("pane-base-index 1\n3.3a\n").is_err());
        assert!(parse_tmux_config_output("base-index 0\n3.3a\n").is_err());
    }

    #[test]
    fn non_numeric_values_are_errors() {
        assert!(parse_tmux_config_output("base-index nope\npane-base-index 1\n").is_err());
        assert!(parse_tmux_config_output("base-index 0\npane-base-index nope\n").is_err());
    }
}

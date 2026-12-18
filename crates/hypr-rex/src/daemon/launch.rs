//! How the daemon starts a pane bridge window.

use std::path::PathBuf;
use std::time::Duration;

use super::plan::Pane;
use crate::model::block_class;

pub struct Launcher {
    /// The terminal command, such as `ghostty`.
    pub terminal: String,
    /// This executable.
    pub exe: PathBuf,
    /// The Rex endpoint, as the panes should be given it.
    pub server: String,
    /// How long a spawned window may take to open before it is asked for again.
    pub spawn_timeout: Duration,
}

impl Launcher {
    /// The shell command for a pane's window.
    pub(super) fn command(&self, pane: &Pane) -> String {
        let bridge = [
            self.exe.to_string_lossy().as_ref(),
            "--server",
            &self.server,
            "pane",
            &pane.session,
            &pane.block,
        ]
        .map(quote)
        .join(" ");
        format!(
            "{} --class={} -e {bridge}",
            self.terminal,
            quote(&block_class(&pane.block))
        )
    }
}

/// One shell word.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launches_the_pane_bridge_in_a_tagged_terminal() {
        let launcher = Launcher {
            terminal: "ghostty".into(),
            exe: "/nix/store/x-hypr-rex/bin/hypr-rex".into(),
            server: "unix:///run/user/1000/it's/server.sock".into(),
            spawn_timeout: Duration::from_secs(1),
        };
        let pane = Pane {
            session: "session:a".into(),
            block: "block:01a2-b".into(),
            workspace: "rex-a-b".into(),
        };

        let command = launcher.command(&pane);
        let words = std::process::Command::new("sh")
            .args(["-c", &format!("printf '%s\\n' {command}")])
            .output()
            .unwrap();
        let words: Vec<_> = String::from_utf8(words.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            words,
            [
                "ghostty",
                "--class=dev.hyprrex.b01a2-b",
                "-e",
                "/nix/store/x-hypr-rex/bin/hypr-rex",
                "--server",
                "unix:///run/user/1000/it's/server.sock",
                "pane",
                "session:a",
                "block:01a2-b",
            ]
        );
    }
}

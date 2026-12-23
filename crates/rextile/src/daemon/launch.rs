//! How the daemon starts a pane bridge window.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use super::plan::Pane;
use crate::model::Programs;
use crate::model::{PROMPT_CLASS, block_class};

/// The width of a question's window, in cells.
const PROMPT_COLUMNS: u16 = 90;

#[derive(Clone)]
pub struct Launcher {
    /// The terminal command, such as `ghostty`.
    pub terminal: String,
    /// The `rex` command.
    pub rex: String,
    /// This executable.
    pub exe: PathBuf,
    /// How long a spawned window may take to open before it is asked for again.
    pub spawn_timeout: Duration,
    /// The user's own commands, which open in place of the terminal.
    pub programs: Arc<Programs>,
}

impl Launcher {
    /// The shell command for a pane's window, reaching its host at `endpoints`, in order.
    pub(super) fn command(&self, pane: &Pane, endpoints: &[String]) -> String {
        match &pane.program {
            Some(program) => run(program, pane, endpoints),
            None => self.bridge(pane, endpoints),
        }
    }

    /// The shell command for the window, `height` lines high, that asks the question held under
    /// `key`.
    pub(super) fn prompt(&self, key: &str, height: usize) -> String {
        format!(
            "{} --class={PROMPT_CLASS} --title=Rex --confirm-close-surface=false \
             --window-width={PROMPT_COLUMNS} --window-height={height} -e {} prompt {}",
            self.terminal,
            quote(&self.exe.to_string_lossy()),
            quote(key)
        )
    }

    fn bridge(&self, pane: &Pane, endpoints: &[String]) -> String {
        let exe = self.exe.to_string_lossy();
        let mut words = vec![exe.as_ref(), "pane"];
        for endpoint in endpoints {
            words.extend(["--endpoint", endpoint]);
        }
        words.extend([pane.session.as_str(), pane.block.as_str()]);
        let bridge = words.into_iter().map(quote).collect::<Vec<_>>().join(" ");
        // No confirmation: closing the window only detaches, the program runs on in Rex.
        format!(
            "{} --class={} --confirm-close-surface=false -e {bridge}",
            self.terminal,
            quote(&block_class(&pane.block))
        )
    }
}

/// The shell command for a user's program. `rex` reads the `REX_` variables too, so that it acts
/// on the pane by default.
fn run(program: &str, pane: &Pane, endpoints: &[String]) -> String {
    let server = endpoints.first().map_or("", String::as_str);
    let env = [
        ("REXTILE_CLASS", block_class(&pane.block)),
        ("REX_SERVER", server.into()),
        ("REX_SESSION", pane.session.clone()),
        ("REX_BLOCK", pane.block.clone()),
    ];
    let env = env.map(|(name, value)| format!("{name}={}", quote(&value)));
    format!("env {} sh -c {}", env.join(" "), quote(program))
}

/// One shell word.
pub(super) fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wm::Manner;

    #[test]
    fn launches_the_pane_bridge_in_a_tagged_terminal() {
        let launcher = Launcher {
            terminal: "ghostty".into(),
            rex: "rex".into(),
            exe: "/nix/store/x-rextile/bin/rextile".into(),
            spawn_timeout: Duration::from_secs(1),
            programs: Arc::default(),
        };
        let endpoints = [
            "unix:///run/user/1000/it's/server.sock".to_string(),
            "studio.tail1234.ts.net".to_string(),
        ];
        let pane = Pane {
            manner: Manner::Tiled,
            host: "host:studio".into(),
            session: "session:a".into(),
            block: "block:01a2-b".into(),
            workspace: "rex-a-b".into(),
            program: None,
        };

        let command = launcher.command(&pane, &endpoints);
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
                "--class=dev.rextile.b01a2-b",
                "--confirm-close-surface=false",
                "-e",
                "/nix/store/x-rextile/bin/rextile",
                "pane",
                "--endpoint",
                "unix:///run/user/1000/it's/server.sock",
                "--endpoint",
                "studio.tail1234.ts.net",
                "session:a",
                "block:01a2-b",
            ]
        );
    }

    #[test]
    fn tells_a_program_its_pane() {
        let launcher = Launcher {
            terminal: "ghostty".into(),
            rex: "rex".into(),
            exe: "rextile".into(),
            spawn_timeout: Duration::from_secs(1),
            programs: Arc::default(),
        };
        let pane = Pane {
            manner: Manner::Tiled,
            host: "host:studio".into(),
            session: "session:a".into(),
            block: "block:01a2-b".into(),
            workspace: "rex-a-b".into(),
            program: Some(
                r#"printf '%s\n' "$REXTILE_CLASS" "$REX_SERVER" "$REX_SESSION" "$REX_BLOCK""#
                    .into(),
            ),
        };
        let endpoints = ["unix:///run/it's/rex.sock".to_string(), "studio".into()];

        let output = std::process::Command::new("sh")
            .args(["-c", &launcher.command(&pane, &endpoints)])
            .output()
            .unwrap();
        assert_eq!(
            String::from_utf8(output.stdout).unwrap(),
            "dev.rextile.b01a2-b\nunix:///run/it's/rex.sock\nsession:a\nblock:01a2-b\n"
        );
    }
}

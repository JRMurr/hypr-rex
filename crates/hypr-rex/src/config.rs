//! `~/.config/hypr-rex/config.toml`.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

const DEFAULT_TERMINAL: &str = "ghostty";
const DEFAULT_SPAWN_TIMEOUT_SECS: u64 = 10;
/// dmenu-style: entries on stdin, the pick on stdout. The prompt is in `$HYPR_REX_PROMPT`.
const DEFAULT_MENU: &str = r#"rofi -dmenu -i -p "$HYPR_REX_PROMPT""#;

#[derive(Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The Rex server's endpoint; `--server` and `REX_SERVER` override it.
    pub server: Option<String>,
    /// The terminal command, given Ghostty's `--class` and `-e` after it.
    pub terminal: String,
    /// The picker `hypr-rex menu` runs through `sh -c`.
    pub menu: String,
    /// Seconds a pane window may take to open before the daemon spawns it again.
    pub spawn_timeout_secs: u64,
    /// How the daemon places a tab's windows.
    pub layout: Layout,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// hypr-rex's Lua layout places windows by Rex's tree; moves made in Hyprland go to Rex.
    #[default]
    Lua,
    /// Hyprland's dwindle, steered one window at a time.
    Dwindle,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: None,
            terminal: DEFAULT_TERMINAL.into(),
            menu: DEFAULT_MENU.into(),
            spawn_timeout_secs: DEFAULT_SPAWN_TIMEOUT_SECS,
            layout: Layout::default(),
        }
    }
}

impl Config {
    /// Read `path`, or the default file. A missing default file means the defaults.
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let (path, required) = match path {
            Some(path) => (path.to_path_buf(), true),
            None => (default_path(), false),
        };

        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if !required && err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(err) => return Err(err).with_context(|| format!("reading {}", path.display())),
        };
        toml::from_str(&text).with_context(|| format!("reading {}", path.display()))
    }
}

fn default_path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")
        });
    base.join("hypr-rex").join("config.toml")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_settings_and_defaults_the_rest() {
        let config: Config = toml::from_str(r#"server = "unix:///run/rex/server.sock""#).unwrap();
        assert_eq!(
            config,
            Config {
                server: Some("unix:///run/rex/server.sock".into()),
                terminal: "ghostty".into(),
                menu: DEFAULT_MENU.into(),
                spawn_timeout_secs: DEFAULT_SPAWN_TIMEOUT_SECS,
                layout: Layout::Lua,
            }
        );
    }

    #[test]
    fn reads_the_layout() {
        let config: Config = toml::from_str(r#"layout = "dwindle""#).unwrap();
        assert_eq!(config.layout, Layout::Dwindle);
        assert_eq!(Config::default().layout, Layout::Lua);
    }

    #[test]
    fn rejects_unknown_settings() {
        assert!(toml::from_str::<Config>("termnial = \"foot\"").is_err());
    }
}

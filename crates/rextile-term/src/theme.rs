//! Where a window's colors come from: a Ghostty theme, or the user's Ghostty config.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
};

use rextile_vt::theme::{Setting, Theme, settings};

/// Without a theme or a Ghostty config that sets colors.
const BUILT_IN: &str = "
foreground = cdd6f4
background = 1e1e2e
selection-foreground = cell-foreground
selection-background = 585b70
";
/// In the order Ghostty reads them.
const CONFIGS: [&str; 2] = ["config", "config.ghostty"];
const THEME: &str = "theme";
const BLINK: &str = "cursor-style-blink";
const BELL: &str = "bell-features";
const INCLUDE: &str = "config-file";
/// Marks an include that may be missing.
const OPTIONAL: char = '?';

/// What the desktop prefers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Light,
    Dark,
}

/// What a program's bell does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bell {
    /// It marks the window's title.
    pub title: bool,
    /// The desktop makes its sound.
    pub system: bool,
}

impl Default for Bell {
    fn default() -> Self {
        Self {
            title: true,
            system: false,
        }
    }
}

/// Where to look.
#[derive(Clone, Debug, Default)]
pub struct Source {
    /// A theme as Ghostty names them; `None` for what its config has.
    pub theme: Option<String>,
    /// Ghostty's config folder.
    pub config: PathBuf,
    /// Folders of themes, besides the config's own.
    pub themes: Vec<PathBuf>,
}

impl Source {
    /// Reads the files anew.
    pub fn theme(&self, scheme: Scheme) -> Theme {
        let config = match &self.theme {
            Some(theme) => vec![(THEME.into(), theme.clone())],
            None => self.config(),
        };
        let theme = config.iter().rfind(|(key, _)| key == THEME);
        let theme = theme.map(|(_, theme)| chosen(theme, scheme));
        // The config's own colors go over its theme's.
        let mut all = theme
            .filter(|theme| !theme.is_empty())
            .and_then(|theme| self.read(theme))
            .unwrap_or_default();
        all.extend(config);

        if !all.iter().any(|(key, _)| Theme::takes(key)) {
            all = settings(BUILT_IN);
        }
        let (theme, problems) = Theme::new(&all);
        for problem in problems {
            eprintln!("rextile-term: colors: {problem}");
        }
        theme
    }

    /// The settings of a theme, by name or path.
    fn read(&self, theme: &str) -> Option<Vec<Setting>> {
        let own = self.config.join("themes");
        let mut folders = std::iter::once(&own).chain(&self.themes);
        // Joined to a folder, a full path stays as it is.
        let found = folders.find_map(|folder| std::fs::read_to_string(folder.join(theme)).ok());
        if found.is_none() {
            eprintln!("rextile-term: no theme {theme:?}");
        }
        found.map(|file| settings(&file))
    }

    /// Whether the cursor blinks where the program doesn't say, as Ghostty's does.
    pub fn blinks(config: &[Setting]) -> bool {
        let set = config.iter().rfind(|(key, _)| key == BLINK);
        set.is_none_or(|(_, value)| value != "false")
    }

    /// What a bell does, as Ghostty's `bell-features` says.
    pub fn bell(config: &[Setting]) -> Bell {
        let mut bell = Bell::default();
        let Some((_, value)) = config.iter().rfind(|(key, _)| key == BELL) else {
            return bell;
        };
        for feature in value.split(',').map(str::trim) {
            let (feature, on) = match feature.strip_prefix("no-") {
                Some(feature) => (feature, false),
                None => (feature, true),
            };
            match feature {
                "title" => bell.title = on,
                "system" => bell.system = on,
                "true" => (bell.title, bell.system) = (true, true),
                "false" => (bell.title, bell.system) = (false, false),
                _ => {}
            }
        }
        bell
    }

    /// Ghostty's config, with the files it includes after it.
    pub fn config(&self) -> Vec<Setting> {
        let mut files: VecDeque<PathBuf> = CONFIGS.map(|name| self.config.join(name)).into();
        let (mut read, mut all) = (Vec::new(), Vec::new());
        while let Some(path) = files.pop_front() {
            if read.contains(&path) {
                continue;
            }
            let file = std::fs::read_to_string(&path).unwrap_or_default();
            let set = settings(&file);
            let folder = path.parent().unwrap_or(Path::new("/"));
            let included = set.iter().filter(|(key, _)| key == INCLUDE);
            files.extend(included.map(|(_, name)| folder.join(included_path(name))));
            all.extend(set);
            read.push(path);
        }
        all
    }
}

fn included_path(name: &str) -> &str {
    let name = name.strip_prefix(OPTIONAL).unwrap_or(name);
    name.trim_matches('"')
}

/// The theme for `scheme` in a setting: a name, or `light:one,dark:another`.
fn chosen(theme: &str, scheme: Scheme) -> &str {
    let mark = match scheme {
        Scheme::Light => "light:",
        Scheme::Dark => "dark:",
    };
    let named = theme.split(',').map(str::trim);
    named
        .filter_map(|one| one.strip_prefix(mark))
        .next_back()
        .map_or(theme, str::trim)
}

#[cfg(test)]
mod tests {
    use rex_fake::scratch;
    use rextile_vt::theme::RgbColor;

    use super::*;

    /// Files in a folder of their own, by path.
    fn source(name: &str, theme: Option<&str>, files: &[(&str, &str)]) -> Source {
        let dir = scratch(name);
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Source {
            theme: theme.map(Into::into),
            config: dir.join("ghostty"),
            themes: vec![dir.join("bundled")],
        }
    }

    fn gray(level: u8) -> RgbColor {
        RgbColor {
            r: level,
            g: level,
            b: level,
        }
    }

    #[test]
    fn the_cursor_blinks_unless_told_not_to() {
        for (file, blinks) in [
            ("", true),
            ("cursor-style-blink = false", false),
            ("cursor-style-blink = false\ncursor-style-blink =", true),
        ] {
            assert_eq!(Source::blinks(&settings(file)), blinks, "{file}");
        }
    }

    #[test]
    fn a_bell_does_what_its_features_say() {
        for (file, title, system) in [
            ("", true, false),
            ("bell-features =", true, false),
            ("bell-features = system,no-title", false, true),
            ("bell-features = no-attention, system", true, true),
            ("bell-features = false", false, false),
        ] {
            let bell = Source::bell(&settings(file));
            assert_eq!(bell, Bell { title, system }, "{file}");
        }
    }

    #[test]
    fn a_theme_is_picked_by_the_desktop_s_scheme() {
        for both in ["light:Day,dark:Night", "dark: Night , light: Day"] {
            assert_eq!(chosen(both, Scheme::Light), "Day");
            assert_eq!(chosen(both, Scheme::Dark), "Night");
        }
        assert_eq!(chosen("Night Owl", Scheme::Light), "Night Owl");
    }

    #[test]
    fn a_named_theme_leaves_the_config_out() {
        let files = [
            ("ghostty/config", "background = 111111\ntheme = Other"),
            ("bundled/Nord", "background = 222222"),
        ];
        let theme = source("theme-named", Some("Nord"), &files).theme(Scheme::Dark);
        assert_eq!(theme.background, gray(0x22));
    }

    #[test]
    fn the_user_s_theme_goes_before_the_bundled_one() {
        let files = [
            ("ghostty/themes/Nord", "background = 111111"),
            ("bundled/Nord", "background = 222222"),
        ];
        let theme = source("theme-user", Some("Nord"), &files).theme(Scheme::Dark);
        assert_eq!(theme.background, gray(0x11));
    }

    #[test]
    fn a_theme_can_be_a_path() {
        let mut source = source("theme-path", None, &[("mine", "background = 333333")]);
        let path = source.config.with_file_name("mine");
        source.theme = Some(path.to_string_lossy().into());
        assert_eq!(source.theme(Scheme::Dark).background, gray(0x33));
    }

    #[test]
    fn the_config_s_colors_go_over_its_theme_s() {
        let files = [
            ("ghostty/config", "background = 111111\ntheme = Nord"),
            ("ghostty/config.ghostty", "cursor-color = 444444"),
            (
                "bundled/Nord",
                "foreground = 222222\nbackground = 222222\ncursor-color = 222222",
            ),
        ];
        let theme = source("theme-config", None, &files).theme(Scheme::Dark);
        assert_eq!(theme.background, gray(0x11));
        assert_eq!(theme.text, gray(0x22));
        assert_eq!(theme.cursor, Some(gray(0x44)));
    }

    /// Each relative to the file that names it, and after all of that file.
    #[test]
    fn included_files_come_last() {
        let files = [
            (
                "ghostty/config",
                "config-file = sub/a\nconfig-file = ?none\nbackground = 111111",
            ),
            (
                "ghostty/sub/a",
                "background = 222222\nforeground = 222222\nconfig-file = b\n",
            ),
            // Around in a circle.
            ("ghostty/sub/b", "foreground = 333333\nconfig-file = a"),
        ];
        let theme = source("theme-includes", None, &files).theme(Scheme::Dark);
        assert_eq!(theme.background, gray(0x22));
        assert_eq!(theme.text, gray(0x33));
    }

    #[test]
    fn without_colors_anywhere_they_are_the_built_in_ones() {
        let (built_in, _) = Theme::new(&settings(BUILT_IN));
        let plain = source("theme-plain", None, &[("ghostty/config", "font-size = 9")]);
        assert_eq!(plain.theme(Scheme::Dark), built_in);
        let missing = source("theme-missing", Some("Nope"), &[]);
        assert_eq!(missing.theme(Scheme::Dark), built_in);
    }
}

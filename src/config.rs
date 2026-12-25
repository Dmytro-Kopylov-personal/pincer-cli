use crate::keymap::KeymapPreset;
use crate::state::{read_bounded_config_file, validated_home_dir};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::str::FromStr;

const MAX_CONFIG_FILE_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PersistedConfig {
    pub keymap: Option<KeymapPreset>,
    pub startup: Option<StartupConfig>,
    pub performance: Option<PerformanceConfig>,
    pub network: Option<NetworkConfig>,
    pub ui: Option<UiConfig>,
    /// Optional custom RSS / Atom feeds shown in tab 8 (`RSS`).
    pub feeds: Option<Vec<CustomFeedConfig>>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CustomFeedConfig {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct StartupConfig {
    pub feed: Option<String>,
    pub page: Option<u32>,
    pub restore_feed_page: Option<bool>,
    pub nav_mode: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct PerformanceConfig {
    pub prefetch_max_pages: Option<u32>,
    pub hn_progressive_initial_comments: Option<usize>,
    pub hn_progressive_step_comments: Option<usize>,
    pub hn_comments_fetch_concurrency: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct NetworkConfig {
    pub connect_timeout_ms: Option<u64>,
    pub request_timeout_ms: Option<u64>,
    pub retry_attempts: Option<usize>,
    pub retry_backoff_ms: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct UiConfig {
    pub high_contrast: Option<bool>,
    pub theme: Option<Theme>,
    pub density: Option<ListDensity>,
    pub images: Option<bool>,
    pub split_pane: Option<bool>,
}

/// Visual density for the story list view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ListDensity {
    /// One-line-per-story compact list.
    #[default]
    Compact,
    /// Two-line story cards with an aligned score column and dedicated metadata row.
    Cozy,
}

impl ListDensity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Cozy => "cozy",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Compact => Self::Cozy,
            Self::Cozy => Self::Compact,
        }
    }
}

impl FromStr for ListDensity {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" | "default" => Ok(Self::Compact),
            "cozy" | "comfortable" | "cards" => Ok(Self::Cozy),
            _ => Err(format!(
                "unknown density '{s}' (expected 'compact' or 'cozy')"
            )),
        }
    }
}

/// Color scheme for the terminal UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Theme {
    /// Default scheme for dark terminals.
    #[default]
    Dark,
    /// Signature warm crustacean palette (lobster coral + sunset amber).
    Pincer,
    /// Catppuccin Mocha palette.
    Catppuccin,
    /// Tokyo Night palette.
    TokyoNight,
    /// Gruvbox Dark palette.
    Gruvbox,
    /// Rosé Pine dark palette.
    RosePine,
    /// Nord Arctic dark palette.
    Nord,
    /// Dracula dark palette.
    Dracula,
    /// Dark-on-light scheme for light terminals.
    Light,
    /// Restricts the UI to the 16 ANSI terminal colors (no truecolor RGB).
    Ansi,
}

impl Theme {
    pub const ALL: [Theme; 10] = [
        Self::Dark,
        Self::Pincer,
        Self::Catppuccin,
        Self::TokyoNight,
        Self::Gruvbox,
        Self::RosePine,
        Self::Nord,
        Self::Dracula,
        Self::Light,
        Self::Ansi,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Pincer => "pincer",
            Self::Catppuccin => "catppuccin",
            Self::TokyoNight => "tokyo-night",
            Self::Gruvbox => "gruvbox",
            Self::RosePine => "rose-pine",
            Self::Nord => "nord",
            Self::Dracula => "dracula",
            Self::Light => "light",
            Self::Ansi => "ansi",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Dark => "Crisp slate dark with cyan & coral accents",
            Self::Pincer => "Signature lobster coral & sunset amber",
            Self::Catppuccin => "Catppuccin Mocha pastel dark",
            Self::TokyoNight => "Deep indigo neon night",
            Self::Gruvbox => "Warm retro earthy dark",
            Self::RosePine => "Muted pine, rose love & foam",
            Self::Nord => "Arctic frost blue & aurora tones",
            Self::Dracula => "Vibrant purple, cyan & pink",
            Self::Light => "Clean ink-on-paper for light terminals",
            Self::Ansi => "Strictly 16 ANSI colors (zero RGB)",
        }
    }

    pub fn cycle(self) -> Self {
        let idx = Self::ALL
            .iter()
            .position(|&candidate| candidate == self)
            .unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

impl FromStr for Theme {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "dark" | "default" => Ok(Self::Dark),
            "pincer" | "lobster" | "coral" => Ok(Self::Pincer),
            "catppuccin" | "mocha" | "catppuccin-mocha" => Ok(Self::Catppuccin),
            "tokyo-night" | "tokyonight" | "tokyo" => Ok(Self::TokyoNight),
            "gruvbox" | "gruvbox-dark" => Ok(Self::Gruvbox),
            "rose-pine" | "rosepine" | "rose" => Ok(Self::RosePine),
            "nord" => Ok(Self::Nord),
            "dracula" => Ok(Self::Dracula),
            "light" => Ok(Self::Light),
            "ansi" | "ansi16" | "ansi-16" | "16" => Ok(Self::Ansi),
            _ => Err(format!(
                "unknown theme '{s}' (expected 'dark', 'pincer', 'catppuccin', 'tokyo-night', 'gruvbox', 'rose-pine', 'nord', 'dracula', 'light', or 'ansi')"
            )),
        }
    }
}

pub fn load_config() -> anyhow::Result<Option<PersistedConfig>> {
    let path = config_file_path()?;
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err).with_context(|| format!("inspecting config {}", path.display()));
        }
    }
    let content = read_bounded_config_file(&path, MAX_CONFIG_FILE_BYTES)
        .with_context(|| format!("reading config from {}", path.display()))?;
    let state = serde_json::from_str::<PersistedConfig>(&content)
        .with_context(|| format!("parsing config from {}", path.display()))?;
    Ok(Some(state))
}

fn config_file_path() -> anyhow::Result<PathBuf> {
    Ok(validated_home_dir()?.join(".config/pincer-cli/config.json"))
}

#[cfg(test)]
mod tests {
    use super::{PersistedConfig, Theme, UiConfig};

    #[test]
    fn theme_parses_common_names() {
        assert_eq!("dark".parse::<Theme>().ok(), Some(Theme::Dark));
        assert_eq!("light".parse::<Theme>().ok(), Some(Theme::Light));
        assert_eq!("ANSI16".parse::<Theme>().ok(), Some(Theme::Ansi));
        assert!("solarized".parse::<Theme>().is_err());
    }

    #[test]
    fn ui_config_theme_is_optional_for_backward_compatibility() {
        let config: UiConfig = serde_json::from_str(r#"{"high_contrast": true}"#).unwrap();
        assert_eq!(config.theme, None);
        assert_eq!(config.high_contrast, Some(true));

        let config: UiConfig = serde_json::from_str(r#"{"theme": "light"}"#).unwrap();
        assert_eq!(config.theme, Some(Theme::Light));
    }

    #[test]
    fn persisted_config_deserializes_nested_sections() {
        let json = r#"
        {
          "keymap": "plain",
          "startup": { "feed": "hn-top", "page": 3, "restore_feed_page": true },
          "performance": {
            "prefetch_max_pages": 15,
            "hn_progressive_initial_comments": 8,
            "hn_progressive_step_comments": 12,
            "hn_comments_fetch_concurrency": 6
          },
          "network": {
            "connect_timeout_ms": 4000,
            "request_timeout_ms": 10000,
            "retry_attempts": 3,
            "retry_backoff_ms": 150
          },
          "ui": { "high_contrast": true }
        }
        "#;

        let parsed: PersistedConfig = serde_json::from_str(json).expect("valid config json");
        assert_eq!(
            parsed.startup.and_then(|s| s.feed),
            Some("hn-top".to_string())
        );
    }
}

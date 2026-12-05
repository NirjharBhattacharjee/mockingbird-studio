//! `server.toml`. `[make]` has the keys the app's `[make]` has, plus
//! `mockingbird`, the program, which the app keeps at the top of its
//! config.toml. `[limits]` holds what `serve` takes.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// How long one step's agent run may take unless `[make] minutes` says.
const MINUTES: u64 = 30;
/// The largest recording taken unless `[limits] recording_mb` says: 4 GB.
const RECORDING_MB: u64 = 4096;
/// The most one upload or download request carries unless `[limits]
/// part_mb` says.
const PART_MB: u64 = 64;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub make: Make,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// The largest recording `POST /videos` takes, in MB.
    #[serde(default = "recording_mb")]
    pub recording_mb: u64,
    /// The most one request to a file route carries, in MB.
    #[serde(default = "part_mb")]
    pub part_mb: u64,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            recording_mb: RECORDING_MB,
            part_mb: PART_MB,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Make {
    /// The agent CLI's words, such as `["claude"]`.
    pub agent: Vec<String>,
    #[serde(default = "minutes")]
    pub minutes: u64,
    #[serde(default = "one")]
    pub at_once: usize,
    /// mockingbird's plugin folder, a full path.
    pub plugin: PathBuf,
    #[serde(default = "ffmpeg")]
    pub ffmpeg: PathBuf,
    #[serde(default = "mockingbird")]
    pub mockingbird: PathBuf,
}

fn part_mb() -> u64 {
    PART_MB
}
fn minutes() -> u64 {
    MINUTES
}
fn one() -> usize {
    1
}
fn recording_mb() -> u64 {
    RECORDING_MB
}
fn ffmpeg() -> PathBuf {
    "ffmpeg".into()
}
fn mockingbird() -> PathBuf {
    "mockingbird".into()
}

/// The `server.toml` at `path`, checked.
pub fn read(path: &Path) -> Result<Server, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Couldn't read {} ({e}).", path.display()))?;
    let s = toml::from_str::<Server>(&text)
        .map_err(|e| format!("{} isn't right: {e}", path.display()))?;
    if s.limits.recording_mb == 0 {
        return Err(format!(
            "In {}, [limits] recording_mb should be the largest recording taken in MB, 1 or more.",
            path.display()
        ));
    }
    if !(1..=1024).contains(&s.limits.part_mb) {
        return Err(format!(
            "In {}, [limits] part_mb should be the most one request carries in MB, 1 to 1024.",
            path.display()
        ));
    }
    let m = &s.make;
    let bad = |what: &str| Err(format!("In {}, [make] {what}.", path.display()));
    if m.agent.first().is_none_or(|w| w.is_empty()) {
        return bad("agent should be the agent CLI's words, such as [\"claude\"]");
    }
    if m.minutes == 0 {
        return bad("minutes should be a whole number of minutes, 1 or more");
    }
    if !(1..=16).contains(&m.at_once) {
        return bad("at_once should be how many agent runs may make a picture at once, 1 to 16");
    }
    if !m.plugin.is_absolute() {
        return bad("plugin should be mockingbird's plugin folder, a full path");
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf(text: &str) -> Result<Server, String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.toml");
        std::fs::write(&path, text).unwrap();
        read(&path)
    }

    #[test]
    fn make_has_the_apps_keys_and_defaults() {
        let s = conf("[make]\nagent = [\"claude\"]\nplugin = \"/opt/mb\"\n").unwrap();
        assert_eq!((s.limits.recording_mb, s.limits.part_mb), (4096, 64));
        let m = s.make;
        assert_eq!((m.minutes, m.at_once), (30, 1));
        assert_eq!(m.ffmpeg, Path::new("ffmpeg"));
        assert_eq!(m.mockingbird, Path::new("mockingbird"));
        for (bad, says) in [
            ("[make]\nagent = []\nplugin = \"/opt/mb\"", "agent should"),
            ("[make]\nagent = [\"c\"]\nplugin = \"mb\"", "plugin should"),
            (
                "[make]\nagent = [\"c\"]\nplugin = \"/mb\"\nminutes = 0",
                "minutes",
            ),
            (
                "[make]\nagent = [\"c\"]\nplugin = \"/mb\"\nat_once = 17",
                "at_once",
            ),
            (
                "[make]\nagent = [\"c\"]\nplugin = \"/mb\"\nkey = \"x\"",
                "unknown field",
            ),
            ("", "missing field `make`"),
            (
                "[make]\nagent = [\"c\"]\nplugin = \"/mb\"\n[limits]\nrecording_mb = 0",
                "recording_mb",
            ),
            (
                "[make]\nagent = [\"c\"]\nplugin = \"/mb\"\n[limits]\npart_mb = 0",
                "part_mb",
            ),
        ] {
            let e = conf(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }
}

//! Native per-user configuration paths; only presentation settings and message drafts live here.
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentBackendKind {
    #[default]
    Cli,
    Acp,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// Whether prompts go to a plain CLI (`cli`) or an ACP stdio agent (`acp`).
    pub backend: AgentBackendKind,
    /// External agent command, e.g. `["claude", "-p"]`, `["opencode", "run"]`, or
    /// `["opencode", "acp"]` when `backend` is `acp`.
    pub command: Vec<String>,
    pub prompt_via: PromptDelivery,
    pub extra_env: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PromptDelivery {
    #[default]
    Stdin,
    FinalArg,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            backend: AgentBackendKind::Cli,
            command: vec![],
            prompt_via: PromptDelivery::Stdin,
            extra_env: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub dark: bool,
    pub group_folders: bool,
    pub soft_wrap: bool,
    pub drafts: BTreeMap<PathBuf, String>,
    pub agent: AgentSettings,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            dark: false,
            group_folders: true,
            soft_wrap: true,
            drafts: BTreeMap::new(),
            agent: AgentSettings::default(),
        }
    }
}
impl Settings {
    pub fn defaults() -> Self {
        Self::default()
    }
    pub fn path() -> Result<PathBuf> {
        if let Some(path) = std::env::var_os("DIFLY_CONFIG_DIR") {
            return Ok(PathBuf::from(path).join("settings.json"));
        }
        directories::ProjectDirs::from("dev", "tommica", "difly")
            .map(|p| p.config_dir().join("settings.json"))
            .context("Could not determine the user configuration directory")
    }
    pub fn load(path: &Path) -> Result<Self> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("Read Difly settings"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::defaults()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn load_migrating(path: &Path) -> Result<Self> {
        if path.exists() || std::env::var_os("DIFLY_CONFIG_DIR").is_some() {
            return Self::load(path);
        }
        let mut settings = Self::defaults();
        if let Some(old) = directories::ProjectDirs::from("", "", "difly") {
            let file = old.data_dir().join("app.ron");
            if let Ok(data) = fs::read_to_string(file)
                && let Ok(values) = ron::from_str::<BTreeMap<String, String>>(&data)
            {
                settings.dark = values.get("theme").is_some_and(|s| s == "dark");
            }
        }
        Ok(settings)
    }
    pub fn save(&self, path: &Path) -> Result<()> {
        let parent = path.parent().context("Settings path needs a parent")?;
        fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write;
        file.write_all(&serde_json::to_vec_pretty(self)?)?;
        file.flush()?;
        file.persist(path).map_err(|e| e.error)?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_settings_default_to_light_and_preferences_and_drafts_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::load(&path).unwrap();
        assert!(!settings.dark && settings.group_folders && settings.soft_wrap);
        settings.dark = true;
        settings
            .drafts
            .insert(PathBuf::from("repo"), "message".into());
        settings.save(&path).unwrap();
        let saved = Settings::load(&path).unwrap();
        assert!(saved.dark);
        assert_eq!(saved.drafts[Path::new("repo")], "message");
        fs::write(&path, "bad settings").unwrap();
        assert!(Settings::load(&path).is_err());
    }
    #[test]
    fn older_settings_with_missing_fields_keep_new_defaults() {
        let settings: Settings = serde_json::from_str(r#"{"dark":true}"#).unwrap();
        assert!(settings.dark && settings.soft_wrap && settings.group_folders);
        assert!(settings.agent.command.is_empty());
    }

    #[test]
    fn agent_settings_round_trip_and_backward_compatible() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::load(&path).unwrap();
        settings.agent.command = vec!["echo".into(), "agent".into()];
        settings.agent.prompt_via = PromptDelivery::FinalArg;
        settings.agent.extra_env.insert("FOO".into(), "bar".into());
        settings.save(&path).unwrap();
        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.agent.command, ["echo", "agent"]);
        assert_eq!(loaded.agent.prompt_via, PromptDelivery::FinalArg);
        assert_eq!(
            loaded.agent.extra_env.get("FOO").map(String::as_str),
            Some("bar")
        );
        let legacy: Settings = serde_json::from_str(r#"{"dark":false,"soft_wrap":true}"#).unwrap();
        assert!(legacy.agent.command.is_empty());
        assert_eq!(legacy.agent.backend, AgentBackendKind::Cli);
    }

    #[test]
    fn agent_acp_backend_round_trip() {
        let settings: Settings =
            serde_json::from_str(r#"{"agent":{"backend":"acp","command":["opencode","acp"]}}"#)
                .unwrap();
        assert_eq!(settings.agent.backend, AgentBackendKind::Acp);
        assert_eq!(settings.agent.command, ["opencode", "acp"]);
    }
}

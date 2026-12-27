use crate::model::Provider;
use serde::{Deserialize, Serialize};
use std::env;
use std::fs::write;
use std::fs::{create_dir_all, read_to_string};
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use toml::{from_str, to_string};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct LLM {
    pub provider: Provider,
    pub model: String,
    pub api_key: Option<String>,
    pub url: Option<String>,
    pub default_temperature: f64,
    /// Overrides the model's context window, in tokens. Needed for models the
    /// daemon does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Config {
    pub llm: LLM,
}

pub fn default_config() -> Config {
    let api_key = env::var("OPENAI_API_KEY").ok();
    Config {
        llm: LLM {
            provider: Provider::OpenAI,
            model: "gpt-3.5-turbo".to_string(),
            api_key,
            url: None,
            default_temperature: 0.0,
            context_window: None,
        },
    }
}

#[cfg(test)]
thread_local! {
    static TEST_CONFIG: std::cell::RefCell<Option<PathBuf>> = Default::default();
}

/// Makes `load_config` on this thread read `cfg_path`, not the user's own file.
#[cfg(test)]
pub(crate) fn use_test_config(cfg_path: PathBuf) {
    TEST_CONFIG.set(Some(cfg_path));
}

pub async fn load_config() -> Result<Config, Error> {
    #[cfg(test)]
    if let Some(cfg_path) = TEST_CONFIG.with_borrow(Clone::clone) {
        return load_config_from(&cfg_path).await;
    }
    load_config_from(&get_config_path()?).await
}

async fn load_config_from(cfg_path: &Path) -> Result<Config, Error> {
    let content = read_to_string(cfg_path)?;
    let toml_parsing: Result<Config, toml::de::Error> = from_str(&content);
    toml_parsing.map_err(|e| Error::new(ErrorKind::InvalidData, e))
}

pub fn save_config(config: &Config) -> Result<(), Error> {
    let cfg_path = get_config_path()?;
    if !cfg_path.exists() {
        if let Some(parent) = cfg_path.parent() {
            create_dir_all(parent)?;
        }
    }
    save_config_to(&cfg_path, config)
}

fn save_config_to(cfg_path: &PathBuf, config: &Config) -> Result<(), Error> {
    write(cfg_path, to_string(config).unwrap())
}

/// The directory that holds the config file and the daemon's other files.
pub fn get_config_dir() -> Result<PathBuf, Error> {
    let mut dir = get_config_path()?;
    dir.pop();
    Ok(dir)
}

fn get_config_path() -> Result<PathBuf, Error> {
    let os = env::consts::OS;
    match os {
        "linux" | "macos" => {
            if let Ok(cfg_path) = env::var("XDG_CONFIG_HOME") {
                Ok(PathBuf::from(cfg_path).join("mobius/config.toml"))
            } else if let Ok(home) = env::var("HOME") {
                Ok(PathBuf::from(home).join(".config/mobius/config.toml"))
            } else {
                Err(Error::new(
                    ErrorKind::NotFound,
                    "cannot determine the config path, check HOME or XDG_CONFIG_HOME.",
                ))
            }
        }
        "windows" => {
            let appdata = env::var("APPDATA");
            if let Ok(cfg_path) = appdata {
                Ok(PathBuf::from(cfg_path).join("mobius\\config.toml"))
            } else {
                Err(Error::new(
                    ErrorKind::NotFound,
                    "%APPDATA% cannot be resolved",
                ))
            }
        }
        _ => Err(Error::new(ErrorKind::Unsupported, "OS not supported")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::remove_file;

    #[test]
    fn test_get_config_path() {
        let os = env::consts::OS;
        let path = get_config_path().unwrap();
        match os {
            "linux" | "macos" => {
                assert_eq!(
                    path.to_str().unwrap(),
                    format!("{}/.config/mobius/config.toml", env::var("HOME").unwrap())
                );
            }
            "windows" => {
                assert_eq!(
                    path.to_str().unwrap(),
                    format!("{}\\mobius\\config.toml", env::var("APPDATA").unwrap())
                );
            }
            _ => {
                panic!("OS not supported");
            }
        }
    }

    #[tokio::test]
    async fn test_read_write_config() {
        let config = Config {
            llm: LLM {
                provider: Provider::OpenAI,
                model: "gpt-3.5-turbo".to_string(),
                api_key: Some("test".to_string()),
                url: None,
                default_temperature: 0.7,
                context_window: Some(1000),
            },
        };
        let tmp_cfg_file = env::temp_dir().join("test_read_write_config.toml");
        remove_file(&tmp_cfg_file).ok();
        save_config_to(&tmp_cfg_file, &config).expect("Failed to save config");
        let loaded_config = load_config_from(&tmp_cfg_file)
            .await
            .expect("Failed to load config");
        assert_eq!(config, loaded_config);
    }
}

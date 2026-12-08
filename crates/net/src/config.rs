//! Persistent configuration: paired devices, folders, UI settings.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DeviceConf {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub added: i64,
    #[serde(default)]
    pub last_seen: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FolderConf {
    pub id: String,
    pub label: String,
    pub path: PathBuf,
    /// Device ids this folder is shared with.
    #[serde(default)]
    pub devices: Vec<String>,
    #[serde(default)]
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub device_name: String,
    #[serde(default)]
    pub devices: Vec<DeviceConf>,
    #[serde(default)]
    pub folders: Vec<FolderConf>,
    /// `folder_id/device_id` offers the user dismissed.
    #[serde(default)]
    pub ignored_offers: Vec<String>,
    #[serde(default = "default_trash_days")]
    pub trash_days: u32,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
}

fn default_trash_days() -> u32 {
    30
}

impl Config {
    pub fn path(data_dir: &Path) -> PathBuf {
        data_dir.join("config.json")
    }

    pub fn load_or_default(data_dir: &Path, default_name: &str) -> Result<Config> {
        match std::fs::read(Self::path(data_dir)) {
            Ok(bytes) => serde_json::from_slice(&bytes).context("config.json is damaged"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config {
                device_name: default_name.to_string(),
                devices: Vec::new(),
                folders: Vec::new(),
                ignored_offers: Vec::new(),
                trash_days: 30,
                settings: BTreeMap::new(),
            }),
            Err(e) => Err(e.into()),
        }
    }

    /// Atomic write: temporary file, then rename.
    pub fn save(&self, data_dir: &Path) -> Result<()> {
        std::fs::create_dir_all(data_dir)?;
        let tmp = data_dir.join("config.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, Self::path(data_dir))?;
        Ok(())
    }

    pub fn device(&self, id: &str) -> Option<&DeviceConf> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub fn folder(&self, id: &str) -> Option<&FolderConf> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn folder_mut(&mut self, id: &str) -> Option<&mut FolderConf> {
        self.folders.iter_mut().find(|f| f.id == id)
    }

    pub fn device_name(&self, id: &str) -> String {
        self.device(id)
            .map(|d| d.name.clone())
            .unwrap_or_else(|| format!("{}…", &id[..8.min(id.len())]))
    }
}

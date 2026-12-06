//! Who may watch: admins from the config, plus players an admin approved (persisted).

use crate::config::AccessConfig;
use crate::protocol::codec::format_uuid;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Admin,
    Approved,
    /// Waits in the lobby until an admin decides.
    Pending,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Approval {
    pub name: String,
    pub uuid: String,
    pub by: String,
    pub at: u64,
}

pub struct Access {
    config: AccessConfig,
    path: PathBuf,
    approved: Mutex<BTreeMap<String, Approval>>,
}

impl Access {
    pub fn load(config: AccessConfig, data_dir: &std::path::Path) -> Self {
        let path = data_dir.join("approved.json");
        let list: Vec<Approval> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let approved = list.into_iter().map(|a| (a.name.to_lowercase(), a)).collect();
        Access { config, path, approved: Mutex::new(approved) }
    }

    pub fn standing(&self, name: &str, uuid: u128) -> Standing {
        let uuid = format_uuid(uuid);
        if self.config.admins.iter().any(|a| a.eq_ignore_ascii_case(name) || a.eq_ignore_ascii_case(&uuid)) {
            Standing::Admin
        } else if !self.config.require_approval || self.approved.lock().unwrap().contains_key(&name.to_lowercase()) {
            Standing::Approved
        } else {
            Standing::Pending
        }
    }

    pub fn approve(&self, name: &str, uuid: u128, by: &str) -> Result<()> {
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let a = Approval { name: name.to_string(), uuid: format_uuid(uuid), by: by.to_string(), at };
        self.approved.lock().unwrap().insert(name.to_lowercase(), a);
        self.save()
    }
    /// Returns whether they were approved before.
    pub fn revoke(&self, name: &str) -> Result<bool> {
        let removed = self.approved.lock().unwrap().remove(&name.to_lowercase()).is_some();
        if removed {
            self.save()?;
        }
        Ok(removed)
    }
    pub fn approved(&self) -> Vec<Approval> {
        self.approved.lock().unwrap().values().cloned().collect()
    }
    fn save(&self) -> Result<()> {
        let list = self.approved();
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&list)?)?;
        std::fs::rename(tmp, &self.path)?;
        Ok(())
    }
}

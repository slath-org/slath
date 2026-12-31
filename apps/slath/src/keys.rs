// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Whether the master keys that stored secrets need are here.

use std::path::PathBuf;

use slath_auth::MasterKey;
use slath_core::config::Config;

/// Master keys that stored secrets were encrypted with, but that this
/// installation doesn't have. It happens after a restore, as backups never
/// contain the key.
#[derive(Debug, PartialEq, Eq)]
pub struct MissingKeys {
    /// Where the master key belongs, and the ID of the one that's there.
    pub path: PathBuf,
    pub present: Option<String>,
    /// The missing keys' IDs with the number of secrets that need them.
    pub missing: Vec<(String, i64)>,
}

impl MissingKeys {
    /// What's missing in one sentence, or `None` if every key is here.
    pub fn problem(&self) -> Option<String> {
        if self.missing.is_empty() {
            return None;
        }
        let keys: Vec<String> = self
            .missing
            .iter()
            .map(|(id, n)| format!("{id} (stored secrets that need it: {n})"))
            .collect();
        let there = match &self.present {
            Some(id) => format!("{} contains the key {id}", self.path.display()),
            None => format!("{} contains no key", self.path.display()),
        };
        Some(format!(
            "this master key is missing: {}; {there}",
            keys.join(", ")
        ))
    }
}

/// Compares the keys that stored secrets need with the configured ones. Unlike
/// a start of the server, this never creates a key.
pub async fn missing(cfg: &Config, pool: &slath_db::PgPool) -> Result<MissingKeys, String> {
    let path = crate::config::master_key_path(cfg);
    let present = MasterKey::load(&path).ok().map(|k| k.id().to_owned());
    let old = cfg.secrets.old_key_files.iter();
    let here: Vec<String> = old
        .filter_map(|p| MasterKey::load(p).ok().map(|k| k.id().to_owned()))
        .chain(present.clone())
        .collect();
    let mut missing = slath_db::secrets::usage(pool)
        .await
        .map_err(|e| e.to_string())?;
    missing.retain(|(id, _)| !here.contains(id));
    Ok(MissingKeys {
        path,
        present,
        missing,
    })
}

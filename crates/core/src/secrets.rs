//! Secrets this machine knows about: their names, where their values come
//! from and where they may be sent. Never the values themselves.
//!
//! The registry lives in `secrets.json` in the Habitat home. Each secret
//! names a source, today an environment variable (`secret://env/NAME`), read
//! when an agent runs, and the domains it may be sent to. An agent uses a
//! secret only if it was granted it (`habitat grant NAME --secret ...`), and
//! only through the broker, which fills it into requests to those domains.
//!
//! See `docs/architecture/broker.md`.

use crate::{CoreError, SecretRef};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

const FORMAT_VERSION: u32 = 0;

/// Where a secret's value comes from, and where it may go.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretSpec {
    /// The source, such as `secret://env/GITHUB_TOKEN`.
    pub source: SecretRef,
    /// Hosts it may be sent to, with their subdomains.
    pub domains: Vec<String>,
}

impl SecretSpec {
    /// Reads the value now. `None` when the source has no value.
    pub fn value(&self) -> Option<String> {
        let rest = self.source.0.strip_prefix("secret://")?;
        let (provider, name) = rest.split_once('/')?;
        match provider {
            "env" => std::env::var(name).ok().filter(|v| !v.is_empty()),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    format_version: u32,
    secrets: BTreeMap<String, SecretSpec>,
}

/// The machine's secret registry.
#[derive(Debug)]
pub struct Secrets {
    path: PathBuf,
    file: SecretsFile,
}

impl Secrets {
    /// Opens the registry at `path`; a missing file means no secrets.
    pub fn open(path: &Path) -> Result<Self, CoreError> {
        let file = match fs::read_to_string(path) {
            Ok(text) => {
                let file: SecretsFile = serde_json::from_str(&text)
                    .map_err(|e| CoreError::Corrupt(format!("{}: {e}", path.display())))?;
                if file.format_version != FORMAT_VERSION {
                    return Err(CoreError::UnsupportedVersion(file.format_version));
                }
                file
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => SecretsFile::default(),
            Err(err) => return Err(err.into()),
        };
        Ok(Self {
            path: path.to_owned(),
            file,
        })
    }

    /// Adds or replaces a secret.
    pub fn set(
        &mut self,
        name: &str,
        source: SecretRef,
        domains: Vec<String>,
    ) -> Result<(), CoreError> {
        validate(name)?;
        if !source.0.starts_with("secret://env/") {
            return Err(CoreError::InvalidSecretRef(source.0));
        }
        let domains: Vec<String> = domains
            .into_iter()
            .map(|d| d.trim().trim_end_matches('.').to_ascii_lowercase())
            .filter(|d| !d.is_empty())
            .collect();
        if domains.is_empty()
            || domains
                .iter()
                .any(|d| d == "*" || !d.contains('.') && d != "localhost")
        {
            return Err(CoreError::Corrupt(
                "a secret needs at least one domain, such as api.github.com (no `*`)".into(),
            ));
        }
        self.file
            .secrets
            .insert(name.to_owned(), SecretSpec { source, domains });
        self.save()
    }

    /// Removes a secret. Returns whether it existed.
    pub fn remove(&mut self, name: &str) -> Result<bool, CoreError> {
        let existed = self.file.secrets.remove(name).is_some();
        self.save()?;
        Ok(existed)
    }

    /// A secret by name.
    pub fn get(&self, name: &str) -> Option<&SecretSpec> {
        self.file.secrets.get(name)
    }

    /// All secrets, by name.
    pub fn all(&self) -> impl Iterator<Item = (&String, &SecretSpec)> {
        self.file.secrets.iter()
    }

    fn save(&self) -> Result<(), CoreError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(&SecretsFile {
            format_version: FORMAT_VERSION,
            secrets: self.file.secrets.clone(),
        })
        .map_err(|e| CoreError::Corrupt(e.to_string()))?;
        let tmp = self.path.with_extension("json.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }
}

/// Secret names: 1 to 64 of a-z, 0-9, `-`, `_`.
pub fn validate(name: &str) -> Result<(), CoreError> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if ok {
        Ok(())
    } else {
        Err(CoreError::Corrupt(format!(
            "invalid secret name `{name}`: use a-z, 0-9, `-` and `_`"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_registry_keeps_sources_and_domains_never_values() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secrets.json");
        let mut secrets = Secrets::open(&path).unwrap();
        secrets
            .set(
                "github",
                SecretRef::parse("secret://env/HABITAT_TEST_TOKEN_X").unwrap(),
                vec!["API.GitHub.com".into()],
            )
            .unwrap();
        assert!(
            secrets
                .set(
                    "bad name",
                    SecretRef::parse("secret://env/X").unwrap(),
                    vec!["a.com".into()]
                )
                .is_err()
        );
        assert!(
            secrets
                .set(
                    "any",
                    SecretRef::parse("secret://env/X").unwrap(),
                    vec!["*".into()]
                )
                .is_err()
        );
        assert!(
            secrets
                .set("none", SecretRef::parse("secret://env/X").unwrap(), vec![])
                .is_err()
        );

        let again = Secrets::open(&path).unwrap();
        let spec = again.get("github").unwrap();
        assert_eq!(spec.domains, ["api.github.com"]);
        assert_eq!(spec.value(), None, "the variable is not set");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("secret://env/HABITAT_TEST_TOKEN_X"));

        let mut again = again;
        assert!(again.remove("github").unwrap());
        assert!(Secrets::open(&path).unwrap().get("github").is_none());
    }
}

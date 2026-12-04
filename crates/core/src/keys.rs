//! This machine's key for receiving agents.
//!
//! Bundles can be encrypted to a public key instead of a passphrase. Each
//! machine keeps one [age](https://age-encryption.org) post-quantum hybrid
//! identity (ML-KEM-768 + X25519) in its Habitat home (`identity.txt`). The
//! public key (`age1pq1...`) is safe to share; the identity file is not, and
//! losing it means bundles sent to this machine cannot be opened.
//!
//! The file uses the same format as `age-keygen -pq`, so the standard `age`
//! tool (1.3 or later) can open bundles too.

use crate::CoreError;
pub use age::pq::{Identity, Recipient};
use age::secrecy::ExposeSecret;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::str::FromStr;

/// Reads the identity at `path`, if there is one.
pub fn load(path: &Path) -> Result<Option<Identity>, CoreError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    };
    parse_identity(&text)
        .map(Some)
        .map_err(|e| CoreError::Crypto(format!("{}: {e}", path.display())))
}

/// Reads the identity at `path`, creating it first if it does not exist.
/// Returns whether it was created.
pub fn load_or_create(path: &Path) -> Result<(Identity, bool), CoreError> {
    if let Some(identity) = load(path)? {
        return Ok((identity, false));
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let identity = Identity::generate();
    let text = format!(
        "# created: {}\n# public key: {}\n{}\n",
        crate::history::now(),
        identity.to_public(),
        identity.to_string().expose_secret()
    );
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    Ok((identity, true))
}

/// The public key of an identity, as `age1pq1...`.
pub fn public_key(identity: &Identity) -> String {
    identity.to_public().to_string()
}

/// Parses a public key (`age1pq1...`).
pub fn parse_recipient(key: &str) -> Result<Recipient, CoreError> {
    Recipient::from_str(key.trim())
        .map_err(|e| CoreError::Crypto(format!("invalid public key `{}`: {e}", key.trim())))
}

/// Parses an identity file: the first key line, ignoring
/// comments and blank lines.
pub fn parse_identity(text: &str) -> Result<Identity, String> {
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .ok_or("no key in the identity file")?;
    Identity::from_str(line).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_key_is_created_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("identity.txt");
        assert!(load(&path).unwrap().is_none());
        let (first, created) = load_or_create(&path).unwrap();
        assert!(created);
        let (again, created) = load_or_create(&path).unwrap();
        assert!(!created);
        assert_eq!(public_key(&first), public_key(&again));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(&format!("# public key: {}", public_key(&first))));
        assert!(public_key(&first).starts_with("age1pq1"));
        parse_recipient(&public_key(&first)).unwrap();
        assert!(parse_recipient("age1nope").is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "only the owner can read it");
        }
    }
}

//! Portable bundles: an agent's whole history in one file, so it can move to
//! another machine.
//!
//! A bundle is a gzip-compressed tar archive, encrypted by default with
//! [age](https://age-encryption.org):
//!
//! ```text
//! bundle.json                 what this is: format, agent id, name, time
//! <name>/agent.json           the agent folder, as it is on disk
//! <name>/log/000000.jsonl
//! <name>/workspace/...
//! <name>/legacy.md            if retired
//! ```
//!
//! A bundle is sealed with a passphrase (scrypt) or to one or more public
//! keys (post-quantum hybrid, see [`crate::keys`]), or left plain when the owner asks.
//! Plain bundles start with the gzip magic; sealed ones with the age header.
//!
//! Moving is exclusive: the source records the move and stops running
//! (`moving` state), so the agent never lives in two places at once.
//!
//! See `docs/architecture/lifecycle.md`.

use crate::history::History;
use crate::{CoreError, LifecycleState, LogEntry};
use age::secrecy::ExposeSecret;
pub use age::secrecy::SecretString;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};

/// Format name written in `bundle.json`.
pub const FORMAT: &str = "habitat-bundle";
/// Version of the bundle format.
pub const VERSION: u32 = 0;

const GZIP_MAGIC: &[u8] = &[0x1f, 0x8b];
const AGE_MAGIC: &[u8] = b"age-encryption.org/";

/// scrypt work factor. `None` lets age pick about one second on this machine.
#[cfg(not(test))]
const WORK_FACTOR: Option<u8> = None;
#[cfg(test)]
const WORK_FACTOR: Option<u8> = Some(8);

/// The description stored as `bundle.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BundleInfo {
    /// Always `habitat-bundle`.
    pub format: String,
    /// Bundle format version.
    pub version: u32,
    /// The agent's stable id.
    pub agent_id: String,
    /// The agent's name, also the folder inside the bundle.
    pub name: String,
    /// When the bundle was made, RFC 3339.
    pub created_at: String,
}

/// How a bundle is sealed when it is written.
pub enum Seal {
    /// Not encrypted. Anyone with the file can read the agent.
    Plain,
    /// Encrypted with a passphrase.
    Passphrase(SecretString),
    /// Encrypted to public keys: any matching identity opens it.
    Recipients(Vec<age::pq::Recipient>),
}

/// How a bundle on disk is sealed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sealing {
    /// Not encrypted.
    Plain,
    /// Needs its passphrase.
    Passphrase,
    /// Needs a matching identity.
    Recipients,
}

/// What can open a sealed bundle.
#[derive(Default)]
pub struct Unlock {
    /// Identities to try, usually this machine's key.
    pub identities: Vec<age::pq::Identity>,
    /// The passphrase, for passphrase bundles.
    pub passphrase: Option<SecretString>,
}

/// Moves an agent out: records the move, marks it `moving` so it cannot run
/// here any more, and writes its bundle to `out`.
pub fn move_out(
    history: &mut History,
    out: &Path,
    from: &str,
    seal: &Seal,
) -> Result<BundleInfo, CoreError> {
    let manifest = history.manifest()?;
    if manifest.state == LifecycleState::Moving {
        return Err(CoreError::Corrupt(format!(
            "agent `{}` has already moved away",
            manifest.name
        )));
    }
    if out.exists() {
        return Err(CoreError::AlreadyExists(out.display().to_string()));
    }
    if let Seal::Recipients(keys) = seal {
        if keys.is_empty() {
            return Err(CoreError::Crypto("no public key to encrypt to".into()));
        }
    }
    let to = format!(
        "bundle:{}",
        out.file_name().and_then(|n| n.to_str()).unwrap_or("bundle")
    );
    history.append(LogEntry::Moved {
        from_body: from.to_owned(),
        to_body: to,
    })?;
    history.set_state(LifecycleState::Moving)?;

    let info = BundleInfo {
        format: FORMAT.into(),
        version: VERSION,
        agent_id: manifest.agent_id.0.clone(),
        name: manifest.name.clone(),
        created_at: crate::history::now(),
    };
    if let Err(err) = write(history.dir(), &info, out, seal) {
        // The bundle was not written: the agent stays here.
        let _ = fs::remove_file(out);
        history.set_state(state_before_move(history)?)?;
        return Err(err);
    }
    Ok(info)
}

fn write(dir: &Path, info: &BundleInfo, out: &Path, seal: &Seal) -> Result<(), CoreError> {
    let file = File::options().write(true).create_new(true).open(out)?;
    let recipients: Vec<Box<dyn age::Recipient>> = match seal {
        Seal::Plain => {
            write_tar(dir, info, file)?.sync_all()?;
            return Ok(());
        }
        Seal::Passphrase(passphrase) => {
            if passphrase.expose_secret().is_empty() {
                return Err(CoreError::Crypto("the passphrase is empty".into()));
            }
            let mut recipient =
                age::scrypt::Recipient::new(passphrase.expose_secret().to_owned().into());
            if let Some(log_n) = WORK_FACTOR {
                recipient.set_work_factor(log_n);
            }
            vec![Box::new(recipient)]
        }
        Seal::Recipients(keys) => keys
            .iter()
            .map(|k| Box::new(k.clone()) as Box<dyn age::Recipient>)
            .collect(),
    };
    let encryptor = age::Encryptor::with_recipients(recipients.iter().map(|r| r.as_ref()))
        .map_err(|e| CoreError::Crypto(e.to_string()))?;
    let sealed = encryptor.wrap_output(file)?;
    write_tar(dir, info, sealed)?.finish()?.sync_all()?;
    Ok(())
}

fn write_tar<W: Write>(dir: &Path, info: &BundleInfo, out: W) -> Result<W, CoreError> {
    let mut tar = tar::Builder::new(GzEncoder::new(out, Compression::default()));
    let json = serde_json::to_vec_pretty(info)
        .map_err(|e| CoreError::Corrupt(format!("bundle.json: {e}")))?;
    let mut header = tar::Header::new_gnu();
    header.set_size(json.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "bundle.json", json.as_slice())?;
    tar.append_dir_all(&info.name, dir)?;
    Ok(tar.into_inner()?.finish()?)
}

/// Tells how a bundle is sealed, without opening it.
pub fn sealing(bundle: &Path) -> Result<Sealing, CoreError> {
    let mut file = BufReader::new(File::open(bundle)?);
    let head = file.fill_buf()?;
    if head.starts_with(GZIP_MAGIC) {
        return Ok(Sealing::Plain);
    }
    if !head.starts_with(AGE_MAGIC) {
        return Err(CoreError::Corrupt("not a Habitat bundle".into()));
    }
    let decryptor = age::Decryptor::new_buffered(file).map_err(crypto_error)?;
    Ok(if decryptor.is_scrypt() {
        Sealing::Passphrase
    } else {
        Sealing::Recipients
    })
}

/// Opens a bundle for reading, decrypting it if it is sealed.
fn open(
    bundle: &Path,
    unlock: &Unlock,
) -> Result<tar::Archive<GzDecoder<Box<dyn Read>>>, CoreError> {
    let mut file = BufReader::new(File::open(bundle)?);
    let head = file.fill_buf()?;
    let reader: Box<dyn Read> = if head.starts_with(GZIP_MAGIC) {
        Box::new(file)
    } else if head.starts_with(AGE_MAGIC) {
        let decryptor = age::Decryptor::new_buffered(file).map_err(crypto_error)?;
        let reader = if decryptor.is_scrypt() {
            let passphrase = unlock.passphrase.as_ref().ok_or_else(|| {
                CoreError::Crypto("this bundle is locked with a passphrase".into())
            })?;
            let identity = age::scrypt::Identity::new(passphrase.expose_secret().to_owned().into());
            decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity))
        } else {
            if unlock.identities.is_empty() {
                return Err(CoreError::Crypto(
                    "this bundle is encrypted to a public key and no key was given".into(),
                ));
            }
            decryptor.decrypt(unlock.identities.iter().map(|i| i as &dyn age::Identity))
        }
        .map_err(crypto_error)?;
        Box::new(reader)
    } else {
        return Err(CoreError::Corrupt("not a Habitat bundle".into()));
    };
    Ok(tar::Archive::new(GzDecoder::new(reader)))
}

fn crypto_error(err: age::DecryptError) -> CoreError {
    match err {
        age::DecryptError::DecryptionFailed | age::DecryptError::NoMatchingKeys => {
            CoreError::Crypto("wrong passphrase or key".into())
        }
        other => CoreError::Crypto(other.to_string()),
    }
}

fn read_info(entry: &mut impl Read) -> Result<BundleInfo, CoreError> {
    let mut text = String::new();
    entry.read_to_string(&mut text)?;
    let info: BundleInfo =
        serde_json::from_str(&text).map_err(|e| CoreError::Corrupt(format!("bundle.json: {e}")))?;
    if info.format != FORMAT {
        return Err(CoreError::Corrupt("not a Habitat bundle".into()));
    }
    if info.version != VERSION {
        return Err(CoreError::UnsupportedVersion(info.version));
    }
    crate::history::validate_name(&info.name)?;
    Ok(info)
}

/// Reads a bundle's description without unpacking it.
pub fn inspect(bundle: &Path, unlock: &Unlock) -> Result<BundleInfo, CoreError> {
    let mut archive = open(bundle, unlock)?;
    let mut entries = archive.entries()?;
    match entries.next() {
        Some(entry) => {
            let mut entry = entry?;
            if entry.path()?.as_os_str() != "bundle.json" {
                return Err(CoreError::Corrupt(
                    "not a Habitat bundle: no bundle.json".into(),
                ));
            }
            read_info(&mut entry)
        }
        None => Err(CoreError::Corrupt("empty bundle".into())),
    }
}

/// Moves an agent in: unpacks the bundle under `root`, records the arrival
/// and restores the state it had before it left.
///
/// An agent can come back to a root it left: a copy in `moving` state with
/// the same id is replaced, only after the bundle unpacked cleanly. Any other
/// agent with the same name is an error.
pub fn move_in(
    root: &Path,
    bundle: &Path,
    to: &str,
    unlock: &Unlock,
) -> Result<History, CoreError> {
    let mut archive = open(bundle, unlock)?;
    let mut entries = archive.entries()?;
    let info = match entries.next() {
        Some(entry) => {
            let mut entry = entry?;
            if entry.path()?.as_os_str() != "bundle.json" {
                return Err(CoreError::Corrupt(
                    "not a Habitat bundle: no bundle.json".into(),
                ));
            }
            read_info(&mut entry)?
        }
        None => return Err(CoreError::Corrupt("empty bundle".into())),
    };
    let dest = root.join(&info.name);
    let returning = dest.exists();
    if returning {
        let here = History::open(root, &info.name)?.manifest()?;
        if here.agent_id.0 != info.agent_id || here.state != LifecycleState::Moving {
            return Err(CoreError::AlreadyExists(info.name));
        }
    }
    fs::create_dir_all(root)?;
    let staging = root.join(format!(".import-{}", info.agent_id));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;
    let unpacked = (|| {
        for entry in entries {
            unpack_entry(&mut entry?, &staging, &info.name)?;
        }
        if !staging.join(&info.name).join("agent.json").exists() {
            return Err(CoreError::Corrupt("bundle has no agent.json".into()));
        }
        Ok(())
    })();
    if let Err(err) = unpacked {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
    }
    if returning {
        fs::remove_dir_all(&dest)?;
    }
    fs::rename(staging.join(&info.name), &dest)?;
    let _ = fs::remove_dir_all(&staging);

    let mut history = History::open(root, &info.name)?;
    let from = format!(
        "bundle:{}",
        bundle
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("bundle")
    );
    history.append(LogEntry::Moved {
        from_body: from,
        to_body: to.to_owned(),
    })?;
    let state = state_before_move(&history)?;
    history.set_state(state)?;
    Ok(history)
}

fn unpack_entry<R: Read>(
    entry: &mut tar::Entry<'_, R>,
    staging: &Path,
    name: &str,
) -> Result<(), CoreError> {
    let path: PathBuf = entry.path()?.into_owned();
    let safe = path
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if !safe || !path.starts_with(name) {
        return Err(CoreError::Corrupt(format!(
            "bundle entry outside the agent folder: {}",
            path.display()
        )));
    }
    if !matches!(
        entry.header().entry_type(),
        tar::EntryType::Regular | tar::EntryType::Directory
    ) {
        return Err(CoreError::Corrupt(format!(
            "bundle entry is not a plain file or folder: {}",
            path.display()
        )));
    }
    entry.unpack_in(staging)?;
    Ok(())
}

/// The state recorded just before the last move out.
fn state_before_move(history: &History) -> Result<LifecycleState, CoreError> {
    let mut state = LifecycleState::Born;
    for record in history.records()? {
        if let LogEntry::State { state: s } = record.entry {
            if s != LifecycleState::Moving {
                state = s;
            }
        }
    }
    Ok(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Goal, Limits};

    fn agent(root: &Path) -> History {
        let mut history = History::create(
            root,
            "traveler",
            Goal {
                objective: "Travel".into(),
                done_when: "Arrived".into(),
            },
            Limits {
                budget_usd: 1.0,
                ttl_days: 1,
            },
        )
        .unwrap();
        history.sleep("2999-01-01T00:00:00Z", None).unwrap();
        let workspace = history.dir().join("workspace/notes");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("a.md"), "hello").unwrap();
        history
    }

    #[test]
    fn an_agent_moves_with_its_history_and_files() {
        let laptop = tempfile::tempdir().unwrap();
        let server = tempfile::tempdir().unwrap();
        let mut history = agent(laptop.path());
        let id = history.manifest().unwrap().agent_id;
        let bundle = laptop.path().join("traveler.habitat");

        let info = move_out(&mut history, &bundle, "local:laptop", &Seal::Plain).unwrap();
        assert_eq!(info.name, "traveler");
        assert_eq!(history.manifest().unwrap().state, LifecycleState::Moving);
        assert!(
            move_out(
                &mut history,
                &laptop.path().join("again.habitat"),
                "x",
                &Seal::Plain
            )
            .is_err()
        );

        let arrived = move_in(server.path(), &bundle, "local:server", &Unlock::default()).unwrap();
        let manifest = arrived.manifest().unwrap();
        assert_eq!(manifest.agent_id, id);
        assert_eq!(
            manifest.state,
            LifecycleState::Sleeping,
            "it keeps sleeping where it arrives"
        );
        assert_eq!(
            fs::read_to_string(arrived.dir().join("workspace/notes/a.md")).unwrap(),
            "hello"
        );
        let moves: Vec<_> = arrived
            .records()
            .unwrap()
            .into_iter()
            .filter(|r| matches!(r.entry, LogEntry::Moved { .. }))
            .collect();
        assert_eq!(moves.len(), 2, "leaving and arriving are both recorded");

        // A second import of the same bundle is refused: the agent already lives there.
        assert!(matches!(
            move_in(server.path(), &bundle, "x", &Unlock::default()),
            Err(CoreError::AlreadyExists(_))
        ));
        // Coming home replaces the copy that stayed behind in `moving` state.
        let home = move_in(laptop.path(), &bundle, "local:laptop", &Unlock::default()).unwrap();
        assert_eq!(home.manifest().unwrap().state, LifecycleState::Sleeping);
    }

    #[test]
    fn bundles_cannot_write_outside_the_agent_folder() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("bad.habitat");
        let mut tar = tar::Builder::new(GzEncoder::new(
            File::create(&bad).unwrap(),
            Compression::default(),
        ));
        let info = serde_json::to_vec(&BundleInfo {
            format: FORMAT.into(),
            version: VERSION,
            agent_id: "agt_x".into(),
            name: "evil".into(),
            created_at: "now".into(),
        })
        .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(info.len() as u64);
        header.set_cksum();
        tar.append_data(&mut header, "bundle.json", info.as_slice())
            .unwrap();
        let mut header = tar::Header::new_gnu();
        header.set_size(1);
        header.set_cksum();
        tar.append_data(&mut header, "other/agent.json", &b"x"[..])
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();

        let root = dir.path().join("agents");
        let err = move_in(&root, &bad, "x", &Unlock::default()).unwrap_err();
        assert!(
            err.to_string().contains("outside the agent folder"),
            "{err}"
        );
        assert!(!root.join("evil").exists());
        assert!(!root.join("other").exists());
    }

    fn secret(text: &str) -> SecretString {
        text.to_owned().into()
    }

    #[test]
    fn a_passphrase_bundle_opens_only_with_its_passphrase() {
        let laptop = tempfile::tempdir().unwrap();
        let server = tempfile::tempdir().unwrap();
        let mut history = agent(laptop.path());
        let bundle = laptop.path().join("traveler.habitat");
        move_out(
            &mut history,
            &bundle,
            "local:laptop",
            &Seal::Passphrase(secret("correct horse")),
        )
        .unwrap();
        assert_eq!(sealing(&bundle).unwrap(), Sealing::Passphrase);
        let raw = fs::read(&bundle).unwrap();
        assert!(
            !raw.windows(5).any(|w| w == b"hello") && !raw.windows(8).any(|w| w == b"traveler"),
            "nothing readable in the file"
        );

        let none = move_in(server.path(), &bundle, "x", &Unlock::default()).unwrap_err();
        assert!(none.to_string().contains("passphrase"), "{none}");
        let wrong = Unlock {
            passphrase: Some(secret("wrong")),
            ..Unlock::default()
        };
        let err = move_in(server.path(), &bundle, "x", &wrong).unwrap_err();
        assert!(err.to_string().contains("wrong passphrase"), "{err}");
        assert!(!server.path().join("traveler").exists());

        let right = Unlock {
            passphrase: Some(secret("correct horse")),
            ..Unlock::default()
        };
        assert_eq!(inspect(&bundle, &right).unwrap().name, "traveler");
        let arrived = move_in(server.path(), &bundle, "local:server", &right).unwrap();
        assert_eq!(
            fs::read_to_string(arrived.dir().join("workspace/notes/a.md")).unwrap(),
            "hello"
        );
    }

    #[test]
    fn a_key_bundle_opens_with_the_matching_identity() {
        let laptop = tempfile::tempdir().unwrap();
        let server = tempfile::tempdir().unwrap();
        let (server_key, _) = crate::keys::load_or_create(&server.path().join("id.txt")).unwrap();
        let (other_key, _) = crate::keys::load_or_create(&laptop.path().join("id.txt")).unwrap();
        let mut history = agent(laptop.path());
        let bundle = laptop.path().join("traveler.habitat");
        move_out(
            &mut history,
            &bundle,
            "local:laptop",
            &Seal::Recipients(vec![server_key.to_public()]),
        )
        .unwrap();
        assert_eq!(sealing(&bundle).unwrap(), Sealing::Recipients);

        let wrong = Unlock {
            identities: vec![other_key],
            ..Unlock::default()
        };
        assert!(move_in(server.path(), &bundle, "x", &wrong).is_err());
        let right = Unlock {
            identities: vec![server_key],
            ..Unlock::default()
        };
        let arrived = move_in(server.path(), &bundle, "local:server", &right).unwrap();
        assert_eq!(arrived.manifest().unwrap().state, LifecycleState::Sleeping);
    }

    #[test]
    fn a_failed_return_keeps_the_copy_that_stayed_behind() {
        let laptop = tempfile::tempdir().unwrap();
        let mut history = agent(laptop.path());
        let bundle = laptop.path().join("traveler.habitat");
        move_out(
            &mut history,
            &bundle,
            "local:laptop",
            &Seal::Passphrase(secret("pw")),
        )
        .unwrap();
        let wrong = Unlock {
            passphrase: Some(secret("nope")),
            ..Unlock::default()
        };
        assert!(move_in(laptop.path(), &bundle, "x", &wrong).is_err());
        assert!(laptop.path().join("traveler/agent.json").exists());
        assert_eq!(history.manifest().unwrap().state, LifecycleState::Moving);
    }
}

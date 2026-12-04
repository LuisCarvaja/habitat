//! Portable bundles: an agent's whole history in one file, so it can move to
//! another machine.
//!
//! A bundle is a gzip-compressed tar archive:
//!
//! ```text
//! bundle.json                 what this is: format, agent id, name, time
//! <name>/agent.json           the agent folder, as it is on disk
//! <name>/log/000000.jsonl
//! <name>/workspace/...
//! <name>/legacy.md            if retired
//! ```
//!
//! Moving is exclusive: the source records the move and stops running
//! (`moving` state), so the agent never lives in two places at once. Bundles
//! are not encrypted yet; treat them like the agent's data.
//!
//! See `docs/architecture/lifecycle.md`.

use crate::history::History;
use crate::{CoreError, LifecycleState, LogEntry};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Format name written in `bundle.json`.
pub const FORMAT: &str = "habitat-bundle";
/// Version of the bundle format.
pub const VERSION: u32 = 0;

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

/// Moves an agent out: records the move, marks it `moving` so it cannot run
/// here any more, and writes its bundle to `out`.
pub fn move_out(history: &mut History, out: &Path, from: &str) -> Result<BundleInfo, CoreError> {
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
    if let Err(err) = write(history.dir(), &info, out) {
        // The bundle was not written: the agent stays here.
        let _ = fs::remove_file(out);
        history.set_state(state_before_move(history)?)?;
        return Err(err);
    }
    Ok(info)
}

fn write(dir: &Path, info: &BundleInfo, out: &Path) -> Result<(), CoreError> {
    let file = File::create(out)?;
    let mut tar = tar::Builder::new(GzEncoder::new(file, Compression::default()));
    let json = serde_json::to_vec_pretty(info)
        .map_err(|e| CoreError::Corrupt(format!("bundle.json: {e}")))?;
    let mut header = tar::Header::new_gnu();
    header.set_size(json.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "bundle.json", json.as_slice())?;
    tar.append_dir_all(&info.name, dir)?;
    tar.into_inner()?.finish()?;
    Ok(())
}

/// Reads a bundle's description without unpacking it.
pub fn inspect(bundle: &Path) -> Result<BundleInfo, CoreError> {
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(bundle)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        if entry.path()?.as_os_str() == "bundle.json" {
            let mut text = String::new();
            entry.read_to_string(&mut text)?;
            let info: BundleInfo = serde_json::from_str(&text)
                .map_err(|e| CoreError::Corrupt(format!("bundle.json: {e}")))?;
            if info.format != FORMAT {
                return Err(CoreError::Corrupt("not a Habitat bundle".into()));
            }
            if info.version != VERSION {
                return Err(CoreError::UnsupportedVersion(info.version));
            }
            return Ok(info);
        }
    }
    Err(CoreError::Corrupt(
        "not a Habitat bundle: no bundle.json".into(),
    ))
}

/// Moves an agent in: unpacks the bundle under `root`, records the arrival
/// and restores the state it had before it left.
///
/// An agent can come back to a root it left: a copy in `moving` state with
/// the same id is replaced. Any other agent with the same name is an error.
pub fn move_in(root: &Path, bundle: &Path, to: &str) -> Result<History, CoreError> {
    let info = inspect(bundle)?;
    crate::history::validate_name(&info.name)?;
    let dest = root.join(&info.name);
    if dest.exists() {
        let here = History::open(root, &info.name)?.manifest()?;
        if here.agent_id.0 != info.agent_id || here.state != LifecycleState::Moving {
            return Err(CoreError::AlreadyExists(info.name));
        }
        fs::remove_dir_all(&dest)?;
    }
    fs::create_dir_all(root)?;
    let staging = root.join(format!(".import-{}", info.agent_id));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;
    let result = unpack(bundle, &staging, &info.name);
    if let Err(err) = result {
        let _ = fs::remove_dir_all(&staging);
        return Err(err);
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

fn unpack(bundle: &Path, staging: &Path, name: &str) -> Result<(), CoreError> {
    let mut archive = tar::Archive::new(GzDecoder::new(File::open(bundle)?));
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry.path()?.into_owned();
        if path.as_os_str() == "bundle.json" {
            continue;
        }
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
    }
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

        let info = move_out(&mut history, &bundle, "local:laptop").unwrap();
        assert_eq!(info.name, "traveler");
        assert_eq!(history.manifest().unwrap().state, LifecycleState::Moving);
        assert!(move_out(&mut history, &laptop.path().join("again.habitat"), "x").is_err());

        let arrived = move_in(server.path(), &bundle, "local:server").unwrap();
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
            move_in(server.path(), &bundle, "x"),
            Err(CoreError::AlreadyExists(_))
        ));
        // Coming home replaces the copy that stayed behind in `moving` state.
        let home = move_in(laptop.path(), &bundle, "local:laptop").unwrap();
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
        let err = move_in(&root, &bad, "x").unwrap_err();
        assert!(
            err.to_string().contains("outside the agent folder"),
            "{err}"
        );
        assert!(!root.join("evil").exists());
        assert!(!root.join("other").exists());
    }
}

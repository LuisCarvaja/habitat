//! Bodies: the disposable places where an agent executes.
//!
//! A body declares what it can do in a [`Capabilities`] manifest. The agent reads
//! the manifest and adapts its plan, or asks to move to a body that can do more.
//! Planned adapters: local microVM (microsandbox), SSH server, cloud bare metal.

use serde::{Deserialize, Serialize};

/// What a body offers to the agent living in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    /// A shell inside an isolated environment.
    pub shell: bool,
    /// A browser the agent can drive (headless Chromium by default).
    pub browser: bool,
    /// A GPU available for local models.
    pub gpu: bool,
    /// CPU cores reserved for the agent.
    pub cpus: u32,
    /// Memory reserved for the agent, in MiB.
    pub memory_mib: u32,
}

/// Kinds of body planned for v0.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BodyKind {
    /// A microVM on the developer's machine.
    LocalMicroVm,
    /// A Linux server reached over SSH.
    SshServer,
}

/// Default capabilities for a local microVM body in v0.1.
pub fn local_microvm_defaults() -> Capabilities {
    Capabilities {
        shell: true,
        browser: true,
        gpu: false,
        cpus: 2,
        memory_mib: 2048,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_bodies_ship_with_a_browser() {
        assert!(local_microvm_defaults().browser);
    }
}

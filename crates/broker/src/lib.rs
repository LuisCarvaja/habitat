//! The egress broker sits between a body and the network.
//!
//! All outbound traffic from the agent (HTTP and browser) goes through it. The
//! broker checks the destination against an allow-list, injects credentials
//! resolved from [`SecretRef`]s at request time, and records the destination in
//! the log. Secret values never enter the body, the log or any snapshot.

use habitat_core::SecretRef;

/// Policy deciding which hosts an agent may reach.
#[derive(Debug, Clone, Default)]
pub struct EgressPolicy {
    allowed_hosts: Vec<String>,
}

impl EgressPolicy {
    /// Creates a policy that allows only the given hosts.
    pub fn allow(hosts: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            allowed_hosts: hosts.into_iter().map(Into::into).collect(),
        }
    }

    /// Returns true if the host is allowed, exactly or as a subdomain.
    pub fn permits(&self, host: &str) -> bool {
        self.allowed_hosts
            .iter()
            .any(|allowed| host == allowed || host.ends_with(&format!(".{allowed}")))
    }
}

/// Resolves secret references to values at request time.
pub trait SecretResolver {
    /// Returns the secret value, or `None` if it is unknown or revoked.
    fn resolve(&self, secret: &SecretRef) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_allows_listed_hosts_and_their_subdomains_only() {
        let policy = EgressPolicy::allow(["github.com"]);
        assert!(policy.permits("github.com"));
        assert!(policy.permits("api.github.com"));
        assert!(!policy.permits("evilgithub.com"));
        assert!(!policy.permits("example.com"));
    }
}

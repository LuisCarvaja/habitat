# 0011: Network and secrets through a broker

- Status: Proposed
- Date: 2026-12-04

## Context

An agent in a VM had no network at all: it could not install a package or
call an API. Giving the VM a network card would let it reach anything, and
any API key given to it would be readable by the model and by any page that
manages to steer it.

## Options

- **A network card with a firewall.** Fast, but rules differ per platform
  (Windows, macOS, Linux) and secrets would still live inside the VM.
- **QEMU `guestfwd` to a host proxy.** No card needed, but it carries one
  connection at a time; the multi-connection form does not work on Windows.
- **Our own tunnel to a host proxy.** Connections inside the VM are
  multiplexed over a serial port to a broker on the host. Portable and fully
  under our control; slower than a card.
- **Secrets inside the VM** (environment variables). Simple, but the agent
  can read and leak them.
- **Secrets as placeholders filled by the broker.** The agent never sees the
  value; the broker sends it only to the secret's domains, only over HTTPS.

## Decision

The VM has no network card. Its only way out is a tunnel over a serial port
to the broker, an HTTP proxy on the host that allows the agent's domains,
logs every request and fills `{{secret:NAME}}` placeholders in headers for
granted secrets on their own domains. Secrets are registered per machine by
name, source and domains; values are read at run time and never stored.

## Consequences

- A VM is offline unless the agent has allowed domains or secrets.
- HTTPS through `CONNECT` is opaque to the broker: only plain-`http://`
  requests can carry secrets, which the broker upgrades to HTTPS.
- Throughput is limited by the serial port; enough for APIs and packages.
- Revisit with virtio-vsock or a network card when per-platform support is
  worth it, and for secrets from the OS keychain.

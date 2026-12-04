# 0010: Host and VM bodies behind one interface

- Status: Proposed
- Date: 2026-12-04

## Context

Some agents should work on the owner's computer: their files, browser
sessions, email. Others should be isolated: browsing untrusted pages, long
unattended tasks. Windows, macOS and Linux each have a different hypervisor,
and no single microVM runtime is mature on all three.

## Options

- **Only microVMs.** Safe, but rules out agents that act for the owner on
  their own machine.
- **Only the host.** Simple, but one malicious page can act with the owner's
  sessions.
- **WSL2 on Windows.** Many developers have it, but every distro shares one
  VM and kernel: agents are isolated from Windows, not from each other.
- **Both kinds, chosen per agent, VMMs behind an interface.**

## Decision

Two body kinds behind one `Body` trait: `host` (no isolation, explicit
grants) and `vm` (one microVM per agent). VM backends are swappable: QEMU
with WHPX on Windows first, libkrun on Linux and macOS, OpenVMM and
Firecracker later, WSL2 only as a fallback that says it isolates less.

## Consequences

- Tools are written once against `exec`.
- Windows needs Windows Hypervisor Platform enabled once (administrator and a
  restart); the installer will do it with one consent prompt.
- Host grants belong to the machine, not the agent: a moved agent must be
  granted again.
- Revisit the Windows backend when OpenVMM or libkrun on WHPX mature.

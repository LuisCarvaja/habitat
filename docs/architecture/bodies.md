# Bodies

A body is where an agent executes. Bodies are disposable; the history is the
agent. Code: [`crates/bodies`](../../crates/bodies). Decision:
[0010](../decisions/0010-bodies.md).

## Two kinds

| | `host` | `vm` |
| --- | --- | --- |
| Runs | Directly on the owner's computer, as the owner | In its own microVM with its own kernel |
| Reaches | The owner's files, shell, browser sessions and apps, as granted | Only its workspace; network through the broker |
| Isolation | None | One microVM per agent |
| For | Personal assistants, automating the owner's own work | Browsing, long tasks, untrusted code |
| Setup | None | Once per machine on Windows; none on macOS; KVM on Linux |

An agent picks its body in its definition (`body: host` or `body: vm`) or with
`--body`. The default will be `vm`; `host` needs the owner's explicit grant.

## Interface

Every body implements `Body`: `kind`, `isolation`, `label` (used in move
records), `capabilities`, `workspace`, `start`, `exec` and `stop`. Tools call
`exec`, so they work the same in both kinds.

`exec` runs a program in the workspace with arguments, environment, optional
standard input and a time limit. A program past its limit is killed. Each
output stream keeps its first 256 KiB; the rest is drained and dropped, so a
chatty program can neither fill memory nor block. Working directories cannot
leave the workspace.

## VM backends

VMs are started by a backend behind the same interface, so the engine can
change without touching tools or the runner.

| Backend | Linux | macOS | Windows | Plan |
| --- | --- | --- | --- | --- |
| libkrun | KVM | Hypervisor.framework | Forks only | Linux and macOS |
| QEMU | KVM | HVF | WHPX | Windows first |
| OpenVMM | KVM | Hypervisor.framework | WHP | May replace QEMU on Windows |
| Firecracker | KVM | No | No | Cloud bodies |
| WSL2 | n/a | n/a | One shared VM | Fallback only: isolates from Windows, not between agents |

`habitat bodies` shows which backends this machine can use and the one step
that fixes each missing one. Detection only looks; it never installs or
enables anything.

Beyond the VM, isolation also needs: only the workspace mounted, network
denied by default and routed through the broker, secrets injected by the
broker outside the VM, and the VM thrown away after use.

## Status

| Piece | State |
| --- | --- |
| `Body` interface, host body with `exec` | Done |
| Backend detection, `habitat bodies` | Done |
| Grants for the host body, recorded in the log | Next |
| `shell` and `browser` tools on `Body` | Planned |
| VM body: QEMU + WHPX, libkrun | Planned |
| Killing a program's whole process tree on timeout | Planned (today only the program itself) |

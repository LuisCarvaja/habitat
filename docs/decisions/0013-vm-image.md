# 0013: The VM's system on a read-only disk; the guest comes with Habitat

- Status: Proposed
- Date: 2026-12-04

## Context

Until `image-v0.2.0` the whole system was one initramfs: the kernel unpacks
it into memory at boot, so a VM needed 768 MiB before the agent did
anything (about 250 MiB of files plus the compressed copy). And
`habitat-guest` lived inside the image, so every change to the guest or to
its protocol meant publishing a new image, and a CLI could meet a guest
that did not match it.

## Decision

- The image is three files: the kernel, a tiny boot initramfs (busybox, the
  overlayfs module, a boot step), and the system as a read-only squashfs
  disk. The boot step mounts the disk under a writable layer in memory and
  switches to it. Files are read from the disk as needed.
- Habitat appends its own `habitat-guest` to the boot initramfs, as a second
  archive, when it can find one built from the same sources; the boot step
  puts it in place of the image's. The image keeps a guest of its own as a
  fallback.
- The guest reports a protocol version on `ping`; the host refuses a guest
  that speaks another.

## Consequences

- A VM boots with 128 MiB; the default is 384 MiB (1024 with Lightpanda),
  and the minimum 256. VMs share one read-only disk file.
- Images change only when the system does (Ubuntu, tools, Lightpanda), not
  when the guest does.
- Building the guest from Windows or macOS needs only
  `rustup target add x86_64-unknown-linux-musl`: `.cargo/config.toml` links
  it with Rust's own linker. Installers will ship it next to `habitat`.
- The overlayfs module must come from the same kernel version as
  `vmlinuz`; `images/build.sh` takes both from the same Ubuntu release.

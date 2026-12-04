# 0009: Bundle encryption

- Status: Proposed
- Date: 2026-12-04

## Context

`habitat move` writes the agent's whole history to a file that leaves the
machine: page contents, model answers, files and memory. Plain bundles leak
all of it to anyone who sees the file in a shared folder, a chat or a bucket.

## Options

- **Our own scheme on top of a crypto library.** Full control, but new
  cryptography is where projects get hurt, and nobody else can open the files.
- **GPG.** Widely known, but heavy, hard to use well, and a large dependency.
- **age.** A small, specified format with a Rust implementation
  (`age` crate) and a CLI. Supports passphrases (scrypt) and public keys,
  including post-quantum hybrid keys since 0.13 / 1.3.

## Decision

Bundles are age files, encrypted by default:

1. Without options, a passphrase, asked twice without echo or taken from
   `HABITAT_PASSPHRASE`.
2. With `--recipient`, public keys (inline or files), any of which opens the
   bundle. Each machine creates its key with `habitat key`, stored in
   `identity.txt` in the Habitat home in `age-keygen` format.
3. Machine keys are post-quantum hybrid (ML-KEM-768 + X25519), as age now
   recommends: a bundle stored today should stay private later.
4. `--no-encrypt` is explicit. `import` detects the format by its first bytes
   and still reads plain bundles.
5. An import that fails (wrong passphrase, wrong key, damaged file) changes
   nothing on disk.

## Consequences

- Owners must keep either a passphrase or `identity.txt`; Habitat cannot
  recover either. A lost key means the bundles sent to it are lost.
- Bundles open with the standard `age` tool, so the format does not depend on
  Habitat surviving.
- Post-quantum public keys are about 2 KB, so they travel as files.
- Encryption happens after the move is recorded; if writing fails, the agent
  returns to its previous state here, as before.
- Revisit when history is stored in buckets (encryption at rest), and when
  identities move to the OS keychain or a hardware key (age plugins).

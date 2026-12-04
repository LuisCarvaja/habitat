# Moving agents

An agent can move to another machine with its whole history and continue
there.

```bash
# On the old machine: asks for a passphrase
habitat move notes --to notes.habitat
# Copy notes.habitat over. On the new machine: asks for the same passphrase
habitat import notes.habitat
habitat run notes
```

Moving is exclusive: the agent stops living on the old machine, so it never
runs in two places.

## Encryption

Bundles are encrypted with [age](https://age-encryption.org). Two ways to
lock them:

| | Passphrase (default) | Machine key (`--recipient`) |
| --- | --- | --- |
| Setup | None | `habitat key` once on the receiving machine |
| On move | Asked twice, or `HABITAT_PASSPHRASE` | `--recipient server.pub` |
| On import | Asked, or `HABITAT_PASSPHRASE` | Nothing: the machine's key opens it |
| Good for | Occasional moves | Regular moves, scripts, servers |

```bash
habitat key > server.pub                                      # on the server, once
habitat move notes --to notes.habitat --recipient server.pub  # on the laptop
habitat import notes.habitat                                  # on the server
```

- Keys are post-quantum hybrid (ML-KEM-768 + X25519). The private key is
  `identity.txt` in the Habitat home: keep it private and back it up.
- Without the passphrase or the key, a bundle cannot be opened, by anyone.
- A wrong passphrase or key changes nothing on disk.
- `--no-encrypt` writes a plain bundle, for tests.
- Grants stay with the old machine; grant again where the agent lands.

Details: [Lifecycle architecture](../architecture/lifecycle.md#encryption).

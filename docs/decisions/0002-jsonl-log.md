# 0002: JSON Lines for the log

- Status: Proposed
- Date: 2026-12-02

## Context

The log is the agent's source of truth: every step is written there before the
agent continues, and a new body resumes from it. It must survive crashes, move
between machines, sync to object storage, and stay readable for years, after
the model and even the Habitat version that wrote it are gone.

## Options

### A. JSON Lines files (one JSON object per line)

- **Portable:** any language reads it with a JSON parser. Nothing to install.
- **Readable and auditable:** open it in an editor, `grep` it, diff it. Useful for enterprise audits.
- **Fits an append-only log:** writing is adding one line at the end.
- **Simple crash safety:** a crash can only damage the last line, which is detected and ignored.
- **Cheap to sync:** a file only grows; once a segment is closed it never changes, so moving an agent uploads only new bytes and new segments.
- **Easy to encrypt per segment** with a standard library.
- Weak at queries: finding "all tool calls of step 12" means reading the file.
- No compression and no indexes.

### B. One SQLite database per agent

- **Strong at queries,** indexes and full-text search.
- Compact, mature, runs everywhere including phones.
- **Hard to sync:** changes touch pages all over the file, so a move re-uploads the whole database or needs WAL shipping (as Litestream does).
- **Opaque:** needs SQLite tools to inspect; harder to audit or to implement from the spec in another language.
- Encryption requires an extension such as SQLCipher.

### C. JSON Lines as source of truth, SQLite as a disposable index

The log stays JSON Lines. When queries are needed, a body builds a local SQLite
index from it. The index is never synced: if it is lost or corrupt, it is
rebuilt from the log.

## Decision

Option A now, with option C as the planned path when we need queries. Memory
search (not the log) may use SQLite from the start, because memory is queried
often and can also be rebuilt from its Markdown and JSON files.

## Consequences

- The history format stays an open, simple spec that others can implement.
- Moves and backups are cheap: append-only segments sync as deltas.
- Reading a long log is linear in its size. We will add segment rollover and,
  if needed, the SQLite index from option C.
- Each append waits for the disk (`fsync`). This costs a few milliseconds per
  step, which is negligible next to model calls that take seconds.

We would revisit if logs grow so large that rebuilding an index on every move
becomes slow, or if users need cross-agent queries over the history itself.

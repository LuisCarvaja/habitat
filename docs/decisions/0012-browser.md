# 0012: Pluggable browsers over CDP

- Status: Proposed
- Date: 2026-12-04

## Context

Without a browser, an agent cannot read pages that render with JavaScript.
Chromium in every VM would grow the image from tens to hundreds of
megabytes and each VM to about 1.5 GiB. Hosted browsers (Kernel,
Browserbase) cost nothing locally but money per minute. Needs differ per
agent.

## Decision

The browser is chosen per agent (`browser:` in the definition or
`--browser`), and Habitat drives it over CDP with one client and one set of
tools (`browser.navigate`, `read`, `click`, `type`):

- `lightpanda`: Lightpanda inside the agent's VM, behind the broker. The VM
  image becomes a minimal Ubuntu (glibc) with Python, curl and git too.
- `cdp:ws(s)://...`: any CDP endpoint, with secret placeholders filled on
  the host from granted secrets.

## Consequences

- The image grows from about 18 MB to about 57 MB, and VMs get 1 GiB.
- Lightpanda is AGPL-3.0: shipped unmodified as a separate program, with a
  link to its source. Modifying it, or offering it as a hosted service,
  needs a license review.
- A hosted Habitat browser can later be one more `cdp:` endpoint.
- Revisit when Lightpanda's coverage, screenshots or session persistence
  become blockers.

# Browsers

Some pages only show their content after JavaScript runs: shops, apps,
dashboards, many search pages. `web.fetch` cannot read those. Give the agent
a browser.

The browser is pluggable: pick one per agent, in its definition or for one
run. Habitat speaks the Chrome DevTools Protocol (CDP) to it, so the agent's
tools are the same whichever you choose.

| `browser:` | Runs | Good for | Cost |
| --- | --- | --- | --- |
| `lightpanda` | Inside the agent's VM | Most pages; fast and light | Free |
| `cdp:wss://...` | Anywhere that speaks CDP: a hosted browser (Kernel, Browserbase) or a Chromium you run | Sites Lightpanda cannot render; screenshots | The provider's price |

## Lightpanda in the VM

```yaml
body: vm
browser: lightpanda
allow_domains: [news.ycombinator.com, github.com]
```

[Lightpanda](https://github.com/lightpanda-io/browser) is a headless browser
built for automation: it runs JavaScript with much less memory than Chrome,
but it does not draw pages (no screenshots), and some sites may not work
yet. It runs inside the agent's VM and reaches the web only through the
broker, so `allow_domains` and the egress log apply to every page it loads.

## A remote browser

```yaml
browser: cdp:wss://connect.browserbase.com?apiKey={{secret:browserbase}}
```

```bash
habitat secret set browserbase --env BROWSERBASE_API_KEY --domain browserbase.com
habitat grant my-agent --secret browserbase
```

Habitat fills the placeholder with the granted secret, only if the address's
host is one of the secret's domains, and connects from the host (through the
broker when the agent runs in a VM). The agent never sees the key. Pages the
agent opens are checked against `allow_domains` before navigating; the
remote browser's own traffic is the provider's.

A Chromium you started yourself works too:
`chrome --headless --remote-debugging-port=9222 --user-data-dir=/tmp/agent`,
then `browser: cdp:ws://127.0.0.1:9222/devtools/browser/<id>` (the address
`chrome` prints).

## The tools

| Tool | What it does |
| --- | --- |
| `browser.navigate` | Opens a URL, waits for it, returns its text and links |
| `browser.read` | The current page's text and links |
| `browser.click` | Clicks an element by CSS selector or visible text |
| `browser.type` | Types into a field; `submit` sends its form |

Clicking and typing can change things on a site, so they are never repeated
on their own after an interruption: the agent is told to read the page
first.

For one run, `habitat run my-agent --browser lightpanda`.

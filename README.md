# DOPE

DOPE is a **Man-in-the-Middle proxy** that **injects userscripts** ([ViolentMonkey](https://violentmonkey.github.io/) / [GreaseMonkey](https://www.greasespot.net/) format) into web pages.
It can intercept HTTP and HTTPS traffic (with a custom CA), tweak headers in requests and responses, and comes with a web admin panel (optional).

## Quick Start

Download a binary from the [releases](https://github.com/Jarmoco/dope/releases/latest) page, or build from source with `./rcc-scripts/build.sh`.

```bash
# 1. Generate a CA certificate
openssl req -x509 -newkey rsa:4096 -keyout ca/ca.key -out ca/ca.cer -days 365 -nodes

# 2. Create a scripts folder and add your userscripts (*.user.js)
mkdir -p scripts

# 3. Start the proxy (default port 8080)
dope

# 4. (Optional) Start the web admin panel
dope-panel
```

Now configure your browser to use the proxy at `http://localhost:8080`. The proxy will generate a default `config.toml` on first run.

## CLI Usage

### `dope` — MITM proxy

```
dope [OPTIONS]

  -h, --help            Print this help message
  -pp                   Pretty-print logs (no timestamps, no targets)
  --scripts <path>      Userscript directory           [default: scripts]
  --logs <path>         Log output directory           [default: logs]
  --ca <path>           CA certificate directory       [default: ca]
  --config <path>       Configuration file path        [default: config.toml]

RUST_LOG            Log level (trace, debug, info, warn, error)
                    Default: info
```

### `dope-panel` — Web admin panel

```
dope-panel [OPTIONS]

  -h, --help            Print this help message
  --scripts <path>      Userscript directory           [default: scripts]
  --logs <path>         Log output directory           [default: logs]
  --config <path>       Configuration file path        [default: config.toml]
```

The panel serves an HTMX-powered UI on `http://127.0.0.1:9090` to view logs and manage configuration.
Expanding a log row can show a sandboxed iframe snapshot of the intercepted HTML response. Snapshots
never execute scripts or load remote assets, and are fetched only when the row is expanded.

## Default Layout

```
dope/
├── dope-x.y.z-os-arch (binary)
├── dope-panel-x.y.z-os-arch (binary, optional)
├── ca/
│   ├── ca.key
│   └── ca.cer
├── scripts/
│   └── example.user.js
├── logs/
│   ├── dope.log
│   ├── dope-traces.jsonl
│   └── bodies/              # HTML snapshots for panel previews
└── config.toml
```

All paths default to the values shown above and can be overridden with the CLI flags listed in the previous section.

## Configuration

The proxy generates a `config.toml` on first launch. You can use the web panel to manage it, or edit it manually.
Inside the config file, you can define:

- **Script injection rules** — which userscripts run on which domains
- **Response modifiers** — CSP handling, header injection/removal, script injection position
- **Request modifiers** — outgoing request header manipulation
- **Logging** — enable/disable logs, set the size cap, toggle HTML snapshots for panel previews

See the inline comments in the generated config file for details.

### Interception model

DOPE uses an allowlist by default: it only terminates TLS for domains that have at least one
active rule. Every other HTTPS connection is passed through as a raw TCP tunnel, so the
browser's own TLS fingerprint, HTTP/2 support and certificates are preserved.

```toml
[server]
port = 8080

# "configured" (default) — only intercept hosts with an active rule
# "all"                  — intercept every HTTPS host (old behaviour)
# "none"                 — tunnel everything
intercept = "configured"

# Hosts that are never intercepted. A bare domain also covers its subdomains.
passthrough = ["amazon.it"]
```

Rule matching is explicit:
- `domain = "example.com"` matches only `example.com`
- `domain = "*.example.com"` matches subdomains, not the apex
- `domain = "*"` matches everything

`passthrough` and `intercept` can be changed from the web panel; they apply to new
connections without restarting the proxy.

### Logging and previews

```toml
[log]
enabled = true
max_size = 10485760    # 10 MB: shared by dope-traces.jsonl and logs/bodies/
html_preview = false   # opt in to HTML bodies for iframe previews in the panel
```

Each captured body is capped at 256 KB. When the combined log size would exceed
`max_size`, the JSONL file is truncated and all stored bodies are cleared together, so
the cap covers both. Turning previews off stops collection but leaves existing snapshots
available until the next rotation. Snapshots are sandboxed, offline: scripts are disabled
and external images, styles and fonts are blocked. Capturing applies to every
intercepted HTML response, including pages without rules and paused pages.

## GM\* Functions

The proxy automatically injects a Greasemonkey API polyfill when userscripts with `GM_` calls are detected. This allows userscripts to use functions like `GM_getValue`, `GM_setValue`, `GM_listValues`, `GM_deleteValue`, and `GM_xmlhttpRequest`.

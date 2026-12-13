# Zenith A2UI 1.0 Cockpit

A minimal, security-by-design Linux host telemetry cockpit built with **Rust**, **Axum**, and **Google A2UI 1.0**.

## Highlights

- **Declarative A2UI 1.0 Surface (`GET /api/a2ui/surface`)**  
  Emits a structured `@a2ui: "1.0"` document bound to the closed catalog `zenith.a2ui.core.v1` with `StatusBadge`, `MetricGrid`, and `ActionBar` components populated directly from Linux `/proc/loadavg`, `/proc/meminfo`, and `/proc/uptime`.
- **Bidirectional `callAgentFunction` (`POST /api/a2ui/call`)**  
  Enforces a strict closed function catalog and caller capability matrix on the server:
  - `host.refresh_metrics` — `rendererOrAgent` (re-reads `/proc` and returns a fresh surface)
  - `host.demo_action` — `rendererOnly`, `requiresUserActivation: true`
  - `internal.audit_only` — `agentOnly` (blocked for renderer callers)
- **Strict Security-by-Design Guarantees**
  - Unknown functions, invalid callers, or policy violations are rejected with `INVALID_FUNCTION_CALL`.
  - User-gated actions invoked without `userActivated: true` are rejected with `USER_ACTIVATION_REQUIRED`.
  - **Zero `innerHTML`:** The OLED dark frontend (`static/index.html`) renders every A2UI component exclusively via `document.createElement` and `textContent`, eliminating DOM-based XSS vectors.
  - Single-binary deployment: `static/index.html` is embedded at compile time via `include_str!`.

## Quick Start

```bash
cargo run --release
```

By default, the server binds to `127.0.0.1:3030`. Override the bind address with `BIND_ADDR`:

```bash
BIND_ADDR=127.0.0.1:8080 cargo run --release
```

Open `http://127.0.0.1:3030` in your browser to inspect live `/proc` telemetry and test the interactive security guards in real time.

## API Reference

### `GET /api/a2ui/surface`

Returns the declarative A2UI 1.0 surface JSON containing `StatusBadge`, `MetricGrid`, `ActionBar`, and the closed function catalog metadata.

### `POST /api/a2ui/call`

Executes a registered function from `zenith.a2ui.core.v1`:

```bash
# Allowed: renderer refreshes metrics
curl -s http://127.0.0.1:3030/api/a2ui/call \
  -H "Content-Type: application/json" \
  -d '{"function":"host.refresh_metrics","caller":"renderer","userActivated":true}'

# Blocked (403 USER_ACTIVATION_REQUIRED): missing user activation
curl -s http://127.0.0.1:3030/api/a2ui/call \
  -H "Content-Type: application/json" \
  -d '{"function":"host.demo_action","caller":"renderer","userActivated":false}'

# Blocked (403 INVALID_FUNCTION_CALL): renderer calling agentOnly function
curl -s http://127.0.0.1:3030/api/a2ui/call \
  -H "Content-Type: application/json" \
  -d '{"function":"internal.audit_only","caller":"renderer","userActivated":true}'
```

## ☕ Support

If you find this project useful, consider supporting my work on **Ko-fi**:

[![ko-fi](https://ko-fi.com/img/githubbutton_sm.svg)](https://ko-fi.com/abraaolucas)

---

## License

MIT — see [LICENSE](LICENSE).

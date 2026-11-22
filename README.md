# grinder

Meta harness for coding agents — one unified chat/code UI over agent TUIs
(pi, claude code, cline, …). Phase 1: **pi** only.

## How it works

- **Tauri 2** app: React + TS frontend, Rust backend.
- The backend spawns the agent's TUI inside a **PTY** and drives it with
  [termwright](https://github.com/fcoury/termwright): it types messages into
  the TUI, scrapes the screen, and parses status (model, thinking level,
  context %, cwd, idle/working) off it. It never talks to the agent backend
  directly — that's what makes it harness-agnostic.
- Agents are abstracted behind one Rust trait (`AgentDriver`): new agent =
  new impl + one arm in `create_driver`. Everything else is shared.
- pi is **auto-detected** from PATH (`pi` npm shim); grinder never installs it.
  claude code / cline / codex are listed but disabled until their drivers exist.
- Shutdown is PID-based (`taskkill /PID <pid> /T /F` on Windows) — never by
  image name, so it can't touch other node processes.

### Windows note (vendored termwright + vt100)

termwright 0.2.0 does not compile on Windows (its `daemon` module uses tokio
Unix sockets unguarded). `src-tauri/vendor/termwright` is a patched copy with
that module stripped, plus small `pid()`/`full_text()` additions. The vendored
`vt100` adds `Screen::full_contents()` (viewport + scrollback) — chat
transcripts are extracted from the fully VT-emulated screen, never the raw
byte stream (ConPTY output is cursor-addressed). If upstream releases fix
these, drop the vendor dirs and the `[patch.crates-io]` section.

## Run

```sh
npm install
npm run tauri dev
```

`cargo test --lib` runs the screen-parser tests;
`cargo test --lib -- --ignored` runs a real end-to-end against the installed
pi (spawn → scrape → shutdown).

## Layout

- `src/` — React UI (home: agents + projects; session: chat transcript + composer)
- `src-tauri/src/agents/` — `AgentDriver` trait, agent catalog, pi driver
- `src-tauri/src/session.rs` — session store
- `src-tauri/src/lib.rs` — Tauri commands

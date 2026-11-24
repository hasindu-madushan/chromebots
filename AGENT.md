# grinder — agent notes

Tauri 2 ticket harness for coding agents. Tickets go in, an agent works, a
result comes back. No chat UI. Phase 1 targets **pi** only.

## Run

```sh
npm install
npm run tauri dev            # from repo root
cargo test --lib             # src-tauri: unit tests (db, parsers, error regex)
cargo test --lib -- --ignored  # real e2e against installed pi (spawns it)
```

## Layout

- `src/` — React + TS UI (`App.tsx`, `api.ts` → Tauri commands in `lib.rs`)
- `src-tauri/src/lib.rs` — Tauri commands; the only place with `#[tauri::command]`
- `src-tauri/src/db.rs` — SQLite store (tickets, comments, settings), `rusqlite` bundled
- `src-tauri/src/tickets.rs` — ticket runner: prompt wrapper, turn watch, `status.md` harvest
- `src-tauri/src/agents/` — `AgentDriver` trait, catalog, `pi.rs` driver
- `src-tauri/vendor/{termwright,vt100}` — patched crates via `[patch.crates-io]`

## Flow

Submit → spawn agent TUI in a PTY → type task (bracketed paste) → watch for
working→idle → agent reports by writing `grinder/tickets/<id>/status.md`
(frontmatter `status: done|blocked|failed`) → stored as comment, ticket updated.

## Rules

- Driver stays dumb: type, scrape status/model/context, detect red error rows.
  No smarter parsing than that.
- New agent = new `AgentDriver` impl + one arm in `create_driver`. Nothing else.
- Shutdown is PID-based (`taskkill /PID <pid> /T /F`), never by image name.
- pi is auto-detected from PATH; grinder never installs it.
- Don't edit `vendor/` unless upstream is broken; drop it if upstream fixes land.
- Frontend talks to Rust only through `src/api.ts`.
- No all-capital titles (no `text-transform: uppercase` on titles) unless
  explicitly asked. Section headings use Title Case ("Recent Projects").
- Use the reusable `Modal` component (`src/Modal.tsx`) for any dialog/overlay.
  Don't hand-roll fixed-position overlays; if Modal lacks something you need,
  extend Modal itself so all dialogs stay consistent.

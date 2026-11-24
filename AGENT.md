# chromebots — agent notes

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
- `src-tauri/src/db.rs` — SQLite store (tickets, comments, bots, projects, settings), `rusqlite` bundled
- `src-tauri/src/tickets.rs` — ticket runner: prompt wrapper, turn watch, `status.md` + `bot.md` harvest
- `src-tauri/src/bots.rs` — built-in Boss, default avatars, `bot.md` parsing, design task
- `src-tauri/src/agents/` — `AgentDriver` trait, `LaunchOptions`, catalog, `pi.rs` driver
- `src-tauri/vendor/{termwright,vt100}` — patched crates via `[patch.crates-io]`

## Bots

A **bot** is a named persona + run settings (`model`, `reasoning`, `tools`,
`prompt`, avatar) on top of an agent provider (`agent`, e.g. "pi"). Tickets
are assigned a bot, never an agent. **Boss** (`boss`) is hard-coded: the
default general-purpose bot and the only one that designs other bots. Only its
agent and model are configurable (settings `boss_agent`/`boss_model`); its
prompt is built at launch and its tools are the agent's own defaults. User
bots live in the `bots` table (global, not per project).

The bot's `prompt` is *appended* to the agent's own instructions; the runner
never replaces them.

Never hardcode what an agent offers. `agents::tools(agent, cwd)` asks the agent
itself (for pi: a one-off `-e` extension that dumps `getAllTools()` and exits)
and `agents::list_models` parses `--list-models`. Same for defaults: the probe
reports pi's real default tool set.

Avatars are image bytes. The defaults are one SVG drawn in code (`bots.rs`, a
cute fox in several palettes; Boss wears a top hat) — no emoji, no asset files.

## Flow

Submit → bot → `LaunchOptions` → spawn agent CLI in a PTY (pi:
`--model`, `--thinking`, `--tools`/`--no-tools`, `--append-system-prompt <tmpfile>`)
→ type task (bracketed paste) → watch for working→idle → agent reports by
writing `chromebots/tickets/<id>/status.md` (frontmatter
`status: done|blocked|failed`) → stored as comment, ticket updated.

If the agent also wrote `chromebots/tickets/<id>/bot.md` (frontmatter `name`,
`responsibility`, `tools`, `model`, `reasoning` + body = prompt), it is
imported as a bot, upserted by name. Ask Boss for that in a normal ticket
("create a bot for …").

**Internal tickets** (`internal=1`) are ordinary tickets hidden from the UI.
The bot form's "generate prompt & tools" runs one: Boss writes a `bot.md`
draft, the form polls the ticket and reads it back with `ticket_bot_def`
(no import). Set `DEBUG=true` in the repo-root `.env` to list them anyway.

## Rules

- Driver stays dumb: type, scrape status/model/context, detect red error rows.
  No smarter parsing than that.
- New agent = new `AgentDriver` impl + arms in `create_driver`, `tools`,
  `thinking_levels`, `list_models`. The driver maps `LaunchOptions` to its
  own CLI; nothing above `agents/` knows the flags. `LaunchOptions.tools` is
  `None` for the agent's own default selection, otherwise the exact list
  (empty = no tools); "default tools" is resolved by the caller from the probe,
  never by the driver.
- Shutdown is PID-based (`taskkill /PID <pid> /T /F`), never by image name.
- pi is auto-detected from PATH; chromebots never installs it.
- Don't edit `vendor/` unless upstream is broken; drop it if upstream fixes land.
- Frontend talks to Rust only through `src/api.ts`.
- No all-capital titles (no `text-transform: uppercase` on titles) unless
  explicitly asked. Section headings use Title Case ("Recent Projects").
- Use the reusable `Modal` component (`src/Modal.tsx`) for any dialog/overlay.
  Don't hand-roll fixed-position overlays; if Modal lacks something you need,
  extend Modal itself so all dialogs stay consistent.

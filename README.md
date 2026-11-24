# grinder

Ticket harness for coding agents. Tickets go in, agents work, results come
back — no chat UI. Phase 1: **pi** only.

## How it works

- **Tauri 2** app: React + TS frontend, Rust backend, local **SQLite**
  (`grinder.db` in the app data dir) for tickets, comments and settings.
- The backend spawns the agent's TUI inside a **PTY** (via a vendored
  [termwright](https://github.com/fcoury/termwright)) and keeps the driver
  deliberately dumb. It only:
  - types a message into the TUI (bracketed paste, so multi-line tasks
    submit as one turn),
  - reads status (idle/working), model + reasoning level, context size
    (current/max), and turn-end (working → idle),
  - detects errors — pi renders them in red; red rows matching an error
    regex (connection refused, usage limit, …) are surfaced to the ticket.
- **Ticket flow**: a ticket has a title, a markdown task and an assigned
  agent (optional model override sent as `/model <name>` first). On submit a
  session is spawned, the task is wrapped in a prompt that tells the agent to
  report back by writing `grinder/tickets/<ticket_id>/status.md`
  (frontmatter `status: done|blocked|failed` + final response as the body).
  When the turn ends, grinder polls for that file, stores the response as a
  ticket comment and updates the ticket status.
- The UI remembers the last project (SQLite) and reopens it automatically;
  a sidebar lists tickets with live status and context usage.
- Agents are abstracted behind one Rust trait (`AgentDriver`): new agent =
  new impl + one arm in `create_driver`.
- pi is **auto-detected** from PATH; grinder never installs it.
- Shutdown is PID-based (`taskkill /PID <pid> /T /F` on Windows) — never by
  image name, so it can't touch other node processes.

### Windows note (vendored termwright + vt100)

termwright 0.2.0 does not compile on Windows (its `daemon` module uses tokio
Unix sockets unguarded). `src-tauri/vendor/termwright` is a patched copy with
that module stripped, plus small `pid()`/`full_text()`/`full_rows_marked()`
additions. The vendored `vt100` adds `full_contents()`/`full_rows_marked()`
(viewport + scrollback, with italic/red row flags — reasoning is italic,
errors are red in pi). If upstream releases fix these, drop the vendor dirs
and the `[patch.crates-io]` section.

## Run

```sh
npm install
npm run tauri dev
```

`cargo test --lib` runs the unit tests (frontmatter parser, db roundtrip,
error regex). `cargo test --lib -- --ignored` runs real end-to-end tests
against the installed pi: spawn → scrape → shutdown, and a full ticket flow
(submit → agent works → status.md → comment → done).

## Layout

- `src/` — React UI (project picker; ticket sidebar + create/view forms)
- `src-tauri/src/agents/` — `AgentDriver` trait, agent catalog, pi driver
- `src-tauri/src/db.rs` — SQLite store (tickets, comments, settings)
- `src-tauri/src/tickets.rs` — ticket runner: prompt wrapper, turn watch,
  status.md harvest
- `src-tauri/src/lib.rs` — Tauri commands

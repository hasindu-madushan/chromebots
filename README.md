# chromebots

Ticket harness for coding agents. Tickets go in, agents work, results come
back — no chat UI. Phase 1: **pi** only.

## How it works

- **Tauri 2** app: React + TS frontend, Rust backend, local **SQLite**
  (`chromebots.db` in the app data dir) for tickets, comments and settings.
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
  report back by writing `chromebots/tickets/<ticket_id>/status.md`
  (frontmatter `status: done|blocked|failed` + final response as the body).
  When the turn ends, chromebots polls for that file, stores the response as a
  ticket comment and updates the ticket status.
- The UI remembers the last project (SQLite) and reopens it automatically;
  a sidebar lists tickets with live status and context usage.
- Agents are abstracted behind one Rust trait (`AgentDriver`): new agent =
  new impl + one arm in `create_driver`.
- pi is **auto-detected** from PATH; chromebots never installs it.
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
- `src-tauri/src/tickets.rs` — ticket runner: prompt wrapper, turn watch,3
  status.md harvest
- `src-tauri/src/lib.rs` — Tauri commands



now we need to implement a bots concept to the chromebots. bots are powered by underline agent provider like (pi, claude code). there
should be a new form to create a bot, like ticket creation. each bot has a name, responsiblity, prompt (generated with name and
responsiblity), a model, reasoning effort, tools (selection via checkbox) and avatar (should have a set of default avatars that
selects randomly, and user can provide one as well, store in db as bytes). we store user created bot data in db. and when creating a
ticket user actually assing a bot (not a aget tool like now). and we executing a ticket we provide system prompt via append prompt
and model via --model command line argumens to the pi command like discussed above. (the model selection should use the
--list-models and show the list to select in bot create/edit). and remember those are for pi so keep things abstract. and also we
have a hardcoded bot called "Boss"  this is the dfault general bot comes with the chromebots and also responsible for initial setups and
everything. so here we had system prompt generation and auto tool selection based on the responsebility for creaating new bots this
shold be done by the Boss agent and this is done using a internal dynamic ticket. those internal tickets are same as a regular
tickets but not visible to user (save with a flag). a user should be able to create a bot via a ticket as wel (like "create a bot for ....").
so it can ask to save it to a markdown with front matter or json and read it (same for prompt generation for manual creation).

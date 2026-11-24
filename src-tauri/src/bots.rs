use crate::agents::ToolInfo;
use crate::db::{Bot, Db};
use std::path::PathBuf;

pub const BOSS_ID: &str = "boss";

/// One avatar design — a cute fox — in several color palettes, so new bots
/// get a random default without shipping image files. SVG keeps it tiny and
/// crisp; it is stored as bytes like any other avatar.
struct Palette {
    fur: &'static str,
    inner: &'static str,
    bg: &'static str,
    blush: &'static str,
}

const fn p(fur: &'static str, inner: &'static str, bg: &'static str, blush: &'static str) -> Palette {
    Palette { fur, inner, bg, blush }
}

const PALETTES: [Palette; 10] = [
    p("#f08a3c", "#5a3322", "#fde9d3", "#ff8f8f"), // orange
    p("#d9502e", "#7a2a16", "#ffe3da", "#ffb08a"), // red
    p("#efe3d3", "#e8b4a0", "#dfe8f2", "#ffb3ba"), // arctic
    p("#9aa3ad", "#4d5560", "#eaeef2", "#ff9fa8"), // grey
    p("#8c5a3c", "#4a2a1a", "#f3e4d8", "#ff9d8a"), // brown
    p("#f2a7b6", "#b8596f", "#fdecf1", "#ff7f9c"), // pink
    p("#e8b84a", "#8a5a14", "#fff4d2", "#ff9f7a"), // golden
    p("#55525f", "#2a2833", "#e4e2ec", "#ff8fa3"), // charcoal
    p("#5fb8a5", "#23695d", "#daf3ed", "#7fd6c4"), // mint
    p("#a48ad4", "#5a3f92", "#efe8fa", "#ffa6c9"), // lavender
];

pub fn avatar_count() -> usize {
    PALETTES.len()
}

/// Default avatar `i` (wraps out-of-range indices).
pub fn default_avatar(i: usize) -> Vec<u8> {
    fox_svg(&PALETTES[i % PALETTES.len()], false).into_bytes()
}

pub fn random_avatar() -> Vec<u8> {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as usize)
        .unwrap_or(0);
    default_avatar(n)
}

const BOSS_PALETTE: Palette = p("#55525f", "#2a2833", "#e4e2ec", "#ff8fa3"); // charcoal, with the hat

/// Boss wears the hat.
pub fn boss_avatar() -> Vec<u8> {
    fox_svg(&BOSS_PALETTE, true).into_bytes()
}

fn fox_svg(c: &Palette, hat: bool) -> String {
    let hat = if hat {
        "<path d='M22 16V6a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v10z' fill='#26242e'/>
         <rect x='18' y='14' width='28' height='3.5' rx='1.75' fill='#26242e'/>
         <rect x='22' y='11' width='20' height='3' fill='#d9502e'/>"
    } else {
        ""
    };
    format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 64 64'>\
         <circle cx='32' cy='32' r='32' fill='{bg}'/>
         <path d='M13 31 9 7l19 12z' fill='{fur}'/>
         <path d='M51 31 55 7 36 19z' fill='{fur}'/>
         <path d='M15 27 13 13l9 6z' fill='{inner}'/>
         <path d='M49 27 51 13l-9 6z' fill='{inner}'/>
         <path d='M32 15c14 0 23 9 23 22 0 12-9 21-23 21S9 49 9 37c0-13 9-22 23-22z' fill='{fur}'/>
         <circle cx='23' cy='45' r='11' fill='#fff8f2'/>
         <circle cx='41' cy='45' r='11' fill='#fff8f2'/>
         <circle cx='22' cy='35' r='3.2' fill='#2d2a2b'/>
         <circle cx='42' cy='35' r='3.2' fill='#2d2a2b'/>
         <circle cx='23.1' cy='33.9' r='1.1' fill='#fff'/>
         <circle cx='43.1' cy='33.9' r='1.1' fill='#fff'/>
         <path d='M28.5 46.5q3.5-2.6 7 0-1.6 3.4-3.5 3.4t-3.5-3.4z' fill='#2d2a2b'/>
         <path d='M32 50v2m0 0q-2.4 3-5 .6M32 52q2.4 3 5 .6' fill='none' stroke='#2d2a2b' stroke-width='1.3' stroke-linecap='round'/>
         <ellipse cx='15.5' cy='42' rx='3.2' ry='2' fill='{blush}' opacity='.75'/>
         <ellipse cx='48.5' cy='42' rx='3.2' ry='2' fill='{blush}' opacity='.75'/>
         {hat}</svg>",
        hat = hat,
        bg = c.bg,
        fur = c.fur,
        inner = c.inner,
        blush = c.blush,
    )
}

/// Built-in Boss first, then the user bots `project` may use (every user bot
/// when `project` is None).
pub fn all(db: &Db, project: Option<&str>) -> Result<Vec<Bot>, String> {
    let mut v = vec![boss(db)];
    v.extend(db.bots_for(project)?);
    Ok(v)
}

pub fn get(db: &Db, id: &str) -> Result<Bot, String> {
    if id == BOSS_ID {
        return Ok(boss(db));
    }
    db.bot(id)
}

/// The built-in general-purpose bot: project setup, anything the user hands
/// it, and the only bot that designs other bots. Only its agent and model are
/// configurable (stored as settings); prompt and tools are not.
pub fn boss(db: &Db) -> Bot {
    Bot {
        id: BOSS_ID.into(),
        name: "Boss".into(),
        responsibility: "General purpose: project setup, any task, and designing other bots.".into(),
        prompt: String::new(), // built at launch; never shown
        agent: db.setting("boss_agent").unwrap_or_else(|| "pi".into()),
        model: db.setting("boss_model").filter(|m| !m.is_empty()),
        reasoning: None,
        tools: vec![], // launch_options: agent's own default selection
        scope: "global".into(), // fixed: Boss is available in every project
        projects: vec![],
        avatar: boss_avatar(),
        created_at: 0,
        updated_at: 0,
    }
}

/// The prompt Boss actually runs with. `known_tools` is the agent's last probed
/// tool list (comma-separated) so it can pick tools for the bots it designs.
pub fn boss_prompt(db: &Db, agent: &str) -> String {
    let tools = db
        .setting(&format!("tools:{agent}"))
        .unwrap_or_else(|| "the tools available to you".into());
    format!(
        "You are Boss, chromebots's built-in general-purpose bot. You take on whatever the user \
         hands you — setting up and scaffolding projects, investigating, fixing, reviewing — \
         and you design other bots.\n\n\
         # Designing bots\n\n\
         When the user asks for a new or updated bot (\"create a bot for …\", \"make a reviewer \
         that …\"), write its definition to `chromebots/tickets/<ticket id>/bot.md` (the ticket id \
         is in your task) instead of only describing it:\n\n\
         ---\n\
         name: reviewer\n\
         responsibility: Reviews code changes for bugs and regressions before merge\n\
         tools: read, grep, bash\n\
         reasoning: high\n\
         ---\n\
         You are Reviewer, a code review bot. …\n\n\
         - `name` is required and unique (short, lowercase); a bot with that name is updated.\n\
         - `tools` is comma-separated. Available tools: {tools}. Pick the smallest set the \
         responsibility needs — a bot that only reads must not get `bash`; leave the value empty \
         for a bot that needs none.\n\
         - `reasoning` is optional; omit the line to use the agent default. Choose from the \
         job: high for design and review, lower for mechanical work.\n\
         - Never write a `model` line. The user picks the model in the bot form; until then \
         chromebots runs the bot with the agent default.\n\
         - The body is the bot's system prompt, appended to the agent's own instructions. Write \
         only what is specific to this bot: role, scope, how it works, what it reports back. \
         Address it as \"you\". Keep it under 400 words.\n\
         - chromebots imports the file when the ticket finishes; tell the user the bot is saved.\n\n\
         # Working tickets\n\n\
         Finish what was asked end to end. If you are blocked, say exactly what you need. \
         Follow the conventions already in the project."
    )
}

pub fn set_boss(db: &Db, agent: &str, model: Option<&str>) -> Result<(), String> {
    if agent.trim().is_empty() {
        return Err("agent is empty".into());
    }
    db.set_setting("boss_agent", agent.trim())?;
    match model.map(str::trim).filter(|m| !m.is_empty()) {
        Some(m) => db.set_setting("boss_model", m),
        None => {
            // no override: drop the setting so the agent default applies
            db.clear_setting("boss_model")
        }
    }
}

/// Task for Boss that makes it write a `bot.md` draft for the bot form.
pub fn design_task(name: &str, responsibility: &str) -> String {
    format!(
        "Design a new chromebots bot.\n\n\
         name: {name}\n\
         responsibility: {responsibility}\n\n\
         Write its definition to `chromebots/tickets/<this ticket's id>/bot.md` as \
         described in your instructions. This is a draft for the user to review in \
         the bot form, so pick the reasoning effort and tools that fit the \
         responsibility. Leave the model to the user: write no `model` line. \
         Do not save it anywhere else."
    )
}

/// Where an agent writes a bot definition during ticket `ticket`.
pub fn bot_def_path(project: &str, ticket: &str) -> PathBuf {
    PathBuf::from(project)
        .join("chromebots")
        .join("tickets")
        .join(ticket)
        .join("bot.md")
}

/// bot.md = frontmatter (`name`, `responsibility`, optional `tools`
/// comma-separated — absent line = `defaults`, empty = none — and optional
/// `model`, `reasoning`) + body = system prompt. Returns a Bot with empty
/// id/avatar, ready for `Db::import_bot`.
pub fn parse_bot_md(text: &str, agent: &str, defaults: &[String]) -> Result<Bot, String> {
    let (fm, body) = frontmatter(text);
    let get = |k: &str| {
        fm.iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let name = get("name").ok_or("bot.md: frontmatter has no `name`")?;
    let tools = match fm.iter().find(|(key, _)| key == "tools") {
        Some((_, v)) => v
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        None => defaults.to_vec(),
    };
    Ok(Bot {
        id: String::new(),
        name,
        responsibility: get("responsibility").unwrap_or_default(),
        prompt: body.trim().to_string(),
        agent: agent.into(),
        scope: "global".into(),
        projects: vec![],
        reasoning: get("reasoning"),
        // the model is the user's choice, made in the bot form — an agent's
        // `model` line is ignored so a guessed id can never reach a launch
        model: None,
        tools,
        avatar: vec![],
        created_at: 0,
        updated_at: 0,
    })
}

/// Keep only tools `known` provides; returns the names that were dropped.
pub fn unknown_tools(tools: &[String], known: &[ToolInfo]) -> Vec<String> {
    tools
        .iter()
        .filter(|t| !known.iter().any(|k| &k.id == *t))
        .cloned()
        .collect()
}

/// `---` key: value `---` frontmatter -> (lowercased keys, body). No opening
/// `---` means no frontmatter: the whole text is the body.
fn frontmatter(text: &str) -> (Vec<(String, String)>, String) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (vec![], text.to_string());
    }
    let (mut fm, mut body, mut in_fm) = (vec![], String::new(), true);
    for line in lines {
        if !in_fm {
            body.push_str(line);
            body.push('\n');
        } else if line.trim() == "---" {
            in_fm = false;
        } else if let Some((k, v)) = line.split_once(':') {
            fm.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    (fm, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_db() -> Db {
        let path = std::env::temp_dir().join(format!(
            "chromebots-bots-{}-{:x}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::remove_file(&path);
        Db::open(&path).unwrap()
    }

    #[test]
    fn parses_bot_md() {
        let defaults = vec!["read".to_string(), "bash".to_string()];
        let b = parse_bot_md(
            "---\nname: Reviewer\nresponsibility: Reviews PRs\nTools: read, grep ,\nmodel: a/b\nreasoning:\n---\n\nYou review code.\ncarefully\n",
            "pi",
            &defaults,
        )
        .unwrap();
        assert_eq!(b.name, "Reviewer");
        assert_eq!(b.responsibility, "Reviews PRs");
        assert_eq!(b.tools, vec!["read", "grep"], "split, trim, drop empties");
        assert_eq!(b.model, None, "a `model` line is ignored: the user picks the model");
        assert_eq!(b.reasoning, None, "empty value = unset");
        assert_eq!(b.prompt, "You review code.\ncarefully");
        let no_tools = parse_bot_md("---\nname: greeter\ntools:\n---\nhi", "pi", &defaults).unwrap();
        assert!(no_tools.tools.is_empty(), "empty tools = none");
        let omitted = parse_bot_md("---\nname: x\n---\nhi", "claude", &defaults).unwrap();
        assert_eq!(omitted.tools, defaults, "omitted tools = agent defaults");
        assert_eq!(omitted.agent, "claude");
        assert!(parse_bot_md("---\nresponsibility: x\n---\nbody", "pi", &defaults).is_err(), "name required");
        assert!(parse_bot_md("no frontmatter", "pi", &defaults).is_err());
    }

    #[test]
    fn boss_is_built_in_and_only_agent_model_configure_it() {
        let db = tmp_db();
        let b = boss(&db);
        assert_eq!((b.id.as_str(), b.agent.as_str(), b.model.as_deref()), (BOSS_ID, "pi", None));
        assert!(b.prompt.is_empty() && b.tools.is_empty(), "not shown, resolved at launch");
        assert!(
            boss_prompt(&db, "pi").contains("Available tools: the tools available to you"),
            "no probe yet: generic wording"
        );

        assert!(
            !boss_prompt(&db, "pi").contains("model: provider/model-id"),
            "the example frontmatter must not invite Boss to set a model"
        );
        let task = design_task("Greeter", "greets the user");
        assert!(
            task.contains("write no `model` line"),
            "the task must keep the model off Boss's plate: {task}"
        );
        assert!(
            boss_prompt(&db, "pi").contains("Never write a `model` line"),
            "the prompt itself must forbid the model line, not only the example"
        );

        db.set_setting("tools:pi", "read, bash, grep").unwrap();
        assert!(boss_prompt(&db, "pi").contains("Available tools: read, bash, grep"));
        set_boss(&db, "pi", Some("a/b")).unwrap();
        assert_eq!(boss(&db).model.as_deref(), Some("a/b"));
        set_boss(&db, "pi", Some("  ")).unwrap();
        assert_eq!(boss(&db).model, None, "blank model clears the override");
        assert!(set_boss(&db, "", None).is_err());

        let known = [("read", true), ("bash", true)]
            .map(|(id, default)| ToolInfo { id: id.into(), label: id.into(), default });
        assert_eq!(
            unknown_tools(&["read".into(), "nope".into()], &known),
            vec!["nope".to_string()]
        );
    }

    #[test]
    fn avatars_are_svg_images() {
        for i in 0..avatar_count() {
            let svg = String::from_utf8(default_avatar(i)).unwrap();
            assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"), "{svg}");
            assert!(!svg.contains('{'), "unfilled placeholder: {svg}");
            assert!(svg.contains("<circle cx='23' cy='45'"), "fox muzzle missing");
        }
        let boss = String::from_utf8(boss_avatar()).unwrap();
        assert!(boss.contains("#26242e"), "Boss must wear the hat");
        assert_ne!(boss.as_bytes(), default_avatar(7).as_slice(), "hat is part of the image");
        let mut set = std::collections::HashSet::new();
        for i in 0..avatar_count() {
            assert!(set.insert(default_avatar(i)), "palette {i} is a duplicate");
        }
    }

    /// Writes an HTML gallery of all avatars for a human to look at.
    /// cargo test --lib avatar_preview -- --ignored --nocapture
    #[test]
    #[ignore]
    fn avatar_preview() {
        let dir = std::env::temp_dir().join("chromebots-avatar-preview");
        std::fs::create_dir_all(&dir).unwrap();
        let mut html = String::from(
            "<body style='margin:0;padding:16px;background:#101010;display:flex;flex-wrap:wrap;gap:12px'>\
             <style>img{width:96px;height:96px;border-radius:50%}</style>",
        );
        for i in 0..avatar_count() {
            std::fs::write(dir.join(format!("fox-{i}.svg")), default_avatar(i)).unwrap();
            html.push_str(&format!("<img src='fox-{i}.svg'>"));
        }
        std::fs::write(dir.join("boss.svg"), boss_avatar()).unwrap();
        html.push_str("<img src='boss.svg'></body>");
        std::fs::write(dir.join("index.html"), html).unwrap();
        println!("{}", dir.join("index.html").display());
    }
}

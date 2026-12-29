//! A main agent's swarm: the agents that work for it in the background, the
//! channels they talk in, and when the main agent hears of them.
//!
//! A main agent has one swarm, known by its own id, which comes about by itself.
//! A channel with a goal is a piece of work. Every turn counts for the channels
//! whose messages started it or went into it, so each such channel is quiet, and
//! reported to the main agent, on its own. The main agent is in no channel.

use crate::backend::{BackendError, KIND_HERDR};
use crate::config;
use crate::hub::{short_name, DeliveryItem, Hub, HubError, LABEL_PARENT, NEWS, NEWS_DIALOG};
use crate::ipc::*;
use crate::messages::{collapse_excerpt, display_name};
use crate::paths;
use crate::subagents::{is_valid_sub_name, main_of, TurnRecord, CLI_ENDED_EVERY, SESSION_DOWN};
use crate::transcript;
use crate::util::{atomic_write_private, now_unix_f64};
use miniserde::json::{self, Array, Object, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The channel every agent of a swarm is in. It never has a goal.
pub(crate) const GENERAL: &str = "general";
/// How agents address the main agent of their swarm.
const MAIN: &str = "main";
/// How many lines of a channel its view shows unless asked for more.
const RECENT: usize = 10;
/// How long nothing may happen before a channel counts as quiet. herdr's status
/// reaches huddle up to three seconds late.
const QUIET: Duration = Duration::from_secs(5);
/// How long the last word of an agent that went on by itself may take to show in
/// its transcript.
const LAST_WORD: Duration = Duration::from_secs(10);
/// What `huddle channel` takes for a command, so no channel is called that.
pub(crate) const VERBS: &[&str] = &[
    "new", "goal", "pin", "invite", "join", "leave", "mute", "unmute", "archive", "unarchive", "ls",
    "log", "view", "show", "help",
];

#[derive(Clone, Default)]
struct Pin {
    n: i64,
    by: String,
    text: String,
}

/// The end of a turn that the main agent has yet to hear of.
#[derive(Clone, Default, PartialEq)]
struct Due {
    id: String,
    n: i64,
    /// "done after 5s."
    how: String,
    /// The channel with whose report its final message came already, for a turn
    /// that counted for several.
    with: String,
}

#[derive(Clone, Default)]
struct Channel {
    /// What is worked on here. Only the main agent sets it.
    goal: String,
    archived: bool,
    members: Vec<String>,
    muted: Vec<String>,
    pins: Vec<Pin>,
    next_pin: i64,
    /// The last turn each agent did for this channel, as far as the main agent is
    /// to hear of it and has not yet.
    unreported: Vec<Due>,

    // Not saved:
    quiet_since: Option<Instant>,
    /// Agents at a dialog that the last report named.
    blocked_told: Vec<String>,
}

impl Channel {
    /// Whether the main agent waits for this channel to be quiet.
    fn is_work(&self) -> bool {
        !self.goal.is_empty() && !self.archived
    }

    /// Keeps a turn to be told of, in place of an earlier one of that agent.
    fn hold(&mut self, due: &Due) {
        self.quiet_since = None;
        self.unreported.retain(|d| d.id != due.id);
        self.unreported.push(due.clone());
    }
}

#[derive(Clone, Default)]
struct Member {
    id: String,
    /// Who started it, or whoever took it over when that agent ended.
    parent: String,
    addr: String,
    /// False while its CLI starts.
    ready: bool,
    kind: String,
    /// What it was started for, as the others are told.
    about: String,
    /// The channel it was started into.
    into: String,
    /// The channels its present turn counts for, or its last one.
    channels: Vec<String>,
    /// Who asked for that turn and is to get its final message: agents that sent
    /// it work or a message of their own. Nobody asked when only other agents of
    /// the swarm said something.
    asked: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Swarm {
    /// Its herdr session, empty while no agent needs one.
    session: String,
    members: Vec<Member>,
    channels: BTreeMap<String, Channel>,

    // Not saved:
    /// Since when its herdr session does not answer.
    down_since: Option<Instant>,
    /// Agents that went on by themselves, and when that was last seen.
    restless: BTreeMap<String, Instant>,
}

/// One line of a channel's log. `by` is empty for huddle's announcements.
struct Entry {
    by: String,
    text: String,
}

/// What an agent is doing, for deciding whether a channel is quiet.
struct Look {
    id: String,
    works: bool,
    blocked: bool,
    turn: Vec<String>,
    waiting: Vec<String>,
}

fn objects<T>(items: &[T], f: impl Fn(&T) -> Object) -> Value {
    let mut arr = Array::new();
    for i in items {
        arr.push(Value::Object(f(i)));
    }
    Value::Array(arr)
}

fn from_objects<T>(o: &Object, key: &str, f: impl Fn(&Object) -> T) -> Vec<T> {
    let Some(Value::Array(arr)) = o.get(key) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| match v {
            Value::Object(o) => Some(f(o)),
            _ => None,
        })
        .collect()
}

impl Swarm {
    fn to_value(&self) -> Value {
        let mut o = Object::new();
        put_str(&mut o, "session", &self.session);
        let members = objects(&self.members, |m| {
            let mut o = Object::new();
            put_str(&mut o, "id", &m.id);
            put_str(&mut o, "parent", &m.parent);
            put_str(&mut o, "addr", &m.addr);
            put_bool(&mut o, "ready", m.ready);
            put_str(&mut o, "kind", &m.kind);
            put_str(&mut o, "about", &m.about);
            put_str(&mut o, "into", &m.into);
            put_str_vec(&mut o, "channels", &m.channels);
            put_str_vec(&mut o, "asked", &m.asked);
            o
        });
        o.insert("members".into(), members);
        let channels: Vec<(&String, &Channel)> = self.channels.iter().collect();
        let channels = objects(&channels, |(name, c)| {
            let mut o = Object::new();
            put_str(&mut o, "name", name);
            put_str(&mut o, "goal", &c.goal);
            put_bool(&mut o, "archived", c.archived);
            put_str_vec(&mut o, "members", &c.members);
            put_str_vec(&mut o, "muted", &c.muted);
            put_i64(&mut o, "next_pin", c.next_pin);
            let pins = objects(&c.pins, |p| {
                let mut o = Object::new();
                put_i64(&mut o, "n", p.n);
                put_str(&mut o, "by", &p.by);
                put_str(&mut o, "text", &p.text);
                o
            });
            o.insert("pins".into(), pins);
            let unreported = objects(&c.unreported, |d| {
                let mut o = Object::new();
                put_str(&mut o, "id", &d.id);
                put_i64(&mut o, "n", d.n);
                put_str(&mut o, "how", &d.how);
                put_str(&mut o, "with", &d.with);
                o
            });
            o.insert("unreported".into(), unreported);
            o
        });
        o.insert("channels".into(), channels);
        Value::Object(o)
    }

    fn from_json(raw: &str) -> Option<Self> {
        let Value::Object(o) = json::from_str::<Value>(raw).ok()? else {
            return None;
        };
        let channels = from_objects(&o, "channels", |c| {
            let pins = from_objects(c, "pins", |p| Pin {
                n: get_i64(p, "n"),
                by: get_str(p, "by"),
                text: get_str(p, "text"),
            });
            let unreported = from_objects(c, "unreported", |u| Due {
                id: get_str(u, "id"),
                n: get_i64(u, "n"),
                how: get_str(u, "how"),
                with: get_str(u, "with"),
            });
            (
                get_str(c, "name"),
                Channel {
                    goal: get_str(c, "goal"),
                    archived: get_bool(c, "archived"),
                    members: get_str_vec(c, "members"),
                    muted: get_str_vec(c, "muted"),
                    next_pin: get_i64(c, "next_pin"),
                    pins,
                    unreported,
                    ..Default::default()
                },
            )
        });
        Some(Self {
            session: get_str(&o, "session"),
            members: from_objects(&o, "members", |m| Member {
                id: get_str(m, "id"),
                parent: get_str(m, "parent"),
                addr: get_str(m, "addr"),
                ready: get_bool(m, "ready"),
                kind: get_str(m, "kind"),
                about: get_str(m, "about"),
                into: get_str(m, "into"),
                channels: get_str_vec(m, "channels"),
                asked: get_str_vec(m, "asked"),
            }),
            channels: channels.into_iter().collect(),
            ..Default::default()
        })
    }

    fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    fn member_mut(&mut self, id: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.id == id)
    }

    /// The id of the agent called `name` here, by its short or full name.
    fn find(&self, name: &str) -> Result<String, HubError> {
        self.members
            .iter()
            .find(|m| m.id == name || short_name(&m.id) == name)
            .map(|m| m.id.clone())
            .ok_or_else(|| {
                HubError::refused(format!(
                    "no agent {name:?} here; huddle channel {GENERAL} shows who is there"
                ))
            })
    }

    fn channel(&mut self, name: &str) -> Result<&mut Channel, HubError> {
        self.channels.get_mut(name).ok_or_else(|| {
            HubError::refused(format!("no channel {name:?}; huddle channel lists them"))
        })
    }

    /// Puts an agent that runs into `general` and the channel it was started into.
    fn enter(&mut self, m: Member) {
        for name in [GENERAL, m.into.as_str()] {
            if let Some(c) = self.channels.get_mut(name) {
                if !c.members.contains(&m.id) {
                    c.members.push(m.id.clone());
                }
            }
        }
        self.members.push(m);
    }

    /// The channels with a goal, still open, that `id` is in or starts into.
    fn work_of(&self, id: &str) -> Vec<String> {
        let Some(m) = self.member(id) else {
            return Vec::new();
        };
        let mine = |(n, c): &(&String, &Channel)| c.is_work() && in_channel(c, n, m);
        self.channels.iter().filter(mine).map(|(n, _)| n.clone()).collect()
    }

    /// Those of `names` that are work the main agent waits for.
    fn open_work(&self, names: &[String]) -> Vec<String> {
        let open = |n: &&String| self.channels.get(*n).is_some_and(Channel::is_work);
        names.iter().filter(open).cloned().collect()
    }

    /// The main agent `owner` no longer waits for channel `ch` to be quiet: a turn
    /// that still counts for it is told when it ends, as if it had asked for it.
    fn let_go(&mut self, owner: &str, ch: &str) {
        for m in &mut self.members {
            if m.parent == owner && m.channels.iter().any(|c| c == ch) {
                add(&mut m.asked, &[owner.to_string()]);
            }
        }
    }
}

fn names(ids: &[String]) -> String {
    ids.iter().map(|i| short_name(i)).collect::<Vec<_>>().join(", ")
}

pub(crate) fn add(to: &mut Vec<String>, more: &[String]) {
    for m in more {
        if !to.contains(m) {
            to.push(m.clone());
        }
    }
}

fn pins_text(c: &Channel) -> String {
    c.pins
        .iter()
        .map(|p| format!("Pin {} ({}): {}\n", p.n, short_name(&p.by), p.text))
        .collect()
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

fn gone() -> HubError {
    HubError::refused("there is nothing here any more; the agents were destroyed")
}

fn need_open(c: &Channel, name: &str) -> Result<(), HubError> {
    if !c.archived {
        return Ok(());
    }
    Err(HubError::refused(format!(
        "{name} is archived; huddle channel unarchive {name} opens it again"
    )))
}

fn need_member(c: &Channel, name: &str, me: &str) -> Result<(), HubError> {
    if c.members.iter().any(|m| m == me) {
        return Ok(());
    }
    Err(HubError::refused(format!(
        "you are not in {name}; join it with huddle channel join {name}"
    )))
}

fn channel_name(name: &str) -> Result<(), HubError> {
    if is_valid_sub_name(name) && !VERBS.contains(&name) {
        return Ok(());
    }
    Err(HubError::refused(format!(
        "{name:?} cannot be a channel's name: use a-z, 0-9 and -, starting with a letter, 24 at most, and not a command of huddle channel"
    )))
}

fn none_to_replace(args: &TellArgs) -> Result<(), HubError> {
    if args.replace != Some(true) {
        return Ok(());
    }
    Err(HubError::refused(
        "not sent: --replace is for messages between main agents; those within your swarm all arrive, so send it without",
    ))
}

impl Hub {
    // --- Records. A swarm is known by its main agent's id. ---

    fn swarm_file(&self, owner: &str, file: &str) -> PathBuf {
        self.swarms_dir.join(owner).join(file)
    }

    pub(crate) fn load_swarms(&self) {
        let Ok(entries) = fs::read_dir(&self.swarms_dir) else {
            return;
        };
        let mut swarms = self.swarms.lock().unwrap();
        for e in entries.flatten() {
            let owner = e.file_name().to_string_lossy().into_owned();
            let Ok(raw) = fs::read_to_string(self.swarm_file(&owner, "swarm.json")) else {
                continue;
            };
            if let Some(s) = Swarm::from_json(&raw).filter(|s| s.channels.contains_key(GENERAL)) {
                swarms.insert(owner, s);
            }
        }
    }

    /// Runs `f` on the swarm of `owner` and saves what it changed.
    fn with_swarm<R>(&self, owner: &str, f: impl FnOnce(&mut Swarm) -> R) -> Option<R> {
        let mut swarms = self.swarms.lock().unwrap();
        let s = swarms.get_mut(owner)?;
        let r = f(s);
        self.save_swarm(owner, s);
        Some(r)
    }

    /// Like `with_swarm`, for an edit that may be refused.
    fn edit<R>(
        &self,
        owner: &str,
        f: impl FnOnce(&mut Swarm) -> Result<R, HubError>,
    ) -> Result<R, HubError> {
        self.with_swarm(owner, f).unwrap_or_else(|| Err(gone()))
    }

    /// Looks at the swarm of `owner` without changing it.
    fn see<R>(&self, owner: &str, f: impl FnOnce(&Swarm) -> R) -> Option<R> {
        self.swarms.lock().unwrap().get(owner).map(f)
    }

    fn save_swarm(&self, owner: &str, s: &Swarm) {
        if self.swarms_dir.as_os_str().is_empty() {
            return;
        }
        let path = self.swarm_file(owner, "swarm.json");
        let text = format!("{}\n", json::to_string(&s.to_value()));
        let saved = fs::create_dir_all(self.swarms_dir.join(owner))
            .map_err(|e| e.to_string())
            .and_then(|_| atomic_write_private(&path, text.as_bytes()));
        if let Err(e) = saved {
            (self.log)(&format!("save the swarm of {owner} failed: {e}"));
        }
    }

    /// The swarm of `owner` comes about with its first channel or agent.
    fn ensure_swarm(&self, owner: &str) {
        let mut swarms = self.swarms.lock().unwrap();
        if !swarms.contains_key(owner) {
            let s = Swarm {
                channels: BTreeMap::from([(GENERAL.to_string(), Channel::default())]),
                ..Default::default()
            };
            self.save_swarm(owner, &s);
            swarms.insert(owner.to_string(), s);
        }
    }

    /// Whether `id` is a main agent with a swarm.
    pub(crate) fn has_swarm(&self, id: &str) -> bool {
        self.swarms.lock().unwrap().contains_key(id)
    }

    /// The main agent whose swarm agent `id` is in.
    pub(crate) fn swarm_of(&self, id: &str) -> Option<String> {
        let swarms = self.swarms.lock().unwrap();
        let owner = main_of(id);
        swarms.get(owner)?.member(id).map(|_| owner.to_string())
    }

    /// The ids of every agent in a swarm, or in that of main agent `owner`.
    pub(crate) fn swarm_agents(&self, owner: Option<&str>) -> Vec<String> {
        let swarms = self.swarms.lock().unwrap();
        swarms
            .iter()
            .filter(|(n, _)| owner.is_none_or(|o| *n == o))
            .flat_map(|(_, s)| s.members.iter().map(|m| m.id.clone()))
            .collect()
    }

    /// Who hears of agent `id` now: whoever took it over when its parent ended.
    pub(crate) fn parent_now(&self, id: &str, recorded: &str) -> String {
        self.see(main_of(id), |s| s.member(id).map(|m| m.parent.clone()))
            .flatten()
            .unwrap_or_else(|| recorded.to_string())
    }

    /// Lets the swarm of `old`, which has no agents, go along with a new name.
    pub(crate) fn move_swarm(&self, old: &str, new: &str) {
        let mut swarms = self.swarms.lock().unwrap();
        if swarms.contains_key(new) {
            return;
        }
        if let Some(s) = swarms.remove(old) {
            let _ = fs::rename(self.swarms_dir.join(old), self.swarms_dir.join(new));
            self.save_swarm(new, &s);
            swarms.insert(new.to_string(), s);
        }
    }

    fn who(&self, id: &str) -> String {
        let kind = self
            .terms
            .read()
            .unwrap()
            .values()
            .find(|r| r.labels.get("huddle.id").is_some_and(|v| v == id))
            .and_then(|r| r.labels.get("huddle.kind").cloned())
            .unwrap_or_default();
        if kind.is_empty() {
            return short_name(id).to_string();
        }
        format!("{} ({})", short_name(id), display_name(&kind))
    }

    fn log_line(&self, owner: &str, channel: &str, by: &str, text: &str) {
        let mut o = Object::new();
        put_f64(&mut o, "at", now_unix_f64());
        put_str(&mut o, "by", by);
        put_str(&mut o, "text", text);
        let line = format!("{}\n", json::to_string(&Value::Object(o)));
        let path = self.swarm_file(owner, &format!("{channel}.jsonl"));
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Err(e) = opts.open(&path).and_then(|mut f| f.write_all(line.as_bytes())) {
            (self.log)(&format!("write {} failed: {e}", path.display()));
        }
    }

    fn log_entries(&self, owner: &str, channel: &str) -> Vec<Entry> {
        let path = self.swarm_file(owner, &format!("{channel}.jsonl"));
        let raw = fs::read_to_string(path).unwrap_or_default();
        raw.lines()
            .filter_map(|l| match json::from_str::<Value>(l) {
                Ok(Value::Object(o)) => Some(Entry {
                    by: get_str(&o, "by"),
                    text: get_str(&o, "text"),
                }),
                _ => None,
            })
            .collect()
    }

    /// The last `n` lines said in a channel, and how to see the rest.
    fn recent(&self, owner: &str, channel: &str, n: usize) -> String {
        let all = self.log_entries(owner, channel);
        if all.is_empty() {
            return "Nothing said here yet.".into();
        }
        let skipped = all.len().saturating_sub(n);
        let mut out = String::from("Said here:");
        if skipped > 0 {
            out.push_str(&format!(" ({skipped} earlier: huddle channel {channel} -n {})", all.len()));
        }
        for e in &all[skipped..] {
            if e.by.is_empty() {
                out.push_str(&format!("\n- {}", e.text));
            } else {
                out.push_str(&format!("\n- {}: {}", short_name(&e.by), e.text));
            }
        }
        out
    }

    // --- What a turn counts for ---

    /// The turn of `id` that begins counts for `channels`, and `asked` asked for it.
    /// Returns what was recorded for the turn before.
    pub(crate) fn turn_counts_for(
        &self,
        id: &str,
        channels: Vec<String>,
        asked: Vec<String>,
    ) -> Option<(Vec<String>, Vec<String>)> {
        self.with_swarm(main_of(id), |s| {
            s.member_mut(id).map(|m| {
                (std::mem::replace(&mut m.channels, channels), std::mem::replace(&mut m.asked, asked))
            })
        })
        .flatten()
    }

    /// Messages that `id` read in the middle of a turn count for it as well.
    pub(crate) fn turn_counts_also(&self, id: &str, channels: &[String], asked: &[String]) {
        if channels.is_empty() && asked.is_empty() {
            return;
        }
        self.with_swarm(main_of(id), |s| {
            if let Some(m) = s.member_mut(id) {
                add(&mut m.channels, channels);
                add(&mut m.asked, asked);
            }
        });
    }

    /// The channels that the present turn of `id`, or its last one, counts for.
    pub(crate) fn turn_channels(&self, id: &str) -> Vec<String> {
        self.see(main_of(id), |s| s.member(id).map(|m| m.channels.clone()))
            .flatten()
            .unwrap_or_default()
    }

    /// The channels that work which `from` gives to `to`, or a private message,
    /// counts for: those with a goal that both are in, and of these the ones
    /// `from` works for right now if there are any. A main agent is in none, so
    /// for it all that `to` is in count.
    pub(crate) fn common_work(&self, from: &str, to: &str) -> Vec<String> {
        // Whoever runs a command is at work, also when it went on by itself.
        let now = self.turn_channels(from);
        self.see(main_of(to), |s| {
            let theirs = s.work_of(to);
            if from == main_of(to) {
                return theirs;
            }
            let mine = s.work_of(from);
            let both: Vec<String> = theirs.into_iter().filter(|c| mine.contains(c)).collect();
            let present: Vec<String> = both.iter().filter(|c| now.contains(c)).cloned().collect();
            if present.is_empty() { both } else { present }
        })
        .unwrap_or_default()
    }

    /// The channels that work which agent `from` hands down counts for: the help
    /// it gets is for what it is doing.
    pub(crate) fn handed_down(&self, from: &str, to: &str) -> Vec<String> {
        if from == main_of(to) {
            return self.common_work(from, to);
        }
        self.turn_channels(from)
    }

    // --- Who gets what ---

    fn queue_for(&self, id: &str, text: &str) -> DeliveryItem {
        let addr = self.current_addr_for_target(id, "");
        crate::hub::new_delivery(id, &addr, text, None, true)
    }

    fn deliver_all(self: &Arc<Self>, items: Vec<DeliveryItem>) {
        if let Err(e) = self.enqueue_all(items) {
            (self.log)(&format!("queue swarm messages failed: {e}"));
        }
    }

    /// Puts a change of agents or channels into `general`. It wakes nobody: the
    /// members see it with the next message that does.
    fn announce(self: &Arc<Self>, owner: &str, actor: &str, text: &str) {
        let to: Vec<String> = self
            .see(owner, |s| {
                let c = &s.channels[GENERAL];
                let hears = |m: &&String| *m != actor && !c.muted.contains(m);
                c.members.iter().filter(hears).cloned().collect()
            })
            .unwrap_or_default();
        self.log_line(owner, GENERAL, "", text);
        let news = |m: &String| {
            let mut item = self.queue_for(m, text);
            item.channel = GENERAL.into();
            item.quiet = true;
            item
        };
        self.deliver_all(to.iter().map(news).collect());
    }

    // --- Views ---

    /// "gc (Codex)", with what it is there for.
    fn person(&self, m: &Member) -> String {
        let charter = self.agent_named(&m.id).map(|a| a.charter).unwrap_or_default();
        let about = if charter.is_empty() { &m.about } else { &charter };
        let about = if about.is_empty() { String::new() } else { format!(": {about}") };
        format!("{} ({}){about}", short_name(&m.id), display_name(&m.kind))
    }

    /// A channel as whoever looks at it sees it: the goal, the pins, who is in it
    /// and what they do, and what was said. `general` shows the channels instead of
    /// what each agent is doing.
    fn view(&self, owner: &str, name: &str, n: usize) -> Result<String, HubError> {
        let (c, members, channels) = self
            .see(owner, |s| {
                let c = s.channels.get(name).cloned();
                (c, s.members.clone(), s.channels.clone())
            })
            .ok_or_else(gone)?;
        let c = c.ok_or_else(|| {
            HubError::refused(format!("no channel {name:?}; huddle channel lists them"))
        })?;
        let mut out = format!("Channel {name}{}", if c.archived { " (archived)" } else { "" });
        if name == GENERAL {
            out.push_str(", which everyone is in.");
            for (n, c) in channels.iter().filter(|(n, c)| *n != GENERAL && !c.archived) {
                let here: Vec<String> = members.iter().filter(|m| in_channel(c, n, m)).map(|m| m.id.clone()).collect();
                out.push_str(&format!(
                    "\n- {n}{}. In it: {}",
                    if c.goal.is_empty() { String::new() } else { format!(": {}", collapse_excerpt(&c.goal, 160)) },
                    if here.is_empty() { "nobody".into() } else { names(&here) }
                ));
            }
            let mut rest = members.iter().filter(|m| {
                !channels.iter().any(|(n, c)| n != GENERAL && !c.archived && in_channel(c, n, m))
            });
            if let Some(first) = rest.next() {
                out.push_str(&format!("\nIn no other channel:\n- {}", self.person(first)));
                for m in rest {
                    out.push_str(&format!("\n- {}", self.person(m)));
                }
            }
        } else {
            if !c.goal.is_empty() {
                out.push_str(&format!("\nGoal: {}", c.goal));
            }
            if !c.pins.is_empty() {
                out.push_str(&format!("\n{}", pins_text(&c).trim_end()));
            }
            out.push_str("\nIn it:");
            for m in members.iter().filter(|m| in_channel(&c, name, m)) {
                let rec = self.agent_named(&m.id);
                let mut now = self.state_word(m, rec.as_ref()).to_string();
                if c.muted.contains(&m.id) {
                    now.push_str(", muted");
                }
                let turn = self.load_turn(&m.id).and_then(|t| t.transcript_path).unwrap_or_default();
                if let Some(t) = transcript::context_tokens(&m.kind, &turn) {
                    now.push_str(&format!(", context {}k tokens", (t + 500) / 1000));
                }
                out.push_str(&format!("\n- {} [{now}]", self.person(m)));
                if let Some(doing) = rec.map(|r| r.doing).filter(|d| !d.is_empty()) {
                    out.push_str(&format!(" now: {doing}"));
                }
            }
            if out.ends_with("In it:") {
                out.push_str(" nobody");
            }
        }
        out.push_str(&format!("\n{}", self.recent(owner, name, n)));
        Ok(out)
    }

    fn state_word(&self, m: &Member, rec: Option<&AgentRecord>) -> &'static str {
        match rec.map(|r| r.state.as_str()) {
            Some("blocked") => "at a dialog",
            _ if !m.ready => "starting",
            Some("working") => "working",
            _ if self.has_active_turn(&m.id) => "working",
            _ => "idle",
        }
    }

    /// What an agent sees when it comes into a channel.
    fn arrival(&self, owner: &str, channel: &str) -> String {
        let mut out = self.view(owner, channel, RECENT).unwrap_or_default();
        out.push_str(&format!("\nTo say something here: huddle say {channel} \"...\""));
        // By name a CLI may find an older copy of the skill, so this is the path.
        if let Some(dir) = paths::skill_dir() {
            out.push_str(&format!("\nMore on this: section Swarms in {}", dir.join("SKILL.md").display()));
        }
        out
    }

    /// What a turn started by messages begins with: where its final message goes.
    pub(crate) fn wake_note(&self, id: &str) -> String {
        let owner = main_of(id);
        let Some((work, asked, told)) = self
            .see(owner, |s| {
                s.member(id).map(|m| {
                    let told = m.parent == owner || m.asked.iter().any(|a| a == owner);
                    (s.open_work(&m.channels), m.asked.clone(), told)
                })
            })
            .flatten()
        else {
            return String::new();
        };
        let mut goes = Vec::new();
        let in_report = told && !work.is_empty();
        if in_report {
            goes.push(format!(
                "Once channel {} is quiet, {owner} gets the last final message you wrote for it: this turn's takes the place of the one before.",
                work.join(" and ")
            ));
        }
        let to: Vec<String> = asked.into_iter().filter(|a| !in_report || a != owner).collect();
        if !to.is_empty() {
            goes.push(format!("The final message of this turn goes to {}.", names(&to)));
        }
        if goes.is_empty() {
            goes.push("Nobody receives the final message of this turn.".into());
        }
        format!(
            "[huddle] {} huddle say and huddle tell reach the others; no answer is needed.\n\n",
            goes.join(" ")
        )
    }

    // --- Coming and going ---

    /// The channel that an agent `caller` is about to start goes into, or None for
    /// a main agent's plain subagent. A subagent that starts one is in the swarm of
    /// its main agent from now on.
    pub(crate) fn place_for_spawn(
        self: &Arc<Self>,
        caller: &AgentRecord,
        wanted: &str,
    ) -> Result<Option<String>, HubError> {
        let owner = main_of(&caller.id).to_string();
        if caller.tier == "main" && wanted.is_empty() {
            return Ok(None);
        }
        if !self.backend.has_herdr() {
            return Err(HubError::refused(
                "agents that work together run in herdr, and herdr is not installed on this machine",
            ));
        }
        if !wanted.is_empty() {
            let known = self.see(&owner, |s| s.channels.get(wanted).map(|c| need_open(c, wanted)));
            known.flatten().unwrap_or_else(|| {
                Err(HubError::refused(format!(
                    "no channel {wanted:?}; huddle channel new {wanted} opens it, huddle channel lists them"
                )))
            })?;
        }
        self.ensure_swarm(&owner);
        if caller.tier == "sub" {
            self.bring_in(&owner, caller);
        }
        if !wanted.is_empty() {
            return Ok(Some(wanted.to_string()));
        }
        let now = self.turn_channels(&caller.id);
        let here = self.see(&owner, |s| s.open_work(&now).into_iter().next()).flatten();
        Ok(Some(here.unwrap_or_else(|| GENERAL.into())))
    }

    /// Makes a subagent that runs already one of the swarm. It keeps its own pane.
    fn bring_in(self: &Arc<Self>, owner: &str, sub: &AgentRecord) {
        // Alone it had its work from its main agent only.
        let asked = if self.has_active_turn(&sub.id) { vec![sub.parent.clone()] } else { Vec::new() };
        let new = self.with_swarm(owner, |s| {
            if s.member(&sub.id).is_some() {
                return false;
            }
            s.enter(Member {
                id: sub.id.clone(),
                parent: sub.parent.clone(),
                addr: sub.terminal.clone(),
                ready: true,
                kind: sub.kind.clone(),
                about: sub.description.clone(),
                asked,
                ..Default::default()
            });
            true
        });
        if new == Some(true) {
            self.announce(owner, &sub.id, &format!("{} is here now", self.who(&sub.id)));
        }
    }

    /// Keeps a place for an agent that is about to start into channel `into`, with
    /// a first turn that counts for `channels`. Returns the herdr session it goes
    /// into, started now if there is none.
    pub(crate) fn take_seat(
        &self,
        id: &str,
        parent: &str,
        kind: &str,
        about: &str,
        into: &str,
        channels: Vec<String>,
    ) -> Result<String, HubError> {
        let owner = main_of(id);
        let max = config::load().map_err(HubError::Internal)?.limits.max_swarm_agents;
        let known = self.edit(owner, |s| {
            if s.member(id).is_some() {
                return Err(HubError::refused(format!("there is an agent {} already", short_name(id))));
            }
            if s.members.len() as i64 >= max {
                return Err(HubError::refused(format!(
                    "{owner} has {}, the most there can be; one has to be destroyed first",
                    count(s.members.len(), "agent")
                )));
            }
            s.members.push(Member {
                id: id.into(),
                parent: parent.into(),
                kind: kind.into(),
                about: about.into(),
                into: into.into(),
                channels,
                asked: vec![parent.into()],
                ..Default::default()
            });
            Ok(s.session.clone())
        })?;
        let sessions = self.backend.herdr_session_list();
        if !known.is_empty() && sessions.iter().any(|s| s.running && s.name == known) {
            return Ok(known);
        }
        // Short, since it is part of a socket's path, and those may have little more
        // than 100 characters.
        let session = numbered(&format!("huddle-{}", crate::hub::trim_cap(owner, 24)), |n| {
            sessions.iter().any(|s| s.name == n)
        });
        if let Err(e) = self.backend.start_herdr_session(&session) {
            let _ = self.backend.delete_herdr_session(&session);
            self.with_swarm(owner, |s| s.members.retain(|m| m.id != id));
            return Err(HubError::Internal(e.to_string()));
        }
        if self.with_swarm(owner, |s| s.session = session.clone()).is_none() {
            let _ = self.backend.delete_herdr_session(&session);
            return Err(gone());
        }
        (self.log)(&format!("the swarm of {owner} runs in herdr session {session}"));
        Ok(session)
    }

    /// The CLI of agent `id` is ready for its task: it is in its channels from now
    /// on. Returns what it is told before that task.
    pub(crate) fn seat_taken(self: &Arc<Self>, id: &str, addr: &str) -> Option<String> {
        let owner = self.swarm_of(id)?;
        let m = self.with_swarm(&owner, |s| {
            let i = s.members.iter().position(|m| m.id == id)?;
            let mut m = s.members.remove(i);
            m.addr = addr.into();
            m.ready = true;
            s.enter(m.clone());
            Some(m)
        })??;
        // Whoever started it may have ended meanwhile.
        self.relabel(addr, &m.parent);
        let place = if m.into == GENERAL { String::new() } else { format!(" in channel {}", m.into) };
        let about = if m.about.is_empty() { String::new() } else { format!(": {}", m.about) };
        let text = format!("{} started {}{place}{about}", short_name(&m.parent), self.who(id));
        self.announce(&owner, id, &text);
        Some(format!("[huddle] You are in channel {}.\n\n{}", m.into, self.arrival(&owner, &m.into)))
    }

    /// What a subagent is told when it is not alone any more.
    pub(crate) fn company(&self, id: &str) -> String {
        self.arrival(main_of(id), GENERAL)
    }

    /// Whether agent `id` has a place but was not ready for its task.
    pub(crate) fn was_starting(&self, id: &str) -> bool {
        self.see(main_of(id), |s| s.member(id).is_some_and(|m| !m.ready)) == Some(true)
    }

    /// Whether agent `id` works in the background: it runs in the swarm's session,
    /// or is in a channel besides `general`.
    pub(crate) fn in_background(&self, id: &str) -> bool {
        self.see(main_of(id), |s| {
            let inside = format!("{KIND_HERDR}:{}:", s.session);
            s.member(id).is_some_and(|m| {
                !m.ready
                    || m.addr.starts_with(&inside)
                    || s.channels.iter().any(|(n, c)| n != GENERAL && !c.archived && in_channel(c, n, m))
            })
        }) == Some(true)
    }

    /// Records `parent` on the pane of an agent.
    fn relabel(&self, addr: &str, parent: &str) {
        let shown = |r: &crate::backend::TermRecord| r.labels.get(LABEL_PARENT).map(String::as_str) == Some(parent);
        if addr.is_empty() || self.terms.read().unwrap().get(addr).is_some_and(shown) {
            return;
        }
        let labels = BTreeMap::from([(LABEL_PARENT.to_string(), parent.to_string())]);
        if let Err(e) = self.backend.set_labels(addr, &labels) {
            (self.log)(&format!("record the new parent of {addr} failed: {e}"));
        } else if let Some(r) = self.terms.write().unwrap().get_mut(addr) {
            r.labels.extend(labels);
        }
    }

    /// After a restart of the daemon: agents that were starting run, or are gone.
    pub(crate) fn settle_seats(self: &Arc<Self>) {
        let open: Vec<String> = {
            let swarms = self.swarms.lock().unwrap();
            let all = swarms.values().flat_map(|s| s.members.iter());
            all.filter(|m| !m.ready).map(|m| m.id.clone()).collect()
        };
        for id in open {
            match self.agent_named(&id) {
                Some(a) => drop(self.seat_taken(&id, &a.terminal)),
                None => drop(self.leave_swarm(&id, "did not start")),
            }
        }
    }

    /// Takes agent `id` out. The agents it started pass to its own parent; returns
    /// them.
    pub(crate) fn leave_swarm(self: &Arc<Self>, id: &str, how: &str) -> Vec<String> {
        let owner = main_of(id).to_string();
        // No turn ends meanwhile: its answer would go to an agent that is gone.
        let turn_end = self.result_mu.lock().unwrap();
        let left = self.with_swarm(&owner, |s| {
            let i = s.members.iter().position(|m| m.id == id)?;
            let gone = s.members.remove(i);
            for c in s.channels.values_mut() {
                c.members.retain(|m| m != id);
                c.muted.retain(|m| m != id);
            }
            let mut orphans = Vec::new();
            for m in s.members.iter_mut() {
                if m.parent == id {
                    m.parent = gone.parent.clone();
                    orphans.push((m.id.clone(), m.addr.clone()));
                }
                if m.asked.iter().any(|a| a == id) {
                    m.asked.retain(|a| a != id);
                    add(&mut m.asked, std::slice::from_ref(&gone.parent));
                }
            }
            Some((gone.ready, gone.parent, orphans))
        });
        let Some(Some((ready, parent, orphans))) = left else {
            return Vec::new();
        };
        let ids: Vec<String> = orphans.iter().map(|(id, _)| id.clone()).collect();
        self.pass_on_news(id, &parent, &ids);
        self.drop_waiting(id, |_| true);
        drop(turn_end);
        for (_, addr) in &orphans {
            self.relabel(addr, &parent);
        }
        if ready {
            self.announce(&owner, id, &format!("{} {how}", short_name(id)));
        }
        ids
    }

    /// Ends every agent of a main agent and forgets its channels.
    fn destroy_all(self: &Arc<Self>, owner: &str) -> Result<Vec<String>, HubError> {
        let _no_spawn = self.spawning.lock().unwrap();
        // One that is away has nothing to come back to, and its address may be
        // another agent's by now. This comes before its swarm goes, after which its
        // messages would be typed in there.
        if self.has_swarm(owner) && self.agent_named(owner).is_none() {
            self.drop_waiting(owner, |_| true);
        }
        let s = self.swarms.lock().unwrap().remove(owner);
        let known = s.is_some();
        let s = s.unwrap_or_default();
        let mut all: Vec<(String, String)> =
            s.members.iter().map(|m| (m.id.clone(), m.addr.clone())).collect();
        // Its plain subagents.
        for sub in self.list_subs_in("", "") {
            if main_of(&sub.id) == owner && !all.iter().any(|(id, _)| *id == sub.id) {
                all.push((sub.id, sub.terminal));
            }
        }
        if !known && all.is_empty() {
            return Err(HubError::refused(format!(
                "no main agent {owner:?} with agents or channels; huddle channel lists those with channels"
            )));
        }
        let inside = format!("{KIND_HERDR}:{}:", s.session);
        for (id, addr) in &all {
            self.finalize_sub_turn_on_close(id, "It was destroyed.");
            self.withdraw_waiting(owner, id, None);
            self.drop_waiting(id, |_| true);
            if !addr.is_empty() && !addr.starts_with(&inside) {
                if let Err(e) = self.kill_and_remove(addr) {
                    (self.log)(&format!("close {id} failed: {e}"));
                }
            }
            self.terms.write().unwrap().remove(addr);
        }
        let ended = if s.session.is_empty() {
            Ok(())
        } else {
            self.backend.delete_herdr_session(&s.session)
        };
        if known {
            if let Err(e) = fs::remove_dir_all(self.swarms_dir.join(owner)) {
                (self.log)(&format!("remove the channels of {owner} failed: {e}"));
            }
        }
        (self.log)(&format!("destroyed all agents of {owner}"));
        ended.map_err(|e| HubError::Internal(e.to_string()))?;
        Ok(all.into_iter().map(|(id, _)| id).collect())
    }

    // --- Commands ---

    pub fn swarm_op(self: &Arc<Self>, from: &FromInfo, a: SwarmArgs) -> Result<TextResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let text = match a.action.as_str() {
            "destroy all" => self.user_destroys_all(caller, &a.swarm),
            "new" => self.channel_new(caller, &a),
            "list" => self.channel_list(caller, &a.swarm),
            _ => {
                let (owner, me) = self.seat(&caller, &a.swarm)?;
                match a.action.as_str() {
                    "view" => {
                        let n = if a.n > 0 { a.n as usize } else { RECENT };
                        self.view(&owner, &a.channel, n)
                    }
                    "say" => self.say(&owner, me, &a.channel, &a.text),
                    "goal" => self.channel_goal(&owner, me, &a),
                    "pin" => self.channel_pin(&owner, me, &a),
                    "invite" => self.channel_invite(caller, &owner, me, &a),
                    _ => self.channel_member_op(&owner, me, &a),
                }
            }
        }?;
        Ok(TextResult { text })
    }

    /// Whose swarm a command is about, and who gives it: an agent in it, its main
    /// agent, or the user (both None).
    fn seat(&self, caller: &Option<AgentRecord>, of: &str) -> Result<(String, Seat), HubError> {
        match caller {
            Some(c) if !of.is_empty() && of != main_of(&c.id) => Err(HubError::refused(
                "--of is for the user's own terminal; you can look only into channels of your own swarm",
            )),
            Some(c) if c.tier == "main" => {
                if self.see(&c.id, |_| ()).is_none() {
                    return Err(HubError::refused(
                        "you have no channels yet; huddle channel new NAME --goal TEXT opens one",
                    ));
                }
                Ok((c.id.clone(), Seat::Main))
            }
            Some(c) => match self.swarm_of(&c.id) {
                Some(owner) => Ok((owner, Seat::Agent(c.id.clone()))),
                None => Err(HubError::refused(
                    "you work alone, so there are no channels; they come when you start an agent with huddle spawn",
                )),
            },
            None => {
                let swarms = self.swarms.lock().unwrap();
                let found: Vec<&String> =
                    swarms.keys().filter(|n| of.is_empty() || n.as_str() == of).collect();
                match found.as_slice() {
                    [one] => Ok((one.to_string(), Seat::User)),
                    [] => Err(HubError::refused("no such channels; huddle channel lists them all")),
                    several => {
                        let list = several.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
                        Err(HubError::refused(format!(
                            "several main agents have channels; add --of with one of: {list}"
                        )))
                    }
                }
            }
        }
    }

    fn user_destroys_all(self: &Arc<Self>, caller: Option<AgentRecord>, owner: &str) -> Result<String, HubError> {
        if caller.is_some() {
            return Err(HubError::refused(
                "only the user does this, from a terminal of their own; huddle destroy NAME ends one agent, huddle channel archive NAME ends a piece of work",
            ));
        }
        let ids = self.destroy_all(owner)?;
        let addr = self.current_addr_for_target(owner, "");
        if !addr.is_empty() {
            let text = "[huddle] The user destroyed all your agents, and your channels.";
            self.enqueue(owner, &addr, text).map_err(HubError::Internal)?;
        }
        Ok(if ids.is_empty() {
            format!("{owner} had no agents; its channels are gone.")
        } else {
            format!("Destroyed {}: {}", count(ids.len(), "agent"), names(&ids))
        })
    }

    fn channel_list(&self, caller: Option<AgentRecord>, of: &str) -> Result<String, HubError> {
        let owners: Vec<String> = match &caller {
            None if of.is_empty() => self.swarms.lock().unwrap().keys().cloned().collect(),
            _ => vec![self.seat(&caller, of)?.0],
        };
        let mut blocks = Vec::new();
        for owner in &owners {
            let mut out = String::new();
            if caller.is_none() {
                let here = self.agent_named(owner).is_some();
                out.push_str(&format!(
                    "Main agent {owner}{}\n",
                    if here { "" } else { " (not running; it gets these back when it takes this name again)" }
                ));
            }
            let lines = self.see(owner, |s| {
                let mut lines: Vec<String> = Vec::new();
                for (n, c) in &s.channels {
                    let here = s.members.iter().filter(|m| in_channel(c, n, m)).count();
                    lines.push(format!(
                        "{n}  [{}{}]{}",
                        count(here, "agent"),
                        if c.archived { ", archived" } else { "" },
                        if n == GENERAL {
                            "  everyone".into()
                        } else if c.goal.is_empty() {
                            String::new()
                        } else {
                            format!("  goal: {}", collapse_excerpt(&c.goal, 160))
                        }
                    ));
                }
                if !s.session.is_empty() {
                    lines.push(format!("see the agents: herdr session attach {}", s.session));
                }
                lines.join("\n")
            });
            out.push_str(&lines.unwrap_or_default());
            blocks.push(out);
        }
        Ok(if blocks.is_empty() { "(no channels)".into() } else { blocks.join("\n\n") })
    }

    fn channel_new(self: &Arc<Self>, caller: Option<AgentRecord>, a: &SwarmArgs) -> Result<String, HubError> {
        let c = caller
            .clone()
            .ok_or_else(|| HubError::refused("an agent opens channels; ask one of yours to"))?;
        channel_name(&a.channel)?;
        let ch = a.channel.as_str();
        let goal = a.text.trim();
        // Nothing changes until all of this is found to be right.
        if c.tier == "main" {
            self.require_introduction(&c, "not opened")?;
        } else if !goal.is_empty() {
            return Err(HubError::refused(
                "only the main agent gives a channel a goal; without --goal this opens a channel to talk in",
            ));
        }
        if self.see(main_of(&c.id), |s| s.channels.contains_key(ch)) == Some(true) {
            return Err(HubError::refused(format!("there is a channel {ch} already")));
        }
        let found = self.find_all(&c, main_of(&c.id), &a.names)?;
        if c.tier == "main" {
            self.ensure_swarm(&c.id);
        }
        let (owner, me) = self.seat(&caller, "")?;
        let ids = self.bring_all_in(&owner, found);
        self.edit(&owner, |s| {
            if s.channels.contains_key(ch) {
                return Err(HubError::refused(format!("there is a channel {ch} already")));
            }
            let members = match &me {
                Seat::Agent(id) => vec![id.clone()],
                _ => Vec::new(),
            };
            s.channels.insert(ch.into(), Channel { goal: goal.into(), members, ..Default::default() });
            Ok(())
        })?;
        let what = if goal.is_empty() { String::new() } else { format!(": {}", collapse_excerpt(goal, 160)) };
        self.announce(&owner, &c.id, &format!("{} opened channel {ch}{what}", short_name(&c.id)));
        let mut out = format!("Channel {ch} is open.");
        if c.tier == "main" {
            out.push_str(&format!(" huddle spawn <profile> -n NAME --in {ch} starts an agent in it."));
        }
        if !ids.is_empty() {
            out.push_str(&format!(" {}", self.invite(&owner, ch, &c.id, ids)));
        }
        Ok(out)
    }

    /// The agents called `names`. A main agent may name its plain subagents, too,
    /// which come with their record.
    fn find_all(
        &self,
        caller: &AgentRecord,
        owner: &str,
        names: &[String],
    ) -> Result<Vec<(String, Option<AgentRecord>)>, HubError> {
        let mut found: Vec<(String, Option<AgentRecord>)> = Vec::new();
        for n in names {
            let known = self.see(owner, |s| s.find(n)).unwrap_or_else(|| Err(gone()));
            let one = match known {
                Ok(id) => (id, None),
                Err(e) if caller.tier != "main" => return Err(e),
                Err(_) => {
                    let sub = self.resolve_sub_of_caller(caller, n)?;
                    (sub.id.clone(), Some(sub))
                }
            };
            if one.0 != caller.id && !found.iter().any(|f| f.0 == one.0) {
                found.push(one);
            }
        }
        Ok(found)
    }

    /// Plain subagents among `found` are with the others from now on.
    fn bring_all_in(
        self: &Arc<Self>,
        owner: &str,
        found: Vec<(String, Option<AgentRecord>)>,
    ) -> Vec<String> {
        for sub in found.iter().filter_map(|f| f.1.as_ref()) {
            self.bring_in(owner, sub);
        }
        found.into_iter().map(|f| f.0).collect()
    }

    fn channel_invite(
        self: &Arc<Self>,
        caller: Option<AgentRecord>,
        owner: &str,
        me: Seat,
        a: &SwarmArgs,
    ) -> Result<String, HubError> {
        let ch = a.channel.as_str();
        let c = caller.ok_or_else(|| HubError::refused("an agent invites others; ask one of yours to"))?;
        self.edit(owner, |s| {
            let c = s.channel(ch)?;
            if let Seat::Agent(id) = &me {
                need_member(c, ch, id)?;
            }
            need_open(c, ch)
        })?;
        let found = self.find_all(&c, owner, &a.names)?;
        let mut ids = self.bring_all_in(owner, found);
        let here = self.see(owner, |s| s.channels[ch].members.clone()).unwrap_or_default();
        ids.retain(|i| !here.contains(i));
        if ids.is_empty() {
            return Ok(format!("They are in {ch} already."));
        }
        Ok(self.invite(owner, ch, &c.id, ids))
    }

    fn invite(self: &Arc<Self>, owner: &str, ch: &str, by: &str, ids: Vec<String>) -> String {
        let msg = format!(
            "[huddle] {} invites you to channel {ch}. huddle channel join {ch} takes you in.\n\n{}",
            self.called(owner, by),
            self.view(owner, ch, RECENT).unwrap_or_default()
        );
        let sender = self.asks(owner, ch, by);
        let invitation = |m: &String| {
            let mut item = self.queue_for(m, &msg);
            item.sender = sender.clone();
            item.channel = ch.to_string();
            // Its work is not done while an invitation is unanswered.
            item.channels = vec![ch.to_string()];
            item
        };
        self.deliver_all(ids.iter().map(invitation).collect());
        format!("Invited {}.", names(&ids))
    }

    /// The sender of what `by` says to the members of channel `ch`. What the main
    /// agent says there asks for an answer when it waits for that channel: the
    /// report has them all. In others each would wake it on its own.
    fn asks(&self, owner: &str, ch: &str, by: &str) -> String {
        let work = self.see(owner, |s| s.channels.get(ch).is_some_and(Channel::is_work));
        if by == owner && work == Some(true) { owner.to_string() } else { String::new() }
    }

    /// "gc (Codex)", or "boss, the main agent".
    fn called(&self, owner: &str, id: &str) -> String {
        if id == owner {
            format!("{owner}, the main agent,")
        } else {
            self.who(id)
        }
    }

    /// Something said in a channel reaches every member who has not muted it. The
    /// main agent may speak in one without being in it.
    fn say(self: &Arc<Self>, owner: &str, me: Seat, ch: &str, text: &str) -> Result<String, HubError> {
        let by = match me {
            Seat::Agent(id) => id,
            Seat::Main => owner.to_string(),
            Seat::User => return Err(HubError::refused("agents speak in channels; tell your main agent instead")),
        };
        let (members, muted) = self.edit(owner, |s| {
            let c = s.channel(ch)?;
            if by != owner {
                need_member(c, ch, &by)?;
            }
            need_open(c, ch)?;
            Ok((c.members.clone(), c.muted.clone()))
        })?;
        self.log_line(owner, ch, &by, text);
        let msg = format!(
            "[huddle] {} in channel {ch} ({}{}).\n\n{text}",
            self.called(owner, &by),
            count(members.len(), "member"),
            if muted.is_empty() { String::new() } else { format!(", {} muted", muted.len()) },
        );
        let (mut now, mut later, mut deaf) = (Vec::new(), Vec::new(), Vec::new());
        for m in members.into_iter().filter(|m| *m != by) {
            if muted.contains(&m) {
                deaf.push(m);
            } else if self.is_idle(&m) {
                now.push(m);
            } else {
                later.push(m);
            }
        }
        let sender = self.asks(owner, ch, &by);
        let said = |m: &String| {
            let mut item = self.queue_for(m, &msg);
            item.sender = sender.clone();
            item.channel = ch.to_string();
            item.channels = vec![ch.to_string()];
            item
        };
        self.deliver_all(now.iter().chain(&later).map(said).collect());
        let mut out = format!("Said in {ch}.");
        for (label, ids) in [
            ("It wakes", &now),
            ("Working now, gets it afterwards:", &later),
            ("Muted, does not get it:", &deaf),
        ] {
            if !ids.is_empty() {
                out.push_str(&format!(" {label} {}.", names(ids)));
            }
        }
        if now.is_empty() && later.is_empty() && deaf.is_empty() {
            out.push_str(if by == owner { " Nobody is in it." } else { " Nobody else is in it." });
        } else if by == owner && sender.is_empty() {
            out.push_str(&format!(
                " {ch} has no goal, so their final messages do not come to you; huddle channel {ch} shows what they say there."
            ));
        }
        Ok(out)
    }

    fn told(&self, target: &str) -> TellResult {
        let state = self.agent_named(target).map(|a| a.state);
        let how = match state.as_deref() {
            None if self.has_swarm(target) => "It is not running: it gets this when it is back",
            _ if self.is_idle(target) => "It is idle: this starts its turn",
            Some("blocked") => "It is at a dialog: it gets this when its turn ends",
            _ => "It is working: it gets this when its turn ends",
        };
        TellResult {
            to: short_name(target).to_string(),
            replaced: false,
            how: Some(how.into()),
        }
    }

    /// A private message from one agent to another, or from one of the main agent's
    /// own agents to it.
    pub(crate) fn tell_in_swarm(
        self: &Arc<Self>,
        me: &AgentRecord,
        args: &TellArgs,
    ) -> Result<TellResult, HubError> {
        none_to_replace(args)?;
        let (to, text) = (args.to.as_str(), &args.text);
        let owner = main_of(&me.id).to_string();
        let to_main = to == MAIN || to == owner;
        let parent = self.parent_now(&me.id, &me.parent);
        if to_main && parent != owner {
            return Err(HubError::refused(format!(
                "only the agents {owner} started itself can message it; you were started by {}",
                short_name(&parent)
            )));
        }
        if !to_main && self.swarm_of(&me.id).is_none() {
            return Err(HubError::refused(
                "you work alone, so there is nobody you can message; your final message goes to the agent that started you",
            ));
        }
        let target = if to_main {
            owner
        } else {
            self.see(&owner, |s| s.find(to)).unwrap_or_else(|| Err(gone()))?
        };
        if target == me.id {
            return Err(HubError::refused("that is you"));
        }
        let own = if to_main { ", your subagent" } else { "" };
        let msg = format!("[huddle] private message from {}{own}.\n\n{text}", self.who(&me.id));
        let mut item = self.queue_for(&target, &msg);
        if !to_main {
            item.channels = self.common_work(&me.id, &target);
        }
        let out = self.told(&target);
        self.deliver_all(vec![item]);
        Ok(out)
    }

    /// A message from a main agent to one of its subagents. It starts a turn when
    /// the subagent is idle, and waits for that otherwise. The turn is the main
    /// agent's to hear of.
    pub(crate) fn tell_sub(
        self: &Arc<Self>,
        main: &AgentRecord,
        sub: &AgentRecord,
        args: &TellArgs,
    ) -> Result<TellResult, HubError> {
        none_to_replace(args)?;
        let text = &args.text;
        let back = if self.swarm_of(&sub.id).is_some() {
            ""
        } else {
            " Your final message goes back to it."
        };
        let msg = format!("[huddle] message from {}, your main agent.{back}\n\n{text}", main.id);
        let mut item = self.queue_for(&sub.id, &msg);
        item.sender = main.id.clone();
        item.channels = self.common_work(&main.id, &sub.id);
        let out = self.told(&sub.id);
        self.deliver_all(vec![item]);
        Ok(out)
    }

    /// Shows a channel's goal, or sets it (`n` is 1), which only the main agent and
    /// the user do.
    fn channel_goal(self: &Arc<Self>, owner: &str, me: Seat, a: &SwarmArgs) -> Result<String, HubError> {
        let ch = a.channel.as_str();
        let goal = a.text.trim();
        if a.n == 0 {
            let goal = self.edit(owner, |s| Ok(s.channel(ch)?.goal.clone()))?;
            return Ok(if goal.is_empty() { format!("Channel {ch} has no goal.") } else { goal });
        }
        if ch == GENERAL {
            return Err(HubError::refused(format!(
                "{GENERAL} is for everyone and has no goal; huddle channel new NAME --goal TEXT opens one that has"
            )));
        }
        if let Seat::Agent(_) = me {
            return Err(HubError::refused("only the main agent sets a channel's goal"));
        }
        let members = self.edit(owner, |s| {
            let c = s.channel(ch)?;
            need_open(c, ch)?;
            c.goal = goal.into();
            let members = c.members.clone();
            if goal.is_empty() {
                s.let_go(owner, ch);
            }
            Ok(members)
        })?;
        let by = if matches!(me, Seat::User) { "the user" } else { owner };
        let line = if goal.is_empty() {
            format!("{by} took the goal away")
        } else {
            format!("{by} set the goal: {goal}")
        };
        self.log_line(owner, ch, "", &line);
        if goal.is_empty() {
            // Nothing to do about it, so it wakes nobody.
            self.announce(owner, owner, &format!("{by} took the goal of channel {ch} away; it is its agents' own now"));
            return Ok(format!("{ch} has no goal any more, so you get no reports of it."));
        }
        // Whoever muted the channel gets it as well.
        let msg = format!("[huddle] in channel {ch}, {line}");
        let change = |m: &String| {
            let mut item = self.queue_for(m, &msg);
            item.sender = owner.to_string();
            item.channel = ch.to_string();
            item.despite_mute = true;
            item.channels = vec![ch.to_string()];
            item
        };
        self.deliver_all(members.iter().map(change).collect());
        Ok(format!("Done. {} told.", count(members.len(), "agent")))
    }

    /// Without a text or a number shows the pins; with a text pins it; with a
    /// number as well replaces that pin, and with only a number removes it. Only a
    /// pin's author and the main agent do that.
    fn channel_pin(&self, owner: &str, me: Seat, a: &SwarmArgs) -> Result<String, HubError> {
        let ch = &a.channel;
        let text = a.text.trim();
        self.edit(owner, |s| {
            let c = s.channel(ch)?;
            if text.is_empty() && a.n == 0 {
                return Ok(if c.pins.is_empty() {
                    format!("Nothing is pinned in {ch}.")
                } else {
                    pins_text(c).trim_end().to_string()
                });
            }
            let by = match &me {
                Seat::Agent(id) => {
                    need_member(c, ch, id)?;
                    id.clone()
                }
                _ => owner.to_string(),
            };
            need_open(c, ch)?;
            if a.n == 0 {
                c.next_pin += 1;
                c.pins.push(Pin { n: c.next_pin, by, text: text.into() });
                return Ok(format!("Pinned in {ch} as {}.", c.next_pin));
            }
            let Some(i) = c.pins.iter().position(|p| p.n == a.n) else {
                return Err(HubError::refused(format!("no pin {} in {ch}", a.n)));
            };
            if by != owner && c.pins[i].by != by {
                return Err(HubError::refused(format!(
                    "only {} and the main agent change pin {}",
                    short_name(&c.pins[i].by),
                    a.n
                )));
            }
            if text.is_empty() {
                c.pins.remove(i);
                return Ok(format!("Removed pin {} from {ch}.", a.n));
            }
            c.pins[i].text = text.into();
            Ok(format!("Changed pin {} in {ch}.", a.n))
        })
    }

    /// What a member does about its own place in a channel, and archiving. A
    /// channel with a goal keeps its members, and only the main agent archives it.
    fn channel_member_op(self: &Arc<Self>, owner: &str, me: Seat, a: &SwarmArgs) -> Result<String, HubError> {
        let ch = a.channel.as_str();
        let action = a.action.as_str();
        if ch == GENERAL && matches!(action, "leave" | "archive") {
            return Err(HubError::refused(format!(
                "everyone stays in {GENERAL}; huddle channel mute {GENERAL} stops its messages"
            )));
        }
        if let "archive" | "unarchive" = action {
            return self.channel_archive(owner, me, ch, action == "archive");
        }
        let Seat::Agent(me) = me else {
            return Err(HubError::refused("the agents in a channel do this for themselves; you are in none"));
        };
        let name = short_name(&me).to_string();
        match action {
            "join" => {
                let new = self.edit(owner, |s| {
                    let c = s.channel(ch)?;
                    need_open(c, ch)?;
                    let new = !c.members.contains(&me);
                    if new {
                        c.members.push(me.clone());
                    }
                    Ok(new)
                })?;
                // What it does from here on in this turn may be for that channel.
                self.turn_counts_also(&me, &[ch.to_string()], &[]);
                if new {
                    self.announce(owner, &me, &format!("{name} joined channel {ch}"));
                }
                Ok(format!("You are in it.\n\n{}", self.arrival(owner, ch)))
            }
            "leave" => {
                self.edit(owner, |s| {
                    let c = s.channel(ch)?;
                    need_member(c, ch, &me)?;
                    if c.is_work() {
                        return Err(HubError::refused(format!(
                            "{ch} has a goal, so its agents stay until the main agent archives it; huddle channel mute {ch} stops its messages"
                        )));
                    }
                    c.members.retain(|m| *m != me);
                    c.muted.retain(|m| *m != me);
                    Ok(())
                })?;
                self.drop_waiting(&me, |i| i.channel == ch);
                self.announce(owner, &me, &format!("{name} left channel {ch}"));
                Ok(format!("You left {ch}."))
            }
            "mute" => {
                self.edit(owner, |s| {
                    let c = s.channel(ch)?;
                    need_member(c, ch, &me)?;
                    if !c.muted.contains(&me) {
                        c.muted.push(me.clone());
                    }
                    Ok(())
                })?;
                self.drop_waiting(&me, |i| i.channel == ch && !i.despite_mute);
                Ok(format!("{ch} is muted for you; huddle channel {ch} shows what is said there."))
            }
            "unmute" => {
                self.edit(owner, |s| {
                    let c = s.channel(ch)?;
                    need_member(c, ch, &me)?;
                    c.muted.retain(|m| *m != me);
                    Ok(())
                })?;
                Ok(format!("You get the messages in {ch} again."))
            }
            other => Err(HubError::refused(format!("unknown command {other:?}"))),
        }
    }

    fn channel_archive(self: &Arc<Self>, owner: &str, me: Seat, ch: &str, archive: bool) -> Result<String, HubError> {
        // What the main agent has not heard of it yet stays recorded, and is told
        // by `report_quiet_channels`.
        let (all, work) = self.edit(owner, |s| {
            let c = s.channel(ch)?;
            if let Seat::Agent(id) = &me {
                if !c.goal.is_empty() {
                    return Err(HubError::refused(format!(
                        "{ch} has a goal, so only the main agent archives it or opens it again"
                    )));
                }
                need_member(c, ch, id)?;
            }
            let work = c.is_work();
            c.archived = archive;
            if archive && work {
                s.let_go(owner, ch);
            }
            Ok((s.members.clone(), work))
        })?;
        let mut out = format!("{ch} is {}.", if archive { "archived" } else { "open again" });
        if archive {
            for m in &all {
                self.drop_waiting(&m.id, |i| i.channel == ch);
            }
            let at_work = |m: &&Member| m.channels.iter().any(|c| c == ch) && self.has_active_turn(&m.id);
            let (yours, others): (Vec<&Member>, Vec<&Member>) = all
                .iter()
                .filter(at_work)
                .partition(|m| m.parent == owner || m.asked.iter().any(|a| a == owner));
            let ids = |of: Vec<&Member>| names(&of.iter().map(|m| m.id.clone()).collect::<Vec<_>>());
            if work && !yours.is_empty() {
                out.push_str(&format!(
                    " Still working for it: {}; what they answer comes when their turn ends.",
                    ids(yours)
                ));
            }
            if work && !others.is_empty() {
                out.push_str(&format!(" Still working for whoever started them: {}.", ids(others)));
            }
        }
        let (actor, by) = match &me {
            Seat::Agent(id) => (id.as_str(), short_name(id)),
            Seat::Main => (owner, owner),
            Seat::User => ("", "the user"),
        };
        let verb = if archive { "archived" } else { "reopened" };
        self.announce(owner, actor, &format!("{by} {verb} channel {ch}"));
        if archive {
            out.push_str(" Its agents are still there, with all they know.");
        }
        Ok(out)
    }

    // --- Quiet ---

    pub(crate) fn agent_named(&self, id: &str) -> Option<AgentRecord> {
        let terms = self.terms.read().unwrap();
        let mut found = terms.values().filter_map(crate::hub::to_agent_record);
        found.find(|a| a.id == id)
    }

    fn is_idle(&self, id: &str) -> bool {
        !self.has_active_turn(id)
            && self
                .agent_named(id)
                .is_some_and(|a| matches!(a.state.as_str(), "idle" | "done" | "error"))
    }

    fn look(&self, owner: &str) -> Vec<Look> {
        let members = self.see(owner, |s| s.members.clone()).unwrap_or_default();
        members
            .into_iter()
            .map(|m| {
                let state = self.agent_named(&m.id).map(|a| a.state).unwrap_or_default();
                let blocked = state == "blocked";
                Look {
                    works: !blocked && (!m.ready || state == "working" || self.has_active_turn(&m.id)),
                    blocked,
                    waiting: self.waiting_channels(&m.id),
                    turn: m.channels,
                    id: m.id,
                }
            })
            .collect()
    }

    /// The turn `tr` of `id` ended, and those in `waited` have seen how. Returns
    /// whether the main agent hears of it later, with a channel, and who is told
    /// now. All of it is decided at once: a channel may be archived meanwhile.
    ///
    /// Whoever asked for the turn hears of it. The main agent also hears of the
    /// turns that agents it started itself did for a channel with a goal, once that
    /// is quiet. A turn that failed is always told at once, and one that only other
    /// agents' messages started is told to nobody. `starter` asked for the turn of
    /// an agent that works alone.
    pub(crate) fn turn_over(
        &self,
        id: &str,
        starter: &str,
        tr: &TurnRecord,
        failed: bool,
        waited: &[String],
    ) -> (bool, Vec<String>) {
        let owner = main_of(id);
        let due = Due { id: id.into(), n: tr.n, how: tr.how_it_ended(), ..Default::default() };
        let seen = |who: &String| waited.contains(who);
        self.with_swarm(owner, |s| {
            let m = s.member(id)?.clone();
            let mut now: Vec<String> = m.asked.iter().filter(|a| !seen(a)).cloned().collect();
            let main = owner.to_string();
            if seen(&main) {
                // Nor an older one that this one took the place of.
                for ch in &m.channels {
                    if let Some(c) = s.channels.get_mut(ch) {
                        c.unreported.retain(|d| d.id != id);
                    }
                }
            } else if !failed && (m.parent == main || now.contains(&main)) {
                let work = s.open_work(&m.channels);
                if !work.is_empty() {
                    for ch in &work {
                        s.channels.get_mut(ch).unwrap().hold(&due);
                    }
                    now.retain(|a| *a != main);
                    return Some((true, now));
                }
            }
            if failed && m.asked.is_empty() && !seen(&m.parent) {
                now.push(m.parent.clone());
            }
            Some((false, now))
        })
        .flatten()
        .unwrap_or_else(|| {
            let who = if starter.is_empty() { owner } else { starter }.to_string();
            (false, if seen(&who) { Vec::new() } else { vec![who] })
        })
    }

    /// `who` has seen how turn `n` of `id` ended, or wants to hear no more of `id`:
    /// if that is its main agent, no channel reports it.
    pub(crate) fn seen_by(&self, id: &str, n: Option<i64>, who: &str) {
        if who != main_of(id) {
            return;
        }
        self.with_swarm(who, |s| {
            for c in s.channels.values_mut() {
                c.unreported.retain(|d| d.id != id || n.is_some_and(|n| d.n != n));
            }
        });
    }

    /// What `caller` is told when it gave `sub` work that runs in the background.
    pub(crate) fn background_note(&self, caller: &AgentRecord, sub: &str) -> String {
        let open = self
            .see(main_of(sub), |s| s.member(sub).map(|m| s.open_work(&m.channels)))
            .flatten()
            .unwrap_or_default();
        let when = if caller.tier == "main" && !open.is_empty() {
            format!(
                "Once your turn has ended and channel {} is quiet, its answer comes to you",
                open.join(" and ")
            )
        } else {
            "Its answer comes to you once your turn has ended".into()
        };
        format!(
            "It runs in the background. {when}. To wait for it alone: huddle wait {}",
            short_name(sub)
        )
    }

    pub(crate) fn swarm_loop(self: Arc<Self>) {
        let mut looked = Instant::now();
        // Agents seen with only a shell in their pane the last time.
        let mut shells: Vec<String> = Vec::new();
        while crate::backend::sleep_interruptible(&self.stop, 1000) {
            let owners: Vec<String> = self.swarms.lock().unwrap().keys().cloned().collect();
            if looked.elapsed() > CLI_ENDED_EVERY {
                looked = Instant::now();
                shells = self.close_shells(&shells);
            }
            for o in owners {
                self.drop_ended(&o);
                self.report_quiet_channels(&o);
            }
        }
    }

    /// Closes the panes in which only a shell is left, as it was in `before`.
    /// Returns those seen for the first time.
    fn close_shells(&self, before: &[String]) -> Vec<String> {
        let addrs: Vec<(String, String)> = {
            let swarms = self.swarms.lock().unwrap();
            let all = swarms.values().flat_map(|s| s.members.iter());
            all.filter(|m| m.ready).map(|m| (m.id.clone(), m.addr.clone())).collect()
        };
        let mut seen = Vec::new();
        for (id, addr) in addrs {
            if self.has_active_turn(&id) || !self.backend.cli_ended(&addr) {
                continue;
            }
            if before.contains(&addr) && self.kill_and_remove(&addr).is_ok() {
                self.terms.write().unwrap().remove(&addr);
            } else {
                seen.push(addr);
            }
        }
        seen
    }

    /// Whether the agent at `addr` is gone for good. A herdr session that does not
    /// answer may only be busy, and there may be hours of work in it.
    fn is_gone(&self, owner: &str, addr: &str) -> bool {
        let down = match self.backend.get(addr) {
            Ok(r) if !r.state.is_empty() && r.state != "live" => return true,
            Ok(_) => false,
            Err(e) if e.is_not_found() || e.is_finished() => return true,
            Err(BackendError::ServerNotRunning(_)) => {
                let session = crate::backend::parse_herdr_addr(addr).map(|(s, _)| s);
                let list = self.backend.herdr_session_list();
                !list.iter().any(|s| s.running && Some(s.name.as_str()) == session)
            }
            Err(_) => false,
        };
        let mut swarms = self.swarms.lock().unwrap();
        let Some(s) = swarms.get_mut(owner) else {
            return false;
        };
        if !down {
            s.down_since = None;
            return false;
        }
        s.down_since.get_or_insert_with(Instant::now).elapsed() > SESSION_DOWN
    }

    /// Takes out agents whose CLI ended. When none is left in the herdr session, it
    /// ends too; the channels stay for the next ones.
    fn drop_ended(self: &Arc<Self>, owner: &str) {
        let members = self.see(owner, |s| s.members.clone()).unwrap_or_default();
        let missing: Vec<&Member> = {
            let terms = self.terms.read().unwrap();
            members.iter().filter(|m| m.ready && !terms.contains_key(&m.addr)).collect()
        };
        if missing.is_empty() {
            if let Some(s) = self.swarms.lock().unwrap().get_mut(owner) {
                s.down_since = None;
            }
        }
        for m in missing {
            // The end of its turn comes first.
            if self.has_active_turn(&m.id) || !self.is_gone(owner, &m.addr) {
                continue;
            }
            // The end of its last turn may have told this already.
            let told = self.load_turn(&m.id).is_some_and(|t| t.status == "exited");
            let text = format!("[huddle] subagent {} ended: its CLI exited.", short_name(&m.id));
            if let Some((parent, addr)) = self.hears_of(&m.id, &m.parent).filter(|_| !told) {
                if self.enqueue_sub_notice(&parent, &addr, &m.id, NEWS, &text).is_err() {
                    (self.log)(&format!("queue the end of {} failed", m.id));
                }
            }
            self.leave_swarm(&m.id, "ended");
        }
        let unused = {
            let mut swarms = self.swarms.lock().unwrap();
            let Some(s) = swarms.get_mut(owner) else { return };
            let inside = format!("{KIND_HERDR}:{}:", s.session);
            let used = s.members.iter().any(|m| !m.ready || m.addr.starts_with(&inside));
            if used || s.session.is_empty() {
                None
            } else {
                let session = std::mem::take(&mut s.session);
                self.save_swarm(owner, s);
                Some(session)
            }
        };
        if let Some(session) = unused {
            if let Err(e) = self.backend.delete_herdr_session(&session) {
                (self.log)(&format!("end the unused herdr session {session} failed: {e}"));
            }
        }
    }

    /// Agents may go on by themselves after a turn, as Claude Code does when a
    /// background command ends. When one has said something new, the main agent
    /// hears of that as well; until then it counts as working.
    fn heed_restless(&self, owner: &str, looks: &mut [Look]) {
        for l in looks {
            if self.has_active_turn(&l.id) {
                self.see_restless(owner, &l.id, None);
                continue;
            }
            if l.works {
                // Right after a turn, "working" may only be herdr's status coming late.
                let ended = self.load_turn(&l.id).and_then(|t| t.ended);
                if ended.is_some_and(|e| now_unix_f64() - e > QUIET.as_secs_f64()) {
                    self.see_restless(owner, &l.id, Some(Instant::now()));
                }
                continue;
            }
            let Some(last) = self.see(owner, |s| s.restless.get(&l.id).copied()).flatten() else {
                continue;
            };
            if l.blocked {
                continue;
            }
            let Some(tr) = self.load_turn(&l.id) else { continue };
            let said = |t: &TurnRecord| t.result.as_deref().and_then(|p| fs::read_to_string(p).ok());
            let before = said(&tr);
            if self.final_message(&l.id, tr.n) != before.filter(|t| !t.is_empty()) {
                let tr = self.load_turn(&l.id).unwrap_or(tr);
                let due = Due { id: l.id.clone(), n: tr.n, how: tr.how_it_ended(), ..Default::default() };
                self.with_swarm(owner, |s| {
                    let Some(m) = s.member(&l.id).cloned() else { return };
                    if m.parent == owner || m.asked.iter().any(|a| a == owner) {
                        for ch in s.open_work(&m.channels) {
                            s.channels.get_mut(&ch).unwrap().hold(&due);
                        }
                    }
                });
                self.see_restless(owner, &l.id, None);
            } else if last.elapsed() > LAST_WORD {
                self.see_restless(owner, &l.id, None);
            } else {
                l.works = true;
            }
        }
    }

    fn see_restless(&self, owner: &str, id: &str, at: Option<Instant>) {
        if let Some(s) = self.swarms.lock().unwrap().get_mut(owner) {
            match at {
                Some(at) => s.restless.insert(id.to_string(), at),
                None => s.restless.remove(id),
            };
        }
    }

    /// Tells the main agent of every channel with a goal that is quiet, and what it
    /// has not heard yet of one it no longer waits for. All of it is one message,
    /// so it starts one turn. What was told is forgotten only once that message is
    /// saved.
    fn report_quiet_channels(self: &Arc<Self>, owner: &str) {
        let mut looks = self.look(owner);
        self.heed_restless(owner, &mut looks);
        let Some(owner_addr) = self.agent_named(owner).map(|a| a.terminal) else {
            return;
        };
        let due: Vec<(String, Channel, Vec<String>)> = {
            let mut swarms = self.swarms.lock().unwrap();
            let Some(s) = swarms.get_mut(owner) else { return };
            let ready = s.channels.iter_mut().filter_map(|(ch, c)| {
                let for_it = |l: &&Look| l.turn.contains(ch) || l.waiting.contains(ch);
                let blocked: Vec<String> =
                    looks.iter().filter(|l| l.blocked).filter(for_it).map(|l| l.id.clone()).collect();
                if !c.is_work() {
                    // A turn told with another channel needs no more words here.
                    c.unreported.retain(|d| d.with.is_empty());
                    return (!c.unreported.is_empty()).then(|| (ch.clone(), c.clone(), Vec::new()));
                }
                let busy = looks
                    .iter()
                    .any(|l| !l.blocked && ((l.works && l.turn.contains(ch)) || l.waiting.contains(ch)));
                let news = !c.unreported.is_empty() || blocked.iter().any(|b| !c.blocked_told.contains(b));
                // A dialog that was answered counts as new when another one comes.
                c.blocked_told.retain(|b| blocked.contains(b));
                if busy || !news {
                    c.quiet_since = None;
                    return None;
                }
                if c.quiet_since.get_or_insert_with(Instant::now).elapsed() < QUIET {
                    return None;
                }
                c.quiet_since = None;
                Some((ch.clone(), c.clone(), blocked))
            });
            ready.collect()
        };
        if due.is_empty() {
            return;
        }

        let mut told: Vec<(Due, &str)> = Vec::new();
        let mut parts = Vec::new();
        for (ch, c, blocked) in &due {
            let mut part = if c.is_work() {
                format!(
                    "[huddle] channel {ch} is quiet: nobody works for it and no message waits. Its goal: {}",
                    collapse_excerpt(&c.goal, 160)
                )
            } else {
                let what = if c.archived { "is archived" } else { "has no goal any more" };
                format!("[huddle] channel {ch} {what}. What you had not heard of it:")
            };
            if !blocked.is_empty() {
                part.push_str(&format!(
                    "\nAt a dialog: {0}. huddle peek NAME shows it, huddle answer NAME <keys> answers it.",
                    names(blocked)
                ));
            }
            for d in &c.unreported {
                part.push_str(&format!("\n\n{}, turn {}: ", self.who(&d.id), d.n));
                let now = told.iter().find(|(t, _)| t.id == d.id && t.n == d.n).map(|(_, with)| *with);
                if let Some(with) = now.or(Some(d.with.as_str()).filter(|w| !w.is_empty())) {
                    part.push_str(&format!("told with channel {with}."));
                    continue;
                }
                part.push_str(&d.how);
                if let Some(t) = self.final_message(&d.id, d.n) {
                    part.push_str(&format!(" Its final message:\n\n{t}"));
                }
                told.push((d.clone(), ch));
            }
            (self.log)(&format!(
                "channel {owner}/{ch} is {}: reported={} blocked={}",
                if c.is_work() { "quiet" } else { "let go" },
                c.unreported.iter().map(|d| format!("{}:{}", short_name(&d.id), d.n)).collect::<Vec<_>>().join(", "),
                names(blocked)
            ));
            parts.push(part);
        }
        let of = due.iter().map(|(ch, ..)| ch.as_str()).collect::<Vec<_>>().join("+");
        let only_dialogs = due.iter().all(|(_, c, _)| c.unreported.is_empty());
        let kind = if only_dialogs { NEWS_DIALOG } else { NEWS };
        let msg = parts.join("\n\n");
        if let Err(e) = self.enqueue_sub_notice(owner, &owner_addr, &format!("channel:{of}"), kind, &msg) {
            (self.log)(&format!("queue the report of {owner} on {of} failed: {e}"));
            return;
        }
        self.with_swarm(owner, |s| {
            for (ch, was, blocked) in &due {
                if let Some(c) = s.channels.get_mut(ch) {
                    c.unreported.retain(|d| !was.unreported.contains(d));
                    c.blocked_told = blocked.clone();
                }
            }
            // The others that such a turn counted for are not quiet yet.
            for d in s.channels.values_mut().flat_map(|c| c.unreported.iter_mut()) {
                if let Some((_, with)) = told.iter().find(|(t, _)| t.id == d.id && t.n == d.n) {
                    d.with = with.to_string();
                }
            }
        });
    }
}

/// Who gives a command about a swarm.
enum Seat {
    /// An agent in it.
    Agent(String),
    Main,
    User,
}

/// Whether `m` is in channel `name`, or about to be.
fn in_channel(c: &Channel, name: &str, m: &Member) -> bool {
    c.members.contains(&m.id) || (!m.ready && m.into == name)
}

/// The folder of every swarm recorded in `dir`, and its herdr session, which is
/// empty while no agent needs one.
pub(crate) fn saved_sessions(dir: &Path) -> Vec<(PathBuf, String)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let raw = fs::read_to_string(e.path().join("swarm.json")).ok()?;
            Some((e.path(), Swarm::from_json(&raw)?.session))
        })
        .collect()
}

/// `base`, or `base-2`, `base-3` … when it is taken.
fn numbered(base: &str, taken: impl Fn(&str) -> bool) -> String {
    let mut name = base.to_string();
    let mut n = 2;
    while taken(&name) {
        name = format!("{base}-{n}");
        n += 1;
    }
    name
}

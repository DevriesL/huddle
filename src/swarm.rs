//! Swarms: agents that agents start, the channels they talk in, and when the
//! main agent hears of them. A swarm belongs to one main agent, which is in none
//! of its channels: the final messages of the agents it started itself reach it
//! once the whole swarm is quiet.

use crate::backend::{BackendError, KIND_HERDR};
use crate::config;
use crate::hub::{short_name, trim_cap, DeliveryItem, Hub, HubError, LABEL_PARENT};
use crate::ipc::*;
use crate::messages::display_name;
use crate::paths;
use crate::subagents::{is_valid_sub_name, CLI_ENDED_EVERY, SESSION_DOWN};
use crate::transcript;
use crate::util::{atomic_write_private, now_unix_f64};
use miniserde::json::{self, Array, Object, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The channel every agent of a swarm is in from the start.
const GENERAL: &str = "general";
/// How agents address the main agent of their swarm.
const MAIN: &str = "main";
/// How many lines of a channel a new member is shown.
const RECENT: usize = 10;
/// How long nothing may happen before a swarm counts as quiet. herdr's status
/// reaches huddle up to three seconds late.
const QUIET: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
struct Pin {
    n: i64,
    by: String,
    text: String,
}

#[derive(Clone, Default)]
struct Channel {
    archived: bool,
    members: Vec<String>,
    muted: Vec<String>,
    pins: Vec<Pin>,
    next_pin: i64,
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
}

#[derive(Default)]
pub(crate) struct Swarm {
    /// The main agent it belongs to.
    owner: String,
    /// The agent that formed it. It and the owner may change the goal.
    creator: String,
    session: String,
    goal: String,
    goal_by: String,
    members: Vec<Member>,
    channels: BTreeMap<String, Channel>,
    /// The owner's own agents whose latest final message it has not had yet.
    unreported: Vec<String>,
    /// Whether an agent was ever in it. It ends with its last one, but one just
    /// formed waits for its first.
    used: bool,

    // Not saved:
    quiet_since: Option<Instant>,
    /// Agents at a dialog that the last report named.
    blocked_told: Vec<String>,
    /// Since when its herdr session does not answer.
    down_since: Option<Instant>,
}

/// One line of a channel's log. `by` is empty for huddle's announcements.
struct Entry {
    by: String,
    text: String,
}

#[derive(PartialEq)]
enum MemberState {
    Busy,
    Blocked,
    Idle,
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
        put_str(&mut o, "owner", &self.owner);
        put_str(&mut o, "creator", &self.creator);
        put_str(&mut o, "session", &self.session);
        put_str(&mut o, "goal", &self.goal);
        put_str(&mut o, "goal_by", &self.goal_by);
        put_str_vec(&mut o, "unreported", &self.unreported);
        put_bool(&mut o, "used", self.used);
        let members = objects(&self.members, |m| {
            let mut o = Object::new();
            put_str(&mut o, "id", &m.id);
            put_str(&mut o, "parent", &m.parent);
            put_str(&mut o, "addr", &m.addr);
            put_bool(&mut o, "ready", m.ready);
            put_str(&mut o, "kind", &m.kind);
            put_str(&mut o, "about", &m.about);
            o
        });
        o.insert("members".into(), members);
        let channels: Vec<(&String, &Channel)> = self.channels.iter().collect();
        let channels = objects(&channels, |(name, c)| {
            let mut o = Object::new();
            put_str(&mut o, "name", name);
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
            (
                get_str(c, "name"),
                Channel {
                    archived: get_bool(c, "archived"),
                    members: get_str_vec(c, "members"),
                    muted: get_str_vec(c, "muted"),
                    next_pin: get_i64(c, "next_pin"),
                    pins,
                },
            )
        });
        Some(Self {
            owner: get_str(&o, "owner"),
            creator: get_str(&o, "creator"),
            session: get_str(&o, "session"),
            goal: get_str(&o, "goal"),
            goal_by: get_str(&o, "goal_by"),
            unreported: get_str_vec(&o, "unreported"),
            used: get_bool(&o, "used"),
            members: from_objects(&o, "members", |m| Member {
                id: get_str(m, "id"),
                parent: get_str(m, "parent"),
                addr: get_str(m, "addr"),
                ready: get_bool(m, "ready"),
                kind: get_str(m, "kind"),
                about: get_str(m, "about"),
            }),
            channels: channels.into_iter().collect(),
            ..Default::default()
        })
    }

    fn member(&self, id: &str) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    /// The id of the agent called `name` here, by its short or full name.
    fn find(&self, name: &str) -> Result<String, HubError> {
        self.members
            .iter()
            .find(|m| m.id == name || short_name(&m.id) == name)
            .map(|m| m.id.clone())
            .ok_or_else(|| {
                HubError::refused(format!(
                    "no agent {name:?} in this swarm; huddle peers lists them"
                ))
            })
    }

    fn channel(&mut self, name: &str) -> Result<&mut Channel, HubError> {
        self.channels.get_mut(name).ok_or_else(|| {
            HubError::refused(format!(
                "no channel {name:?} in this swarm; huddle channel ls lists them"
            ))
        })
    }

    fn enter(&mut self, m: Member) {
        let general = self.channels.entry(GENERAL.into()).or_default();
        if !general.members.contains(&m.id) {
            general.members.push(m.id.clone());
        }
        self.members.push(m);
        self.used = true;
    }
}

/// "idx, gc (muted), redis"
fn roll(c: &Channel) -> String {
    if c.members.is_empty() {
        return "nobody".into();
    }
    c.members
        .iter()
        .map(|id| {
            let muted = if c.muted.contains(id) { " (muted)" } else { "" };
            format!("{}{muted}", short_name(id))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn names(ids: &[String]) -> String {
    ids.iter().map(|i| short_name(i)).collect::<Vec<_>>().join(", ")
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

fn need_open(c: &Channel, name: &str) -> Result<(), HubError> {
    if !c.archived {
        return Ok(());
    }
    Err(HubError::refused(format!(
        "{name} is archived; huddle channel unarchive {name} opens it again"
    )))
}

fn channel_name(name: &str) -> Result<&str, HubError> {
    if is_valid_sub_name(name) {
        return Ok(name);
    }
    Err(HubError::refused(format!(
        "{name:?} cannot be a name: use a-z, 0-9 and -, starting with a letter, 24 at most"
    )))
}

impl Hub {
    // --- Records ---

    // A swarm is known by "<main agent>/<name>", as its agents are: two main agents
    // may both have a swarm "fix". What agents read shows the name alone.

    fn swarm_dir(&self, swarm: &str) -> PathBuf {
        self.swarms_dir.join(paths::agent_key(swarm))
    }

    fn swarm_file(&self, swarm: &str, file: &str) -> PathBuf {
        self.swarm_dir(swarm).join(file)
    }

    pub(crate) fn load_swarms(&self) {
        let Ok(entries) = fs::read_dir(&self.swarms_dir) else {
            return;
        };
        let mut swarms = self.swarms.lock().unwrap();
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().replace('~', "/");
            let Ok(raw) = fs::read_to_string(self.swarm_file(&name, "swarm.json")) else {
                continue;
            };
            if let Some(s) = Swarm::from_json(&raw) {
                swarms.insert(name, s);
            }
        }
    }

    /// Runs `f` on swarm `name` and saves what it changed.
    fn with_swarm<R>(&self, name: &str, f: impl FnOnce(&mut Swarm) -> R) -> Option<R> {
        let mut swarms = self.swarms.lock().unwrap();
        let s = swarms.get_mut(name)?;
        let r = f(s);
        self.save_swarm(name, s);
        Some(r)
    }

    fn save_swarm(&self, name: &str, s: &Swarm) {
        if self.swarms_dir.as_os_str().is_empty() {
            return;
        }
        let path = self.swarm_file(name, "swarm.json");
        let text = format!("{}\n", json::to_string(&s.to_value()));
        let saved = fs::create_dir_all(self.swarm_dir(name))
            .map_err(|e| e.to_string())
            .and_then(|_| atomic_write_private(&path, text.as_bytes()));
        if let Err(e) = saved {
            (self.log)(&format!("save swarm {name} failed: {e}"));
        }
    }

    /// The swarm agent `id` is in.
    pub(crate) fn swarm_of(&self, id: &str) -> Option<String> {
        let swarms = self.swarms.lock().unwrap();
        swarms
            .iter()
            .find(|(_, s)| s.member(id).is_some())
            .map(|(n, _)| n.clone())
    }

    /// The ids of every agent in a swarm, or in those of main agent `owner`.
    pub(crate) fn swarm_agents(&self, owner: Option<&str>) -> Vec<String> {
        let swarms = self.swarms.lock().unwrap();
        swarms
            .values()
            .filter(|s| owner.is_none_or(|o| s.owner == o))
            .flat_map(|s| s.members.iter().map(|m| m.id.clone()))
            .collect()
    }

    /// Who hears of agent `id` now: whoever took it over when its parent ended.
    pub(crate) fn parent_now(&self, id: &str, recorded: &str) -> String {
        let swarms = self.swarms.lock().unwrap();
        swarms
            .values()
            .find_map(|s| s.member(id))
            .map_or_else(|| recorded.to_string(), |m| m.parent.clone())
    }

    pub(crate) fn owns_swarm(&self, id: &str) -> bool {
        self.swarms.lock().unwrap().values().any(|s| s.owner == id)
    }

    /// The agents of the swarm that `id` is in.
    pub(crate) fn swarm_mates(&self, id: &str) -> Option<Vec<AgentRecord>> {
        let members = {
            let swarms = self.swarms.lock().unwrap();
            swarms.values().find(|s| s.member(id).is_some())?.members.clone()
        };
        let mates = members.iter().filter_map(|m| self.agent_named(&m.id));
        Some(
            mates
                .map(|mut a| {
                    if a.charter.is_empty() {
                        a.charter = a.description.clone();
                    }
                    a
                })
                .collect(),
        )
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

    fn log_line(&self, swarm: &str, channel: &str, by: &str, text: &str) {
        let mut o = Object::new();
        put_f64(&mut o, "at", now_unix_f64());
        put_str(&mut o, "by", by);
        put_str(&mut o, "text", text);
        let line = format!("{}\n", json::to_string(&Value::Object(o)));
        let path = self.swarm_file(swarm, &format!("{channel}.jsonl"));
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

    fn log_entries(&self, swarm: &str, channel: &str) -> Vec<Entry> {
        let path = self.swarm_file(swarm, &format!("{channel}.jsonl"));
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

    /// The last `n` lines of a channel, and how to see the rest.
    fn recent(&self, swarm: &str, channel: &str, n: usize) -> String {
        let all = self.log_entries(swarm, channel);
        let skipped = all.len().saturating_sub(n);
        let mut out = String::new();
        if skipped > 0 {
            out.push_str(&format!(
                "({skipped} earlier: huddle channel log {channel} -n {})\n",
                all.len()
            ));
        }
        for e in &all[skipped..] {
            if e.by.is_empty() {
                out.push_str(&format!("- {}\n", e.text));
            } else {
                out.push_str(&format!("- {}: {}\n", short_name(&e.by), e.text));
            }
        }
        out
    }

    // --- Who gets what ---

    fn queue_for(&self, id: &str, channel: &str, quiet: bool, text: &str) -> DeliveryItem {
        let addr = self.current_addr_for_target(id, "");
        let mut item = crate::hub::new_delivery(id, &addr, text, None, true);
        item.channel = channel.to_string();
        item.quiet = quiet;
        item
    }

    fn deliver_all(self: &Arc<Self>, items: Vec<DeliveryItem>) {
        if let Err(e) = self.enqueue_all(items) {
            (self.log)(&format!("queue swarm messages failed: {e}"));
        }
    }

    /// Puts a change of agents or channels into `general`. It wakes nobody: the
    /// members see it with the next message that does.
    fn announce(self: &Arc<Self>, swarm: &str, actor: &str, text: &str) {
        let to: Vec<String> = {
            let swarms = self.swarms.lock().unwrap();
            let Some(c) = swarms.get(swarm).and_then(|s| s.channels.get(GENERAL)) else {
                return;
            };
            c.members
                .iter()
                .filter(|m| *m != actor && !c.muted.contains(m))
                .cloned()
                .collect()
        };
        self.log_line(swarm, GENERAL, "", text);
        self.deliver_all(to.iter().map(|m| self.queue_for(m, GENERAL, true, text)).collect());
    }

    /// Who is in `swarm` with agent `id`, those still starting too, and where it
    /// says how they reach each other. The file is named by its path: by name a
    /// CLI may find an older copy of the skill.
    pub(crate) fn company(&self, swarm: &str, id: &str) -> String {
        let others: Vec<Member> = {
            let swarms = self.swarms.lock().unwrap();
            let all = swarms.get(swarm).map(|s| s.members.clone()).unwrap_or_default();
            all.into_iter().filter(|m| m.id != id).collect()
        };
        let mut out = String::new();
        if !others.is_empty() {
            out.push_str("With you in this swarm:\n");
        }
        for m in &others {
            let charter = self.agent_named(&m.id).map(|a| a.charter).unwrap_or_default();
            let about = if charter.is_empty() { &m.about } else { &charter };
            out.push_str(&format!("- {} ({})", short_name(&m.id), display_name(&m.kind)));
            if !about.is_empty() {
                out.push_str(&format!(": {about}"));
            }
            out.push('\n');
        }
        if let Some(dir) = paths::skill_dir() {
            out.push_str(&format!(
                "How you reach each other: section Swarms in {}",
                dir.join("SKILL.md").display()
            ));
        }
        out.trim_end().to_string()
    }

    /// What agent `id` is told when it comes into a swarm, before its task.
    fn welcome(&self, swarm: &str, id: &str) -> String {
        let (goal, by) = {
            let swarms = self.swarms.lock().unwrap();
            let s = swarms.get(swarm);
            s.map(|s| (s.goal.clone(), s.goal_by.clone())).unwrap_or_default()
        };
        let mut out = format!("[huddle] You are in swarm {}.", short_name(swarm));
        if !goal.is_empty() {
            out.push_str(&format!("\n\nIts goal, from {}:\n{goal}", short_name(&by)));
        }
        let company = self.company(swarm, id);
        if !company.is_empty() {
            out.push_str(&format!("\n\n{company}"));
        }
        let recent = self.recent(swarm, GENERAL, RECENT);
        if !recent.is_empty() {
            out.push_str(&format!("\n\nIn channel {GENERAL} so far:\n{}", recent.trim_end()));
        }
        out
    }

    /// What a turn started by messages begins with: where its final message goes.
    /// `asked`: the main agent's own message is among them.
    pub(crate) fn wake_note(&self, id: &str, asked: bool) -> String {
        let swarms = self.swarms.lock().unwrap();
        let Some((_, s)) = swarms.iter().find(|(_, s)| s.member(id).is_some()) else {
            return String::new();
        };
        if asked || s.member(id).is_some_and(|m| m.parent == s.owner) {
            format!(
                "[huddle] Once the whole swarm is quiet, {} gets the last final message you wrote: this turn's takes the place of the one before. huddle say and huddle tell reach the others; no answer is needed.\n\n",
                s.owner
            )
        } else {
            "[huddle] Nobody receives the final message of this turn. huddle say and huddle tell reach the others; no answer is needed.\n\n".into()
        }
    }

    // --- Forming, joining, leaving ---

    /// Forms swarm `name` of main agent `owner` and returns its key.
    fn form_swarm(
        &self,
        name: &str,
        owner: &str,
        creator: &str,
        goal: &str,
    ) -> Result<String, HubError> {
        channel_name(name)?;
        let key = format!("{owner}/{name}");
        if !self.backend.has_herdr() {
            return Err(HubError::refused(
                "a swarm runs in herdr, and herdr is not installed on this machine",
            ));
        }
        let max = config::load().map_err(HubError::Internal)?.limits.max_swarms;
        let mut taken: Vec<String> =
            self.backend.herdr_session_list().into_iter().map(|s| s.name).collect();
        let session = {
            let mut swarms = self.swarms.lock().unwrap();
            if swarms.contains_key(&key) {
                return Err(HubError::refused(format!("you have a swarm {name} already")));
            }
            if swarms.len() as i64 >= max {
                let live: Vec<&str> = swarms.keys().map(String::as_str).collect();
                return Err(HubError::refused(format!(
                    "{} are live, the most there can be: {}. One has to be destroyed first (huddle swarm destroy)",
                    count(live.len(), "swarm"),
                    live.join(", ")
                )));
            }
            // Short, since it is part of a socket's path, and those may have little
            // more than 100 characters. Another main agent may be forming one, too.
            taken.extend(swarms.values().map(|s| s.session.clone()));
            let session = numbered(&format!("huddle-{name}"), |s| taken.iter().any(|t| t == s));
            let s = Swarm {
                owner: owner.into(),
                creator: creator.into(),
                session: session.clone(),
                goal: goal.into(),
                goal_by: if goal.is_empty() { String::new() } else { creator.into() },
                channels: BTreeMap::from([(GENERAL.to_string(), Channel::default())]),
                ..Default::default()
            };
            // Holds the name while its session starts.
            swarms.insert(key.clone(), s);
            session
        };
        let started = self.backend.start_herdr_session(&session);
        // Saves it, unless it was destroyed in the meantime.
        let open = self.with_swarm(&key, |_| ()).is_some();
        if started.is_err() || !open {
            self.swarms.lock().unwrap().remove(&key);
            let _ = fs::remove_dir_all(self.swarm_dir(&key));
            let _ = self.backend.delete_herdr_session(&session);
            return Err(match started {
                Err(e) => HubError::Internal(e.to_string()),
                Ok(()) => HubError::refused(format!("swarm {name} was destroyed while it started")),
            });
        }
        (self.log)(&format!("formed swarm {key} creator={creator} session={session}"));
        Ok(key)
    }

    /// The swarm that the agent `caller` is about to start belongs to: the one a
    /// main agent names, or the caller's own, formed now if it has none.
    pub(crate) fn swarm_for_spawn(
        self: &Arc<Self>,
        caller: &AgentRecord,
        wanted: &str,
    ) -> Result<Option<String>, HubError> {
        if caller.tier == "main" {
            if wanted.is_empty() {
                return Ok(None);
            }
            return self.swarm_of_main(&caller.id, wanted).map(Some);
        }
        if let Some(own) = self.swarm_of(&caller.id) {
            if !wanted.is_empty() && wanted != short_name(&own) {
                return Err(HubError::refused(format!("you are in swarm {}, not {wanted}", short_name(&own))));
            }
            return Ok(Some(own));
        }
        let taken: Vec<String> = self.swarms.lock().unwrap().keys().cloned().collect();
        let name = numbered(&trim_cap(short_name(&caller.id), 21), |n| {
            taken.contains(&format!("{}/{n}", caller.parent))
        });
        let swarm = self.form_swarm(&name, &caller.parent, &caller.id, "")?;
        let me = Member {
            id: caller.id.clone(),
            parent: caller.parent.clone(),
            addr: caller.terminal.clone(),
            ready: true,
            kind: caller.kind.clone(),
            about: caller.description.clone(),
        };
        self.with_swarm(&swarm, |s| s.enter(me));
        Ok(Some(swarm))
    }

    /// Keeps a place in `swarm` for an agent that is about to start. Returns the
    /// herdr session it goes into.
    pub(crate) fn take_seat(
        &self,
        swarm: &str,
        id: &str,
        parent: &str,
        kind: &str,
        about: &str,
    ) -> Result<String, HubError> {
        let max = config::load().map_err(HubError::Internal)?.limits.max_swarm_agents;
        self.with_swarm(swarm, |s| {
                if s.member(id).is_some() {
                    return Err(HubError::refused(format!(
                        "there is an agent {} in swarm {} already",
                        short_name(id),
                        short_name(swarm)
                    )));
                }
                if s.members.len() as i64 >= max {
                    return Err(HubError::refused(format!(
                        "swarm {} has {} agents, the most it can have; one has to be destroyed first",
                        short_name(swarm),
                        s.members.len()
                    )));
                }
                s.members.push(Member {
                    id: id.into(),
                    parent: parent.into(),
                    kind: kind.into(),
                    about: about.into(),
                    ..Default::default()
                });
                Ok(s.session.clone())
            })
            .unwrap_or_else(|| Err(HubError::refused(format!("swarm {} has ended", short_name(swarm)))))
    }

    /// The CLI of agent `id` is ready for its task: it is in `general` from now on.
    /// Returns what it is told before that task.
    pub(crate) fn seat_taken(self: &Arc<Self>, id: &str, addr: &str) -> Option<String> {
        let swarm = self.swarm_of(id)?;
        let (parent, about) = self.with_swarm(&swarm, |s| {
            let i = s.members.iter().position(|m| m.id == id)?;
            let mut m = s.members.remove(i);
            m.addr = addr.into();
            m.ready = true;
            let known = (m.parent.clone(), m.about.clone());
            s.enter(m);
            Some(known)
        })??;
        // Whoever started it may have ended meanwhile.
        self.relabel(addr, &parent);
        let about = if about.is_empty() { about } else { format!(": {about}") };
        let text = format!("{} started {}{about}", short_name(&parent), self.who(id));
        self.announce(&swarm, id, &text);
        Some(self.welcome(&swarm, id))
    }

    /// Whether agent `id` has a place in a swarm but was not ready for its task.
    pub(crate) fn was_starting(&self, id: &str) -> bool {
        let swarms = self.swarms.lock().unwrap();
        swarms.values().any(|s| s.member(id).is_some_and(|m| !m.ready))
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

    /// Takes agent `id` out of its swarm. The agents it started pass to its own
    /// parent. Returns the swarm and those agents.
    pub(crate) fn leave_swarm(self: &Arc<Self>, id: &str, how: &str) -> Option<(String, Vec<String>)> {
        let swarm = self.swarm_of(id)?;
        let (ready, parent, orphans) = self.with_swarm(&swarm, |s| {
            let gone = s.members.iter().position(|m| m.id == id).map(|i| s.members.remove(i))?;
            for c in s.channels.values_mut() {
                c.members.retain(|m| m != id);
                c.muted.retain(|m| m != id);
            }
            let mut orphans = Vec::new();
            for m in s.members.iter_mut().filter(|m| m.parent == id) {
                m.parent = gone.parent.clone();
                orphans.push((m.id.clone(), m.addr.clone()));
            }
            Some((gone.ready, gone.parent, orphans))
        })??;
        self.drop_waiting(id, None);
        for (_, addr) in &orphans {
            self.relabel(addr, &parent);
        }
        if ready {
            self.announce(&swarm, id, &format!("{} {how}", short_name(id)));
        }
        Some((swarm, orphans.into_iter().map(|(id, _)| id).collect()))
    }

    // --- Commands ---

    pub fn swarm_op(self: &Arc<Self>, from: &FromInfo, a: SwarmArgs) -> Result<TextResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let text = match a.action.as_str() {
            "new" => self.swarm_new(caller, &a),
            "add" => self.swarm_add(caller, &a),
            "ls" => self.swarm_ls(caller, &a.swarm),
            "goal" => self.swarm_goal(caller, &a),
            "destroy" => self.swarm_destroy(caller, &a.swarm),
            "say" => self.say(caller, &a.channel, &a.text),
            _ => self.channel_op(caller, &a),
        }?;
        Ok(TextResult { text })
    }

    /// The swarm called `wanted` of main agent `owner`, or its only one.
    fn swarm_of_main(&self, owner: &str, wanted: &str) -> Result<String, HubError> {
        let swarms = self.swarms.lock().unwrap();
        let own: Vec<&String> =
            swarms.iter().filter(|(_, s)| s.owner == owner).map(|(n, _)| n).collect();
        if let Some(n) = own.iter().find(|n| short_name(n) == wanted || **n == wanted) {
            return Ok(n.to_string());
        }
        match own.as_slice() {
            [] => Err(HubError::refused("you have no swarm; huddle swarm new <name> forms one")),
            [one] if wanted.is_empty() => Ok(one.to_string()),
            _ => {
                let list = own.iter().map(|n| short_name(n)).collect::<Vec<_>>().join(", ");
                Err(HubError::refused(if wanted.is_empty() {
                    format!("you have several swarms, name one of them: {list}")
                } else {
                    format!("you have no swarm {wanted:?}; yours: {list}")
                }))
            }
        }
    }

    /// The swarm a command is about, and the caller's id when it is in it. A main
    /// agent and the user look in from outside.
    fn seat(
        &self,
        caller: &Option<AgentRecord>,
        wanted: &str,
    ) -> Result<(String, Option<String>), HubError> {
        match caller {
            Some(c) if c.tier == "main" => Ok((self.swarm_of_main(&c.id, wanted)?, None)),
            Some(c) => match self.swarm_of(&c.id) {
                Some(own) if wanted.is_empty() || wanted == short_name(&own) => {
                    Ok((own, Some(c.id.clone())))
                }
                Some(own) => Err(HubError::refused(format!(
                    "you are in swarm {}, not {wanted}",
                    short_name(&own)
                ))),
                None => Err(HubError::refused(
                    "you are in no swarm; one forms when you start an agent with huddle spawn",
                )),
            },
            None => {
                let swarms = self.swarms.lock().unwrap();
                let fits = |n: &&String| wanted.is_empty() || *n == wanted || short_name(n) == wanted;
                let found: Vec<&String> = swarms.keys().filter(fits).collect();
                match found.as_slice() {
                    [one] => Ok((one.to_string(), None)),
                    [] => Err(HubError::refused("no such swarm; huddle swarm ls lists them")),
                    several => {
                        let list = several.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
                        Err(HubError::refused(format!("name one of these swarms: {list}")))
                    }
                }
            }
        }
    }

    fn swarm_new(self: &Arc<Self>, caller: Option<AgentRecord>, a: &SwarmArgs) -> Result<String, HubError> {
        let c = caller
            .filter(|c| c.tier == "main")
            .ok_or_else(|| HubError::refused("only a main agent forms a swarm this way; a subagent's swarm forms when it starts an agent with huddle spawn"))?;
        self.require_introduction(&c, "not formed")?;
        self.form_swarm(&a.swarm, &c.id, &c.id, a.text.trim())?;
        Ok(format!(
            "Swarm {0} is ready. Start agents in it with huddle spawn <profile> -n NAME --in {0}.",
            a.swarm
        ))
    }

    fn swarm_add(self: &Arc<Self>, caller: Option<AgentRecord>, a: &SwarmArgs) -> Result<String, HubError> {
        let c = caller
            .filter(|c| c.tier == "main")
            .ok_or_else(|| HubError::refused("only a main agent adds its subagents to a swarm"))?;
        let swarm = self.swarm_of_main(&c.id, &a.swarm)?;
        let max = config::load().map_err(HubError::Internal)?.limits.max_swarm_agents;
        let mut added = Vec::new();
        for n in &a.names {
            let sub = self.resolve_sub_of_caller(&c, n)?;
            if let Some(s) = self.swarm_of(&sub.id) {
                return Err(HubError::refused(format!("{n} is in swarm {} already", short_name(&s))));
            }
            let welcome = self.welcome(&swarm, &sub.id);
            let me = Member {
                id: sub.id.clone(),
                parent: c.id.clone(),
                addr: sub.terminal.clone(),
                ready: true,
                kind: sub.kind.clone(),
                about: sub.description.clone(),
            };
            let full = self.with_swarm(&swarm, |s| {
                let full = s.members.len() as i64 >= max;
                if !full {
                    s.enter(me);
                }
                full
            });
            if full != Some(false) {
                return Err(HubError::refused(format!("swarm {} is full", short_name(&swarm))));
            }
            self.announce(&swarm, &sub.id, &format!("{} added {}", short_name(&c.id), self.who(&sub.id)));
            self.deliver_all(vec![self.queue_for(&sub.id, "", false, &welcome)]);
            added.push(sub.id);
        }
        Ok(format!("{} joined swarm {}.", names(&added), short_name(&swarm)))
    }

    fn swarm_goal(self: &Arc<Self>, caller: Option<AgentRecord>, a: &SwarmArgs) -> Result<String, HubError> {
        let (swarm, me) = self.seat(&caller, &a.swarm)?;
        let by = caller.map(|c| c.id).unwrap_or_else(|| "the user".into());
        let text = a.text.trim();
        let members = self
            .with_swarm(&swarm, |s| {
                if a.n == 0 {
                    return Ok(None);
                }
                if me.as_ref().is_some_and(|id| *id != s.creator) {
                    return Err(HubError::refused(format!(
                        "only {} and {} change this swarm's goal",
                        short_name(&s.creator),
                        s.owner
                    )));
                }
                s.goal = text.into();
                s.goal_by = by.clone();
                Ok(Some(s.members.iter().filter(|m| m.id != by && m.ready).map(|m| m.id.clone()).collect::<Vec<_>>()))
            })
            .unwrap_or(Ok(None))?;
        let Some(members) = members else {
            let swarms = self.swarms.lock().unwrap();
            let s = swarms.get(&swarm).ok_or_else(|| HubError::refused("the swarm has ended"))?;
            return Ok(if s.goal.is_empty() {
                format!("Swarm {} has no goal.", short_name(&swarm))
            } else {
                format!("Goal of swarm {}, from {}:\n{}", short_name(&swarm), short_name(&s.goal_by), s.goal)
            });
        };
        let text = if text.is_empty() { "(none any more)" } else { text };
        let line = format!("{} set the goal: {text}", short_name(&by));
        self.log_line(&swarm, GENERAL, "", &line);
        // Whoever muted `general` gets it as well.
        let msg = format!("[huddle] new goal of swarm {}, from {}.\n\n{text}", short_name(&swarm), short_name(&by));
        self.deliver_all(members.iter().map(|m| self.queue_for(m, "", false, &msg)).collect());
        Ok(format!("Set. {} told.", count(members.len(), "agent")))
    }

    fn swarm_ls(&self, caller: Option<AgentRecord>, wanted: &str) -> Result<String, HubError> {
        let mine: Vec<String> = match &caller {
            None if wanted.is_empty() => self.swarms.lock().unwrap().keys().cloned().collect(),
            Some(c) if c.tier == "main" && wanted.is_empty() => {
                let swarms = self.swarms.lock().unwrap();
                swarms.iter().filter(|(_, s)| s.owner == c.id).map(|(n, _)| n.clone()).collect()
            }
            _ => vec![self.seat(&caller, wanted)?.0],
        };
        if mine.is_empty() {
            return Ok("(no swarms)".into());
        }
        let mut blocks = Vec::new();
        for name in mine {
            let (owner, session, goal, members, channels) = {
                let swarms = self.swarms.lock().unwrap();
                let Some(s) = swarms.get(&name) else { continue };
                (s.owner.clone(), s.session.clone(), s.goal.clone(), s.members.clone(), s.channels.clone())
            };
            let gone = if self.agent_named(&owner).is_none() {
                " (not running; it gets the swarm back when it takes this name again)"
            } else {
                ""
            };
            let mut out = format!(
                "{}  [{}]  main agent {owner}{gone}\n    see it: herdr session attach {session}",
                short_name(&name),
                count(members.len(), "agent")
            );
            if !goal.is_empty() {
                out.push_str(&format!("\n    goal: {}", goal.replace('\n', "\n          ")));
            }
            for m in &members {
                let rec = self.agent_named(&m.id);
                let state = match self.member_state(m) {
                    MemberState::Busy if !m.ready => "starting",
                    MemberState::Busy => "working",
                    MemberState::Blocked => "blocked at a dialog",
                    MemberState::Idle => "idle",
                };
                let kind = rec.as_ref().map(|r| r.kind.clone()).unwrap_or_default();
                out.push_str(&format!(
                    "\n    {}  [{kind}, {state}]  from {}",
                    short_name(&m.id),
                    short_name(&m.parent)
                ));
                if let Some(tr) = self.load_turn(&m.id) {
                    out.push_str(&format!("  turn {} {} {}", tr.n, tr.status, tr.took()));
                    let path = tr.transcript_path.as_deref().unwrap_or("");
                    if let Some(t) = transcript::context_tokens(&kind, path) {
                        out.push_str(&format!("  context {}k tokens", (t + 500) / 1000));
                    }
                }
                let about = rec.map(|r| if r.charter.is_empty() { r.description } else { r.charter });
                if let Some(about) = about.filter(|a| !a.is_empty()) {
                    out.push_str(&format!("\n        {about}"));
                }
            }
            let list: Vec<String> = channels
                .iter()
                .filter(|(_, c)| !c.archived)
                .map(|(n, c)| format!("{n} ({})", c.members.len()))
                .collect();
            out.push_str(&format!("\n    channels: {}", list.join(", ")));
            blocks.push(out);
        }
        Ok(blocks.join("\n"))
    }

    fn swarm_destroy(self: &Arc<Self>, caller: Option<AgentRecord>, wanted: &str) -> Result<String, HubError> {
        if caller.as_ref().is_some_and(|c| c.tier != "main") {
            return Err(HubError::refused("only the main agent of a swarm destroys it"));
        }
        if wanted.is_empty() {
            return Err(HubError::refused("name the swarm to destroy; huddle swarm ls lists them"));
        }
        let (swarm, _) = self.seat(&caller, wanted)?;
        if let Some(c) = &caller {
            self.withdraw_waiting(&c.id, &format!("swarm:{swarm}"));
        }
        let owner = {
            let swarms = self.swarms.lock().unwrap();
            swarms.get(&swarm).map(|s| s.owner.clone()).unwrap_or_default()
        };
        let (members, kept) = self.end_swarm(&swarm).map_err(HubError::Internal)?;
        let addr = self.current_addr_for_target(&owner, "");
        if caller.is_none() && !addr.is_empty() {
            let text = format!("[huddle] The user destroyed swarm {}.", short_name(&swarm));
            self.enqueue(&owner, &addr, &text).map_err(HubError::Internal)?;
        }
        Ok(format!(
            "Destroyed swarm {}{}{}.",
            short_name(&swarm),
            if members.is_empty() { String::new() } else { format!(" with {} and all they knew", names(&members)) },
            if kept.is_empty() {
                String::new()
            } else {
                format!("; {} still runs as your subagent", names(&kept))
            }
        ))
    }

    /// Ends a swarm with every agent in its session. Agents that run elsewhere
    /// are plain subagents again. Returns both.
    fn end_swarm(self: &Arc<Self>, swarm: &str) -> Result<(Vec<String>, Vec<String>), String> {
        let Some(s) = self.swarms.lock().unwrap().remove(swarm) else {
            return Ok(Default::default());
        };
        let inside = format!("{KIND_HERDR}:{}:", s.session);
        let (closed, kept): (Vec<Member>, Vec<Member>) =
            s.members.into_iter().partition(|m| m.addr.is_empty() || m.addr.starts_with(&inside));
        for m in &closed {
            self.finalize_sub_turn_on_close(&m.id, "The swarm was destroyed.");
            self.withdraw_waiting(&s.owner, &m.id);
            self.drop_waiting(&m.id, None);
            self.terms.write().unwrap().remove(&m.addr);
        }
        for m in &kept {
            self.drop_waiting(&m.id, None);
        }
        let res = self.backend.delete_herdr_session(&s.session);
        if let Err(e) = fs::remove_dir_all(self.swarm_dir(swarm)) {
            (self.log)(&format!("remove the records of swarm {swarm} failed: {e}"));
        }
        (self.log)(&format!("ended swarm {swarm}"));
        let ids = |v: Vec<Member>| v.into_iter().map(|m| m.id).collect();
        res.map(|()| (ids(closed), ids(kept))).map_err(|e| e.to_string())
    }

    // --- Channels ---

    fn say(self: &Arc<Self>, caller: Option<AgentRecord>, channel: &str, text: &str) -> Result<String, HubError> {
        let (swarm, me) = self.seat(&caller, "")?;
        let me = me.ok_or_else(|| {
            HubError::refused("you are in no channel; huddle send and huddle steer reach the agents you started")
        })?;
        let (members, muted) = self
            .with_swarm(&swarm, |s| {
                let c = s.channel(channel)?;
                if !c.members.contains(&me) {
                    return Err(HubError::refused(format!(
                        "you are not in {channel}; join it with huddle channel join {channel}"
                    )));
                }
                need_open(c, channel)?;
                Ok((c.members.clone(), c.muted.clone()))
            })
            .unwrap_or_else(|| Err(HubError::refused("the swarm has ended")))?;
        self.log_line(&swarm, channel, &me, text);
        let msg = format!(
            "[huddle] {} in channel {channel} ({}{}).\n\n{text}",
            self.who(&me),
            count(members.len(), "member"),
            if muted.is_empty() { String::new() } else { format!(", {} muted", muted.len()) },
        );
        let (mut now, mut later, mut deaf) = (Vec::new(), Vec::new(), Vec::new());
        for m in members.into_iter().filter(|m| *m != me) {
            if muted.contains(&m) {
                deaf.push(m);
            } else if self.is_idle(&m) {
                now.push(m);
            } else {
                later.push(m);
            }
        }
        self.deliver_all(
            now.iter().chain(&later).map(|m| self.queue_for(m, channel, false, &msg)).collect(),
        );
        let mut out = format!("Said in {channel}.");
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
            out.push_str(" Nobody else is in it.");
        }
        Ok(out)
    }

    /// A private message inside a swarm, or from one of the owner's own agents to it.
    pub(crate) fn tell_in_swarm(
        self: &Arc<Self>,
        me: &AgentRecord,
        to: &str,
        text: &str,
    ) -> Result<TellResult, HubError> {
        let Some(swarm) = self.swarm_of(&me.id) else {
            return Err(HubError::refused("you are in no swarm, so there is nobody you can message; your final message goes to the agent that started you"));
        };
        let (owner, parent, target) = {
            let swarms = self.swarms.lock().unwrap();
            let s = swarms.get(&swarm).ok_or_else(|| HubError::refused("the swarm has ended"))?;
            let parent = s.member(&me.id).map(|m| m.parent.clone()).unwrap_or_default();
            let target = if to == MAIN || to == s.owner { Ok(s.owner.clone()) } else { s.find(to) };
            (s.owner.clone(), parent, target?)
        };
        if target == me.id {
            return Err(HubError::refused("that is you"));
        }
        if target == owner && parent != owner {
            return Err(HubError::refused(format!(
                "only the agents {owner} started itself can message it; you were started by {}",
                short_name(&parent)
            )));
        }
        let mut head = format!("[huddle] private message from {}", self.who(&me.id));
        if target == owner {
            head.push_str(&format!(", your subagent in swarm {}", short_name(&swarm)));
        }
        self.deliver_all(vec![self.queue_for(&target, "", false, &format!("{head}.\n\n{text}"))]);
        Ok(TellResult { to: short_name(&target).to_string(), replaced: false })
    }

    /// A message from a main agent to one of its subagents, in a swarm or not. It
    /// starts a turn when the subagent is idle, and waits for that otherwise.
    pub(crate) fn tell_sub(
        self: &Arc<Self>,
        main: &AgentRecord,
        sub: &AgentRecord,
        text: &str,
    ) -> Result<TellResult, HubError> {
        let back = if self.swarm_of(&sub.id).is_some() {
            ""
        } else {
            " Your final message goes back to it."
        };
        let msg = format!("[huddle] message from {}, your main agent.{back}\n\n{text}", main.id);
        let mut item = self.queue_for(&sub.id, "", false, &msg);
        item.sender = main.id.clone();
        self.deliver_all(vec![item]);
        Ok(TellResult { to: short_name(&sub.id).to_string(), replaced: false })
    }

    fn channel_op(self: &Arc<Self>, caller: Option<AgentRecord>, a: &SwarmArgs) -> Result<String, HubError> {
        let (swarm, me) = self.seat(&caller, &a.swarm)?;
        let ch = a.channel.as_str();
        // Looking is open to the main agent and the user; the rest is for members.
        if let "channel ls" | "channel log" = a.action.as_str() {
            return self.channel_show(&swarm, a);
        }
        if a.action == "channel pin" {
            return self.channel_pin(&swarm, me, a);
        }
        let me = me.ok_or_else(|| HubError::refused("only the agents of a swarm do this; you are in no channel"))?;
        if ch == GENERAL && matches!(a.action.as_str(), "channel leave" | "channel archive") {
            return Err(HubError::refused(format!(
                "every agent stays in {GENERAL}; huddle channel mute {GENERAL} stops its messages"
            )));
        }
        let edit = |f: &mut dyn FnMut(&mut Channel) -> Result<(), HubError>| {
            self.with_swarm(&swarm, |s| s.channel(ch).and_then(|c| f(c).map(|()| c.clone())))
                .unwrap_or_else(|| Err(HubError::refused("the swarm has ended")))
        };
        let need_member = |c: &Channel| {
            if c.members.contains(&me) {
                return Ok(());
            }
            Err(HubError::refused(format!(
                "you are not in {ch}; join it with huddle channel join {ch}"
            )))
        };
        let name = short_name(&me).to_string();
        match a.action.as_str() {
            "channel new" => {
                channel_name(ch)?;
                let invited = self.with_swarm(&swarm, |s| {
                    if s.channels.contains_key(ch) {
                        return Err(HubError::refused(format!("there is a channel {ch} already")));
                    }
                    let mut ids = a.names.iter().map(|n| s.find(n)).collect::<Result<Vec<_>, _>>()?;
                    ids.sort();
                    ids.dedup();
                    ids.retain(|i| *i != me);
                    let mut c = Channel { members: vec![me.clone()], ..Default::default() };
                    if !a.text.trim().is_empty() {
                        c.next_pin = 1;
                        c.pins.push(Pin { n: 1, by: me.clone(), text: a.text.trim().into() });
                    }
                    s.channels.insert(ch.into(), c);
                    Ok(ids)
                });
                let invited = invited.unwrap_or_else(|| Err(HubError::refused("the swarm has ended")))?;
                self.announce(&swarm, &me, &format!("{name} opened channel {ch}"));
                let mut out = format!("Channel {ch} is open; you are in it.");
                if !invited.is_empty() {
                    out.push_str(&self.invite(&swarm, ch, &me, invited));
                }
                Ok(out)
            }
            "channel invite" => {
                let ids = {
                    let swarms = self.swarms.lock().unwrap();
                    let s = swarms.get(&swarm).ok_or_else(|| HubError::refused("the swarm has ended"))?;
                    a.names.iter().map(|n| s.find(n)).collect::<Result<Vec<_>, _>>()?
                };
                let c = edit(&mut |c| need_member(c).and_then(|()| need_open(c, ch)))?;
                let mut ids: Vec<String> = ids.into_iter().filter(|i| !c.members.contains(i)).collect();
                ids.sort();
                ids.dedup();
                if ids.is_empty() {
                    return Ok(format!("They are in {ch} already."));
                }
                Ok(self.invite(&swarm, ch, &me, ids).trim_start().to_string())
            }
            "channel join" => {
                let mut new = false;
                let c = edit(&mut |c| {
                    new = !c.members.contains(&me);
                    if new {
                        c.members.push(me.clone());
                    }
                    Ok(())
                })?;
                if new {
                    self.announce(&swarm, &me, &format!("{name} joined channel {ch}"));
                }
                let recent = self.recent(&swarm, ch, RECENT);
                Ok(format!("You are in {ch}: {}.\n{}{recent}", roll(&c), pins_text(&c)).trim_end().to_string())
            }
            "channel leave" => {
                edit(&mut |c| {
                    need_member(c)?;
                    c.members.retain(|m| *m != me);
                    c.muted.retain(|m| *m != me);
                    Ok(())
                })?;
                self.drop_waiting(&me, Some(ch));
                self.announce(&swarm, &me, &format!("{name} left channel {ch}"));
                Ok(format!("You left {ch}."))
            }
            "channel mute" => {
                edit(&mut |c| {
                    need_member(c)?;
                    if !c.muted.contains(&me) {
                        c.muted.push(me.clone());
                    }
                    Ok(())
                })?;
                self.drop_waiting(&me, Some(ch));
                Ok(format!("{ch} is muted for you; huddle channel log {ch} shows what is said there."))
            }
            "channel unmute" => {
                edit(&mut |c| {
                    need_member(c)?;
                    c.muted.retain(|m| *m != me);
                    Ok(())
                })?;
                Ok(format!("You get the messages in {ch} again."))
            }
            "channel archive" | "channel unarchive" => {
                let archive = a.action == "channel archive";
                edit(&mut |c| {
                    need_member(c)?;
                    c.archived = archive;
                    Ok(())
                })?;
                let verb = if archive { "archived" } else { "reopened" };
                self.announce(&swarm, &me, &format!("{name} {verb} channel {ch}"));
                Ok(format!("{ch} is {verb}."))
            }
            other => Err(HubError::refused(format!("unknown command {other:?}"))),
        }
    }

    fn invite(self: &Arc<Self>, swarm: &str, ch: &str, me: &str, ids: Vec<String>) -> String {
        let c = {
            let swarms = self.swarms.lock().unwrap();
            swarms.get(swarm).and_then(|s| s.channels.get(ch)).cloned().unwrap_or_default()
        };
        let msg = format!(
            "[huddle] {} invites you to channel {ch}. In it: {}.\n{}Join it with: huddle channel join {ch}",
            self.who(me),
            roll(&c),
            pins_text(&c)
        );
        self.deliver_all(ids.iter().map(|m| self.queue_for(m, "", false, &msg)).collect());
        format!(" Invited {}.", names(&ids))
    }

    fn channel_show(&self, swarm: &str, a: &SwarmArgs) -> Result<String, HubError> {
        if a.action == "channel log" {
            self.with_swarm(swarm, |s| s.channel(&a.channel).map(|_| ()))
                .unwrap_or_else(|| Err(HubError::refused("the swarm has ended")))?;
            let n = if a.n > 0 { a.n as usize } else { 30 };
            let text = self.recent(swarm, &a.channel, n);
            return Ok(if text.is_empty() { "(nothing yet)".into() } else { text.trim_end().into() });
        }
        let swarms = self.swarms.lock().unwrap();
        let Some(s) = swarms.get(swarm) else {
            return Err(HubError::refused("the swarm has ended"));
        };
        // `n` is 1 for --all.
        let shown = s.channels.iter().filter(|(_, c)| a.n > 0 || !c.archived);
        Ok(shown
            .map(|(n, c)| {
                let pins: String = pins_text(c).lines().map(|l| format!("\n    {l}")).collect();
                format!("{n}{}  {}{pins}", if c.archived { "  (archived)" } else { "" }, roll(c))
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    /// With a text, pins it; with a number as well, replaces that pin; with only
    /// a number, removes it. Only a pin's author and the main agent may do that.
    fn channel_pin(&self, swarm: &str, me: Option<String>, a: &SwarmArgs) -> Result<String, HubError> {
        let ch = &a.channel;
        let text = a.text.trim();
        self.with_swarm(swarm, |s| {
            let owner = s.owner.clone();
            let c = s.channel(ch)?;
            if text.is_empty() && a.n == 0 {
                return Ok(if c.pins.is_empty() {
                    format!("Nothing is pinned in {ch}.")
                } else {
                    pins_text(c).trim_end().to_string()
                });
            }
            let by = match &me {
                Some(id) if c.members.contains(id) => id.clone(),
                Some(_) => {
                    return Err(HubError::refused(format!(
                        "you are not in {ch}; join it with huddle channel join {ch}"
                    )))
                }
                None => owner,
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
            if me.is_some() && c.pins[i].by != by {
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
        .unwrap_or_else(|| Err(HubError::refused("the swarm has ended")))
    }

    // --- Quiet ---

    fn agent_named(&self, id: &str) -> Option<AgentRecord> {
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

    fn member_state(&self, m: &Member) -> MemberState {
        let state = self.agent_named(&m.id).map(|a| a.state).unwrap_or_default();
        if state == "blocked" {
            return MemberState::Blocked;
        }
        if !m.ready || state == "working" || self.has_active_turn(&m.id) || self.has_waiting(&m.id) {
            return MemberState::Busy;
        }
        MemberState::Idle
    }

    /// Keeps the end of a turn of `id` for the report the main agent gets once
    /// the swarm is quiet.
    pub(crate) fn hold_result(&self, id: &str) {
        let Some(swarm) = self.swarm_of(id) else {
            return;
        };
        self.with_swarm(&swarm, |s| {
            s.quiet_since = None;
            if !s.unreported.iter().any(|u| u == id) {
                s.unreported.push(id.into());
            }
        });
    }

    /// `who` has seen how the last turn of `id` ended: no report of it is due if
    /// that is its main agent.
    pub(crate) fn seen_by(&self, id: &str, who: &str) {
        if let Some(swarm) = self.swarm_of(id) {
            self.with_swarm(&swarm, |s| {
                if s.owner == who {
                    s.unreported.retain(|u| u != id);
                }
            });
        }
    }

    /// Whether the main agent hears of a turn of `id` once the swarm is quiet: it
    /// started that agent itself, or asked for that turn.
    pub(crate) fn told_when_quiet(&self, id: &str, starter: &str) -> bool {
        let swarms = self.swarms.lock().unwrap();
        swarms
            .values()
            .any(|s| s.member(id).is_some_and(|m| m.parent == s.owner || starter == s.owner))
    }

    /// What `caller` is told when it gave agent `name` work in a swarm.
    pub(crate) fn background_note(&self, swarm: &str, caller: &AgentRecord, name: &str) -> String {
        let when = if caller.tier == "main" {
            "Once your turn has ended and nobody in the swarm works any more, its answer comes to you"
        } else {
            "Its answer comes to you once your turn has ended"
        };
        format!(
            "It runs in the background in swarm {}. {when}. To wait for it alone: huddle wait {name}",
            short_name(swarm)
        )
    }

    pub(crate) fn swarm_loop(self: Arc<Self>) {
        let mut looked = Instant::now();
        // Agents seen with only a shell in their pane the last time.
        let mut shells: Vec<String> = Vec::new();
        while crate::backend::sleep_interruptible(&self.stop, 1000) {
            let names: Vec<String> = self.swarms.lock().unwrap().keys().cloned().collect();
            if looked.elapsed() > CLI_ENDED_EVERY {
                looked = Instant::now();
                shells = self.close_shells(&shells);
            }
            for n in names {
                self.drop_ended(&n);
                self.report_when_quiet(&n);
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
    /// answer may only be busy, and a swarm holds hours of work.
    fn is_gone(&self, swarm: &str, addr: &str) -> bool {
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
        let Some(s) = swarms.get_mut(swarm) else {
            return false;
        };
        if !down {
            s.down_since = None;
            return false;
        }
        s.down_since.get_or_insert_with(Instant::now).elapsed() > SESSION_DOWN
    }

    /// Takes out agents whose CLI ended, and ends a swarm that has none left.
    fn drop_ended(self: &Arc<Self>, swarm: &str) {
        let (members, used) = {
            let swarms = self.swarms.lock().unwrap();
            let s = swarms.get(swarm);
            s.map(|s| (s.members.clone(), s.used)).unwrap_or_default()
        };
        let missing: Vec<&Member> = {
            let terms = self.terms.read().unwrap();
            members.iter().filter(|m| m.ready && !terms.contains_key(&m.addr)).collect()
        };
        if missing.is_empty() {
            if let Some(s) = self.swarms.lock().unwrap().get_mut(swarm) {
                s.down_since = None;
            }
        }
        for m in missing {
            // The end of its turn comes first.
            if self.has_active_turn(&m.id) || !self.is_gone(swarm, &m.addr) {
                continue;
            }
            let parent = self.parent_now(&m.id, &m.parent);
            self.leave_swarm(&m.id, "ended");
            // The end of its last turn may have told this already.
            if self.load_turn(&m.id).is_some_and(|t| t.status == "exited") {
                continue;
            }
            let addr = self.current_addr_for_target(&parent, "");
            let text = format!("[huddle] subagent {} ended: its CLI exited.", short_name(&m.id));
            if !addr.is_empty() && self.enqueue_sub_notice(&parent, &addr, &m.id, &text).is_err() {
                (self.log)(&format!("queue the end of {} failed", m.id));
            }
        }
        let empty = {
            let swarms = self.swarms.lock().unwrap();
            // What the main agent has not had yet waits for it to come back.
            swarms.get(swarm).filter(|s| s.members.is_empty()).map(|s| (s.owner.clone(), s.unreported.is_empty()))
        };
        if used && empty.is_some_and(|(owner, told)| told || self.agent_named(&owner).is_some()) {
            self.report_rest(swarm);
            if let Err(e) = self.end_swarm(swarm) {
                (self.log)(&format!("end empty swarm {swarm} failed: {e}"));
            }
        }
    }

    fn report_when_quiet(self: &Arc<Self>, swarm: &str) {
        let (owner, members, told) = {
            let swarms = self.swarms.lock().unwrap();
            let Some(s) = swarms.get(swarm) else { return };
            (s.owner.clone(), s.members.clone(), s.blocked_told.clone())
        };
        let mut blocked = Vec::new();
        let mut quiet = true;
        for m in &members {
            // It went on by itself: the main agent hears how that ends, too. Right
            // after a turn, "working" may only be herdr's status coming late.
            let rested = |t: crate::subagents::TurnRecord| {
                t.ended.is_some_and(|e| now_unix_f64() - e > QUIET.as_secs_f64())
            };
            if m.parent == owner
                && !self.has_active_turn(&m.id)
                && self.agent_named(&m.id).is_some_and(|a| a.state == "working")
                && self.load_turn(&m.id).is_some_and(rested)
            {
                self.hold_result(&m.id);
            }
            match self.member_state(m) {
                MemberState::Busy => quiet = false,
                MemberState::Blocked => blocked.push(m.id.clone()),
                MemberState::Idle => {}
            }
        }
        let owner_addr = self.agent_named(&owner).map(|a| a.terminal);
        let reported = {
            let mut swarms = self.swarms.lock().unwrap();
            let Some(s) = swarms.get_mut(swarm) else { return };
            let news = !s.unreported.is_empty() || blocked.iter().any(|b| !told.contains(b));
            // A dialog that was answered counts as new when another one comes.
            s.blocked_told.retain(|b| blocked.contains(b));
            if !quiet || !news || owner_addr.is_none() {
                s.quiet_since = None;
                return;
            }
            if s.quiet_since.get_or_insert_with(Instant::now).elapsed() < QUIET {
                return;
            }
            s.quiet_since = None;
            s.blocked_told = blocked.clone();
            let out = std::mem::take(&mut s.unreported);
            self.save_swarm(swarm, s);
            out
        };

        let mut note = format!(
            "swarm {} is quiet: nobody in it works ({}) and no message waits.",
            short_name(swarm),
            count(members.len(), "agent")
        );
        if !blocked.is_empty() {
            note.push_str(&format!(
                " At a dialog: {0}. huddle peek NAME shows it, huddle answer NAME <keys> answers it.",
                names(&blocked)
            ));
        }
        (self.log)(&format!(
            "swarm {swarm} is quiet: reported={} blocked={}",
            names(&reported),
            names(&blocked)
        ));
        let addr = owner_addr.unwrap_or_default();
        self.report(swarm, &owner, &addr, &note, &reported);
    }

    fn report(self: &Arc<Self>, swarm: &str, owner: &str, addr: &str, note: &str, ids: &[String]) {
        let mut msg = format!("[huddle] {note}");
        for id in ids {
            let out = self.latest_outcome(id);
            msg.push_str(&format!(
                "\n\n{}, turn {}: {} after {}.{}",
                self.who(id),
                out.turn,
                out.status,
                out.took.unwrap_or_default(),
                out.note.map(|n| format!(" {n}")).unwrap_or_default(),
            ));
            if let Some(t) = out.text {
                msg.push_str(&format!(" Its final message:\n\n{t}"));
            }
        }
        if let Err(e) = self.enqueue_sub_notice(owner, addr, &format!("swarm:{swarm}"), &msg) {
            (self.log)(&format!("queue the report of swarm {swarm} failed: {e}"));
        }
    }

    /// Hands over what the main agent has not had when the last agent is gone.
    fn report_rest(self: &Arc<Self>, swarm: &str) {
        let Some((owner, ids)) =
            self.with_swarm(swarm, |s| (s.owner.clone(), std::mem::take(&mut s.unreported)))
        else {
            return;
        };
        let addr = self.current_addr_for_target(&owner, "");
        if !ids.is_empty() && !addr.is_empty() {
            let note = format!("swarm {} ended: its last agent is gone.", short_name(swarm));
            self.report(swarm, &owner, &addr, &note, &ids);
        }
    }
}

/// The folder and herdr session of every swarm recorded in `dir`.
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

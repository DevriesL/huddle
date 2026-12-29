use crate::backend::{
    format_herdr_addr, herdr_scope, parse_herdr_session_from_socket, sleep_interruptible, Backend,
    Event, TermRecord, KIND_HERDR, SCOPE_HERDR_APP,
};
use crate::command_layer::ActiveOp;
use crate::config;
use crate::ipc::{
    get_bool, get_f64, get_i64, get_opt_f64, get_opt_str, get_str, get_str_vec, put_bool, put_f64, put_i64, put_opt_f64,
    put_opt_str, put_str, put_str_vec,
    AgentRecord, AskArgs, AskResult, CloseResult, FromInfo, FromValue, HerdrEventArgs, InboxResult,
    LsResult,
    MeArgs, PeersResult, ProfilesResult, RenameArgs, ReplyArgs, ReplyResult, TellArgs, TellResult,
    Terminal,
    ToValue,
};
use crate::messages::{
    fmt_wait, format_ask, format_batch, format_news, format_reply_notice, format_tell, lost_name_text,
    with_wait,
};
use crate::paths;
use crate::screen;
use crate::subagents::{ActiveTurn, Woken};
use crate::swarm::Swarm;
use crate::util::{atomic_write_private, now_unix_f64, random_hex};
use miniserde::json::{self, Array, Object, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;
use std::time::{Duration, Instant};

pub const LABEL_ID: &str = "huddle.id";
pub const LABEL_TIER: &str = "huddle.tier";
pub const LABEL_KIND: &str = "huddle.kind";
pub const LABEL_PROJECT: &str = "huddle.project";
pub const LABEL_CHARTER: &str = "huddle.charter";
pub const LABEL_DOING: &str = "huddle.doing";
pub const LABEL_PARENT: &str = "huddle.parent";
pub const LABEL_PARENT_PANE: &str = "huddle.parent_pane";
pub const LABEL_PROFILE: &str = "huddle.profile";
pub const LABEL_DESCRIPTION: &str = "huddle.description";
pub const LABEL_MANAGED: &str = "huddle.managed";
pub const LABEL_HERDR_AGENT: &str = "huddle.agent";
pub const LABEL_HERDR_SPACE: &str = "herdr.space";
pub const LABEL_HERDR_TAB: &str = "herdr.tab";

const REFUSE_SUB_ASK: &str = "a subagent cannot wait for an answer; huddle say and huddle tell reach the agents around you, and their answer comes as a message";

#[cfg_attr(test, derive(Debug))]
pub enum HubError {
    Refused(String),
    Cancelled,
    Internal(String),
}

impl HubError {
    pub fn refused(msg: impl Into<String>) -> Self {
        HubError::Refused(msg.into())
    }
}

// --- Detection & Naming (port of internal/hub/kinds.go) ---

pub fn detect_kind(rec: &TermRecord) -> &'static str {
    if !rec.state.is_empty() && rec.state != "live" {
        return "";
    }
    if !rec.reported || !rec.has_status {
        return "";
    }
    let k = map_app_word(&rec.status_app);
    if !k.is_empty() {
        return k;
    }
    if let Some(first) = rec.foreground_argv.first() {
        let k = map_argv0(first);
        if !k.is_empty() {
            return k;
        }
    }
    ""
}

fn map_app_word(app: &str) -> &'static str {
    match app.trim().to_ascii_lowercase().as_str() {
        "claude-code" | "claude" => "claude",
        "codex" | "codex-cli" => "codex",
        "kimi" | "kimi-code" | "kimi-cli" => "kimi",
        "grok" | "grok-cli" => "grok",
        "antigravity" | "agy" => "agy",
        "qodercli" | "qoder-cli" | "qoder" | "qoderclicn" | "qodercn" => "qodercli",
        "pi" => "pi",
        _ => "",
    }
}

fn map_argv0(argv0: &str) -> &'static str {
    let trimmed = argv0.trim_end_matches(['/', '\\']);
    let base = trimmed
        .rsplit_once(['/', '\\'])
        .map(|(_, b)| b)
        .unwrap_or(trimmed)
        .trim()
        .to_ascii_lowercase();
    let base = base.strip_suffix(".exe").unwrap_or(&base);
    match base {
        "claude" => "claude",
        "codex" => "codex",
        "kimi" | "kimi-code" => "kimi",
        "grok" => "grok",
        "agy" => "agy",
        "qodercli" | "qoder" | "qoderclicn" | "qodercn" => "qodercli",
        "pi" => "pi",
        _ => "",
    }
}

/// Hand-written port of 1.x / Go `Slug` without regex.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut last_dash = false;
    for c in text.chars() {
        let lc = c.to_ascii_lowercase();
        if lc.is_ascii_lowercase() || lc.is_ascii_digit() {
            out.push(lc);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed
        .as_bytes()
        .first()
        .is_some_and(|b| b.is_ascii_lowercase())
    {
        trimmed.to_string()
    } else {
        format!("w-{trimmed}").trim_end_matches('-').to_string()
    }
}

pub(crate) fn trim_cap(s: &str, max_len: usize) -> String {
    let end = if s.len() > max_len { max_len } else { s.len() };
    s[..end].trim_end_matches('-').to_string()
}

pub fn main_id(project: &str, identity: &str) -> String {
    let trimmed = project.trim_end_matches(['/', '\\']);
    let base = Path::new(trimmed)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && *s != ".")
        .unwrap_or("root");
    let workspace = slug(base);
    let id = slug(identity);
    let prefix = format!("{workspace}-");
    if id.starts_with(&prefix) {
        return trim_cap(&id, 40);
    }
    let room = (40usize.saturating_sub(id.len() + 1)).max(12);
    let ws = trim_cap(&workspace, room);
    trim_cap(&format!("{ws}-{id}"), 40)
}

pub fn unique_main_id(base: &str, taken: &BTreeSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    (2usize..)
        .map(|n| numbered_main_id(base, n))
        .find(|id| !taken.contains(id))
        .unwrap()
}

fn numbered_main_id(base: &str, n: usize) -> String {
    let suffix = format!("-{n}");
    let room = 40 - suffix.len();
    // Too long with the suffix: shorten the project part, keep the CLI.
    let prefix = match base.rsplit_once('-') {
        _ if base.len() <= room => base.to_string(),
        Some((head, tail)) if tail.len() + 2 < room => {
            format!("{}-{tail}", trim_cap(head, room - tail.len() - 1))
        }
        _ => trim_cap(base, room),
    };
    format!("{prefix}{suffix}")
}

/// Whether `id` is `base` or `base` with a number, as `unique_main_id` makes it.
fn is_default_id(id: &str, base: &str) -> bool {
    id == base || (2..100).any(|n| numbered_main_id(base, n) == id)
}

pub fn project_root(cwd: &str) -> String {
    if cwd.is_empty() {
        return paths::home_dir()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    if let Ok(out) = Command::new("git")
        .args(["-C", cwd, "rev-parse", "--show-toplevel"])
        .stdin(Stdio::null())
        .output()
    {
        if out.status.success() {
            let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !top.is_empty() {
                return top;
            }
        }
    }
    cwd.to_string()
}

pub fn short_name(id: &str) -> &str {
    id.split_once('/').map(|(_, after)| after).unwrap_or(id)
}

// --- Persisted records ---

#[derive(Clone, Default)]
struct MainMemoryEntry {
    charter: String,
    updated: f64,
    /// The agent chose this name (huddle me --name, huddle rename, -n).
    named: bool,
    /// For a chosen name, the default name that agent had before. It tells
    /// which project and CLI the name was used with.
    default: String,
}

impl MainMemoryEntry {
    /// Whether an agent in the project and CLI that `base` stands for had this
    /// name, `id`.
    fn belongs_to(&self, id: &str, base: &str) -> bool {
        is_default_id(if self.named { &self.default } else { id }, base)
    }
}

fn write_mains_map(path: &Path, data: &BTreeMap<String, MainMemoryEntry>) -> Result<(), String> {
    let mut root = Object::new();
    for (k, v) in data {
        let mut o = Object::new();
        put_str(&mut o, "charter", &v.charter);
        put_f64(&mut o, "updated", v.updated);
        if v.named {
            put_bool(&mut o, "named", true);
            put_str(&mut o, "default", &v.default);
        }
        root.insert(k.clone(), Value::Object(o));
    }
    let encoded = format!("{}\n", json::to_string(&Value::Object(root)));
    atomic_write_private(path, encoded.as_bytes())
}

fn read_mains_map(path: &Path) -> BTreeMap<String, MainMemoryEntry> {
    let Ok(raw) = fs::read_to_string(path) else {
        return BTreeMap::new();
    };
    let Ok(Value::Object(root)) = json::from_str::<Value>(&raw) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (k, v) in root.iter() {
        if let Value::Object(o) = v {
            out.insert(
                k.clone(),
                MainMemoryEntry {
                    charter: get_str(o, "charter"),
                    updated: get_f64(o, "updated"),
                    named: get_bool(o, "named"),
                    default: get_str(o, "default"),
                },
            );
        }
    }
    out
}

/// `DeliveryItem::turn` of news about a dialog, which the next news makes stale.
pub(crate) const NEWS_DIALOG: i64 = 0;
/// `DeliveryItem::turn` of news about no single turn.
pub(crate) const NEWS: i64 = -1;

#[derive(Clone)]
pub(crate) struct DeliveryItem {
    id: String,
    target_id: String,
    target_addr: String,
    text: String,
    op_id: Option<String>,
    /// The agent whose tell or ask this is, or the subagent this notice is
    /// about.
    pub(crate) sender: String,
    /// The turn that a notice tells of.
    turn: i64,
    /// The question id when this is an agent's ask.
    qid: String,
    /// Messages from agents and huddle's notices share one prompt with the others
    /// waiting; messages from the user go alone.
    together: bool,
    /// Unix time the message was queued.
    queued: f64,
    /// News that starts no turn: it goes along with the next message that does.
    pub(crate) quiet: bool,
    /// The swarm channel it was said in or is about.
    pub(crate) channel: String,
    /// It arrives also when its target mutes that channel meanwhile.
    pub(crate) despite_mute: bool,
    /// The channels that a turn it starts, or goes into, counts for.
    pub(crate) channels: Vec<String>,
}

impl ToValue for DeliveryItem {
    fn to_value(&self) -> Value {
        let mut o = Object::new();
        put_str(&mut o, "id", &self.id);
        put_str(&mut o, "target_id", &self.target_id);
        put_str(&mut o, "target_addr", &self.target_addr);
        put_str(&mut o, "text", &self.text);
        put_opt_str(&mut o, "op_id", &self.op_id);
        put_str(&mut o, "sender", &self.sender);
        put_i64(&mut o, "turn", self.turn);
        put_str(&mut o, "qid", &self.qid);
        put_bool(&mut o, "together", self.together);
        put_f64(&mut o, "queued", self.queued);
        put_bool(&mut o, "quiet", self.quiet);
        put_str(&mut o, "channel", &self.channel);
        put_bool(&mut o, "despite_mute", self.despite_mute);
        put_str_vec(&mut o, "channels", &self.channels);
        Value::Object(o)
    }
}

impl FromValue for DeliveryItem {
    fn from_obj(o: &Object) -> Self {
        Self {
            id: get_str(o, "id"),
            target_id: get_str(o, "target_id"),
            target_addr: get_str(o, "target_addr"),
            text: get_str(o, "text"),
            op_id: get_opt_str(o, "op_id"),
            sender: get_str(o, "sender"),
            // Files of older versions have none.
            turn: o.get("turn").map_or(NEWS, |_| get_i64(o, "turn")),
            qid: get_str(o, "qid"),
            together: get_bool(o, "together"),
            queued: get_f64(o, "queued"),
            quiet: get_bool(o, "quiet"),
            channel: get_str(o, "channel"),
            despite_mute: get_bool(o, "despite_mute"),
            channels: get_str_vec(o, "channels"),
        }
    }
}

/// The one prompt that `batch` makes, with `extra` as its last message.
fn batch_text(batch: &[DeliveryItem], extra: Option<String>) -> String {
    let now = now_unix_f64();
    let mut texts: Vec<String> = batch
        .iter()
        .filter(|i| !i.quiet)
        .map(|i| with_wait(&i.text, if i.queued > 0.0 { now - i.queued } else { 0.0 }))
        .collect();
    let news: Vec<&str> = batch.iter().filter(|i| i.quiet).map(|i| i.text.as_str()).collect();
    if !news.is_empty() {
        texts.push(format_news(&news));
    }
    texts.extend(extra);
    format_batch(texts, &random_hex(3))
}

/// What `enqueue_item` did with a message.
enum Queued {
    Added,
    /// It took the place of this earlier message from the same sender.
    Replaced(DeliveryItem),
    /// Not queued: this earlier message from the same sender is still waiting.
    Waiting(DeliveryItem),
}

pub(crate) struct WakeSignal {
    fired: Mutex<bool>,
    cvar: Condvar,
}

impl WakeSignal {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self {
            fired: Mutex::new(false),
            cvar: Condvar::new(),
        })
    }

    pub(crate) fn notify(&self) {
        if let Ok(mut f) = self.fired.lock() {
            *f = true;
            self.cvar.notify_all();
        }
    }

    pub(crate) fn wait_timeout(&self, stop: &AtomicBool, dur: Duration) -> bool {
        let deadline = Instant::now() + dur;
        let mut f = self.fired.lock().unwrap();
        loop {
            if stop.load(Ordering::Relaxed) {
                return false;
            }
            if *f {
                *f = false;
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return true;
            }
            let step = (deadline - now).min(Duration::from_millis(200));
            let (guard, _) = self.cvar.wait_timeout(f, step).unwrap();
            f = guard;
        }
    }
}

struct TargetQueue {
    /// Only those that are not `quiet` start a turn.
    items: VecDeque<DeliveryItem>,
    /// Ids of the items being typed into the target right now.
    sending: Vec<String>,
    /// The last prompt typed into the target, when it was lost.
    missed: Option<Missed>,
    wake: Arc<WakeSignal>,
    running: bool,
}

/// What became of a prompt typed into an agent.
#[derive(Clone, Copy, PartialEq)]
enum Typed {
    Started,
    /// No turn started, but the text shows on the screen.
    Shown,
    /// Neither: the text is lost.
    Lost,
}

/// A prompt the target did not take: it started no turn and the text is not on
/// its screen. A panel open in the CLI (agy's `/usage`) swallows a prompt this
/// way while the status stays `idle`.
struct Missed {
    /// How many times in a row.
    tries: u32,
    at: Instant,
    /// The target's turn and screen afterwards.
    turn: i64,
    screen: String,
}

impl Missed {
    /// Whether to type the prompt again: at once after the target had a turn;
    /// else once more after 30 seconds, then only when its screen has changed,
    /// at growing intervals.
    fn retry_due(&self, turn: i64, screen: &str) -> bool {
        let pause = Duration::from_secs(30 << (self.tries - 1).min(4));
        turn != self.turn
            || (self.at.elapsed() >= pause && (self.tries == 1 || screen != self.screen))
    }
}

impl TargetQueue {
    fn new() -> Self {
        Self {
            items: VecDeque::new(),
            sending: Vec::new(),
            missed: None,
            wake: WakeSignal::new(),
            running: false,
        }
    }

    /// Where the message from `sender` still waiting is: queued and not being
    /// typed in yet.
    fn waiting_from(&self, sender: &str) -> Option<usize> {
        if sender.is_empty() {
            return None;
        }
        self.items
            .iter()
            .position(|o| o.sender == sender && !self.sending.contains(&o.id))
    }

    fn has_loud(&self) -> bool {
        self.items.iter().any(|i| !i.quiet)
    }

    /// Whether the agent may take `item` itself with `huddle inbox`: it is not
    /// being typed in, and no request waits on the turn it starts.
    fn takeable(&self, item: &DeliveryItem) -> bool {
        !self.sending.contains(&item.id)
            && item.op_id.as_deref().map_or(true, |o| o.trim().is_empty())
    }
}

#[derive(Clone)]
pub(crate) struct QuestionRecord {
    pub(crate) id: String,
    pub(crate) from: String,
    pub(crate) caller: Option<String>,
    pub(crate) to: String,
    pub(crate) body: String,
    pub(crate) asked: f64,
    pub(crate) reply: Option<String>,
    pub(crate) replied: Option<f64>,
}

impl ToValue for QuestionRecord {
    fn to_value(&self) -> Value {
        let mut o = Object::new();
        put_str(&mut o, "id", &self.id);
        put_str(&mut o, "from", &self.from);
        put_opt_str(&mut o, "caller", &self.caller);
        put_str(&mut o, "to", &self.to);
        put_str(&mut o, "body", &self.body);
        put_f64(&mut o, "asked", self.asked);
        put_opt_str(&mut o, "reply", &self.reply);
        put_opt_f64(&mut o, "replied", self.replied);
        Value::Object(o)
    }
}

impl FromValue for QuestionRecord {
    fn from_obj(o: &Object) -> Self {
        Self {
            id: get_str(o, "id"),
            from: get_str(o, "from"),
            caller: get_opt_str(o, "caller"),
            to: get_str(o, "to"),
            body: get_str(o, "body"),
            asked: get_f64(o, "asked"),
            reply: get_opt_str(o, "reply"),
            replied: get_opt_f64(o, "replied"),
        }
    }
}

struct QuestionWaiter {
    /// `Ok(reply)`, or `Err(by)` when a later message took the question's place
    /// before delivery (`by` is the new question's id, or "" for a plain message).
    slot: Mutex<Option<Result<String, String>>>,
    cvar: Condvar,
}

impl QuestionWaiter {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            slot: Mutex::new(None),
            cvar: Condvar::new(),
        })
    }

    fn deliver(&self, outcome: Result<String, String>) {
        if let Ok(mut s) = self.slot.lock() {
            *s = Some(outcome);
            self.cvar.notify_all();
        }
    }
}

enum DeliveryOutcome {
    /// These items were typed in, together in one prompt.
    Sent(Vec<String>),
    Dropped,
    Interrupted,
}

/// The queue a delivery worker serves: its target's, or, after the target was
/// renamed, the same queue under the new name (found by its wake signal).
fn worker_queue<'a>(
    qs: &'a mut QueueState,
    target_id: &mut String,
    wake: &Arc<WakeSignal>,
) -> Option<&'a mut TargetQueue> {
    if !qs
        .queues
        .get(target_id.as_str())
        .is_some_and(|q| Arc::ptr_eq(&q.wake, wake))
    {
        *target_id = qs
            .queues
            .iter()
            .find(|(_, q)| Arc::ptr_eq(&q.wake, wake))?
            .0
            .clone();
    }
    qs.queues.get_mut(target_id.as_str())
}

pub(crate) fn new_delivery(
    target_id: &str,
    target_addr: &str,
    text: &str,
    op_id: Option<String>,
    together: bool,
) -> DeliveryItem {
    DeliveryItem {
        id: format!("d-{}", random_hex(6)),
        target_id: target_id.to_string(),
        target_addr: target_addr.to_string(),
        text: text.to_string(),
        op_id,
        sender: String::new(),
        turn: NEWS,
        qid: String::new(),
        together,
        queued: now_unix_f64(),
        quiet: false,
        channel: String::new(),
        despite_mute: false,
        channels: Vec::new(),
    }
}

// --- Hub ---

pub struct Hub {
    pub(crate) backend: Arc<dyn Backend>,
    mains_path: PathBuf,
    deliveries_path: PathBuf,
    pub(crate) questions_dir: PathBuf,
    pub(crate) turns_dir: PathBuf,
    pub(crate) results_dir: PathBuf,
    pub(crate) ops_dir: PathBuf,
    pub(crate) swarms_dir: PathBuf,
    pub(crate) log: Arc<dyn Fn(&str) + Send + Sync>,
    pub(crate) stop: Arc<AtomicBool>,
    adopt_mu: Mutex<()>,
    pub(crate) terms: RwLock<BTreeMap<String, TermRecord>>,
    mains_mu: Mutex<()>,
    /// Held while a subagent's turn ends (result saved, then the notice queued)
    /// and while a `wait` or `result` withdraws that notice, so neither runs
    /// in the middle of the other.
    pub(crate) result_mu: Mutex<()>,
    pub(crate) q_mu: Mutex<QueueState>,
    /// The questions without a reply yet, as their files have them.
    open_questions: Mutex<BTreeMap<String, QuestionRecord>>,
    pub(crate) active_turns: Mutex<BTreeMap<String, Arc<ActiveTurn>>>,
    pub(crate) active_ops: Mutex<BTreeMap<String, Arc<ActiveOp>>>,
    /// Never held while another lock of the hub is taken.
    pub(crate) swarms: Mutex<BTreeMap<String, Swarm>>,
    /// Held while a spawn takes its name and its place.
    pub(crate) spawning: Mutex<()>,
}

pub(crate) struct QueueState {
    queues: BTreeMap<String, TargetQueue>,
    waiters: BTreeMap<String, Arc<QuestionWaiter>>,
}

impl Hub {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        backend: Arc<dyn Backend>,
        mains_path: PathBuf,
        deliveries_path: PathBuf,
        questions_dir: PathBuf,
        turns_dir: PathBuf,
        results_dir: PathBuf,
        ops_dir: PathBuf,
        swarms_dir: PathBuf,
        stop: Arc<AtomicBool>,
        log: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self {
            backend,
            mains_path,
            deliveries_path,
            questions_dir,
            turns_dir,
            results_dir,
            ops_dir,
            swarms_dir,
            log,
            stop,
            adopt_mu: Mutex::new(()),
            terms: RwLock::new(BTreeMap::new()),
            mains_mu: Mutex::new(()),
            result_mu: Mutex::new(()),
            q_mu: Mutex::new(QueueState {
                queues: BTreeMap::new(),
                waiters: BTreeMap::new(),
            }),
            open_questions: Mutex::new(BTreeMap::new()),
            active_turns: Mutex::new(BTreeMap::new()),
            active_ops: Mutex::new(BTreeMap::new()),
            swarms: Mutex::new(BTreeMap::new()),
            spawning: Mutex::new(()),
        })
    }

    pub fn start(self: &Arc<Self>) -> thread::JoinHandle<()> {
        self.load_swarms();
        if let Err(e) = self.sync_and_adopt() {
            (self.log)(&format!("initial adopt failed: {e}"));
        }
        self.load_open_questions();
        self.load_and_start_deliveries();
        self.resume_subagent_turns();
        self.resume_op_turns();
        self.settle_seats();
        let hub = Arc::clone(self);
        crate::util::spawn_thread(Box::new(move || hub.swarm_loop()));
        let hub = Arc::clone(self);
        crate::util::spawn_thread(Box::new(move || hub.watch_events_loop()))
    }

    pub fn default_backend(&self) -> &'static str {
        self.backend.default_backend()
    }

    pub fn ensure_herdr_session(&self, session: &str) -> bool {
        let s = session.trim();
        if s.is_empty() {
            return false;
        }
        let added = self.backend.ensure_herdr_session(s);
        if added {
            (self.log)(&format!("registered herdr session={s}"));
        }
        added
    }

    pub fn learn_caller_session(&self, from: &FromInfo) -> String {
        let mut sess = from.env_val("HUDDLE_HERDR_SESSION").trim().to_string();
        if sess.is_empty() {
            sess = parse_herdr_session_from_socket(from.env_val("HERDR_SOCKET_PATH"));
        }
        if sess.is_empty() && !from.env_val("HERDR_PANE_ID").is_empty() {
            sess = "default".to_string();
        }
        if !sess.is_empty() {
            self.ensure_herdr_session(&sess);
        }
        sess
    }

    pub fn handle_herdr_hook(
        &self,
        from: &FromInfo,
        args: HerdrEventArgs,
    ) -> Result<(), HubError> {
        let mut sess = self.learn_caller_session(from);
        if sess.is_empty() {
            if let Ok(v) = std::env::var("HUDDLE_HERDR_SESSION") {
                sess = v.trim().to_string();
            }
        }
        if sess.is_empty() {
            sess = "default".to_string();
        }
        self.ensure_herdr_session(&sess);

        match args.event.as_str() {
            "detected" => {
                if let Some(pane) = args.pane_id.as_deref().map(str::trim).filter(|s| !s.is_empty())
                {
                    let addr = format_herdr_addr(&sess, pane);
                    if self.adopt_address(&addr).is_ok() {
                        return Ok(());
                    }
                }
                self.sync_and_adopt().map_err(HubError::Internal)
            }
            "closed" => {
                self.sync_and_adopt().map_err(HubError::Internal)?;
                self.close_orphans();
                Ok(())
            }
            _ => self.sync_and_adopt().map_err(HubError::Internal),
        }
    }

    fn watch_events_loop(self: Arc<Self>) {
        while !self.stop.load(Ordering::Relaxed) {
            let h = Arc::clone(&self);
            let handler: Arc<dyn Fn(Event) + Send + Sync> = Arc::new(move |ev| {
                h.handle_event(ev);
            });
            let res = self
                .backend
                .watch_events(Arc::clone(&self.stop), handler);
            if self.stop.load(Ordering::Relaxed) {
                break;
            }
            if let Err(e) = res {
                (self.log)(&format!("hc events disconnected ({e}); reconnecting"));
            }
            if !sleep_interruptible(&self.stop, 1000) {
                return;
            }
        }
    }

    fn handle_event(self: &Arc<Self>, ev: Event) {
        let mut adopt_addr: Option<String> = None;
        let mut wake_addr: Option<String> = None;
        let mut check_orphans = false;
        let is_snapshot = matches!(ev, Event::Snapshot { .. });

        {
            let mut terms = self.terms.write().unwrap();
            match ev {
                Event::Snapshot { backend, records } => {
                    let mut next = BTreeMap::new();
                    if !backend.is_empty() {
                        for (k, v) in terms.iter() {
                            if v.backend_kind() != backend {
                                next.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    for r in records {
                        if r.state.is_empty() || r.state == "live" {
                            next.insert(r.address.clone(), r);
                        }
                    }
                    *terms = next;
                }
                Event::Created { terminal, record } => {
                    let need = needs_adoption(&record);
                    terms.insert(terminal.clone(), record);
                    if need {
                        adopt_addr = Some(terminal);
                    }
                }
                Event::Foreground {
                    terminal,
                    cwd,
                    name,
                    argv,
                } => {
                    if let Some(rec) = terms.get_mut(&terminal) {
                        rec.foreground_cwd = cwd;
                        rec.foreground_name = name;
                        rec.foreground_argv = argv;
                    }
                }
                Event::Status {
                    terminal,
                    reported,
                    has_status,
                    app,
                    state,
                    msg,
                    turn,
                    has_turn,
                } => {
                    let wake = matches!(state.as_str(), "idle" | "done" | "error" | "blocked");
                    if let Some(rec) = terms.get_mut(&terminal) {
                        rec.reported = reported;
                        rec.has_status = has_status;
                        rec.status_app = app;
                        rec.status_state = state;
                        rec.status_msg = msg;
                        if has_turn {
                            rec.turn = turn;
                        }
                        if needs_adoption(rec) {
                            adopt_addr = Some(terminal.clone());
                        }
                    } else if reported && has_status {
                        adopt_addr = Some(terminal.clone());
                    }
                    if wake {
                        wake_addr = Some(terminal);
                    }
                }
                Event::Labels { terminal, labels } => {
                    if let Some(rec) = terms.get_mut(&terminal) {
                        rec.labels = labels;
                        if needs_adoption(rec) {
                            adopt_addr = Some(terminal);
                        }
                    }
                }
                Event::Title { terminal, title } => {
                    if let Some(rec) = terms.get_mut(&terminal) {
                        rec.title = title;
                    }
                }
                Event::Finished { terminal } | Event::Removed { terminal } => {
                    if let Some(old) = terms.remove(&terminal) {
                        if old.backend_kind() == KIND_HERDR {
                            check_orphans = true;
                        }
                    }
                    wake_addr = Some(terminal);
                }
            }
        }

        if is_snapshot {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || {
                if let Err(e) = hub.sync_and_adopt() {
                    if !hub.stop.load(Ordering::Relaxed) {
                        (hub.log)(&format!("snapshot adopt error: {e}"));
                    }
                }
                hub.wake_all_deliveries();
                hub.wake_all_sub_turns();
                hub.wake_all_ops();
            }));
            return;
        }

        if let Some(addr) = adopt_addr {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || {
                if let Err(e) = hub.adopt_address(&addr) {
                    if !hub.stop.load(Ordering::Relaxed) {
                        (hub.log)(&format!("adopt {addr} error: {e}"));
                    }
                }
            }));
        }
        if check_orphans {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || hub.close_orphans()));
        }
        if let Some(addr) = wake_addr {
            self.wake_terminal(&addr);
        }
    }

    pub fn sync_and_adopt(&self) -> Result<(), String> {
        let _guard = self.adopt_mu.lock().unwrap();
        let recs = self
            .backend
            .list_detailed()
            .map_err(|e| e.to_string())?;

        let mut term_map: BTreeMap<String, TermRecord> = BTreeMap::new();
        for r in recs {
            term_map.insert(r.address.clone(), r);
        }

        let addrs: Vec<String> = term_map.keys().cloned().collect();
        for addr in addrs {
            let rec = match term_map.get(&addr) {
                Some(r) if needs_adoption(r) => r.clone(),
                _ => continue,
            };
            match self.adopt_one_locked(rec, &term_map) {
                Ok(updated) => {
                    term_map.insert(addr, updated);
                }
                Err(e) if e.is_not_found() => {
                    term_map.remove(&addr);
                }
                Err(e) => return Err(e.to_string()),
            }
        }

        *self.terms.write().unwrap() = term_map;
        self.close_orphans();
        Ok(())
    }

    fn close_orphans(&self) {
        // A swarm waits for its main agent to come back.
        let in_swarms = self.swarm_agents(None);
        let orphans: Vec<TermRecord> = {
            let terms = self.terms.read().unwrap();
            let mut live_mains = BTreeSet::new();
            let mut live_panes = BTreeSet::new();
            for (addr, rec) in terms.iter() {
                if !rec.state.is_empty() && rec.state != "live" {
                    continue;
                }
                live_panes.insert(addr.as_str());
                if let Some(a) = to_agent_record(rec) {
                    if a.tier == "main" {
                        live_mains.insert(a.id);
                    }
                }
            }
            let mut found = Vec::new();
            for rec in terms.values() {
                if rec.backend_kind() != KIND_HERDR {
                    continue;
                }
                if !rec.state.is_empty() && rec.state != "live" {
                    continue;
                }
                if rec.labels.get(LABEL_TIER).map(String::as_str) != Some("sub") {
                    continue;
                }
                if rec.labels.get(LABEL_ID).is_some_and(|id| in_swarms.contains(id)) {
                    continue;
                }
                let Some(parent_pane) = rec.labels.get(LABEL_PARENT_PANE).filter(|s| !s.is_empty())
                else {
                    continue;
                };
                let parent_id = rec.labels.get(LABEL_PARENT).map(String::as_str).unwrap_or("");
                let parent_addr = format_herdr_addr(&rec.session, parent_pane);
                if !live_panes.contains(parent_addr.as_str())
                    || (!parent_id.is_empty() && !live_mains.contains(parent_id))
                {
                    found.push(rec.clone());
                }
            }
            found
        };

        for rec in orphans {
            let sub_id = rec.labels.get(LABEL_ID).map(String::as_str).unwrap_or("");
            self.finalize_orphan_turn(sub_id);
            let _ = self.kill_and_remove(&rec.address);
            self.terms.write().unwrap().remove(&rec.address);
            (self.log)(&format!(
                "closed orphan herdr subagent id={sub_id} addr={}",
                rec.address
            ));
        }
    }

    pub(crate) fn kill_and_remove(&self, addr: &str) -> Result<(), String> {
        if let Err(e) = self.backend.kill(addr) {
            if !e.is_not_found() && !e.is_finished() {
                return Err(e.to_string());
            }
        }
        for _ in 0..15 {
            match self.backend.remove(addr) {
                Ok(()) => return Ok(()),
                Err(e) if e.is_not_found() => return Ok(()),
                Err(_) => thread::sleep(Duration::from_millis(200)),
            }
        }
        Ok(())
    }

    fn adopt_address(&self, addr: &str) -> Result<(), String> {
        let _guard = self.adopt_mu.lock().unwrap();
        let fresh = match self.backend.get(addr) {
            Ok(r) => r,
            Err(e) if e.is_not_found() => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        if !needs_adoption(&fresh) {
            self.terms
                .write()
                .unwrap()
                .insert(addr.to_string(), fresh);
            return Ok(());
        }

        let mut snapshot = self.terms.read().unwrap().clone();
        snapshot.insert(addr.to_string(), fresh.clone());

        let updated = match self.adopt_one_locked(fresh, &snapshot) {
            Ok(u) => u,
            Err(e) if e.is_not_found() => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        self.terms
            .write()
            .unwrap()
            .insert(addr.to_string(), updated);
        Ok(())
    }

    fn adopt_one_locked(
        &self,
        mut rec: TermRecord,
        all: &BTreeMap<String, TermRecord>,
    ) -> Result<TermRecord, crate::backend::BackendError> {
        let kind = detect_kind(&rec);
        let mut labels = BTreeMap::new();
        // The identity a different CLI in the same pane replaces, for the log.
        let mut replaced = String::new();
        if stale_herdr_identity(&rec) {
            // Replace all fields in one write, including managed/subagent metadata.
            for key in rec.labels.keys().filter(|k| k.starts_with("huddle.")) {
                labels.insert(key.clone(), String::new());
            }
            replaced = format!(
                "id={} kind={}",
                rec.labels.get(LABEL_ID).map(String::as_str).unwrap_or(""),
                rec.labels.get(LABEL_KIND).map(String::as_str).unwrap_or("")
            );
        }
        if kind.is_empty() {
            self.backend.set_labels(&rec.address, &labels)?;
            rec.labels.retain(|key, _| !labels.contains_key(key));
            if !replaced.is_empty() {
                (self.log)(&format!(
                    "cleared terminal={} {replaced}: the pane now runs {}, which huddle does not support",
                    rec.address,
                    rec.status_app.trim()
                ));
            }
            return Ok(rec);
        }

        let cwd = rec.folder().to_string();
        let project = project_root(&cwd);

        let mut taken = BTreeSet::new();
        for (addr, other) in all {
            if addr == &rec.address {
                continue;
            }
            if !other.state.is_empty() && other.state != "live" {
                continue;
            }
            if let Some(a) = to_agent_record(other) {
                if !a.id.is_empty() {
                    taken.insert(a.id);
                }
            }
        }

        // Which of the names used here before is this agent's, if any, only the
        // agent can tell: `lost_name_notice` asks it.
        let agent_id = self.default_main_id(&project, kind, taken);

        labels.insert(LABEL_ID.to_string(), agent_id.clone());
        labels.insert(LABEL_TIER.to_string(), "main".to_string());
        labels.insert(LABEL_KIND.to_string(), kind.to_string());
        labels.insert(LABEL_PROJECT.to_string(), project.clone());
        labels.insert(LABEL_CHARTER.to_string(), String::new());
        labels.insert(LABEL_DOING.to_string(), String::new());
        if rec.backend_kind() == KIND_HERDR {
            labels.insert(
                LABEL_HERDR_AGENT.to_string(),
                rec.local_address().to_string(),
            );
        }

        self.backend.set_labels(&rec.address, &labels)?;

        for (k, v) in labels {
            if v.is_empty() {
                rec.labels.remove(&k);
            } else {
                rec.labels.insert(k, v);
            }
        }
        (self.log)(&format!(
            "adopted terminal={} id={agent_id} kind={kind} project={project}{}",
            rec.address,
            if replaced.is_empty() { String::new() } else { format!(" replacing {replaced}") }
        ));
        Ok(rec)
    }

    pub(crate) fn remembered_charter(&self, agent_id: &str) -> String {
        if self.mains_path.as_os_str().is_empty() {
            return String::new();
        }
        let _guard = self.mains_mu.lock().unwrap();
        let data = read_mains_map(&self.mains_path);
        data.get(agent_id)
            .map(|e| e.charter.clone())
            .unwrap_or_default()
    }

    fn remember_charter(&self, agent_id: &str, charter: &str) -> Result<(), String> {
        if self.mains_path.as_os_str().is_empty() {
            return Ok(());
        }
        let _guard = self.mains_mu.lock().unwrap();
        let mut data = read_mains_map(&self.mains_path);
        if data
            .get(agent_id)
            .is_some_and(|cur| cur.charter == charter)
        {
            return Ok(());
        }
        let entry = data.entry(agent_id.to_string()).or_default();
        entry.charter = charter.to_string();
        entry.updated = now_unix_f64();
        write_mains_map(&self.mains_path, &data)
    }

    /// Whether the agent named `id` chose that name.
    pub(crate) fn has_chosen_name(&self, id: &str) -> bool {
        if self.mains_path.as_os_str().is_empty() {
            return false;
        }
        let _guard = self.mains_mu.lock().unwrap();
        read_mains_map(&self.mains_path)
            .get(id)
            .is_some_and(|e| e.named)
    }

    /// The name for a main agent that has not chosen one: its project and CLI,
    /// with a number when a live agent has that name or an agent chose it before.
    pub(crate) fn default_main_id(
        &self,
        project: &str,
        kind: &str,
        mut taken: BTreeSet<String>,
    ) -> String {
        if !self.mains_path.as_os_str().is_empty() {
            let _guard = self.mains_mu.lock().unwrap();
            let chosen = read_mains_map(&self.mains_path).into_iter().filter(|(_, e)| e.named);
            taken.extend(chosen.map(|(id, _)| id));
        }
        unique_main_id(&main_id(project, kind), &taken)
    }

    /// Records that `agent` chose `new_id`. The name comes with the charter
    /// kept for it when the agent has none; returns the charter.
    pub(crate) fn remember_name(&self, agent: &AgentRecord, new_id: &str) -> Result<String, String> {
        if self.mains_path.as_os_str().is_empty() {
            return Ok(agent.charter.clone());
        }
        let _guard = self.mains_mu.lock().unwrap();
        let mut data = read_mains_map(&self.mains_path);
        let mut default = agent.id.clone();
        // An unnamed agent can have the default name of an earlier one, whose
        // charter stays.
        if data
            .get(&agent.id)
            .is_some_and(|e| e.named || e.charter == agent.charter)
        {
            let old = data.remove(&agent.id).unwrap();
            if old.named {
                default = old.default;
            }
        } else if let Some(e) = data.get(new_id).filter(|e| e.named) {
            default = e.default.clone();
        }
        let charter = match data.get(new_id) {
            Some(e) if agent.charter.is_empty() => e.charter.clone(),
            _ => agent.charter.clone(),
        };
        data.insert(
            new_id.to_string(),
            MainMemoryEntry {
                charter: charter.clone(),
                updated: now_unix_f64(),
                named: true,
                default,
            },
        );
        write_mains_map(&self.mains_path, &data)?;
        Ok(charter)
    }

    /// Asks a main agent that has no name whether it had one of those used in
    /// its project with its CLI before. Restarting herdr loses an agent's name,
    /// while its conversation goes on. Empty when there is nothing to ask.
    pub fn lost_name_notice(&self, agent: &AgentRecord) -> String {
        if agent.tier != "main" || self.mains_path.as_os_str().is_empty() {
            return String::new();
        }
        let base = main_id(&agent.project, &agent.kind);
        let live: BTreeSet<String> =
            self.list_mains_in("").into_iter().map(|a| a.id).filter(|id| *id != agent.id).collect();
        let mut names: Vec<(String, MainMemoryEntry)> = {
            let _guard = self.mains_mu.lock().unwrap();
            let data = read_mains_map(&self.mains_path);
            if data.get(&agent.id).is_some_and(|e| e.named) {
                return String::new();
            }
            data.into_iter()
                .filter(|(id, e)| e.belongs_to(id, &base) && !live.contains(id))
                .filter(|(id, e)| *id != agent.id || e.charter != agent.charter)
                .collect()
        };
        if names.is_empty() {
            return String::new();
        }
        names.sort_by(|a, b| b.1.updated.total_cmp(&a.1.updated));
        names.truncate(8);
        lost_name_text(&agent.id, names.iter().map(|(id, e)| (id.as_str(), e.charter.as_str())))
    }

    /// `lost_name_notice` for the agent running a huddle command.
    pub fn lost_name_notice_for(&self, from: &FromInfo) -> String {
        self.resolve_caller(from)
            .map(|c| self.lost_name_notice(&c))
            .unwrap_or_default()
    }

    /// Refuses a main agent's first message or subagent until it has chosen a
    /// name and said what it is doing, so others know who is asking.
    pub(crate) fn require_introduction(
        &self,
        caller: &AgentRecord,
        refused: &str,
    ) -> Result<(), HubError> {
        if caller.tier != "main" {
            return Ok(());
        }
        let named = self.has_chosen_name(&caller.id);
        let doing = !caller.doing.trim().is_empty();
        let fix = match (named, doing) {
            (true, true) => return Ok(()),
            (false, false) => "pick a name for this session and say what you are doing:\n  huddle me --name <name> --doing \"<what you are working on>\"",
            (false, true) => "pick a name for this session:\n  huddle me --name <name>",
            (true, false) => "say what you are doing:\n  huddle me --doing \"<what you are working on>\"",
        };
        let now = if named {
            String::new()
        } else {
            let lost = self.lost_name_notice(caller);
            if lost.is_empty() {
                format!("\nYou are {}, the name huddle gave you.", caller.id)
            } else {
                format!("\n{lost}")
            }
        };
        Err(HubError::refused(format!(
            "{refused}: other agents should know who they are dealing with. First {fix}{now}\nThen try again."
        )))
    }

    /// Gives main agent `target` the name it chose. Its queued messages and
    /// open questions move with it. Refused while it has subagents, whose
    /// names carry their parent's.
    pub(crate) fn rename_main(&self, target: &AgentRecord, name: &str) -> Result<String, HubError> {
        if target.tier != "main" {
            return Err(HubError::refused(
                "a subagent keeps the name it was started with",
            ));
        }
        let new_id = trim_cap(&slug(name), 40);
        if name.trim().is_empty() || new_id.is_empty() {
            return Err(HubError::refused(format!("invalid agent name {name:?}")));
        }
        let old_id = target.id.clone();
        let _no_spawn = self.spawning.lock().unwrap();
        if new_id != old_id
            && !old_id.is_empty()
            && (!self.list_subs_in(&old_id, "").is_empty() || !self.swarm_agents(Some(&old_id)).is_empty())
        {
            return Err(HubError::refused(format!(
                "{old_id} has subagents; they have to be destroyed first (huddle ls, huddle channel, huddle destroy)"
            )));
        }
        let others: BTreeSet<String> = self
            .terms
            .read()
            .unwrap()
            .values()
            .filter_map(to_agent_record)
            .map(|a| a.id)
            .filter(|id| id != &old_id)
            .collect();
        if others.contains(&new_id) {
            return Err(HubError::refused(format!("the name {new_id} is taken")));
        }
        if new_id != old_id {
            let mut labels = BTreeMap::new();
            labels.insert(LABEL_ID.to_string(), new_id.clone());
            self.backend
                .set_labels(&target.terminal, &labels)
                .map_err(|e| HubError::Internal(e.to_string()))?;
            if let Some(rec) = self.terms.write().unwrap().get_mut(&target.terminal) {
                rec.labels.insert(LABEL_ID.to_string(), new_id.clone());
            }
            self.move_swarm(&old_id, &new_id);
            self.move_deliveries(&old_id, &new_id);
            self.move_questions(&old_id, &new_id);
        }
        let charter = self
            .remember_name(target, &new_id)
            .map_err(HubError::Internal)?;
        if charter != target.charter {
            let labels = BTreeMap::from([(LABEL_CHARTER.to_string(), charter.clone())]);
            self.backend
                .set_labels(&target.terminal, &labels)
                .map_err(|e| HubError::Internal(e.to_string()))?;
            if let Some(rec) = self.terms.write().unwrap().get_mut(&target.terminal) {
                rec.labels.extend(labels);
            }
        }
        (self.log)(&format!("renamed {old_id} to {new_id}"));
        Ok(new_id)
    }

    /// Points queued messages for and from `old` at `new`.
    fn move_deliveries(&self, old: &str, new: &str) {
        let mut qs = self.q_mu.lock().unwrap();
        for tq in qs.queues.values_mut() {
            for it in tq.items.iter_mut() {
                if it.sender == old {
                    it.sender = new.to_string();
                }
            }
        }
        if let Some(mut tq) = qs.queues.remove(old) {
            for it in tq.items.iter_mut() {
                it.target_id = new.to_string();
            }
            if let Some(mut existing) = qs.queues.remove(new) {
                existing.items.extend(tq.items.drain(..));
                if existing.running {
                    tq = existing;
                } else {
                    // The worker of the old name serves both.
                    tq.items = existing.items;
                }
            }
            tq.wake.notify();
            qs.queues.insert(new.to_string(), tq);
        }
        if let Err(e) = self.persist_deliveries_locked(&qs) {
            (self.log)(&format!("persist deliveries after renaming {old} failed: {e}"));
        }
    }

    /// Points open questions asked by or of `old` at `new`.
    fn move_questions(&self, old: &str, new: &str) {
        if self.questions_dir.as_os_str().is_empty() {
            return;
        }
        let _qs = self.q_mu.lock().unwrap();
        let Ok(entries) = fs::read_dir(&self.questions_dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let Some(qid) = name.to_str().and_then(|n| n.strip_suffix(".json")) else {
                continue;
            };
            let Ok(mut q) = self.load_question_locked(qid) else {
                continue;
            };
            if q.reply.is_some() || (q.to != old && q.from != old) {
                continue;
            }
            if q.to == old {
                q.to = new.to_string();
            }
            if q.from == old {
                q.from = new.to_string();
            }
            let _ = self.save_question_locked(&q);
        }
    }

    // --- Persisted Delivery Queue (port of internal/hub/delivery.go) ---

    fn load_and_start_deliveries(self: &Arc<Self>) {
        if self.deliveries_path.as_os_str().is_empty() {
            return;
        }
        let Ok(raw) = fs::read_to_string(&self.deliveries_path) else {
            return;
        };
        let Ok(Value::Array(arr)) = json::from_str::<Value>(&raw) else {
            return;
        };
        let mut items = Vec::with_capacity(arr.len());
        for v in arr.iter() {
            if let Value::Object(o) = v {
                items.push(DeliveryItem::from_obj(o));
            }
        }
        if items.is_empty() {
            return;
        }
        let count = items.len();
        let mut to_spawn: Vec<(String, Arc<WakeSignal>)> = Vec::new();
        {
            let mut qs = self.q_mu.lock().unwrap();
            for it in items {
                let tq = qs
                    .queues
                    .entry(it.target_id.clone())
                    .or_insert_with(TargetQueue::new);
                tq.items.push_back(it);
            }
            for (target_id, tq) in qs.queues.iter_mut() {
                if tq.has_loud() && !tq.running {
                    tq.running = true;
                    to_spawn.push((target_id.clone(), Arc::clone(&tq.wake)));
                }
            }
        }
        for (target_id, wake) in to_spawn {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || hub.run_target_worker(target_id, wake)));
        }
        (self.log)(&format!(
            "resumed {count} persisted pending delivery item(s)"
        ));
    }

    fn persist_deliveries_locked(&self, qs: &QueueState) -> Result<(), String> {
        if self.deliveries_path.as_os_str().is_empty() {
            return Ok(());
        }
        let mut arr = Array::new();
        for tq in qs.queues.values() {
            for item in &tq.items {
                arr.push(item.to_value());
            }
        }
        let encoded = format!("{}\n", json::to_string(&Value::Array(arr)));
        atomic_write_private(&self.deliveries_path, encoded.as_bytes())
    }

    /// Queues a notice for an agent: a reply to its question or news of its
    /// subagent. It shares a prompt with the other agent messages waiting.
    pub fn enqueue(
        self: &Arc<Self>,
        target_id: &str,
        target_addr: &str,
        text: &str,
    ) -> Result<(), String> {
        let item = new_delivery(target_id, target_addr, text, None, true);
        self.enqueue_item(item, false).map(|_| ())
    }

    /// Queues news of subagent `sub_id`, or of a channel, for whoever hears of it:
    /// how `turn` ended, `NEWS_DIALOG` or `NEWS`. What it said earlier stays, since
    /// each may hold an answer; only a dialog still waiting to be told is stale.
    pub(crate) fn enqueue_sub_notice(
        self: &Arc<Self>,
        parent: &str,
        addr: &str,
        sub_id: &str,
        turn: i64,
        text: &str,
    ) -> Result<(), String> {
        self.withdraw_waiting(parent, sub_id, Some(NEWS_DIALOG));
        let mut item = new_delivery(parent, addr, text, None, true);
        item.sender = sub_id.to_string();
        item.turn = turn;
        item.channels = self.turn_channels(sub_id);
        self.enqueue_all(vec![item])
    }

    /// Queues items for several agents as one change of the queue file. Each is
    /// added to what waits already, whoever sent it.
    pub(crate) fn enqueue_all(self: &Arc<Self>, items: Vec<DeliveryItem>) -> Result<(), String> {
        let mut to_spawn: Vec<(String, Arc<WakeSignal>)> = Vec::new();
        let saved = {
            let mut qs = self.q_mu.lock().unwrap();
            for item in items {
                let target_id = item.target_id.clone();
                let tq = qs
                    .queues
                    .entry(target_id.clone())
                    .or_insert_with(TargetQueue::new);
                tq.items.push_back(item);
                if tq.running {
                    tq.wake.notify();
                } else if tq.has_loud() {
                    tq.running = true;
                    to_spawn.push((target_id, Arc::clone(&tq.wake)));
                }
            }
            self.persist_deliveries_locked(&qs)
        };
        for (target_id, wake) in to_spawn {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || hub.run_target_worker(target_id, wake)));
        }
        saved
    }

    /// The channels that the messages waiting to start a turn of `target_id` count
    /// for.
    pub(crate) fn waiting_channels(&self, target_id: &str) -> Vec<String> {
        let qs = self.q_mu.lock().unwrap();
        let items = qs.queues.get(target_id).into_iter().flat_map(|tq| tq.items.iter());
        items.filter(|i| !i.quiet).flat_map(|i| i.channels.iter().cloned()).collect()
    }

    /// Takes the items that wait for `target_id` and that `which` names off its
    /// queue. What is being typed in stays.
    pub(crate) fn drop_waiting(
        &self,
        target_id: &str,
        which: impl Fn(&DeliveryItem) -> bool,
    ) -> Vec<DeliveryItem> {
        let mut qs = self.q_mu.lock().unwrap();
        let Some(tq) = qs.queues.get_mut(target_id) else {
            return Vec::new();
        };
        let sending = &tq.sending;
        let (dropped, kept): (Vec<_>, Vec<_>) =
            tq.items.drain(..).partition(|i| !sending.contains(&i.id) && which(i));
        tq.items = kept.into();
        if dropped.is_empty() {
            return dropped;
        }
        tq.wake.notify();
        if let Err(e) = self.persist_deliveries_locked(&qs) {
            (self.log)(&format!("persist deliveries of {target_id} failed: {e}"));
        }
        dropped
    }

    /// Withdraws the news of `sender` still waiting for `target_id`: that of one
    /// turn and of a dialog, or all of it.
    pub(crate) fn withdraw_waiting(&self, target_id: &str, sender: &str, turn: Option<i64>) {
        self.drop_waiting(target_id, |i| {
            i.sender == sender && turn.is_none_or(|n| i.turn == n || i.turn == NEWS_DIALOG)
        });
    }

    /// The news of `ids` waiting for `from`, which is gone, goes to `to`.
    pub(crate) fn pass_on_news(self: &Arc<Self>, from: &str, to: &str, ids: &[String]) {
        let mut items = self.drop_waiting(from, |i| ids.contains(&i.sender));
        let addr = self.current_addr_for_target(to, "");
        for i in &mut items {
            i.target_id = to.to_string();
            i.target_addr = addr.clone();
        }
        if let Err(e) = self.enqueue_all(items) {
            (self.log)(&format!("pass the news of {from} on failed: {e}"));
        }
    }

    /// The news waiting for `target_id`, to go along with a prompt from its parent.
    pub(crate) fn take_news(&self, target_id: &str) -> String {
        let mut qs = self.q_mu.lock().unwrap();
        let Some(tq) = qs.queues.get_mut(target_id) else {
            return String::new();
        };
        let (news, kept): (Vec<_>, Vec<_>) = tq.items.drain(..).partition(|i| i.quiet);
        tq.items = kept.into();
        if news.is_empty() {
            return String::new();
        }
        if let Err(e) = self.persist_deliveries_locked(&qs) {
            (self.log)(&format!("persist deliveries of {target_id} failed: {e}"));
        }
        batch_text(&news, None)
    }

    /// The line every huddle command of an agent ends with while messages
    /// wait for it, empty when none do.
    pub fn inbox_notice(&self, from: &FromInfo) -> String {
        let Some(caller) = self.resolve_caller(from) else {
            return String::new();
        };
        let qs = self.q_mu.lock().unwrap();
        let n = qs
            .queues
            .get(&caller.id)
            .map_or(0, |tq| tq.items.iter().filter(|i| !i.quiet && tq.takeable(i)).count());
        match n {
            0 => String::new(),
            1 => "[huddle] 1 message waits for you until you are idle. Read it now: huddle inbox".to_string(),
            n => format!("[huddle] {n} messages wait for you until you are idle. Read them now: huddle inbox"),
        }
    }

    /// What `items` make of the turn of `id` that they start or go into: the
    /// channels it counts for, and who asked for it. That is the main agent when
    /// something it sent is among them. News of an agent that `id` started itself
    /// belongs to the work `id` did for whoever started it.
    fn made_by(&self, id: &str, items: &[DeliveryItem]) -> (Vec<String>, Vec<String>) {
        let main = crate::subagents::main_of(id);
        let (mut channels, mut asked) = (Vec::new(), Vec::new());
        for i in items.iter().filter(|i| !i.quiet) {
            crate::swarm::add(&mut channels, &i.channels);
            if i.sender == main {
                crate::swarm::add(&mut asked, &[main.to_string()]);
            } else if i.sender.contains('/') {
                crate::swarm::add(&mut asked, &[self.parent_now(id, main)]);
            }
        }
        (channels, asked)
    }

    /// Takes the messages waiting for the caller off its queue and returns
    /// them as they would have been typed in. They are not typed in later.
    pub fn inbox(&self, from: &FromInfo) -> Result<InboxResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self
            .resolve_caller(from)
            .ok_or_else(|| self.caller_error(from))?;
        let taken: Vec<DeliveryItem> = {
            let mut qs = self.q_mu.lock().unwrap();
            let Some(tq) = qs.queues.get_mut(&caller.id) else {
                return Ok(InboxResult { count: 0, text: String::new() });
            };
            let before = tq.items.clone();
            let (taken, kept): (Vec<_>, Vec<_>) =
                before.iter().cloned().partition(|i| tq.takeable(i));
            if taken.is_empty() {
                return Ok(InboxResult { count: 0, text: String::new() });
            }
            tq.items = kept.into();
            tq.wake.notify();
            if let Err(e) = self.persist_deliveries_locked(&qs) {
                qs.queues.get_mut(&caller.id).unwrap().items = before;
                return Err(HubError::Internal(e));
            }
            taken
        };
        let (counts, asked) = self.made_by(&caller.id, &taken);
        self.turn_counts_also(&caller.id, &counts, &asked);
        let ids: Vec<&str> = taken.iter().map(|i| i.id.as_str()).collect();
        (self.log)(&format!("taken id={} to={} by huddle inbox", ids.join(","), caller.id));
        Ok(InboxResult {
            count: taken.len() as i64,
            text: batch_text(&taken, None),
        })
    }

    /// Queues a message from the user (their terminal or a desktop app). It
    /// reaches the agent in a prompt of its own.
    pub fn enqueue_with_op(
        self: &Arc<Self>,
        target_id: &str,
        target_addr: &str,
        text: &str,
        op_id: Option<String>,
    ) -> Result<(), String> {
        let item = new_delivery(target_id, target_addr, text, op_id, false);
        self.enqueue_item(item, false).map(|_| ())
    }

    /// Queues `item`. An agent has at most one message waiting for each target:
    /// while one is, a new one takes its place when `replace` is set and is not
    /// queued otherwise. A message already being typed in no longer counts as
    /// waiting.
    fn enqueue_item(self: &Arc<Self>, item: DeliveryItem, replace: bool) -> Result<Queued, String> {
        let target_id = item.target_id.clone();
        let by = item.qid.clone();
        let outcome;
        let spawn_wake: Option<Arc<WakeSignal>>;
        {
            let mut qs = self.q_mu.lock().unwrap();
            let tq = qs
                .queues
                .entry(target_id.clone())
                .or_insert_with(TargetQueue::new);
            let waiting = tq.waiting_from(&item.sender);
            let at = match waiting {
                Some(i) if !replace => return Ok(Queued::Waiting(tq.items[i].clone())),
                Some(i) => {
                    outcome = Queued::Replaced(std::mem::replace(&mut tq.items[i], item));
                    i
                }
                None => {
                    tq.items.push_back(item);
                    outcome = Queued::Added;
                    tq.items.len() - 1
                }
            };
            if let Err(e) = self.persist_deliveries_locked(&qs) {
                let tq = qs.queues.get_mut(&target_id).unwrap();
                match outcome {
                    Queued::Replaced(old) => tq.items[at] = old,
                    _ => {
                        tq.items.pop_back();
                    }
                }
                return Err(e);
            }
            // A replaced question never reached its target: drop it, and end a
            // `huddle ask` still waiting for its reply.
            if let Queued::Replaced(old) = &outcome {
                if !old.qid.is_empty() {
                    if let Some(w) = qs.waiters.remove(&old.qid) {
                        w.deliver(Err(by));
                    }
                    if !self.questions_dir.as_os_str().is_empty() {
                        self.forget_question(&old.qid);
                    }
                }
            }
            let tq = qs.queues.get_mut(&target_id).unwrap();
            if !tq.running {
                tq.running = true;
                spawn_wake = Some(Arc::clone(&tq.wake));
            } else {
                tq.wake.notify();
                spawn_wake = None;
            }
        }

        if let Some(wake) = spawn_wake {
            let hub = Arc::clone(self);
            crate::util::spawn_thread(Box::new(move || hub.run_target_worker(target_id, wake)));
        }
        Ok(outcome)
    }

    /// The refusal for a message not queued because `old`, from the same
    /// sender, is still waiting.
    fn waiting_refusal(old: &DeliveryItem, verb: &str) -> HubError {
        let to = &old.target_id;
        let what = if old.qid.is_empty() { "message" } else { "question" };
        let body = old.text.split_once("\n\n").map_or(old.text.as_str(), |(_, b)| b);
        HubError::refused(format!(
            "not sent: your earlier {what} to {to} has not been delivered yet (waiting {}). It says:\n\n{body}\n\nTo send one message in its place: huddle {verb} --replace {to} …",
            fmt_wait(now_unix_f64() - old.queued)
        ))
    }

    fn wake_terminal(&self, addr: &str) {
        let matched_id = self
            .terms
            .read()
            .unwrap()
            .get(addr)
            .and_then(|r| r.labels.get(LABEL_ID))
            .cloned()
            .unwrap_or_default();

        let qs = self.q_mu.lock().unwrap();
        for (target_id, tq) in &qs.queues {
            if !matched_id.is_empty() && target_id == &matched_id {
                tq.wake.notify();
            } else if tq.items.front().is_some_and(|i| i.target_addr == addr) {
                tq.wake.notify();
            }
        }
        drop(qs);
        self.wake_sub_turn_by_addr(addr);
        self.wake_ops_by_addr(addr);
    }

    pub fn wake_all_deliveries(&self) {
        let qs = self.q_mu.lock().unwrap();
        for tq in qs.queues.values() {
            tq.wake.notify();
        }
    }

    fn run_target_worker(self: Arc<Self>, mut target_id: String, wake: Arc<WakeSignal>) {
        loop {
            let item = {
                let mut qs = self.q_mu.lock().unwrap();
                match worker_queue(&mut qs, &mut target_id, &wake) {
                    Some(tq) if tq.has_loud() => {
                        tq.items.iter().find(|i| !i.quiet).unwrap().clone()
                    }
                    Some(tq) => {
                        tq.running = false;
                        return;
                    }
                    None => return,
                }
            };

            if self.stop.load(Ordering::Relaxed) {
                let mut qs = self.q_mu.lock().unwrap();
                if let Some(tq) = worker_queue(&mut qs, &mut target_id, &wake) {
                    tq.running = false;
                }
                return;
            }

            let (sent, done) = match self.deliver_one(&item, &wake) {
                DeliveryOutcome::Sent(ids) => (true, ids),
                DeliveryOutcome::Dropped => (false, vec![item.id.clone()]),
                DeliveryOutcome::Interrupted => {
                    let mut qs = self.q_mu.lock().unwrap();
                    if let Some(tq) = worker_queue(&mut qs, &mut target_id, &wake) {
                        tq.sending.clear();
                        tq.running = false;
                    }
                    return;
                }
            };

            let more = {
                let mut qs = self.q_mu.lock().unwrap();
                let mut persist_err = None;
                let more = if let Some(tq) = worker_queue(&mut qs, &mut target_id, &wake) {
                    tq.sending.clear();
                    let n = tq.items.len();
                    tq.items.retain(|i| !done.contains(&i.id));
                    if tq.items.len() != n {
                        if let Err(e) = self.persist_deliveries_locked(&qs) {
                            persist_err = Some(e);
                        }
                    }
                    qs.queues
                        .get(&target_id)
                        .is_some_and(TargetQueue::has_loud)
                } else {
                    false
                };
                if let Some(e) = persist_err {
                    (self.log)(&format!("persist deliveries after {} failed: {e}", item.id));
                }
                more
            };

            if sent && more {
                if !sleep_interruptible(&self.stop, 500) {
                    let mut qs = self.q_mu.lock().unwrap();
                    if let Some(tq) = worker_queue(&mut qs, &mut target_id, &wake) {
                        tq.running = false;
                    }
                    return;
                }
            }
        }
    }

    fn deliver_one(self: &Arc<Self>, item: &DeliveryItem, wake: &WakeSignal) -> DeliveryOutcome {
        let op_id = item
            .op_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        // Once the message has waited a minute, the log says why it still
        // waits: again when the reason changes, else every half hour.
        let mut noted: Option<(String, Instant)> = None;
        let mut note_wait = |addr: &str, why: String| {
            let waited = now_unix_f64() - item.queued;
            if item.queued <= 0.0 || waited < 60.0 {
                return;
            }
            if noted
                .as_ref()
                .is_some_and(|(w, at)| *w == why && at.elapsed() < Duration::from_secs(1800))
            {
                return;
            }
            (self.log)(&format!(
                "delivery waiting id={} to={} addr={addr} for {}: {why}",
                item.id,
                item.target_id,
                fmt_wait(waited)
            ));
            noted = Some((why, Instant::now()));
        };
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return DeliveryOutcome::Interrupted;
            }
            // Its old address may be another agent's by now. Looked at before the
            // queue, which `destroy_all` empties before the swarm goes.
            let away = op_id.is_none()
                && self.has_swarm(&item.target_id)
                && self.agent_named(&item.target_id).is_none();
            // The agent took it with `huddle inbox`, or it was withdrawn or
            // replaced: the worker goes on with whatever waits now.
            let queued = self
                .q_mu
                .lock()
                .unwrap()
                .queues
                .get(&item.target_id)
                .is_some_and(|tq| tq.items.iter().any(|i| i.id == item.id));
            if !queued {
                return DeliveryOutcome::Sent(Vec::new());
            }

            // A subagent gets no message in the middle of a turn huddle follows.
            if op_id.is_none() && self.has_active_turn(&item.target_id) {
                note_wait(&item.target_addr, "its turn runs".to_string());
                if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                    return DeliveryOutcome::Interrupted;
                }
                continue;
            }

            let addr = if away {
                String::new()
            } else {
                self.current_addr_for_target(&item.target_id, &item.target_addr)
            };
            if addr.is_empty() {
                if self.comes_back(item, &addr, "target terminal unknown") {
                    note_wait(&addr, "it is not running".to_string());
                    if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                        return DeliveryOutcome::Interrupted;
                    }
                    continue;
                }
                return DeliveryOutcome::Dropped;
            }

            let rec = match self.backend.get(&addr) {
                Ok(r) => r,
                Err(e) => {
                    if self.stop.load(Ordering::Relaxed) {
                        return DeliveryOutcome::Interrupted;
                    }
                    if e.is_not_found() || e.is_finished() {
                        if !self.comes_back(item, &addr, "target is gone") {
                            return DeliveryOutcome::Dropped;
                        }
                        if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                            return DeliveryOutcome::Interrupted;
                        }
                        continue;
                    }
                    (self.log)(&format!(
                        "delivery check failed id={} to={} addr={addr}: {e}",
                        item.id, item.target_id
                    ));
                    if !wake.wait_timeout(&self.stop, Duration::from_millis(1500)) {
                        return DeliveryOutcome::Interrupted;
                    }
                    continue;
                }
            };

            if !rec.state.is_empty() && rec.state != "live" {
                if !self.comes_back(item, &addr, "target finished") {
                    return DeliveryOutcome::Dropped;
                }
                if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                    return DeliveryOutcome::Interrupted;
                }
                continue;
            }

            if !rec.has_status || !matches!(rec.status_state.as_str(), "idle" | "done" | "error") {
                note_wait(
                    &addr,
                    if rec.has_status {
                        format!("its status is {}", rec.status_state)
                    } else {
                        "it reports no status".to_string()
                    },
                );
                if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                    return DeliveryOutcome::Interrupted;
                }
                continue;
            }

            let tier = rec.labels.get(LABEL_TIER).map(String::as_str);
            if rec.backend_kind() == KIND_HERDR && (tier == Some("main") || op_id.is_none()) {
                if let Ok(ansi) = self.backend.read_ansi(&addr) {
                    if !screen::input_empty(&ansi) {
                        note_wait(&addr, "its input box has text in it".to_string());
                        if !wake.wait_timeout(&self.stop, Duration::from_secs(2)) {
                            return DeliveryOutcome::Interrupted;
                        }
                        continue;
                    }
                }
            }

            let screen = self.backend.read(&addr, 0).unwrap_or_default();
            // Tries so far without a turn in between.
            let mut tries = 0;
            let mut hold = false;
            if let Some(TargetQueue { missed: Some(m), .. }) =
                self.q_mu.lock().unwrap().queues.get(&item.target_id)
            {
                hold = !m.retry_due(rec.turn, &screen);
                if m.turn == rec.turn {
                    tries = m.tries;
                }
            }
            if hold {
                note_wait(&addr, format!("it did not take the text (tries: {tries})"));
                if !wake.wait_timeout(&self.stop, Duration::from_secs(2)) {
                    return DeliveryOutcome::Interrupted;
                }
                continue;
            }

            if op_id.is_none() && tier == Some("sub") {
                match self.wake_with_batch(item, &addr, &screen) {
                    Woken::Started(ids) => {
                        if let Some(tq) = self.q_mu.lock().unwrap().queues.get_mut(&item.target_id) {
                            tq.missed = None;
                        }
                        return DeliveryOutcome::Sent(ids);
                    }
                    Woken::Exited => return DeliveryOutcome::Dropped,
                    Woken::Cancelled => return DeliveryOutcome::Interrupted,
                    Woken::Busy => {}
                    Woken::Failed(e) => {
                        (self.log)(&format!(
                            "delivery failed id={} to={} addr={addr}: {e}",
                            item.id, item.target_id
                        ));
                        let missed = Missed {
                            tries: tries + 1,
                            at: Instant::now(),
                            turn: rec.turn,
                            screen: self.backend.read(&addr, 0).unwrap_or_default(),
                        };
                        if let Some(tq) = self.q_mu.lock().unwrap().queues.get_mut(&item.target_id) {
                            tq.sending.clear();
                            tq.missed = Some(missed);
                        }
                    }
                }
                if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                    return DeliveryOutcome::Interrupted;
                }
                continue;
            }

            let base_turn = rec.turn;
            let was_error = rec.status_state == "error";
            let if_status = if rec.status_state == "idle" {
                "idle"
            } else {
                ""
            };
            // Everything waiting from agents goes in one prompt; a message from the
            // user goes alone.
            let batch = self.take_batch(&item.target_id);
            let Some(first) = batch.first() else {
                return DeliveryOutcome::Sent(Vec::new());
            };
            let op_id = first
                .op_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let ids: Vec<String> = batch.iter().map(|i| i.id.clone()).collect();
            let lost_name = self
                .agent_at(&addr)
                .map(|a| self.lost_name_notice(&a))
                .filter(|n| !n.is_empty());
            let text = batch_text(&batch, lost_name);
            match self.backend.send(&addr, &text, if_status) {
                Ok(()) => {
                    // A request from a desktop app follows its turn itself and
                    // reports when none starts.
                    let typed = match op_id {
                        Some(_) => Typed::Started,
                        None => self.confirm_typed(&rec, &text, &screen),
                    };
                    (self.log)(&format!(
                        "{} id={} to={} addr={addr} chars={}",
                        match typed {
                            Typed::Started => "delivered",
                            Typed::Shown => "delivered, but no turn started yet",
                            Typed::Lost => "not taken, stays queued",
                        },
                        ids.join(","),
                        item.target_id,
                        text.len()
                    ));
                    if let Some(oid) = op_id {
                        self.on_op_message_delivered(oid, &addr, base_turn, was_error);
                    }
                    let missed = (typed == Typed::Lost).then(|| Missed {
                        tries: tries + 1,
                        at: Instant::now(),
                        turn: base_turn,
                        screen: self.backend.read(&addr, 0).unwrap_or_default(),
                    });
                    let lost = missed.is_some();
                    if let Some(tq) = self.q_mu.lock().unwrap().queues.get_mut(&item.target_id) {
                        tq.missed = missed;
                        if lost {
                            tq.sending.clear();
                        }
                    }
                    if !lost {
                        return DeliveryOutcome::Sent(ids);
                    }
                }
                Err(e) => {
                    if let Some(tq) = self.q_mu.lock().unwrap().queues.get_mut(&item.target_id) {
                        tq.sending.clear();
                    }
                    if self.stop.load(Ordering::Relaxed) {
                        return DeliveryOutcome::Interrupted;
                    }
                    if e.is_status_mismatch() || e.is_blocked() {
                        if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                            return DeliveryOutcome::Interrupted;
                        }
                        continue;
                    }
                    if e.is_not_found() || e.is_finished() {
                        if !self.comes_back(first, &addr, "target exited during send") {
                            return DeliveryOutcome::Dropped;
                        }
                        if !wake.wait_timeout(&self.stop, Duration::from_secs(1)) {
                            return DeliveryOutcome::Interrupted;
                        }
                        continue;
                    }
                    (self.log)(&format!(
                        "delivery send error id={} to={} addr={addr}: {e} (retrying)",
                        item.id, item.target_id
                    ));
                    if !wake.wait_timeout(&self.stop, Duration::from_millis(1500)) {
                        return DeliveryOutcome::Interrupted;
                    }
                }
            }
        }
    }

    /// The target of `item` is gone. Whether it may come back, so that the item
    /// waits: a main agent gets its swarm back when it takes its name again. Else
    /// the item is dropped, which is recorded here.
    fn comes_back(self: &Arc<Self>, item: &DeliveryItem, addr: &str, why: &str) -> bool {
        let op_id = item.op_id.as_deref().map(str::trim).filter(|s| !s.is_empty());
        if op_id.is_none() && self.has_swarm(&item.target_id) {
            return true;
        }
        (self.log)(&format!("delivery dropped id={} to={} addr={addr}: {why}", item.id, item.target_id));
        if let Some(oid) = op_id {
            self.on_op_message_dropped(oid, "The CLI exited before the message was delivered.");
        }
        false
    }

    /// Starts a turn of a swarm's agent with everything that waits for it.
    fn wake_with_batch(self: &Arc<Self>, item: &DeliveryItem, addr: &str, before: &str) -> Woken {
        let Some(sub) = self.agent_at(addr) else {
            return Woken::Busy;
        };
        let mut ids = Vec::new();
        let mut text = String::new();
        // One that works alone hears from nobody but its main agent.
        let alone = self.swarm_of(&sub.id).is_none();
        let starter = if alone { crate::subagents::main_of(&sub.id) } else { "" };
        let mut before_it = None;
        let woken = self.wake_sub(&sub, starter, || {
            let batch = self.take_batch(&item.target_id);
            // The one this was about may be gone, with a request from a desktop
            // app next: that follows its turn itself.
            if batch.is_empty() || batch.iter().any(|i| i.op_id.is_some()) {
                return None;
            }
            ids = batch.iter().map(|i| i.id.clone()).collect();
            let (counts, asked) = self.made_by(&sub.id, &batch);
            before_it = self.turn_counts_for(&sub.id, counts, asked);
            text = format!("{}{}", self.wake_note(&sub.id), batch_text(&batch, None));
            Some(text.clone())
        });
        let shown = matches!(woken, Woken::Failed(_))
            && self
                .backend
                .read(addr, 0)
                .is_ok_and(|now| screen::shows_new(before, &now, &text));
        if shown || matches!(woken, Woken::Started(_)) {
            (self.log)(&format!(
                "delivered{} id={} to={} addr={addr}",
                if shown { ", but no turn started yet," } else { "" },
                ids.join(","),
                item.target_id
            ));
            return Woken::Started(ids);
        }
        // The turn before is still the last one.
        if let Some((counts, asked)) = before_it {
            self.turn_counts_for(&sub.id, counts, asked);
        }
        if let Woken::Busy = woken {
            if let Some(tq) = self.q_mu.lock().unwrap().queues.get_mut(&item.target_id) {
                tq.sending.clear();
            }
        }
        woken
    }

    /// Picks what goes into the next prompt for `target_id` and marks it as
    /// being sent: the first message that starts a turn, alone if it is from the
    /// user, else with every agent message and all news up to the next one from
    /// the user.
    fn take_batch(&self, target_id: &str) -> Vec<DeliveryItem> {
        let mut qs = self.q_mu.lock().unwrap();
        let Some(tq) = qs.queues.get_mut(target_id) else {
            return Vec::new();
        };
        let batch: Vec<DeliveryItem> = match tq.items.iter().find(|i| !i.quiet) {
            None => Vec::new(),
            Some(first) if !first.together => vec![first.clone()],
            Some(_) => {
                // The prompt is one argument of a command, and those have a
                // limit. News is cut to a few lines, so it does not count.
                const LIMIT: usize = if cfg!(windows) { 16_000 } else { 60_000 };
                let mut size = 0;
                let fits = |i: &&DeliveryItem| {
                    let first = size == 0;
                    if !i.quiet {
                        size += i.text.len();
                    }
                    i.together && (i.quiet || first || size < LIMIT)
                };
                tq.items.iter().take_while(fits).cloned().collect()
            }
        };
        tq.sending = batch.iter().map(|i| i.id.clone()).collect();
        batch
    }

    pub(crate) fn current_addr_for_target(&self, target_id: &str, fallback_addr: &str) -> String {
        // A pane keeps its labels after its CLI exits, and a new agent can get
        // the same name elsewhere. The live agent is the one meant; a pane
        // whose CLI exited counts only while no live agent has the name.
        let terms = self.terms.read().unwrap();
        let mut labelled = None;
        for rec in terms.values() {
            if rec.labels.get(LABEL_ID).map(String::as_str) == Some(target_id) {
                if to_agent_record(rec).is_some() {
                    return rec.address.clone();
                }
                labelled.get_or_insert_with(|| rec.address.clone());
            }
        }
        labelled.unwrap_or_else(|| fallback_addr.to_string())
    }

    /// Waits for the agent to start on `text`, just typed into it. `rec` and
    /// `before` are the agent and its screen before the text went in.
    fn confirm_typed(&self, rec: &TermRecord, text: &str, before: &str) -> Typed {
        let addr = &rec.address;
        let mut shown = false;
        let mut started = |wait: Duration| -> bool {
            let deadline = Instant::now() + wait;
            loop {
                match self.backend.get(addr) {
                    Ok(r) => {
                        if r.turn > rec.turn
                            || r.status_state == "working"
                            || r.status_state == "blocked"
                        {
                            return true;
                        }
                    }
                    Err(e) if e.is_not_found() || e.is_finished() => return true,
                    Err(_) => {}
                }
                shown = shown
                    || self
                        .backend
                        .read(addr, 0)
                        .is_ok_and(|now| screen::shows_new(before, &now, text));
                if Instant::now() >= deadline || !sleep_interruptible(&self.stop, 500) {
                    return false;
                }
            }
        };
        if rec.backend_kind() == KIND_HERDR {
            if started(Duration::from_secs(15)) {
                return Typed::Started;
            }
            if !self.stop.load(Ordering::Relaxed) {
                let _ = self.backend.keys(addr, &["enter"]);
            }
        }
        // `hc send` has already waited a few seconds for the turn.
        if started(Duration::from_secs(10)) {
            Typed::Started
        } else if shown {
            Typed::Shown
        } else {
            Typed::Lost
        }
    }

    // --- Messaging: Tell / Ask / Reply (port of internal/hub/questions.go) ---

    pub fn tell(
        self: &Arc<Self>,
        from: &FromInfo,
        via: &str,
        args: TellArgs,
    ) -> Result<TellResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        if let Some(c) = caller.as_ref().filter(|c| c.tier == "sub") {
            return self.tell_in_swarm(c, &args);
        }
        let scope = self.caller_scope(from, caller.as_ref());
        let target = self.resolve_main_in_scope(&args.to, &scope);
        if let Some(ref c) = caller {
            if let Ok(sub) = self.resolve_sub_of_caller(c, &args.to) {
                if args.to != sub.id && target.as_ref().is_ok_and(|t| t.id != c.id) {
                    return Err(HubError::refused(format!(
                        "{0} is a main agent here and one of your subagents too. The subagent is {1}: huddle tell {1}. A question reaches the main agent: huddle ask {0}",
                        args.to, sub.id
                    )));
                }
                return self.tell_sub(c, &sub, &args);
            }
        }
        let target = target?;
        if let Some(ref c) = caller {
            if c.id == target.id {
                return Err(HubError::refused("that is you"));
            }
            self.require_introduction(c, "not sent")?;
        }

        let msg = format_tell(caller.as_ref(), via, &args.text);
        let replace = args.replace.unwrap_or(false);
        let replaced = self.queue_from(caller.as_ref(), &target, &msg, "", replace, "tell")?;
        Ok(TellResult {
            to: target.id,
            replaced,
            how: None,
        })
    }

    /// Queues a tell or ask from `caller` (None: the user's own terminal), and
    /// says whether it took the place of the caller's earlier message.
    fn queue_from(
        self: &Arc<Self>,
        caller: Option<&AgentRecord>,
        target: &AgentRecord,
        text: &str,
        qid: &str,
        replace: bool,
        verb: &str,
    ) -> Result<bool, HubError> {
        let mut item = new_delivery(&target.id, &target.terminal, text, None, caller.is_some());
        item.sender = caller.map(|c| c.id.clone()).unwrap_or_default();
        item.qid = qid.to_string();
        match self.enqueue_item(item, replace).map_err(HubError::Internal)? {
            Queued::Added => Ok(false),
            Queued::Replaced(_) => Ok(true),
            Queued::Waiting(old) => Err(Self::waiting_refusal(&old, verb)),
        }
    }

    pub fn ask(
        self: &Arc<Self>,
        from: &FromInfo,
        via: &str,
        args: AskArgs,
        cancel: &AtomicBool,
    ) -> Result<AskResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        if caller.as_ref().is_some_and(|c| c.tier == "sub") {
            return Err(HubError::refused(REFUSE_SUB_ASK));
        }
        let scope = self.caller_scope(from, caller.as_ref());
        let target = self.resolve_main_in_scope(&args.to, &scope)?;
        if let Some(ref c) = caller {
            if c.id == target.id {
                return Err(HubError::refused("that is you"));
            }
            self.require_introduction(c, "not sent")?;
        }

        let from_id = caller.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let no_wait = args.no_wait.unwrap_or(false);
        let timeout_secs = args.timeout_seconds.unwrap_or(0.0);

        let (qid, waiter) = {
            let mut qs = self.q_mu.lock().unwrap();
            let qid = self.new_question_id_locked();
            let q = QuestionRecord {
                id: qid.clone(),
                from: from_id,
                caller: None,
                to: target.id.clone(),
                body: args.text.clone(),
                asked: now_unix_f64(),
                reply: None,
                replied: None,
            };
            self.save_question_locked(&q).map_err(HubError::Internal)?;
            let waiter = if !no_wait {
                let w = QuestionWaiter::new();
                qs.waiters.insert(qid.clone(), Arc::clone(&w));
                Some(w)
            } else {
                None
            };
            (qid, waiter)
        };

        let msg = format_ask(&qid, caller.as_ref(), via, &args.text);
        let replace = args.replace.unwrap_or(false);
        let replaced = match self.queue_from(caller.as_ref(), &target, &msg, &qid, replace, "ask") {
            Ok(r) => r,
            Err(e) => {
                if let Some(ref w) = waiter {
                    self.remove_waiter(&qid, w);
                }
                if !self.questions_dir.as_os_str().is_empty() {
                    self.forget_question(&qid);
                }
                return Err(e);
            }
        };

        if no_wait {
            return Ok(AskResult {
                id: qid,
                to: target.id,
                queued: true,
                replaced,
                ..Default::default()
            });
        }

        let w = waiter.unwrap();
        let deadline = if timeout_secs > 0.0 {
            Some(Instant::now() + Duration::from_secs_f64(timeout_secs))
        } else {
            None
        };

        let result = {
            let mut slot = w.slot.lock().unwrap();
            loop {
                if let Some(outcome) = slot.take() {
                    let (reply, replaced_by) = match outcome {
                        Ok(reply) => (reply, None),
                        Err(by) => (String::new(), Some(by)),
                    };
                    break Ok(AskResult {
                        id: qid.clone(),
                        to: target.id.clone(),
                        reply,
                        replaced_by,
                        ..Default::default()
                    });
                }
                if cancel.load(Ordering::Relaxed) || self.stop.load(Ordering::Relaxed) {
                    break Err(HubError::Cancelled);
                }
                if let Some(dl) = deadline {
                    let now = Instant::now();
                    if now >= dl {
                        break Ok(AskResult {
                            id: qid.clone(),
                            to: target.id.clone(),
                            timed_out: true,
                            ..Default::default()
                        });
                    }
                    let step = (dl - now).min(Duration::from_millis(100));
                    let (g, _) = w.cvar.wait_timeout(slot, step).unwrap();
                    slot = g;
                } else {
                    let (g, _) = w
                        .cvar
                        .wait_timeout(slot, Duration::from_millis(100))
                        .unwrap();
                    slot = g;
                }
            }
        };

        self.remove_waiter(&qid, &w);
        result
    }

    pub fn reply(
        self: &Arc<Self>,
        from: &FromInfo,
        via: &str,
        args: ReplyArgs,
    ) -> Result<ReplyResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self
            .resolve_caller(from)
            .ok_or_else(|| self.caller_error(from))?;

        let qid = args.id.trim();
        if qid.is_empty() || qid.contains(['/', '\\']) {
            return Err(HubError::refused(format!("no question {:?}", args.id)));
        }

        let (q, delivered_to_waiter) = {
            let mut qs = self.q_mu.lock().unwrap();
            let mut q = match self.load_question_locked(qid) {
                Ok(loaded) => loaded,
                Err(LoadQErr::NotFound) => {
                    return Err(HubError::refused(format!("no question {qid:?}")));
                }
                Err(LoadQErr::Other(e)) => return Err(HubError::Internal(e)),
            };
            if q.to != caller.id {
                return Err(HubError::refused("that question was not addressed to you"));
            }
            if q.reply.is_some() {
                return Err(HubError::refused("that question already has a reply"));
            }
            q.reply = Some(args.text.clone());
            q.replied = Some(now_unix_f64());
            self.save_question_locked(&q).map_err(HubError::Internal)?;

            let delivered = if let Some(w) = qs.waiters.remove(qid) {
                w.deliver(Ok(args.text.clone()));
                true
            } else {
                false
            };
            (q, delivered)
        };

        if !delivered_to_waiter && !q.from.is_empty() {
            let notice = format_reply_notice(&q.id, &q.body, &caller, via, &args.text);
            let asker_addr = self.current_addr_for_target(&q.from, "");
            self.enqueue(&q.from, &asker_addr, &notice)
                .map_err(HubError::Internal)?;
        }

        Ok(ReplyResult {
            id: q.id,
            from: q.from,
        })
    }

    fn remove_waiter(&self, qid: &str, w: &Arc<QuestionWaiter>) {
        let mut qs = self.q_mu.lock().unwrap();
        if qs
            .waiters
            .get(qid)
            .is_some_and(|cur| Arc::ptr_eq(cur, w))
        {
            qs.waiters.remove(qid);
        }
    }

    pub(crate) fn question_path(&self, qid: &str) -> PathBuf {
        self.questions_dir.join(format!("{qid}.json"))
    }

    pub(crate) fn new_question_id_locked(&self) -> String {
        for _ in 0..64 {
            let cand = format!("q-{}", random_hex(2));
            if !self.question_path(&cand).exists() {
                return cand;
            }
        }
        format!("q-{}", random_hex(4))
    }

    pub(crate) fn save_question_locked(&self, q: &QuestionRecord) -> Result<(), String> {
        if self.questions_dir.as_os_str().is_empty() {
            return Ok(());
        }
        let encoded = format!("{}\n", json::to_string(&q.to_value()));
        atomic_write_private(&self.question_path(&q.id), encoded.as_bytes())?;
        let mut open = self.open_questions.lock().unwrap();
        if q.reply.is_none() {
            open.insert(q.id.clone(), q.clone());
        } else {
            open.remove(&q.id);
        }
        Ok(())
    }

    fn forget_question(&self, qid: &str) {
        self.open_questions.lock().unwrap().remove(qid);
        let _ = fs::remove_file(self.question_path(qid));
    }

    fn load_open_questions(&self) {
        let _qs = self.q_mu.lock().unwrap();
        let Ok(entries) = fs::read_dir(&self.questions_dir) else {
            return;
        };
        let mut open = self.open_questions.lock().unwrap();
        for e in entries.flatten() {
            let name = e.file_name();
            let qid = name.to_str().and_then(|n| n.strip_suffix(".json"));
            if let Some(Ok(q)) = qid.map(|id| self.load_question_locked(id)) {
                if q.reply.is_none() {
                    open.insert(q.id.clone(), q);
                }
            }
        }
    }

    /// Writes the queued messages and the open questions again after the
    /// runtime folder was deleted. Running turns write their own files.
    pub fn restore_files(&self) {
        let qs = self.q_mu.lock().unwrap();
        let open: Vec<QuestionRecord> =
            self.open_questions.lock().unwrap().values().cloned().collect();
        let saved = open
            .iter()
            .try_for_each(|q| self.save_question_locked(q))
            .and_then(|()| self.persist_deliveries_locked(&qs));
        if let Err(e) = saved {
            (self.log)(&format!("write messages and questions again: {e}"));
        }
    }

    pub(crate) fn load_question_locked(&self, qid: &str) -> Result<QuestionRecord, LoadQErr> {
        let p = self.question_path(qid);
        let raw = match fs::read_to_string(&p) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::NotFound => return Err(LoadQErr::NotFound),
            Err(e) => return Err(LoadQErr::Other(format!("read {}: {e}", p.display()))),
        };
        let val = json::from_str::<Value>(&raw)
            .map_err(|e| LoadQErr::Other(format!("parse {}: {e}", p.display())))?;
        QuestionRecord::from_value(Some(val))
            .map_err(|e| LoadQErr::Other(format!("parse {}: {e}", p.display())))
    }

    // --- Queries, `me`, `ls`, `close` ---

    pub fn list_terminals(&self) -> Result<Vec<Terminal>, HubError> {
        self.backend
            .list()
            .map_err(|e| HubError::Internal(e.to_string()))
    }

    pub fn profiles(&self) -> Result<ProfilesResult, HubError> {
        let cfg = config::load().map_err(HubError::Internal)?;
        let mut out = Vec::with_capacity(cfg.profile_order.len());
        for name in &cfg.profile_order {
            if let Some(p) = cfg.profiles.get(name) {
                if config::find_cli(&p.kind).is_some() {
                    out.push(p.to_dto());
                }
            }
        }
        Ok(ProfilesResult { profiles: out })
    }

    pub fn peers(&self, from: &FromInfo, query: &[String]) -> Result<PeersResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let you = caller.as_ref().map(|c| c.id.clone()).unwrap_or_default();
        let scope = self.caller_scope(from, caller.as_ref());

        if caller.as_ref().is_some_and(|c| c.tier == "sub" && self.swarm_of(&c.id).is_some()) {
            return Err(HubError::refused(
                "the others are in the channels: huddle channel lists them, huddle channel NAME shows one with who is in it",
            ));
        }
        let mains = self.list_mains_in(&scope);
        let words: Vec<String> = query
            .iter()
            .map(|w| w.trim().to_ascii_lowercase())
            .filter(|w| !w.is_empty())
            .collect();

        let filtered: Vec<AgentRecord> = mains
            .into_iter()
            .filter(|m| {
                if words.is_empty() {
                    return true;
                }
                let haystack = format!("{} {} {} {}", m.id, m.charter, m.doing, m.project)
                    .to_ascii_lowercase();
                words.iter().all(|w| haystack.contains(w.as_str()))
            })
            .collect();

        Ok(PeersResult {
            you,
            scope,
            agents: filtered,
        })
    }

    fn caller_error(&self, from: &FromInfo) -> HubError {
        let pane = from.env_val("HERDR_PANE_ID");
        let terminal = from.env_val("HC_TERMINAL_ID");
        let addr = if !pane.is_empty() {
            format_herdr_addr(&herdr_session_from_env(from), pane)
        } else if !terminal.is_empty() {
            terminal.to_string()
        } else {
            return HubError::refused("outside herdr/hc (HERDR_PANE_ID and HC_TERMINAL_ID are unset)");
        };
        let terms = self.terms.read().unwrap();
        if let Some(rec) = terms.get(&addr) {
            let app = rec.status_app.trim();
            if rec.reported && !app.is_empty() && map_app_word(app).is_empty() {
                return HubError::refused(format!("{app} is not supported by huddle ({addr})"));
            }
        }
        HubError::refused(format!("no active huddle agent at {addr}"))
    }

    pub fn me(&self, from: &FromInfo, args: MeArgs) -> Result<AgentRecord, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let mut caller = self
            .resolve_caller(from)
            .ok_or_else(|| self.caller_error(from))?;

        if let Some(name) = args.name.as_deref() {
            self.rename_main(&caller, name)?;
            caller = self.agent_at(&caller.terminal).unwrap_or(caller);
        }
        let mut updates = BTreeMap::new();
        let charter_changed = args.charter.is_some();
        if let Some(c) = args.charter {
            let trimmed = c.trim().to_string();
            updates.insert(LABEL_CHARTER.to_string(), trimmed.clone());
            caller.charter = trimmed;
        }
        if let Some(d) = args.doing {
            let trimmed = d.trim().to_string();
            updates.insert(LABEL_DOING.to_string(), trimmed.clone());
            caller.doing = trimmed;
        }

        if !updates.is_empty() {
            self.backend
                .set_labels(&caller.terminal, &updates)
                .map_err(|e| HubError::Internal(e.to_string()))?;
            if charter_changed && caller.tier == "main" {
                if let Err(e) = self.remember_charter(&caller.id, &caller.charter) {
                    (self.log)(&format!("remember charter failed for {}: {e}", caller.id));
                }
            }
            let mut terms = self.terms.write().unwrap();
            if let Some(rec) = terms.get_mut(&caller.terminal) {
                for (k, v) in updates {
                    if v.is_empty() {
                        rec.labels.remove(&k);
                    } else {
                        rec.labels.insert(k, v);
                    }
                }
            }
        }
        if caller.tier == "sub" {
            if let Some(tr) = self.load_turn(&caller.id) {
                caller.turn = Some(tr.to_turn_info());
            }
        }
        Ok(caller)
    }

    /// `huddle rename`: the user (or an agent, for itself) names a main agent.
    pub fn rename(&self, from: &FromInfo, args: RenameArgs) -> Result<AgentRecord, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let scope = self.caller_scope(from, caller.as_ref());
        let target = self.resolve_main_in_scope(&args.agent, &scope)?;
        if caller.as_ref().is_some_and(|c| c.id != target.id) {
            return Err(HubError::refused(
                "an agent chooses only its own name, with huddle me --name",
            ));
        }
        self.rename_main(&target, &args.name)?;
        self.agent_at(&target.terminal)
            .ok_or_else(|| HubError::Internal(format!("{} is gone", target.terminal)))
    }

    /// The agent record of the terminal at `addr`.
    pub(crate) fn agent_at(&self, addr: &str) -> Option<AgentRecord> {
        self.terms.read().unwrap().get(addr).and_then(to_agent_record)
    }

    pub fn list_subs(&self, from: &FromInfo) -> Result<LsResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let scope = self.caller_scope(from, caller.as_ref());
        let mut subagents = match caller {
            // A main agent sees those that work in channels there.
            Some(ref c) if c.tier == "main" => {
                let mut own = self.list_subs_in(&c.id, "");
                own.retain(|s| !self.in_background(&s.id));
                own
            }
            Some(ref c) => self.list_subs_in(&c.id, ""),
            None => self.list_subs_in("", &scope),
        };
        for s in &mut subagents {
            if let Some(tr) = self.load_turn(&s.id) {
                s.turn = Some(tr.to_turn_info());
            }
        }
        Ok(LsResult { subagents })
    }

    pub fn close(self: &Arc<Self>, from: &FromInfo, name: &str) -> Result<CloseResult, HubError> {
        self.sync_and_adopt().map_err(HubError::Internal)?;
        let caller = self.resolve_caller(from);
        let scope = self.caller_scope(from, caller.as_ref());
        let target = match caller {
            None => self
                .resolve_any_in_scope(name, &scope)
                .ok_or_else(|| HubError::refused(format!("no live agent {name:?}")))?,
            Some(ref c) => self.resolve_sub_of_caller(c, name)?,
        };
        if target.tier == "sub" {
            self.finalize_sub_turn_on_close(&target.id, "The subagent was destroyed.");
            // The parent closing it needs no news of it any more.
            if let Some(ref c) = caller {
                self.withdraw_waiting(&c.id, &target.id, None);
                self.seen_by(&target.id, None, &c.id);
            }
        }
        let left = self.leave_swarm(&target.id, "was destroyed");
        self.kill_and_remove(&target.terminal)
            .map_err(HubError::Internal)?;
        self.terms.write().unwrap().remove(&target.terminal);
        Ok(CloseResult { id: target.id, passed: left })
    }

    pub(crate) fn list_mains_in(&self, scope: &str) -> Vec<AgentRecord> {
        let terms = self.terms.read().unwrap();
        let mut rows: Vec<AgentRecord> = terms
            .values()
            .filter_map(to_agent_record)
            .filter(|a| a.tier == "main" && in_scope(a, scope))
            .collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id).then_with(|| a.terminal.cmp(&b.terminal)));
        rows
    }

    pub(crate) fn list_subs_in(&self, parent: &str, scope: &str) -> Vec<AgentRecord> {
        let terms = self.terms.read().unwrap();
        let mut rows: Vec<AgentRecord> = terms
            .values()
            .filter_map(to_agent_record)
            .filter(|a| {
                a.tier == "sub" && in_scope(a, scope) && (parent.is_empty() || a.parent == parent)
            })
            .collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        rows
    }

    fn resolve_main_in_scope(&self, id: &str, scope: &str) -> Result<AgentRecord, HubError> {
        for a in self.list_mains_in(scope) {
            if a.id == id {
                return Ok(a);
            }
        }
        let here = if scope.is_empty() { "" } else { " in this session" };
        let maybe = self.maybe_named(id, scope);
        let hint = if maybe.is_empty() {
            String::new()
        } else {
            format!(
                ". It may have lost that name in a restart and be here as {}: send your message there, and huddle asks along with it whether the name was theirs",
                maybe.join(" or ")
            )
        };
        Err(HubError::refused(format!(
            "no running main agent {id:?}{here}; huddle peers lists them{hint}"
        )))
    }

    /// The live agents without a name, in the project and with the CLI, that
    /// the name `id` was used with.
    fn maybe_named(&self, id: &str, scope: &str) -> Vec<String> {
        if self.mains_path.as_os_str().is_empty() {
            return Vec::new();
        }
        let mains = self.list_mains_in(scope);
        let _guard = self.mains_mu.lock().unwrap();
        let data = read_mains_map(&self.mains_path);
        let Some(entry) = data.get(id) else {
            return Vec::new();
        };
        mains
            .into_iter()
            .filter(|a| !data.get(&a.id).is_some_and(|e| e.named))
            .filter(|a| entry.belongs_to(id, &main_id(&a.project, &a.kind)))
            .map(|a| a.id)
            .collect()
    }

    fn resolve_any_in_scope(&self, id: &str, scope: &str) -> Option<AgentRecord> {
        let terms = self.terms.read().unwrap();
        for rec in terms.values() {
            if let Some(a) = to_agent_record(rec) {
                if a.id == id && in_scope(&a, scope) {
                    return Some(a);
                }
            }
        }
        None
    }

    pub(crate) fn resolve_sub_of_caller(
        &self,
        caller: &AgentRecord,
        name: &str,
    ) -> Result<AgentRecord, HubError> {
        let named = |s: &AgentRecord| short_name(&s.id) == name || s.id == name;
        if let Some(s) = self.list_subs_in(&caller.id, "").into_iter().find(named) {
            return Ok(s);
        }
        // A main agent can reach every agent in its swarms.
        if caller.tier == "main" {
            let in_swarms = self.swarm_agents(Some(&caller.id));
            let all = self.list_subs_in("", "").into_iter();
            if let Some(s) = all.filter(|s| in_swarms.contains(&s.id)).find(named) {
                return Ok(s);
            }
        }
        Err(HubError::refused(format!(
            "no subagent {name:?} of yours; huddle ls lists them"
        )))
    }

    pub(crate) fn resolve_caller(&self, from: &FromInfo) -> Option<AgentRecord> {
        let pane_id = from.env_val("HERDR_PANE_ID");
        let term_id = from.env_val("HC_TERMINAL_ID");
        let huddle_id = from.env_val("HUDDLE_ID");

        let terms = self.terms.read().unwrap();
        if !pane_id.is_empty() {
            let explicit_sess = !from.env_val("HUDDLE_HERDR_SESSION").trim().is_empty()
                || !parse_herdr_session_from_socket(from.env_val("HERDR_SOCKET_PATH")).is_empty();
            let q_addr = format_herdr_addr(&herdr_session_from_env(from), pane_id);
            if let Some(rec) = terms.get(&q_addr) {
                return to_agent_record(rec);
            }
            if !explicit_sess {
                for rec in terms.values() {
                    if rec.backend_kind() == KIND_HERDR && rec.local_address() == pane_id {
                        if let Some(a) = to_agent_record(rec) {
                            return Some(a);
                        }
                    }
                }
            }
            return None;
        }
        if !term_id.is_empty() {
            if let Some(rec) = terms.get(term_id) {
                if let Some(a) = to_agent_record(rec) {
                    return Some(a);
                }
            }
        }
        if !huddle_id.is_empty() {
            for rec in terms.values() {
                if let Some(a) = to_agent_record(rec) {
                    if a.id == huddle_id {
                        return Some(a);
                    }
                }
            }
        }
        None
    }

    pub(crate) fn resolve_agent_by_id_or_addr(&self, ref_str: &str) -> Result<AgentRecord, HubError> {
        let r = ref_str.trim();
        if r.is_empty() {
            return Err(HubError::refused("agent name is required"));
        }
        let terms = self.terms.read().unwrap();
        if let Some(rec) = terms.get(r) {
            if let Some(a) = to_agent_record(rec) {
                return Ok(a);
            }
        }
        let mut matches: Vec<AgentRecord> = terms
            .values()
            .filter_map(to_agent_record)
            .filter(|a| a.id == r)
            .collect();
        match matches.len() {
            0 => Err(HubError::refused(format!("no live agent {r:?}"))),
            1 => Ok(matches.remove(0)),
            _ => {
                matches.sort_by(|a, b| a.terminal.cmp(&b.terminal));
                let where_list: Vec<String> = matches
                    .iter()
                    .map(|a| format!("{} in {}", a.terminal, a.scope))
                    .collect();
                Err(HubError::refused(format!(
                    "several agents are named {r:?} ({}); give the address instead",
                    where_list.join(", ")
                )))
            }
        }
    }

    pub(crate) fn caller_scope(&self, from: &FromInfo, caller: Option<&AgentRecord>) -> String {
        if let Some(c) = caller {
            return c.scope.clone();
        }
        if !from.env_val("HERDR_PANE_ID").is_empty()
            || !from.env_val("HERDR_SOCKET_PATH").is_empty()
            || !from.env_val("HUDDLE_HERDR_SESSION").is_empty()
        {
            return herdr_scope(&herdr_session_from_env(from));
        }
        if !from.env_val("HC_TERMINAL_ID").is_empty() {
            return SCOPE_HERDR_APP.to_string();
        }
        String::new()
    }
}

pub(crate) enum LoadQErr {
    NotFound,
    Other(String),
}

fn herdr_session_from_env(from: &FromInfo) -> String {
    let s = from.env_val("HUDDLE_HERDR_SESSION").trim();
    if !s.is_empty() {
        return s.to_string();
    }
    let s = parse_herdr_session_from_socket(from.env_val("HERDR_SOCKET_PATH"));
    if !s.is_empty() {
        return s;
    }
    "default".to_string()
}

fn in_scope(a: &AgentRecord, scope: &str) -> bool {
    scope.is_empty() || a.scope == scope
}

// A pane can outlive its CLI. Missing reports during startup aren't a switch.
fn stale_herdr_identity(rec: &TermRecord) -> bool {
    rec.backend_kind() == KIND_HERDR
        && rec.reported
        && !rec.status_app.trim().is_empty()
        && match rec.labels.get(LABEL_KIND) {
            Some(old) => old != map_app_word(&rec.status_app),
            None => rec.labels.contains_key(LABEL_ID) && map_app_word(&rec.status_app).is_empty(),
        }
}

fn needs_adoption(rec: &TermRecord) -> bool {
    if stale_herdr_identity(rec) {
        return true;
    }
    let kind = detect_kind(rec);
    if kind.is_empty() {
        return false;
    }
    let tier = rec.labels.get(LABEL_TIER).map(String::as_str).unwrap_or("");
    if !tier.is_empty() && tier != "main" {
        return false;
    }
    let id = rec.labels.get(LABEL_ID).map(String::as_str).unwrap_or("");
    let lbl_kind = rec.labels.get(LABEL_KIND).map(String::as_str).unwrap_or("");
    if !id.is_empty() && tier == "main" && lbl_kind == kind {
        return false;
    }
    true
}

pub fn to_agent_record(rec: &TermRecord) -> Option<AgentRecord> {
    if !rec.state.is_empty() && rec.state != "live" {
        return None;
    }
    if stale_herdr_identity(rec) {
        return None;
    }
    let id = rec.labels.get(LABEL_ID)?.as_str();
    let tier = rec.labels.get(LABEL_TIER)?.as_str();
    if id.is_empty() || (tier != "main" && tier != "sub") {
        return None;
    }

    let mut kind = rec.labels.get(LABEL_KIND).cloned().unwrap_or_default();
    if tier == "main" {
        let detected = detect_kind(rec);
        if detected.is_empty() {
            let managed = rec
                .labels
                .get(LABEL_MANAGED)
                .map(String::as_str)
                .unwrap_or("");
            if managed != "1" || kind.is_empty() || rec.reported {
                return None;
            }
        } else if kind.is_empty() {
            kind = detected.to_string();
        }
    }

    let project = rec
        .labels
        .get(LABEL_PROJECT)
        .filter(|s| !s.is_empty())
        .cloned()
        .unwrap_or_else(|| rec.folder().to_string());
    let state = if rec.status_state.is_empty() {
        "starting".to_string()
    } else {
        rec.status_state.clone()
    };

    Some(AgentRecord {
        id: id.to_string(),
        backend: rec.backend_kind().to_string(),
        session: rec.session.clone(),
        scope: rec.scope(),
        tier: tier.to_string(),
        kind,
        profile: rec.labels.get(LABEL_PROFILE).cloned().unwrap_or_default(),
        parent: rec.labels.get(LABEL_PARENT).cloned().unwrap_or_default(),
        terminal: rec.address.clone(),
        project,
        cwd: rec.folder().to_string(),
        state,
        charter: rec.labels.get(LABEL_CHARTER).cloned().unwrap_or_default(),
        doing: rec.labels.get(LABEL_DOING).cloned().unwrap_or_default(),
        description: rec
            .labels
            .get(LABEL_DESCRIPTION)
            .cloned()
            .unwrap_or_default(),
        turn_count: rec.turn,
        turn: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{BackendError, RunOptions, KIND_HC};

    struct FakeBackend {
        terms: Mutex<BTreeMap<String, TermRecord>>,
        delivered: Mutex<Vec<(String, String)>>,
        killed: Mutex<Vec<String>>,
    }

    impl FakeBackend {
        fn new(list: Vec<TermRecord>) -> Arc<Self> {
            let mut map = BTreeMap::new();
            for r in list {
                map.insert(r.address.clone(), r);
            }
            Arc::new(Self {
                terms: Mutex::new(map),
                delivered: Mutex::new(Vec::new()),
                killed: Mutex::new(Vec::new()),
            })
        }
    }

    impl Backend for FakeBackend {
        fn list_detailed(&self) -> Result<Vec<TermRecord>, BackendError> {
            Ok(self.terms.lock().unwrap().values().cloned().collect())
        }
        fn get(&self, addr: &str) -> Result<TermRecord, BackendError> {
            self.terms
                .lock()
                .unwrap()
                .get(addr)
                .cloned()
                .ok_or_else(|| BackendError::NotFound(addr.into()))
        }
        fn set_labels(
            &self,
            addr: &str,
            labels: &BTreeMap<String, String>,
        ) -> Result<(), BackendError> {
            let mut m = self.terms.lock().unwrap();
            let rec = m
                .get_mut(addr)
                .ok_or_else(|| BackendError::NotFound(addr.into()))?;
            for (k, v) in labels {
                if v.is_empty() {
                    rec.labels.remove(k);
                } else {
                    rec.labels.insert(k.clone(), v.clone());
                }
            }
            Ok(())
        }
        fn read(&self, _addr: &str, _lines: usize) -> Result<String, BackendError> {
            Ok("❯ \n".into())
        }
        fn read_ansi(&self, _addr: &str) -> Result<String, BackendError> {
            Ok("❯ \x1b[2mAsk anything\x1b[0m\n".into())
        }
        fn send(&self, addr: &str, text: &str, _if_status: &str) -> Result<(), BackendError> {
            self.delivered
                .lock()
                .unwrap()
                .push((addr.to_string(), text.to_string()));
            // Advance turn so confirm_typed returns immediately.
            if let Some(r) = self.terms.lock().unwrap().get_mut(addr) {
                r.turn += 1;
            }
            Ok(())
        }
        fn send_force(&self, addr: &str, text: &str) -> Result<(), BackendError> {
            self.send(addr, text, "")
        }
        fn keys(&self, _addr: &str, _keys: &[&str]) -> Result<(), BackendError> {
            Ok(())
        }
        fn interrupt(&self, _addr: &str) -> Result<(), BackendError> {
            Ok(())
        }
        fn kill(&self, addr: &str) -> Result<(), BackendError> {
            self.killed.lock().unwrap().push(addr.to_string());
            self.terms.lock().unwrap().remove(addr);
            Ok(())
        }
        fn remove(&self, _addr: &str) -> Result<(), BackendError> {
            Ok(())
        }
        fn run(&self, opts: &RunOptions) -> Result<TermRecord, BackendError> {
            let rec = TermRecord {
                backend: opts.backend.clone(),
                session: opts.session.clone(),
                address: format!("spawn-{}", opts.name),
                raw_address: format!("spawn-{}", opts.name),
                state: "live".into(),
                reported: true,
                has_status: true,
                status_app: opts.kind.clone(),
                status_state: "idle".into(),
                cwd: opts.cwd.clone(),
                labels: opts.labels.clone(),
                ..Default::default()
            };
            self.terms
                .lock()
                .unwrap()
                .insert(rec.address.clone(), rec.clone());
            Ok(rec)
        }
        fn watch_events(
            &self,
            stop: Arc<AtomicBool>,
            _on_event: Arc<dyn Fn(Event) + Send + Sync>,
        ) -> Result<(), BackendError> {
            while !stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(20));
            }
            Ok(())
        }
    }

    fn env_from(pairs: &[(&str, &str)]) -> FromInfo {
        let mut map = BTreeMap::new();
        for &(k, v) in pairs {
            map.insert(k.to_string(), v.to_string());
        }
        FromInfo {
            pid: 1234,
            cwd: None,
            env: if map.is_empty() { None } else { Some(map) },
        }
    }

    #[test]
    fn sub_notices_add_up_and_withdraw_spares_in_flight() {
        // Stopped, so delivery workers leave the queue alone.
        let hub = Hub::new(
            FakeBackend::new(vec![]),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            Arc::new(AtomicBool::new(true)),
            Arc::new(|_| {}),
        );
        let texts = |hub: &Hub| -> Vec<String> {
            let qs = hub.q_mu.lock().unwrap();
            qs.queues["dev"].items.iter().map(|i| i.text.clone()).collect()
        };
        hub.enqueue_sub_notice("dev", "t1", "dev/a", 1, "a one").unwrap();
        hub.enqueue_sub_notice("dev", "t1", "dev/a", NEWS_DIALOG, "a blocked").unwrap();
        hub.enqueue_sub_notice("dev", "t1", "dev/b", 1, "b done").unwrap();
        hub.enqueue_sub_notice("dev", "t1", "dev/a", 2, "a two").unwrap();
        assert_eq!(texts(&hub), ["a one", "b done", "a two"], "only the dialog is stale");
        {
            let mut qs = hub.q_mu.lock().unwrap();
            let tq = qs.queues.get_mut("dev").unwrap();
            tq.sending = vec![tq.items[0].id.clone()];
        }
        hub.withdraw_waiting("dev", "dev/a", None);
        assert_eq!(texts(&hub), ["a one", "b done"], "a notice being typed in stays");
        hub.q_mu.lock().unwrap().queues.get_mut("dev").unwrap().sending.clear();
        hub.withdraw_waiting("other", "dev/a", None);
        hub.withdraw_waiting("dev", "dev/a", Some(2));
        assert_eq!(texts(&hub), ["a one", "b done"]);
        hub.withdraw_waiting("dev", "dev/a", Some(1));
        assert_eq!(texts(&hub), ["b done"]);
    }

    #[test]
    fn restored_agents_take_their_own_names_back() {
        let dir = std::env::temp_dir().join(format!("huddle-names-{}", random_hex(4)));
        fs::create_dir_all(&dir).unwrap();
        let mains = dir.join("mains.json");
        let entry = |charter: &str, updated: f64, named: bool| MainMemoryEntry {
            charter: charter.into(),
            updated,
            named,
            default: if named { "proj-claude".into() } else { String::new() },
        };
        write_mains_map(
            &mains,
            &BTreeMap::from([
                ("cto".to_string(), entry("decides", 2.0, true)),
                ("proj-claude".to_string(), entry("an earlier agent's", 1.0, false)),
                ("tester".to_string(), entry("tests", 3.0, true)),
            ]),
        )
        .unwrap();
        let pane = |n: usize| TermRecord {
            backend: KIND_HC.into(),
            address: format!("t{n}"),
            state: "live".into(),
            reported: true,
            has_status: true,
            status_app: "claude".into(),
            status_state: "idle".into(),
            cwd: "/nowhere/proj".into(),
            ..Default::default()
        };
        let hub = Hub::new(
            FakeBackend::new(vec![pane(1), pane(2)]),
            mains.clone(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            PathBuf::new(),
            Arc::new(AtomicBool::new(true)),
            Arc::new(|_| {}),
        );
        hub.sync_and_adopt().unwrap();
        let (a, b) = (hub.agent_at("t1").unwrap(), hub.agent_at("t2").unwrap());
        assert_eq!((a.id.as_str(), a.charter.as_str()), ("proj-claude", ""));
        assert_eq!(b.id, "proj-claude-2");
        let notice = hub.lost_name_notice(&a);
        assert!(notice.contains("- cto: decides") && notice.contains("- tester: tests"), "{notice}");

        hub.rename_main(&a, "tester").unwrap();
        let a = hub.agent_at("t1").unwrap();
        assert_eq!((a.id.as_str(), a.charter.as_str()), ("tester", "tests"));
        assert_eq!(hub.lost_name_notice(&a), "");
        assert!(!hub.lost_name_notice(&b).contains("tester"), "a live agent has it");
        match hub.resolve_main_in_scope("cto", "") {
            Err(HubError::Refused(m)) => assert!(m.contains("be here as proj-claude-2"), "{m}"),
            _ => panic!("cto has not come back yet"),
        }
        let kept = read_mains_map(&mains);
        assert_eq!(kept["cto"].charter, "decides");
        assert_eq!(kept["proj-claude"].charter, "an earlier agent's");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn slug_and_main_id_rules() {
        assert_eq!(slug("My_Project 2"), "my-project-2");
        assert_eq!(slug("123app"), "w-123app");
        assert_eq!(slug("___"), "w");
        assert_eq!(main_id("/Users/dev/huddle", "claude"), "huddle-claude");
        assert_eq!(main_id("/Users/dev/huddle", "huddle-agy"), "huddle-agy");

        let mut taken = BTreeSet::new();
        taken.insert("huddle-claude".to_string());
        assert_eq!(unique_main_id("huddle-claude", &taken), "huddle-claude-2");
        let long = main_id("/w/matrix-runtime-rs-reborn-project", "claude");
        assert_eq!(long, "matrix-runtime-rs-reborn-project-claude");
        let taken: BTreeSet<String> = [long.clone()].into_iter().collect();
        assert_eq!(unique_main_id(&long, &taken), "matrix-runtime-rs-reborn-projec-claude-2");
    }

    #[test]
    fn detect_kind_matches_status_app_and_argv() {
        let mut r = TermRecord {
            state: "live".into(),
            reported: true,
            has_status: true,
            status_app: "claude-code".into(),
            ..Default::default()
        };
        assert_eq!(detect_kind(&r), "claude");
        r.status_app = "kimi-code".into();
        assert_eq!(detect_kind(&r), "kimi");
        r.status_app = "antigravity".into();
        assert_eq!(detect_kind(&r), "agy");
        for app in ["qodercli", "qoder-cli", "qoder", "qoderclicn", "qodercn"] {
            r.status_app = app.into();
            assert_eq!(detect_kind(&r), "qodercli");
        }
        r.status_app = "unknown".into();
        for exe in [
            "/opt/homebrew/bin/qodercli",
            r"C:\bin\qodercli.exe",
            "qoder",
            "qoderclicn",
            "qodercn",
        ] {
            r.foreground_argv = vec![exe.into()];
            assert_eq!(detect_kind(&r), "qodercli");
        }
        r.foreground_argv = vec!["/opt/homebrew/bin/codex".into()];
        assert_eq!(detect_kind(&r), "codex");
        r.status_app = " QODER ".into();
        r.foreground_argv.clear();
        assert_eq!(detect_kind(&r), "qodercli");
        r.reported = false;
        assert_eq!(detect_kind(&r), "");
        r.state = "finished".into();
        assert_eq!(detect_kind(&r), "");
    }

    #[test]
    fn session_scoping_tell_ask_reply_and_orphan_cleanup() {
        let dir = std::env::temp_dir().join(format!("huddle-hub-test-{}", random_hex(4)));
        fs::create_dir_all(&dir).unwrap();

        let hc_addr = "t1".to_string();
        let h_a1 = format_herdr_addr("sess-a", "w1:t1:p1");
        let h_a2 = format_herdr_addr("sess-a", "w2:t1:p1");
        let h_sub = format_herdr_addr("sess-a", "w1:t2:p2");

        let mut sub_labels = BTreeMap::new();
        sub_labels.insert(LABEL_ID.into(), "alpha-claude/s1".into());
        sub_labels.insert(LABEL_TIER.into(), "sub".into());
        sub_labels.insert(LABEL_PARENT.into(), "alpha-claude".into());
        sub_labels.insert(LABEL_PARENT_PANE.into(), "w1:t1:p1".into());
        sub_labels.insert(LABEL_KIND.into(), "claude".into());
        sub_labels.insert(LABEL_PROFILE.into(), "claude".into());
        sub_labels.insert(LABEL_PROJECT.into(), dir.join("alpha").display().to_string());

        let fb = FakeBackend::new(vec![
            TermRecord {
                backend: KIND_HC.into(),
                address: hc_addr.clone(),
                raw_address: hc_addr,
                state: "live".into(),
                reported: true,
                has_status: true,
                status_app: "claude-code".into(),
                status_state: "idle".into(),
                cwd: dir.join("hcproj").display().to_string(),
                ..Default::default()
            },
            TermRecord {
                backend: KIND_HERDR.into(),
                session: "sess-a".into(),
                address: h_a1.clone(),
                raw_address: "w1:t1:p1".into(),
                state: "live".into(),
                reported: true,
                has_status: true,
                status_app: "claude".into(),
                status_state: "idle".into(),
                cwd: dir.join("alpha").display().to_string(),
                ..Default::default()
            },
            TermRecord {
                backend: KIND_HERDR.into(),
                session: "sess-a".into(),
                address: h_a2.clone(),
                raw_address: "w2:t1:p1".into(),
                state: "live".into(),
                reported: true,
                has_status: true,
                status_app: "codex".into(),
                status_state: "idle".into(),
                cwd: dir.join("beta").display().to_string(),
                ..Default::default()
            },
            TermRecord {
                backend: KIND_HERDR.into(),
                session: "sess-a".into(),
                address: h_sub.clone(),
                raw_address: "w1:t2:p2".into(),
                state: "live".into(),
                reported: true,
                has_status: true,
                status_app: "claude".into(),
                status_state: "idle".into(),
                cwd: dir.join("alpha").display().to_string(),
                labels: sub_labels,
                ..Default::default()
            },
        ]);

        let stop = Arc::new(AtomicBool::new(false));
        let hub = Hub::new(
            fb.clone(),
            dir.join("mains.json"),
            dir.join("deliveries.json"),
            dir.join("questions"),
            dir.join("turns"),
            dir.join("results"),
            dir.join("ops"),
            dir.join("swarms"),
            Arc::clone(&stop),
            Arc::new(|_| {}),
        );
        let handle = hub.start();

        // Stale HC_TERMINAL_ID is ignored when HERDR_PANE_ID is present.
        let herdr_caller = env_from(&[
            ("HC_TERMINAL_ID", "t1"),
            ("HERDR_PANE_ID", "w1:t1:p1"),
            ("HERDR_SOCKET_PATH", "/tmp/xdg/herdr/sessions/sess-a/herdr.sock"),
        ]);
        let hc_shell = env_from(&[("HC_TERMINAL_ID", "t9")]);
        let plain = env_from(&[]);

        let p_herdr = hub.peers(&herdr_caller, &[]).unwrap();
        assert_eq!(p_herdr.scope, "herdr:sess-a");
        assert_eq!(p_herdr.agents.len(), 2);

        let p_hc = hub.peers(&hc_shell, &[]).unwrap();
        assert_eq!(p_hc.scope, SCOPE_HERDR_APP);
        assert_eq!(p_hc.agents.len(), 1);
        assert_eq!(p_hc.agents[0].id, "hcproj-claude");

        let p_plain = hub.peers(&plain, &[]).unwrap();
        assert_eq!(p_plain.scope, "");
        assert_eq!(p_plain.agents.len(), 3);

        // A plain shell in sess-b with the same local pane ID ("w2:t1:p1") as beta-codex in sess-a
        // must NOT resolve to sess-a's agent and must stay scoped to herdr:sess-b.
        let sess_b_shell = env_from(&[
            ("HERDR_PANE_ID", "w2:t1:p1"),
            ("HERDR_SOCKET_PATH", "/tmp/xdg/herdr/sessions/sess-b/herdr.sock"),
        ]);
        let p_b = hub.peers(&sess_b_shell, &[]).unwrap();
        assert_eq!(p_b.scope, "herdr:sess-b");
        assert_eq!(p_b.you, "");
        assert!(p_b.agents.is_empty());

        // Cross-session tell is refused with Go's exact wording.
        match hub.tell(
            &herdr_caller,
            "cli",
            TellArgs {
                to: "hcproj-claude".into(),
                text: "cross".into(),
                replace: None,
            },
        ) {
            Err(HubError::Refused(m)) => assert!(m.contains("in this session"), "got: {m}"),
            Err(other) => panic!("expected refused, got {other:?}"),
            Ok(r) => panic!("expected refused, got Ok({})", r.to),
        }

        // An agent says who it is before it asks anything.
        let cancel = AtomicBool::new(false);
        let unintroduced = hub.ask(
            &herdr_caller,
            "cli",
            AskArgs {
                to: "beta-codex".into(),
                text: "ping?".into(),
                no_wait: Some(true),
                ..Default::default()
            },
            &cancel,
        );
        match unintroduced {
            Err(HubError::Refused(m)) => assert!(m.contains("huddle me --name"), "got: {m}"),
            _ => panic!("expected the introduction refusal"),
        }
        // Keeping its name is a choice too, and allowed while it has a subagent.
        let me = hub
            .me(
                &herdr_caller,
                MeArgs {
                    name: Some("alpha-claude".into()),
                    doing: Some("testing".into()),
                    charter: None,
                },
            )
            .unwrap();
        assert_eq!(me.id, "alpha-claude");

        // Same-session ask (--no-wait) + reply delivers async reply notice.
        let ask_res = hub
            .ask(
                &herdr_caller,
                "cli",
                AskArgs {
                    to: "beta-codex".into(),
                    text: "ping?".into(),
                    no_wait: Some(true),
                    timeout_seconds: None,
                    replace: None,
                },
                &cancel,
            )
            .unwrap();
        assert!(ask_res.queued);
        let qid = ask_res.id;

        let beta_caller = env_from(&[
            ("HERDR_PANE_ID", "w2:t1:p1"),
            ("HUDDLE_HERDR_SESSION", "sess-a"),
        ]);
        hub.reply(
            &beta_caller,
            "cli",
            ReplyArgs {
                id: qid.clone(),
                text: "pong".into(),
            },
        )
        .unwrap();

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if fb.delivered.lock().unwrap().len() >= 2 {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }
        let msgs = fb.delivered.lock().unwrap().clone();
        assert!(msgs.len() >= 2, "expected question + reply notice, got {}", msgs.len());
        assert!(msgs.iter().any(|(a, m)| a == &h_a2 && m.contains(&qid)));
        assert!(msgs.iter().any(|(a, m)| a == &h_a1 && m.contains("pong")));

        // Removing parent pane triggers close_orphans for herdr subagent.
        fb.terms.lock().unwrap().remove(&h_a1);
        hub.sync_and_adopt().unwrap();
        assert_eq!(*fb.killed.lock().unwrap(), vec![h_sub]);

        stop.store(true, Ordering::SeqCst);
        hub.wake_all_deliveries();
        let _ = handle.join();
        let _ = fs::remove_dir_all(&dir);
    }
}

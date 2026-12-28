mod adapters;
mod backend;
mod caller;
mod client;
mod command_layer;
mod config;
mod daemon;
mod http;
mod hub;
mod ipc;
mod mcp;
mod messages;
mod paths;
mod screen;
mod setup;
mod subagents;
mod swarm;
mod transcript;
mod util;
mod version;

use client::CallError;
use ipc::{
    AgentRecord, AgentsResult, AnswerArgs, AnswerResult, AskArgs, AskResult, CloseResult,
    EmptyResult, HerdrEventArgs, InboxResult, LsResult, MeArgs, NameArgs, PeekArgs, PeekResult, PeersArgs,
    PeersResult, ProfilesResult, RenameArgs, ReplyArgs, ReplyResult, ResultArgs, ResultResponse, SendArgs,
    SpawnArgs, StartMainArgs, StartMainResult, StatusResult, SteerArgs, SwarmArgs, TellArgs, TellResult,
    TextResult, TurnOutcome, WaitArgs, OP_AGENTS, OP_ANSWER, OP_ASK, OP_CLOSE, OP_HERDR_EVENT, OP_INBOX, OP_LS, OP_ME,
    OP_PEEK, OP_PEERS, OP_PROFILES, OP_RENAME, OP_REPLY, OP_RESULT, OP_SEND, OP_SPAWN, OP_START_MAIN,
    OP_STATUS, OP_STEER, OP_STOP, OP_SWARM, OP_TELL, OP_WAIT,
};
use miniserde::json::{self, Array, Value};
use std::collections::BTreeMap;
use std::env;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process;
use std::time::Duration;

const EXIT_TIMEOUT: i32 = subagents::EXIT_TIMEOUT as i32;

enum CliErr {
    Exit { code: i32, msg: String },
    Call(CallError),
    Msg(String),
}

impl From<CallError> for CliErr {
    fn from(e: CallError) -> Self {
        CliErr::Call(e)
    }
}

impl From<String> for CliErr {
    fn from(s: String) -> Self {
        CliErr::Msg(s)
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 2 {
        print_usage(&mut io::stderr());
        process::exit(2);
    }

    let cmd = args[1].as_str();
    let rest = &args[2..];

    if !is_local_command(cmd) && !cmd.starts_with('-') {
        if let Err(msg) = check_codex_shared_server() {
            eprintln!("{msg}");
            process::exit(1);
        }
    }

    let res: Result<(), CliErr> = match cmd {
        "version" | "--version" | "-v" => {
            println!("{}", version::version());
            Ok(())
        }
        "install" => run_install(rest),
        "update" => run_update(rest),
        "uninstall" => run_uninstall(rest),
        "doctor" => run_doctor(rest),
        "selftest" => run_selftest(rest),
        "up" => {
            println!(
                "huddle up is no longer needed; the huddle daemon starts automatically (run: huddle status)"
            );
            Ok(())
        }
        "attach" => {
            println!(
                "huddle attach is no longer needed; open herdr-app to view your agents (or run: herdr session attach for legacy herdr)"
            );
            Ok(())
        }
        "daemon" => daemon::run(version::version(), rest.iter().any(|a| a == "--service"))
            .map_err(CliErr::Msg),
        "status" => run_status(),
        "agents" => run_agents(),
        "profiles" => run_profiles(rest),
        "spawn" => run_spawn(rest),
        "send" => run_send(rest),
        "wait" => run_wait(rest),
        "result" => run_result(rest),
        "steer" => run_steer(rest),
        "stop" => run_stop(rest),
        "destroy" => run_destroy(rest),
        "close" => Err(exit_usage(CLOSE_RENAMED)),
        "ls" => run_ls(rest),
        "peek" => run_peek(rest),
        "answer" => run_answer(rest),
        "swarm" => Err(exit_usage(SWARM_GONE)),
        "channel" => run_channel(rest),
        "say" => run_say(rest),
        "me" => run_me(rest),
        "rename" => run_rename(rest),
        "peers" => run_peers(rest, false),
        "find" => run_peers(rest, true),
        "tell" => run_tell(rest),
        "ask" => run_ask(rest),
        "reply" => run_reply(rest),
        "inbox" => run_inbox(rest),
        "claude" | "codex" | "kimi" | "grok" | "agy" | "qodercli" | "pi" => run_start_main(cmd, rest),
        "_startup" => run_herdr_hook("startup"),
        "_detected" => run_herdr_hook("detected"),
        "_closed" => run_herdr_hook("closed"),
        "mcp-url" => run_mcp_url(),
        "mcp" => mcp::run_stdio_bridge().map_err(CliErr::Msg),
        "help" | "-h" | "--help" => {
            print_usage(&mut io::stdout());
            Ok(())
        }
        _ => {
            eprintln!("unknown subcommand {cmd:?}\n");
            print_usage(&mut io::stderr());
            process::exit(2);
        }
    };

    let code = match res {
        Ok(()) => 0,
        Err(CliErr::Exit { code, msg }) => {
            if !msg.is_empty() {
                eprintln!("{msg}");
            }
            code
        }
        Err(CliErr::Call(CallError::Cancelled)) => 130,
        Err(CliErr::Call(CallError::Refused(msg))) => {
            eprintln!("huddle: {msg}");
            1
        }
        Err(CliErr::Call(CallError::Other(msg)) | CliErr::Msg(msg)) => {
            eprintln!("huddle {cmd}: {msg}");
            1
        }
    };
    let notice = client::take_notice();
    if !notice.is_empty() {
        let _ = io::stdout().flush();
        eprintln!("{notice}");
    }
    if code != 0 {
        process::exit(code);
    }
}

fn is_local_command(cmd: &str) -> bool {
    matches!(
        cmd,
        "version"
            | "help"
            | "daemon"
            | "mcp-url"
            | "mcp"
            | "profiles"
            | "install"
            | "update"
            | "uninstall"
            | "doctor"
            | "selftest"
            | "up"
            | "attach"
            | "_startup"
            | "_detected"
            | "_closed"
    )
}

const CODEX_SHARED_SERVER_MSG: &str = "huddle: this Codex session gives its commands no herdr-app terminal (HC_TERMINAL_ID is unset), so huddle cannot tell which agent you are. If this Codex runs in herdr-app, its session is running in Codex's shared background server: start Codex with --no-daemon (or ask your user to turn off Codex's background server) and restart this Codex.";

fn check_codex_shared_server() -> Result<(), &'static str> {
    let inside = env::var_os("HC_TERMINAL_ID").is_some_and(|v| !v.is_empty())
        || env::var_os("HERDR_PANE_ID").is_some_and(|v| !v.is_empty())
        || env::var_os("HUDDLE_ID").is_some_and(|v| !v.is_empty());
    let has_codex_thread = env::var_os("CODEX_THREAD_ID").is_some_and(|v| !v.is_empty());
    if !inside && has_codex_thread {
        return Err(CODEX_SHARED_SERVER_MSG);
    }
    Ok(())
}

const USAGE_TEXT: &str = "\
usage: huddle <command> [args]

commands:
  version                                         print huddle version
  install [--yes]                                 set up huddle, daemon service, CLI rules, and desktop MCP
  update                                          download and install the latest release
  uninstall [--yes] [--purge]                     undo huddle install (--purge also removes config dir)
  doctor                                          check install, daemon, backends, CLIs, and desktop MCP
  selftest [clis...] [--backend hc|herdr] [--keep] run one subagent turn per installed CLI
  daemon                                          run the huddle daemon in the foreground
  status                                          show daemon status (starts daemon if not running)
  agents                                          list live terminals/agents
  me [--name X] [--charter X] [--doing X] [--json] show or set your name, charter and what you are doing
  rename <agent> <new-name>                       rename a main agent (from your own terminal)
  peers [words...] [--json]                       list main agents and their charters
  find <words...> [--json]                        find main agents matching words
  tell [--replace] <to> [text...]                 send a one-way message to an agent
  ask <to> [text...] [--no-wait] [--timeout S] [--replace]
                                                  ask a main agent and wait for its reply
  reply <qid> [text...]                           answer a question addressed to you
  inbox                                           read the messages waiting for you now
  profiles [--json]                               list installed subagent profiles
  spawn <profile> -n NAME [-d DESC] [-C DIR] [--in CHANNEL] [--no-wait] [--timeout S] [prompt...]
                                                  start a subagent and run turn 1
  send NAME [--no-wait] [--timeout S] [prompt...] run the next turn on a subagent
  wait NAME [--timeout S]                         wait for a subagent's current turn
  result NAME [N | --turn N]                      print a subagent's saved turn output
  steer NAME [text...]                            add a note to a subagent mid-turn
  stop NAME                                       interrupt a subagent's running turn
  destroy NAME                                    end a subagent for good, with all it knows
  destroy --all MAIN-AGENT                        end all subagents of a main agent, and its channels (you, from a terminal)
  ls [--json]                                     list your live subagents
  peek NAME [-n LINES]                            show a subagent's screen
  answer NAME [keys...] [--text T]                answer a subagent's blocking dialog
  channel                                         list the channels: goal, how many agents
  channel CHANNEL [-n LINES]                      show one: goal, pins, who is in it, what was said
  channel new CHANNEL [--goal TEXT] [NAME...]     open a channel and invite agents to it
  channel goal CHANNEL [--set TEXT]               show or set what is worked on in it (main agents)
  channel pin CHANNEL [--replace N | --remove N] [text...]
                                                  show, add, change or remove pins
  channel invite CHANNEL NAME...
  channel join|leave|mute|unmute|archive|unarchive CHANNEL
  say CHANNEL [text...]                           say something in a channel
  <cli> [-C DIR] [-n NAME] [--profile P] [--session herdr-app|NAME] [prompt...]
                                                  start a main agent (claude, codex, kimi, grok, agy, qodercli, pi)
  mcp-url                                         print the MCP URL with auth token in the path
  mcp                                             stdio-to-HTTP JSON-RPC bridge for desktop MCP clients
";

fn print_usage(w: &mut dyn Write) {
    let _ = w.write_all(USAGE_TEXT.as_bytes());
}

fn format_uptime(secs: i64) -> String {
    let s = secs.max(0);
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let rem = s % 60;
    if h > 0 {
        format!("{h}h{m}m{rem}s")
    } else if m > 0 {
        format!("{m}m{rem}s")
    } else {
        format!("{rem}s")
    }
}

#[inline(never)]
fn exit_usage(msg: impl Into<String>) -> CliErr {
    CliErr::Exit {
        code: 2,
        msg: msg.into(),
    }
}

#[inline(never)]
fn unknown_flag(cmd: &str, arg: &str) -> CliErr {
    exit_usage(format!("huddle {cmd}: unknown flag {arg:?}"))
}

#[inline(never)]
fn unexpected_arg(cmd: &str, arg: &str) -> CliErr {
    exit_usage(format!("huddle {cmd}: unexpected argument {arg:?}"))
}

#[inline(never)]
fn take_val<'a>(
    cmd: &str,
    flag: &str,
    what: &str,
    args: &'a [String],
    i: &mut usize,
) -> Result<&'a str, CliErr> {
    if *i + 1 >= args.len() {
        return Err(exit_usage(format!("huddle {cmd}: {flag} requires {what}")));
    }
    *i += 1;
    Ok(args[*i].as_str())
}

#[inline(never)]
fn parse_timeout(cmd: &str, raw: &str, positive_only: bool) -> Result<f64, CliErr> {
    match raw.parse::<f64>() {
        Ok(v) if v.is_finite() && (if positive_only { v > 0.0 } else { v >= 0.0 }) => Ok(v),
        _ => Err(exit_usage(format!("huddle {cmd}: invalid --timeout {raw:?}"))),
    }
}

fn run_status() -> Result<(), CliErr> {
    let st: StatusResult = client::call::<(), StatusResult>(OP_STATUS, None)?;
    println!("pid:     {}", st.pid);
    println!("version: {}", st.version);
    println!("uptime:  {}", format_uptime(st.uptime_seconds));
    println!("socket:  {}", st.socket_path);
    println!("mcp:     {}", st.mcp_url);
    Ok(())
}

fn run_agents() -> Result<(), CliErr> {
    let res: AgentsResult = client::call::<(), AgentsResult>(OP_AGENTS, None)?;
    if res.agents.is_empty() {
        println!("No live agents.");
        return Ok(());
    }

    let mut rows: Vec<Vec<String>> = Vec::with_capacity(res.agents.len() + 1);
    rows.push(vec![
        "ADDRESS".into(),
        "NAME".into(),
        "PROGRAM".into(),
        "FOLDER".into(),
        "STATUS".into(),
        "DOING".into(),
        "PARENT".into(),
    ]);
    for a in &res.agents {
        rows.push(vec![
            dash_empty(&a.address),
            dash_empty(&a.name),
            dash_empty(&a.program),
            dash_empty(&a.folder),
            dash_empty(&a.status),
            dash_empty(&one_line(&a.doing)),
            dash_empty(&a.parent),
        ]);
    }
    util::print_table(&mut io::stdout(), &rows);
    Ok(())
}

fn run_profiles(args: &[String]) -> Result<(), CliErr> {
    let mut want_json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => want_json = true,
            "-h" | "--help" => {
                println!("usage: huddle profiles [--json]");
                return Ok(());
            }
            _ => return Err(unexpected_arg("profiles", arg)),
        }
    }

    if let Some(notice) = config::legacy_toml_notice() {
        eprintln!("{notice}");
    }

    let res: ProfilesResult = client::call::<(), ProfilesResult>(OP_PROFILES, None)?;
    if want_json {
        let mut arr = Array::new();
        for p in &res.profiles {
            arr.push(ipc::ToValue::to_value(p));
        }
        println!("{}", util::pretty_json(&Value::Array(arr)));
        return Ok(());
    }
    if res.profiles.is_empty() {
        println!("(no profiles)");
        return Ok(());
    }
    for p in &res.profiles {
        println!("{}  ({})\n    {}", p.name, p.kind, p.r#use);
    }
    Ok(())
}

fn run_me(args: &[String]) -> Result<(), CliErr> {
    let mut charter: Option<String> = None;
    let mut doing: Option<String> = None;
    let mut name: Option<String> = None;
    let mut want_json = false;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--json" {
            want_json = true;
        } else if arg == "--charter" {
            charter = Some(take_val("me", "--charter", "a value", args, &mut i)?.into());
        } else if let Some(v) = arg.strip_prefix("--charter=") {
            charter = Some(v.into());
        } else if arg == "--name" {
            name = Some(take_val("me", "--name", "a value", args, &mut i)?.into());
        } else if let Some(v) = arg.strip_prefix("--name=") {
            name = Some(v.into());
        } else if arg == "--doing" {
            doing = Some(take_val("me", "--doing", "a value", args, &mut i)?.into());
        } else if let Some(v) = arg.strip_prefix("--doing=") {
            doing = Some(v.into());
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle me [--name X] [--charter X] [--doing X] [--json]");
            return Ok(());
        } else {
            return Err(unexpected_arg("me", arg));
        }
        i += 1;
    }

    let req_args = MeArgs {
        charter,
        doing,
        name,
    };
    let rec: AgentRecord = client::call(OP_ME, Some(&req_args))?;
    if want_json {
        println!("{}", util::pretty_json(&rec.to_json_value()));
        return Ok(());
    }
    if rec.tier == "sub" {
        println!("{}", format_sub(&rec));
    } else {
        println!("{}", format_main(&rec, &rec.id, false));
    }
    Ok(())
}

fn run_rename(args: &[String]) -> Result<(), CliErr> {
    const USAGE: &str = "usage: huddle rename <agent> <new-name>";
    if args.first().is_some_and(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let [agent, name] = args else {
        return Err(exit_usage(USAGE));
    };
    let req = RenameArgs {
        agent: agent.clone(),
        name: name.clone(),
    };
    let rec: AgentRecord = client::call(OP_RENAME, Some(&req))?;
    eprintln!("[huddle] {agent} is now {}", rec.id);
    Ok(())
}

fn run_peers(args: &[String], require_query: bool) -> Result<(), CliErr> {
    let mut want_json = false;
    let mut query: Vec<String> = Vec::new();
    let cmd_name = if require_query { "find" } else { "peers" };

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            query.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "--json" {
            want_json = true;
        } else if arg == "-h" || arg == "--help" {
            println!(
                "{}",
                if require_query {
                    "usage: huddle find <words...> [--json]"
                } else {
                    "usage: huddle peers [words...] [--json]"
                }
            );
            return Ok(());
        } else if arg.starts_with('-') {
            return Err(unknown_flag(cmd_name, arg));
        } else {
            query.push(args[i].clone());
        }
        i += 1;
    }

    if require_query && query.is_empty() {
        return Err(exit_usage("usage: huddle find <words...> [--json]"));
    }

    let req_args = PeersArgs {
        query: if query.is_empty() { None } else { Some(query) },
    };
    let res: PeersResult = client::call(OP_PEERS, Some(&req_args))?;
    if want_json {
        let mut arr = Array::new();
        for a in &res.agents {
            arr.push(a.to_json_value());
        }
        println!("{}", util::pretty_json(&Value::Array(arr)));
        return Ok(());
    }
    if res.agents.is_empty() {
        println!("(no main agents)");
        return Ok(());
    }
    let show_session = res.scope.is_empty();
    for a in &res.agents {
        println!("{}", format_main(a, &res.you, show_session));
    }
    Ok(())
}

const TELL_USAGE: &str = "usage: huddle tell [--replace] <to> [text...]";

fn run_tell(args: &[String]) -> Result<(), CliErr> {
    let replace = args.first().is_some_and(|a| a == "--replace");
    let args = &args[replace as usize..];
    if args.is_empty() {
        return Err(exit_usage(TELL_USAGE));
    }
    if args[0] == "-h" || args[0] == "--help" {
        println!("{TELL_USAGE}");
        return Ok(());
    }
    let to = args[0].clone();
    let text = read_message_text(&args[1..])?;

    let req = TellArgs {
        to,
        text,
        replace: replace.then_some(true),
    };
    let res: TellResult = client::call(OP_TELL, Some(&req))?;
    if let Some(how) = res.how {
        eprintln!("[huddle] message for {}. {how}", res.to);
        return Ok(());
    }
    eprintln!(
        "[huddle] message for {} queued{}; it arrives when {} is idle and its input box is empty",
        res.to,
        replace_note(replace, res.replaced),
        res.to
    );
    Ok(())
}

fn replace_note(asked: bool, replaced: bool) -> &'static str {
    if replaced {
        " in place of your earlier one"
    } else if asked {
        " (no earlier message of yours was still waiting)"
    } else {
        ""
    }
}

const ASK_USAGE: &str = "usage: huddle ask <to> [text...] [--no-wait] [--timeout S] [--replace]";

fn run_ask(args: &[String]) -> Result<(), CliErr> {
    let mut no_wait = false;
    let mut replace = false;
    let mut timeout_sec: f64 = 0.0;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "--no-wait" {
            no_wait = true;
        } else if arg == "--replace" {
            replace = true;
        } else if arg == "--timeout" {
            timeout_sec = parse_timeout("ask", take_val("ask", "--timeout", "a value", args, &mut i)?, false)?;
        } else if let Some(raw) = arg.strip_prefix("--timeout=") {
            timeout_sec = parse_timeout("ask", raw, false)?;
        } else if arg == "-h" || arg == "--help" {
            println!("{ASK_USAGE}");
            return Ok(());
        } else if arg.starts_with('-') && pos.is_empty() {
            return Err(unknown_flag("ask", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.is_empty() {
        return Err(exit_usage(ASK_USAGE));
    }

    let to = pos[0].clone();
    let text = read_message_text(&pos[1..])?;
    let req = AskArgs {
        to,
        text,
        no_wait: if no_wait { Some(true) } else { None },
        timeout_seconds: if timeout_sec > 0.0 {
            Some(timeout_sec)
        } else {
            None
        },
        replace: replace.then_some(true),
    };

    let res: AskResult = if no_wait {
        client::call(OP_ASK, Some(&req))?
    } else {
        util::install_stop_signal();
        client::call_long(OP_ASK, Some(&req))?
    };

    if let Some(by) = &res.replaced_by {
        if by.is_empty() {
            eprintln!(
                "[huddle] question {} was replaced by your later message before {} saw it; it gets no reply",
                res.id, res.to
            );
        } else {
            eprintln!(
                "[huddle] question {} was replaced by {by} before {} saw it; the reply will come to {by}",
                res.id, res.to
            );
        }
        return Ok(());
    }
    if res.queued {
        eprintln!(
            "[huddle] question {} for {} queued{}; the reply will be delivered to you",
            res.id,
            res.to,
            replace_note(replace, res.replaced)
        );
        return Ok(());
    }
    if res.timed_out {
        eprintln!(
            "[huddle] no reply from {} yet; it will be delivered to you when it comes ({})",
            res.to, res.id
        );
        return Err(CliErr::Exit {
            code: EXIT_TIMEOUT,
            msg: String::new(),
        });
    }

    eprintln!("[huddle] reply from {} to {}:", res.to, res.id);
    println!("{}", res.reply);
    Ok(())
}

fn run_inbox(args: &[String]) -> Result<(), CliErr> {
    if let Some(arg) = args.first() {
        if arg == "-h" || arg == "--help" {
            println!("usage: huddle inbox");
            return Ok(());
        }
        return Err(unexpected_arg("inbox", arg));
    }
    let res: InboxResult = client::call::<(), InboxResult>(OP_INBOX, None)?;
    if res.count == 0 {
        println!("No messages wait for you.");
    } else {
        println!("{}", res.text);
    }
    Ok(())
}

fn run_reply(args: &[String]) -> Result<(), CliErr> {
    if args.is_empty() {
        return Err(exit_usage("usage: huddle reply <qid> [text...]"));
    }
    if args[0] == "-h" || args[0] == "--help" {
        println!("usage: huddle reply <qid> [text...]");
        return Ok(());
    }
    let id = args[0].clone();
    let text = read_message_text(&args[1..])?;

    let res: ReplyResult = client::call(OP_REPLY, Some(&ReplyArgs { id, text }))?;
    let target = if res.from.is_empty() {
        "caller"
    } else {
        res.from.as_str()
    };
    eprintln!("[huddle] reply to {} sent to {target}", res.id);
    Ok(())
}

const ANSWER_COMES: &str = "Its answer comes to you once your turn has ended.";

fn run_spawn(args: &[String]) -> Result<(), CliErr> {
    let mut name = String::new();
    let mut desc = String::new();
    let mut dir = String::new();
    let mut channel = String::new();
    let mut no_wait = false;
    let mut timeout_sec: f64 = 0.0;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "--in" {
            channel = take_val("spawn", "--in", "a channel", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--in=") {
            channel = v.into();
        } else if arg == "-n" || arg == "--name" {
            name = take_val("spawn", "-n/--name", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--name=") {
            name = v.into();
        } else if arg == "-d" || arg == "--description" {
            desc = take_val("spawn", "-d/--description", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--description=") {
            desc = v.into();
        } else if arg == "-C" {
            dir = take_val("spawn", "-C", "a directory", args, &mut i)?.into();
        } else if arg == "--no-wait" {
            no_wait = true;
        } else if arg == "--timeout" {
            timeout_sec = parse_timeout("spawn", take_val("spawn", "--timeout", "a value", args, &mut i)?, false)?;
        } else if let Some(raw) = arg.strip_prefix("--timeout=") {
            timeout_sec = parse_timeout("spawn", raw, false)?;
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle spawn <profile> -n NAME [-d DESC] [-C DIR] [--in CHANNEL] [--no-wait] [--timeout S] [prompt...|stdin]");
            return Ok(());
        } else if arg.starts_with('-') && arg != "-" && pos.len() <= 1 {
            return Err(unknown_flag("spawn", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.is_empty() || name.is_empty() {
        return Err(exit_usage("usage: huddle spawn <profile> -n NAME [-d DESC] [-C DIR] [--in CHANNEL] [--no-wait] [--timeout S] [prompt...|stdin]"));
    }
    let profile = pos[0].clone();
    let prompt = read_message_text(&pos[1..])?;
    let req = SpawnArgs {
        profile,
        name,
        description: if desc.is_empty() { None } else { Some(desc) },
        dir: if dir.is_empty() { None } else { Some(dir) },
        prompt,
        no_wait: if no_wait { Some(true) } else { None },
        timeout_seconds: if timeout_sec > 0.0 {
            Some(timeout_sec)
        } else {
            None
        },
        channel: (!channel.is_empty()).then_some(channel),
    };

    let out: TurnOutcome = if no_wait {
        client::call_slow(OP_SPAWN, Some(&req))?
    } else {
        util::install_stop_signal();
        client::call_long(OP_SPAWN, Some(&req))?
    };
    if out.status == "queued" {
        eprintln!(
            "[huddle] {} is starting. {}",
            out.name,
            out.note.unwrap_or_else(|| ANSWER_COMES.into())
        );
        return Ok(());
    }
    handle_turn_outcome(out)
}

fn run_send(args: &[String]) -> Result<(), CliErr> {
    let mut no_wait = false;
    let mut timeout_sec: f64 = 0.0;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "--no-wait" {
            no_wait = true;
        } else if arg == "--timeout" {
            timeout_sec = parse_timeout("send", take_val("send", "--timeout", "a value", args, &mut i)?, false)?;
        } else if let Some(raw) = arg.strip_prefix("--timeout=") {
            timeout_sec = parse_timeout("send", raw, false)?;
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle send NAME [--no-wait] [--timeout S] [prompt...|stdin]");
            return Ok(());
        } else if arg.starts_with('-') && arg != "-" && pos.len() <= 1 {
            return Err(unknown_flag("send", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.is_empty() {
        return Err(exit_usage("usage: huddle send NAME [--no-wait] [--timeout S] [prompt...|stdin]"));
    }
    let name = pos[0].clone();
    let prompt = read_message_text(&pos[1..])?;
    let req = SendArgs {
        name,
        prompt,
        no_wait: if no_wait { Some(true) } else { None },
        timeout_seconds: if timeout_sec > 0.0 {
            Some(timeout_sec)
        } else {
            None
        },
    };

    let out: TurnOutcome = if no_wait {
        client::call(OP_SEND, Some(&req))?
    } else {
        util::install_stop_signal();
        client::call_long(OP_SEND, Some(&req))?
    };
    if out.status == "queued" {
        eprintln!(
            "[huddle] turn {} of {} begins. {}",
            out.turn,
            out.name,
            out.note.unwrap_or_else(|| ANSWER_COMES.into())
        );
        return Ok(());
    }
    handle_turn_outcome(out)
}

fn run_wait(args: &[String]) -> Result<(), CliErr> {
    let mut timeout_sec: f64 = 0.0;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--timeout" {
            timeout_sec = parse_timeout("wait", take_val("wait", "--timeout", "a value", args, &mut i)?, false)?;
        } else if let Some(raw) = arg.strip_prefix("--timeout=") {
            timeout_sec = parse_timeout("wait", raw, false)?;
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle wait NAME [--timeout S]");
            return Ok(());
        } else if arg.starts_with('-') {
            return Err(unknown_flag("wait", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.len() != 1 {
        return Err(exit_usage("usage: huddle wait NAME [--timeout S]"));
    }

    let req = WaitArgs {
        name: pos[0].clone(),
        timeout_seconds: if timeout_sec > 0.0 {
            Some(timeout_sec)
        } else {
            None
        },
    };
    util::install_stop_signal();
    let out: TurnOutcome = client::call_long(OP_WAIT, Some(&req))?;
    handle_turn_outcome(out)
}

fn handle_turn_outcome(out: TurnOutcome) -> Result<(), CliErr> {
    match out.status.as_str() {
        "blocked" => {
            eprintln!(
                "[huddle] {} is blocked at a dialog:\n{}\n\nAnswer with: huddle answer {} <keys>   then resume waiting with: huddle wait {}",
                out.name,
                out.screen.as_deref().unwrap_or(""),
                out.name,
                out.name
            );
            Err(CliErr::Exit {
                code: subagents::EXIT_BLOCKED as i32,
                msg: String::new(),
            })
        }
        "timeout" => {
            eprintln!(
                "[huddle] {} is still on turn {}; resume waiting with: huddle wait {}",
                out.name, out.turn, out.name
            );
            Err(CliErr::Exit {
                code: EXIT_TIMEOUT,
                msg: String::new(),
            })
        }
        _ => {
            let took = out.took.as_deref().unwrap_or("");
            let mut msg = format!(
                "[huddle] {} turn {}: {} after {took}.",
                out.name, out.turn, out.status
            );
            if let Some(ref note) = out.note {
                if !note.is_empty() {
                    msg.push(' ');
                    msg.push_str(note);
                }
            }
            eprintln!("{msg}");
            println!("{}", out.text.as_deref().unwrap_or(""));
            if out.exit_code != 0 {
                return Err(CliErr::Exit {
                    code: out.exit_code as i32,
                    msg: String::new(),
                });
            }
            Ok(())
        }
    }
}

fn run_result(args: &[String]) -> Result<(), CliErr> {
    let mut turn_n: i64 = 0;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--turn" {
            turn_n = parse_pos_int("result", "--turn", take_val("result", "--turn", "a number", args, &mut i)?)?;
        } else if let Some(raw) = arg.strip_prefix("--turn=") {
            turn_n = parse_pos_int("result", "--turn", raw)?;
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle result NAME [N | --turn N]");
            return Ok(());
        } else if arg.starts_with('-') {
            return Err(unknown_flag("result", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.is_empty() || pos.len() > 2 {
        return Err(exit_usage("usage: huddle result NAME [N | --turn N]"));
    }
    if pos.len() == 2 {
        turn_n = parse_pos_int("result", "turn", &pos[1])?;
    }

    let req = ResultArgs {
        name: pos[0].clone(),
        turn: if turn_n > 0 { Some(turn_n) } else { None },
    };
    let res: ResultResponse = client::call(OP_RESULT, Some(&req))?;
    println!("{}", res.text);
    Ok(())
}

fn run_steer(args: &[String]) -> Result<(), CliErr> {
    if args.is_empty() {
        return Err(exit_usage("usage: huddle steer NAME [text...|stdin]"));
    }
    if args[0] == "-h" || args[0] == "--help" {
        println!("usage: huddle steer NAME [text...|stdin]");
        return Ok(());
    }
    let name = args[0].clone();
    let text = read_message_text(&args[1..])?;
    let _: EmptyResult = client::call(OP_STEER, Some(&SteerArgs { name, text }))?;
    Ok(())
}

fn run_stop(args: &[String]) -> Result<(), CliErr> {
    if args.len() != 1 || args[0] == "-h" || args[0] == "--help" {
        if args.first().is_some_and(|a| a == "-h" || a == "--help") {
            println!("usage: huddle stop NAME");
            return Ok(());
        }
        return Err(exit_usage("usage: huddle stop NAME"));
    }
    let _: EmptyResult = client::call(
        OP_STOP,
        Some(&NameArgs {
            name: args[0].clone(),
        }),
    )?;
    eprintln!(
        "[huddle] interrupted {}; shell commands it started may keep running",
        args[0]
    );
    Ok(())
}

fn run_peek(args: &[String]) -> Result<(), CliErr> {
    let mut lines: i64 = 30;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-n" || arg == "--lines" {
            lines = parse_pos_int("peek", "lines", take_val("peek", "-n/--lines", "a number", args, &mut i)?)?;
        } else if let Some(raw) = arg.strip_prefix("--lines=") {
            lines = parse_pos_int("peek", "lines", raw)?;
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle peek NAME [-n|--lines LINES]");
            return Ok(());
        } else if arg.starts_with('-') {
            return Err(unknown_flag("peek", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.len() != 1 {
        return Err(exit_usage("usage: huddle peek NAME [-n|--lines LINES]"));
    }

    let res: PeekResult = client::call(
        OP_PEEK,
        Some(&PeekArgs {
            name: pos[0].clone(),
            lines: Some(lines),
        }),
    )?;
    println!("{}", format_sub(&res.agent));
    println!("{}", res.screen);
    Ok(())
}

fn run_answer(args: &[String]) -> Result<(), CliErr> {
    let mut text = String::new();
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "--text" {
            text = take_val("answer", "--text", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--text=") {
            text = v.into();
        } else if arg == "-h" || arg == "--help" {
            println!("usage: huddle answer NAME [keys...] [--text T]");
            return Ok(());
        } else if arg.starts_with('-') && pos.is_empty() {
            return Err(unknown_flag("answer", arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if pos.is_empty() {
        return Err(exit_usage("usage: huddle answer NAME [keys...] [--text T]"));
    }

    let keys = pos[1..].to_vec();
    let res: AnswerResult = client::call(
        OP_ANSWER,
        Some(&AnswerArgs {
            name: pos[0].clone(),
            text: if text.is_empty() { None } else { Some(text) },
            keys: if keys.is_empty() { None } else { Some(keys) },
        }),
    )?;
    println!("{}", res.screen);
    Ok(())
}

#[inline(never)]
fn parse_pos_int(cmd: &str, label: &str, raw: &str) -> Result<i64, CliErr> {
    match raw.parse::<i64>() {
        Ok(v) if v > 0 => Ok(v),
        _ => Err(exit_usage(format!("huddle {cmd}: invalid {label} {raw:?}"))),
    }
}

const CLOSE_RENAMED: &str = "huddle: close is now called destroy: huddle destroy NAME ends the agent for good, with its conversation and all it has read. An idle agent costs no tokens. A piece of work that is finished: huddle channel archive CHANNEL, which keeps its agents";
const SWARM_GONE: &str = "huddle: there is no huddle swarm command. Agents work together in channels: huddle channel new CHANNEL --goal TEXT, huddle spawn PROFILE -n NAME --in CHANNEL, huddle channel";
const DESTROY_USAGE: &str = "usage: huddle destroy NAME\n       huddle destroy --all MAIN-AGENT   (you, from a terminal of your own)";

fn run_destroy(args: &[String]) -> Result<(), CliErr> {
    match args {
        [h] if h == "-h" || h == "--help" => {
            println!("{DESTROY_USAGE}");
            return Ok(());
        }
        [all, owner] if all == "--all" => {
            return swarm_call(SwarmArgs {
                action: "destroy all".into(),
                swarm: owner.clone(),
                ..Default::default()
            });
        }
        [name] if !name.starts_with('-') => {}
        _ => return Err(exit_usage(DESTROY_USAGE)),
    }
    let res: CloseResult = client::call(
        OP_CLOSE,
        Some(&NameArgs {
            name: args[0].clone(),
        }),
    )?;
    eprintln!("[huddle] destroyed {}", res.id);
    if !res.passed.is_empty() {
        let names: Vec<&str> = res.passed.iter().map(|p| hub::short_name(p)).collect();
        eprintln!("[huddle] still running, started by it: {}", names.join(", "));
    }
    Ok(())
}

fn run_ls(args: &[String]) -> Result<(), CliErr> {
    let mut want_json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => want_json = true,
            "-h" | "--help" => {
                println!("usage: huddle ls [--json]");
                return Ok(());
            }
            _ => return Err(unexpected_arg("ls", arg)),
        }
    }

    let res: LsResult = client::call::<(), LsResult>(OP_LS, None)?;
    if want_json {
        let mut arr = Array::new();
        for s in &res.subagents {
            arr.push(s.to_json_value());
        }
        println!("{}", util::pretty_json(&Value::Array(arr)));
        return Ok(());
    }
    if res.subagents.is_empty() {
        println!("(no subagents)");
        return Ok(());
    }
    for s in &res.subagents {
        println!("{}", format_sub(s));
    }
    Ok(())
}

fn run_start_main(cli: &str, args: &[String]) -> Result<(), CliErr> {
    let mut dir = String::new();
    let mut name = String::new();
    let mut profile = String::new();
    let mut backend_kind = String::new();
    let mut session = String::new();
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            pos.extend(args[i + 1..].iter().cloned());
            break;
        } else if arg == "-C" || arg == "--cwd" {
            dir = take_val(cli, arg, "a directory", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--cwd=") {
            dir = v.into();
        } else if arg == "-n" || arg == "--name" {
            name = take_val(cli, "-n/--name", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--name=") {
            name = v.into();
        } else if arg == "--profile" {
            profile = take_val(cli, "--profile", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--profile=") {
            profile = v.into();
        } else if arg == "--backend" {
            backend_kind = take_val(cli, "--backend", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--backend=") {
            backend_kind = v.into();
        } else if arg == "--session" {
            session = take_val(cli, "--session", "a value", args, &mut i)?.into();
        } else if let Some(v) = arg.strip_prefix("--session=") {
            session = v.into();
        } else if arg == "-h" || arg == "--help" {
            println!(
                "usage: huddle {cli} [-C DIR] [-n NAME] [--profile PROFILE] [--session herdr-app|NAME] [prompt...]"
            );
            return Ok(());
        } else if arg.starts_with('-') && arg != "-" && pos.is_empty() {
            return Err(unknown_flag(cli, arg));
        } else {
            pos.push(args[i].clone());
        }
        i += 1;
    }

    if !dir.is_empty() && !Path::new(&dir).is_absolute() && !dir.starts_with('~') {
        if let Ok(cwd) = env::current_dir() {
            dir = cwd.join(&dir).to_string_lossy().into_owned();
        }
    }

    let mut prompt = String::new();
    if !pos.is_empty() && pos != ["-"] {
        prompt = pos.join(" ");
    } else if !util::is_stdin_tty() {
        let mut raw = String::new();
        if io::stdin().read_to_string(&mut raw).is_ok() {
            let text = raw.trim_end_matches(['\r', '\n']);
            if !text.trim().is_empty() {
                prompt = text.to_string();
            }
        }
    }

    let req = StartMainArgs {
        cli: Some(cli.to_string()),
        profile: if profile.is_empty() { None } else { Some(profile) },
        backend: if backend_kind.is_empty() {
            None
        } else {
            Some(backend_kind)
        },
        session: if session.is_empty() { None } else { Some(session) },
        dir: if dir.is_empty() { None } else { Some(dir) },
        prompt: if prompt.is_empty() { None } else { Some(prompt) },
        name: if name.is_empty() { None } else { Some(name) },
    };

    let res: StartMainResult =
        client::call_with_timeout(OP_START_MAIN, Some(&req), Some(Duration::from_secs(135)), false)?;
    println!("id:      {}", res.agent);
    println!("address: {}", res.address);
    Ok(())
}

fn run_herdr_hook(event: &str) -> Result<(), CliErr> {
    let mut pane_id = None;
    if event == "detected" {
        if let Ok(raw) = env::var("HERDR_PLUGIN_EVENT_JSON") {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                if let Ok(val) = json::from_str::<Value>(trimmed) {
                    pane_id = find_json_string_key(&val, "pane_id");
                }
            }
        }
    }
    let _: EmptyResult = client::call(
        OP_HERDR_EVENT,
        Some(&HerdrEventArgs {
            event: event.to_string(),
            pane_id,
        }),
    )?;
    Ok(())
}

fn find_json_string_key(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(obj) => {
            if let Some(Value::String(s)) = obj.get(key) {
                if !s.is_empty() {
                    return Some(s.clone());
                }
            }
            for val in obj.values() {
                if let Some(found) = find_json_string_key(val, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(arr) => {
            for item in arr.iter() {
                if let Some(found) = find_json_string_key(item, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn swarm_call(req: SwarmArgs) -> Result<(), CliErr> {
    let res: TextResult = client::call_slow(OP_SWARM, Some(&req))?;
    println!("{}", res.text);
    Ok(())
}

/// Splits the arguments of `cmd` into words and the values of `flags`; a flag
/// ending in "!" takes no value. After `names` words comes a text: whatever looks
/// like a flag there is text, except that `--name` flags of this command are
/// refused. They belong before the text, and guessing could remove something.
fn split_flags(
    cmd: &str,
    args: &[String],
    flags: &[&str],
    names: usize,
) -> Result<(Vec<String>, BTreeMap<String, String>), CliErr> {
    let mut words = Vec::new();
    let mut vals = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "--" {
            words.extend(args[i + 1..].iter().cloned());
            break;
        }
        let text = words.len() > names;
        let flag = arg.split('=').next().unwrap_or(arg);
        if text && flag.starts_with("--") && flags.contains(&flag) {
            return Err(exit_usage(format!(
                "huddle {cmd}: {flag} goes before the text; if it is part of the text, quote the text as one argument or put -- before it"
            )));
        }
        // A flag has no spaces before its value; a quoted text may begin with a dash.
        let spaced = arg.split('=').next().is_some_and(|f| f.contains(char::is_whitespace));
        if text || spaced || arg == "-" || !arg.starts_with('-') {
            words.push(args[i].clone());
        } else {
            let (name, given) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v)),
                _ => (arg, None),
            };
            let val = if flags.contains(&format!("{name}!").as_str()) && given.is_none() {
                String::new()
            } else if !flags.contains(&name) {
                return Err(unknown_flag(cmd, arg));
            } else if let Some(v) = given {
                v.to_string()
            } else {
                take_val(cmd, name, "a value", args, &mut i)?.to_string()
            };
            vals.insert(name.to_string(), val);
        }
        i += 1;
    }
    Ok((words, vals))
}

const CHANNEL_USAGE: &str = "\
usage: huddle channel                         list the channels
       huddle channel CHANNEL [-n LINES]      show one
       huddle channel new CHANNEL [--goal TEXT] [NAME...]
       huddle channel goal CHANNEL [--set TEXT]
       huddle channel pin CHANNEL [--replace N | --remove N] [text...]
       huddle channel invite CHANNEL NAME...
       huddle channel join|leave|mute|unmute|archive|unarchive CHANNEL
A text of - is read from stdin. From your own terminal, --of MAIN-AGENT says
whose channels are meant.";

fn run_channel(args: &[String]) -> Result<(), CliErr> {
    if args.first().is_some_and(|a| matches!(a.as_str(), "-h" | "--help" | "help")) {
        println!("{CHANNEL_USAGE}");
        return Ok(());
    }
    // The first word, after any flags with their values, is a command or a channel
    // to look at.
    let mut at = 0;
    while args.get(at).is_some_and(|a| a.starts_with('-')) {
        at += if args[at] == "--" || args[at].contains('=') { 1 } else { 2 };
    }
    let mut rest = args.to_vec();
    let action = match args.get(at).map(String::as_str) {
        None => "list",
        Some(a) if swarm::VERBS.contains(&a) => {
            rest.remove(at);
            match a {
                "ls" => "list",
                "log" | "view" | "show" => "view",
                _ => a,
            }
        }
        Some(_) => "view",
    };
    let (flags, names): (&[&str], usize) = match action {
        "view" => (&["-n", "--of"], 9),
        "new" => (&["--goal"], usize::MAX),
        "goal" => (&["--set", "--of"], 9),
        "pin" => (&["--replace", "--remove", "--of"], 1),
        _ => (&["--of"], usize::MAX),
    };
    let (words, vals) = split_flags("channel", &rest, flags, names)?;
    let number = |flag: &str| match vals.get(flag) {
        Some(raw) => parse_pos_int("channel", flag, raw),
        None => Ok(0),
    };
    let text = |flag: &str| optional_text(&vals.get(flag).cloned().into_iter().collect::<Vec<_>>());
    let mut req = SwarmArgs {
        action: action.to_string(),
        swarm: vals.get("--of").cloned().unwrap_or_default(),
        channel: words.first().cloned().unwrap_or_default(),
        ..Default::default()
    };
    let more = words.get(1..).unwrap_or_default();
    match (action, words.len()) {
        ("list", 0) | ("join" | "leave" | "mute" | "unmute" | "archive" | "unarchive", 1) => {}
        ("view", 1) => req.n = number("-n")?,
        ("invite", 2..) => req.names = more.to_vec(),
        ("new", 1..) => {
            req.names = more.to_vec();
            req.text = text("--goal")?;
        }
        ("goal", 1) => {
            req.n = vals.contains_key("--set") as i64;
            req.text = text("--set")?;
        }
        ("pin", 1..) => {
            req.n = number("--remove")?;
            if req.n > 0 {
                if !more.is_empty() || vals.contains_key("--replace") {
                    return Err(exit_usage("huddle channel: --remove N takes no text; --replace N changes a pin"));
                }
            } else {
                req.n = number("--replace")?;
                req.text = optional_text(more)?;
                if req.n > 0 && req.text.is_empty() {
                    return Err(exit_usage("huddle channel: --replace needs the new text"));
                }
            }
        }
        _ => return Err(exit_usage(CHANNEL_USAGE)),
    }
    swarm_call(req)
}

fn run_say(args: &[String]) -> Result<(), CliErr> {
    const USAGE: &str = "usage: huddle say CHANNEL [text...|stdin]";
    match args.first().map(String::as_str) {
        None => return Err(exit_usage(USAGE)),
        Some("-h" | "--help") => {
            println!("{USAGE}");
            return Ok(());
        }
        Some(_) => {}
    }
    swarm_call(SwarmArgs {
        action: "say".into(),
        channel: args[0].clone(),
        text: read_message_text(&args[1..])?,
        ..Default::default()
    })
}

/// A text that may be left out. Reading stdin unasked could wait for good in an
/// agent's shell.
fn optional_text(parts: &[String]) -> Result<String, CliErr> {
    match parts {
        [] => Ok(String::new()),
        [empty] if empty.is_empty() => Ok(String::new()),
        _ => read_message_text(parts),
    }
}

/// A text from the arguments, or from stdin when there are none or only "-".
fn read_message_text(parts: &[String]) -> Result<String, CliErr> {
    if !parts.is_empty() && !matches!(parts, [dash] if dash == "-") {
        return Ok(parts.join(" "));
    }
    if !util::is_stdin_tty() {
        let mut raw = String::new();
        io::stdin()
            .read_to_string(&mut raw)
            .map_err(|e| CliErr::Msg(format!("read stdin: {e}")))?;
        let text = raw.trim_end_matches(['\r', '\n']);
        if !text.trim().is_empty() {
            return Ok(text.to_string());
        }
    }
    Err(CliErr::Exit {
        code: 1,
        msg: "huddle: give the text as an argument or on stdin (heredoc)".into(),
    })
}

fn run_install(args: &[String]) -> Result<(), CliErr> {
    let mut yes = false;
    for a in args {
        match a.as_str() {
            "--yes" | "-y" => yes = true,
            "-h" | "--help" => {
                println!("usage: huddle install [--yes]");
                return Ok(());
            }
            _ => return Err(unknown_flag("install", a)),
        }
    }
    let env = setup::Env::from_process()?;
    let stdin = io::stdin();
    let mut r = stdin.lock();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let code = setup::run_install(&env, yes, util::is_stdin_tty(), &mut r, &mut out, &mut err);
    if code != 0 {
        return Err(CliErr::Exit {
            code,
            msg: String::new(),
        });
    }
    Ok(())
}

fn run_update(args: &[String]) -> Result<(), CliErr> {
    if let Some(a) = args.first() {
        if a == "-h" || a == "--help" {
            println!("usage: huddle update    download and install the latest release");
            return Ok(());
        }
        return Err(unknown_flag("update", a));
    }
    let env = setup::Env::from_process()?;
    let stdin = io::stdin();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    match setup::update::run_update(&env, &mut stdin.lock(), &mut out, &mut err) {
        0 => Ok(()),
        code => Err(CliErr::Exit { code, msg: String::new() }),
    }
}

fn run_uninstall(args: &[String]) -> Result<(), CliErr> {
    let (mut yes, mut purge) = (false, false);
    for a in args {
        match a.as_str() {
            "--yes" | "-y" => yes = true,
            "--purge" => purge = true,
            "-h" | "--help" => {
                println!("usage: huddle uninstall [--yes] [--purge]");
                return Ok(());
            }
            _ => return Err(unknown_flag("uninstall", a)),
        }
    }
    let env = setup::Env::from_process()?;
    let stdin = io::stdin();
    let mut r = stdin.lock();
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let code = setup::run_uninstall(
        &env,
        yes,
        purge,
        util::is_stdin_tty(),
        &mut r,
        &mut out,
        &mut err,
    );
    if code != 0 {
        return Err(CliErr::Exit {
            code,
            msg: String::new(),
        });
    }
    Ok(())
}

fn run_doctor(args: &[String]) -> Result<(), CliErr> {
    for a in args {
        if a == "-h" || a == "--help" {
            println!("usage: huddle doctor");
            return Ok(());
        }
        return Err(unexpected_arg("doctor", a));
    }
    let env = setup::Env::from_process()?;
    let mut out = io::stdout();
    let code = setup::doctor::run_doctor(&env, &mut out);
    if code != 0 {
        return Err(CliErr::Exit {
            code,
            msg: String::new(),
        });
    }
    Ok(())
}

fn run_selftest(args: &[String]) -> Result<(), CliErr> {
    let mut opts = setup::selftest::SelftestOptions::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--keep" {
            opts.keep = true;
        } else if a == "--backend" {
            opts.backend = take_val("selftest", "--backend", "hc or herdr", args, &mut i)?.into();
        } else if let Some(v) = a.strip_prefix("--backend=") {
            opts.backend = v.into();
        } else if a == "--timeout" {
            opts.timeout_secs = parse_timeout("selftest", take_val("selftest", "--timeout", "seconds", args, &mut i)?, true)?;
        } else if let Some(v) = a.strip_prefix("--timeout=") {
            opts.timeout_secs = parse_timeout("selftest", v, true)?;
        } else if a == "-h" || a == "--help" {
            println!("usage: huddle selftest [claude|codex|kimi|grok|agy|qodercli|pi...] [--backend hc|herdr] [--keep] [--timeout S]");
            return Ok(());
        } else if a.starts_with('-') {
            return Err(unknown_flag("selftest", a));
        } else {
            opts.kinds.push(args[i].clone());
        }
        i += 1;
    }
    let (mut out, mut err) = (io::stdout(), io::stderr());
    let code = setup::selftest::run_selftest(opts, &mut out, &mut err);
    if code != 0 {
        return Err(CliErr::Exit {
            code,
            msg: String::new(),
        });
    }
    Ok(())
}

fn run_mcp_url() -> Result<(), CliErr> {
    let token_path = paths::token_path()?;
    let token = mcp::load_or_create_token(&token_path)?;
    let port = paths::mcp_port()?;
    println!("http://127.0.0.1:{port}/mcp/{token}");
    Ok(())
}

fn format_main(rec: &AgentRecord, you: &str, show_session: bool) -> String {
    let you_suffix = if !you.is_empty() && rec.id == you {
        " (you)"
    } else {
        ""
    };
    let mut out = if show_session && !rec.scope.is_empty() {
        format!(
            "{}{}  [{}, {}, {}]  {}",
            rec.id, you_suffix, rec.kind, rec.state, rec.scope, rec.project
        )
    } else {
        format!(
            "{}{}  [{}, {}]  {}",
            rec.id, you_suffix, rec.kind, rec.state, rec.project
        )
    };
    if !rec.charter.is_empty() {
        out.push_str("\n    charter: ");
        out.push_str(&rec.charter);
    }
    if !rec.doing.is_empty() {
        out.push_str("\n    doing:   ");
        out.push_str(&rec.doing);
    }
    out
}

fn format_sub(rec: &AgentRecord) -> String {
    let turn_state = match rec.turn {
        Some(ref t) if t.n > 0 => format!(
            "turn {} {} {}",
            t.n,
            t.status,
            t.took.as_deref().unwrap_or("")
        ),
        _ => "no turn".to_string(),
    };
    let mut out = format!(
        "{}  [{}, {}]  {turn_state}",
        hub::short_name(&rec.id),
        rec.profile,
        rec.state
    );
    if !rec.description.is_empty() {
        out.push_str("\n    ");
        out.push_str(&rec.description);
    }
    if !rec.doing.is_empty() {
        out.push_str("\n    doing: ");
        out.push_str(&rec.doing);
    }
    out
}

fn dash_empty(s: &str) -> String {
    if s.trim().is_empty() {
        "-".to_string()
    } else {
        s.to_string()
    }
}

fn one_line(s: &str) -> String {
    s.replace("\r\n", " ")
        .replace(['\n', '\t'], " ")
        .trim()
        .to_string()
}

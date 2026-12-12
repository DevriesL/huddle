/// English strings for huddle CLI output.
pub struct En;

impl super::Lang for En {
    // ── top-level / misc ──────────────────────────────────────────────────
    fn unknown_subcommand(&self, cmd: &str) -> String {
        format!("unknown subcommand {cmd:?}\n")
    }
    fn codex_shared_server_msg(&self) -> &str {
        "huddle: this Codex session gives its commands no herdr-app terminal \
(HC_TERMINAL_ID is unset), so huddle cannot tell which agent you are. \
If this Codex runs in herdr-app, its session is running in Codex's shared \
background server: start Codex with --no-daemon (or ask your user to turn off \
Codex's background server) and restart this Codex."
    }
    fn give_text_on_stdin(&self) -> &str {
        "huddle: give the text as an argument or on stdin (heredoc)"
    }

    // ── usage text ────────────────────────────────────────────────────────
    fn usage_text(&self) -> &str {
        "usage: huddle <command> [args]

commands:
  version                                         print huddle version
  install [--yes]                                 set up huddle, daemon service, CLI rules, and desktop MCP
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
  tell [--replace] <to> [text...]                 send a one-way message to a main agent
  ask <to> [text...] [--no-wait] [--timeout S] [--replace]
                                                  ask a main agent and wait for its reply
  reply <qid> [text...]                           answer a question addressed to you
  profiles [--json]                               list installed subagent profiles
  spawn <profile> -n NAME [-d DESC] [-C DIR] [--no-wait] [--timeout S] [prompt...]
                                                  start a subagent and run turn 1
  send NAME [--no-wait] [--timeout S] [prompt...] run the next turn on a subagent
  wait NAME [--timeout S]                         wait for a subagent's current turn
  result NAME [N | --turn N]                      print a subagent's saved turn output
  steer NAME [text...]                            add a note to a subagent mid-turn
  stop NAME                                       interrupt a subagent's running turn
  close NAME                                      end and remove a subagent
  ls [--json]                                     list your live subagents
  peek NAME [-n LINES]                            show a subagent's screen
  answer NAME [keys...] [--text T]                answer a subagent's blocking dialog
  <cli> [-C DIR] [-n NAME] [--profile P] [--session herdr-app|NAME] [prompt...]
                                                  start a main agent (claude, codex, kimi, grok, agy)
  mcp-url                                         print the MCP URL with auth token in the path
  mcp                                             stdio-to-HTTP JSON-RPC bridge for desktop MCP clients
"
    }

    // ── status ────────────────────────────────────────────────────────────
    fn status_pid(&self) -> &str { "pid:     " }
    fn status_version(&self) -> &str { "version: " }
    fn status_uptime(&self) -> &str { "uptime:  " }
    fn status_socket(&self) -> &str { "socket:  " }
    fn status_mcp(&self) -> &str { "mcp:     " }

    // ── agents table headers ──────────────────────────────────────────────
    fn col_address(&self) -> &str { "ADDRESS" }
    fn col_name(&self) -> &str { "NAME" }
    fn col_program(&self) -> &str { "PROGRAM" }
    fn col_folder(&self) -> &str { "FOLDER" }
    fn col_status(&self) -> &str { "STATUS" }
    fn col_doing(&self) -> &str { "DOING" }
    fn col_parent(&self) -> &str { "PARENT" }

    // ── peers / ls / me ───────────────────────────────────────────────────
    fn no_live_agents(&self) -> &str { "No live agents." }
    fn no_main_agents(&self) -> &str { "(no main agents)" }
    fn no_profiles(&self) -> &str { "(no profiles)" }
    fn no_subagents(&self) -> &str { "(no subagents)" }
    fn you_suffix(&self) -> &str { " (you)" }
    fn charter_label(&self) -> &str { "\n    charter: " }
    fn doing_label(&self) -> &str { "\n    doing:   " }
    fn doing_short_label(&self) -> &str { "\n    doing: " }
    fn no_turn(&self) -> &str { "no turn" }
    fn turn_label(&self) -> &str { "turn" }

    // ── rename ────────────────────────────────────────────────────────────
    fn renamed(&self, from: &str, to: &str) -> String {
        format!("[huddle] {from} is now {to}")
    }

    // ── tell ──────────────────────────────────────────────────────────────
    fn tell_usage(&self) -> &str { "usage: huddle tell [--replace] <to> [text...]" }
    fn tell_queued(&self, to: &str, replace_note: &str) -> String {
        format!(
            "[huddle] message for {to} queued{replace_note}; it arrives when {to} is idle and its input box is empty"
        )
    }
    fn replace_note_replaced(&self) -> &str { " in place of your earlier one" }
    fn replace_note_no_earlier(&self) -> &str { " (no earlier message of yours was still waiting)" }
    fn replace_note_none(&self) -> &str { "" }

    // ── ask ───────────────────────────────────────────────────────────────
    fn ask_usage(&self) -> &str {
        "usage: huddle ask <to> [text...] [--no-wait] [--timeout S] [--replace]"
    }
    fn ask_replaced_by_empty(&self, id: &str, to: &str) -> String {
        format!(
            "[huddle] question {id} was replaced by your later message before {to} saw it; it gets no reply"
        )
    }
    fn ask_replaced_by(&self, id: &str, by: &str, to: &str) -> String {
        format!(
            "[huddle] question {id} was replaced by {by} before {to} saw it; the reply will come to {by}"
        )
    }
    fn ask_queued(&self, id: &str, to: &str, replace_note: &str) -> String {
        format!(
            "[huddle] question {id} for {to} queued{replace_note}; the reply will be delivered to you"
        )
    }
    fn ask_timed_out(&self, to: &str, id: &str) -> String {
        format!(
            "[huddle] no reply from {to} yet; it will be delivered to you when it comes ({id})"
        )
    }
    fn ask_reply_header(&self, to: &str, id: &str) -> String {
        format!("[huddle] reply from {to} to {id}:")
    }

    // ── reply ─────────────────────────────────────────────────────────────
    fn reply_usage(&self) -> &str { "usage: huddle reply <qid> [text...]" }
    fn reply_sent(&self, id: &str, target: &str) -> String {
        format!("[huddle] reply to {id} sent to {target}")
    }

    // ── spawn / send / wait / result / steer / stop / close ──────────────
    fn spawn_usage(&self) -> &str {
        "usage: huddle spawn <profile> -n NAME [-d DESC] [-C DIR] [--no-wait] [--timeout S] [prompt...|stdin]"
    }
    fn spawn_queued(&self, name: &str) -> String {
        format!("[huddle] {name} starting; its answer will be delivered to you")
    }
    fn send_usage(&self) -> &str {
        "usage: huddle send NAME [--no-wait] [--timeout S] [prompt...|stdin]"
    }
    fn send_queued(&self, turn: i64, name: &str) -> String {
        format!("[huddle] turn {turn} for {name} queued; its answer will be delivered to you")
    }
    fn wait_usage(&self) -> &str { "usage: huddle wait NAME [--timeout S]" }
    fn blocked(&self, name: &str, screen: &str) -> String {
        format!(
            "[huddle] {name} is blocked at a dialog:\n{screen}\n\nAnswer with: huddle answer {name} <keys>   then resume waiting with: huddle wait {name}"
        )
    }
    fn still_on_turn(&self, name: &str, turn: i64) -> String {
        format!("[huddle] {name} is still on turn {turn}; resume waiting with: huddle wait {name}")
    }
    fn turn_outcome(&self, name: &str, turn: i64, status: &str, took: &str) -> String {
        format!("[huddle] {name} turn {turn}: {status} after {took}.")
    }
    fn result_usage(&self) -> &str { "usage: huddle result NAME [N | --turn N]" }
    fn steer_usage(&self) -> &str { "usage: huddle steer NAME [text...|stdin]" }
    fn stop_usage(&self) -> &str { "usage: huddle stop NAME" }
    fn interrupted(&self, name: &str) -> String {
        format!("[huddle] interrupted {name}; shell commands it started may keep running")
    }
    fn close_usage(&self) -> &str { "usage: huddle close NAME" }
    fn closed(&self, id: &str) -> String { format!("[huddle] closed {id}") }

    // ── ls / peek / answer ────────────────────────────────────────────────
    fn ls_usage(&self) -> &str { "usage: huddle ls [--json]" }
    fn peek_usage(&self) -> &str { "usage: huddle peek NAME [-n|--lines LINES]" }
    fn answer_usage(&self) -> &str { "usage: huddle answer NAME [keys...] [--text T]" }

    // ── start main agent ──────────────────────────────────────────────────
    fn start_main_id(&self) -> &str { "id:      " }
    fn start_main_address(&self) -> &str { "address: " }

    // ── install / uninstall ───────────────────────────────────────────────
    fn install_usage(&self) -> &str { "usage: huddle install [--yes]" }
    fn uninstall_usage(&self) -> &str { "usage: huddle uninstall [--yes] [--purge]" }
    fn install_no_skill_dir(&self) -> &str {
        "huddle install: cannot locate skill folder containing agents.json \
(set HUDDLE_SKILL_DIR or run from the huddle skill folder)."
    }
    fn install_missing_startup_exe(&self) -> &str {
        "huddle install: missing huddle-startup.exe. Extract the Windows release ZIP \
or build with --features windows-startup."
    }
    fn install_no_backend(&self) -> &str {
        "huddle install: neither hc (herdr-app) nor herdr is installed. \
Install herdr-app or herdr first."
    }
    fn install_no_cli(&self) -> &str {
        "huddle install: none of claude, codex, kimi, grok or agy is installed; \
install a coding agent first."
    }
    fn install_newer_exists(&self, newer: &str, newer_ver: &str, this_ver: &str, launcher: &str) -> String {
        format!(
            "huddle install: {newer} holds a newer huddle ({newer_ver}) than this one ({this_ver}); \
run {launcher} install instead."
        )
    }
    fn install_already_done(&self, ver: &str) -> String {
        format!("huddle {ver} is installed; nothing to do.")
    }
    fn install_will(&self, task: &str) -> String {
        format!("huddle install will {task}:")
    }
    fn install_task_install(&self, ver: &str) -> String { format!("install huddle {ver}") }
    fn install_task_update(&self, from: &str, to: &str) -> String {
        format!("update huddle {from} to {to}")
    }
    fn install_note_label(&self) -> &str { "Note:" }
    fn install_skipped_label(&self) -> &str { "Skipped (not applicable):" }
    fn install_step_done(&self) -> &str { "done" }
    fn install_step_failed(&self) -> &str { "failed" }
    fn install_updated(&self, ver: &str) -> String {
        format!(
            "\nhuddle is updated to {ver}. Your profiles, charters, and MCP token are kept. \
Check with: huddle doctor"
        )
    }
    fn install_next_header(&self) -> &str { "\nNext:" }
    fn install_reopen_terminal(&self) -> &str {
        "  - Reopen your terminal and herdr to pick up the user Path."
    }
    fn install_path_missing(&self, dir: &str) -> String {
        format!(
            "  - {dir} is not on your PATH. Add it in your shell profile, e.g.\n      \
echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc\n    then open a new terminal."
        )
    }
    fn install_restart_agents(&self) -> &str {
        "  - Open herdr-app (or herdr) and restart any already-running coding agents \
so they pick up the updated skill."
    }
    fn install_check_doctor(&self) -> &str { "  - Check everything with: huddle doctor" }

    fn uninstall_nothing(&self) -> &str { "huddle is not installed; nothing to do." }
    fn uninstall_will(&self) -> &str { "huddle uninstall will:" }
    fn uninstall_left_header(&self) -> &str { "\nLeft in place:" }
    fn uninstall_left_skill_installer(&self, path: &str) -> String {
        format!("  - {path}: your skill installer put it there; remove it the same way.")
    }
    fn uninstall_left_config(&self, path: &str) -> String {
        format!("  - {path} (your profiles, charters, and MCP token); --purge removes it.")
    }
    fn uninstall_left_herdr_integrations(&self) -> &str {
        "  - herdr's integrations for your CLIs (herdr integration uninstall <cli> removes one)."
    }
    fn uninstall_left_codex_daemon(&self, path: &str) -> String {
        format!(
            "  - features.daemon_auto_start = false in {path}; delete that line to restore Codex's default."
        )
    }

    // ── confirm prompt ────────────────────────────────────────────────────
    fn confirm_prompt(&self) -> &str { "Proceed? [y/N] " }
    fn confirm_aborted(&self) -> &str { "Aborted." }

    // ── doctor ────────────────────────────────────────────────────────────
    fn doctor_usage(&self) -> &str { "usage: huddle doctor" }
    fn doctor_all_passed(&self) -> &str { "\nall checks passed" }
    fn doctor_problems(&self, n: usize) -> String { format!("\n{n} problem(s) found") }
    fn doctor_section_install(&self, ver: &str, src: &str) -> String {
        format!("install (huddle {ver}, {src})")
    }
    fn doctor_section_daemon(&self) -> &str { "daemon & service" }
    fn doctor_section_backends(&self) -> &str { "backends" }
    fn doctor_section_clis(&self) -> &str { "CLIs" }

    // ── deprecated commands ───────────────────────────────────────────────
    fn up_deprecated(&self) -> &str {
        "huddle up is no longer needed; the huddle daemon starts automatically (run: huddle status)"
    }
    fn attach_deprecated(&self) -> &str {
        "huddle attach is no longer needed; open herdr-app to view your agents \
(or run: herdr session attach for legacy herdr)"
    }
}

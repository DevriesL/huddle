mod en;
mod zh_cn;

pub use en::En;
pub use zh_cn::ZhCn;

use std::env;

/// Trait every language module implements.
pub trait Lang: Send + Sync {
    fn unknown_subcommand(&self, cmd: &str) -> String;
    fn codex_shared_server_msg(&self) -> &str;
    fn give_text_on_stdin(&self) -> &str;
    fn usage_text(&self) -> &str;

    fn status_pid(&self) -> &str;
    fn status_version(&self) -> &str;
    fn status_uptime(&self) -> &str;
    fn status_socket(&self) -> &str;
    fn status_mcp(&self) -> &str;

    fn col_address(&self) -> &str;
    fn col_name(&self) -> &str;
    fn col_program(&self) -> &str;
    fn col_folder(&self) -> &str;
    fn col_status(&self) -> &str;
    fn col_doing(&self) -> &str;
    fn col_parent(&self) -> &str;

    fn no_live_agents(&self) -> &str;
    fn no_main_agents(&self) -> &str;
    fn no_profiles(&self) -> &str;
    fn no_subagents(&self) -> &str;
    fn you_suffix(&self) -> &str;
    fn charter_label(&self) -> &str;
    fn doing_label(&self) -> &str;
    fn doing_short_label(&self) -> &str;
    fn no_turn(&self) -> &str;
    fn turn_label(&self) -> &str;

    fn renamed(&self, from: &str, to: &str) -> String;

    fn tell_usage(&self) -> &str;
    fn tell_queued(&self, to: &str, replace_note: &str) -> String;
    fn replace_note_replaced(&self) -> &str;
    fn replace_note_no_earlier(&self) -> &str;
    fn replace_note_none(&self) -> &str;

    fn ask_usage(&self) -> &str;
    fn ask_replaced_by_empty(&self, id: &str, to: &str) -> String;
    fn ask_replaced_by(&self, id: &str, by: &str, to: &str) -> String;
    fn ask_queued(&self, id: &str, to: &str, replace_note: &str) -> String;
    fn ask_timed_out(&self, to: &str, id: &str) -> String;
    fn ask_reply_header(&self, to: &str, id: &str) -> String;

    fn reply_usage(&self) -> &str;
    fn reply_sent(&self, id: &str, target: &str) -> String;

    fn spawn_usage(&self) -> &str;
    fn spawn_queued(&self, name: &str) -> String;
    fn send_usage(&self) -> &str;
    fn send_queued(&self, turn: i64, name: &str) -> String;
    fn wait_usage(&self) -> &str;
    fn blocked(&self, name: &str, screen: &str) -> String;
    fn still_on_turn(&self, name: &str, turn: i64) -> String;
    fn turn_outcome(&self, name: &str, turn: i64, status: &str, took: &str) -> String;
    fn result_usage(&self) -> &str;
    fn steer_usage(&self) -> &str;
    fn stop_usage(&self) -> &str;
    fn interrupted(&self, name: &str) -> String;
    fn close_usage(&self) -> &str;
    fn closed(&self, id: &str) -> String;

    fn ls_usage(&self) -> &str;
    fn peek_usage(&self) -> &str;
    fn answer_usage(&self) -> &str;

    fn start_main_id(&self) -> &str;
    fn start_main_address(&self) -> &str;

    fn install_usage(&self) -> &str;
    fn uninstall_usage(&self) -> &str;
    fn install_no_skill_dir(&self) -> &str;
    fn install_missing_startup_exe(&self) -> &str;
    fn install_no_backend(&self) -> &str;
    fn install_no_cli(&self) -> &str;
    fn install_newer_exists(&self, newer: &str, newer_ver: &str, this_ver: &str, launcher: &str) -> String;
    fn install_already_done(&self, ver: &str) -> String;
    fn install_will(&self, task: &str) -> String;
    fn install_task_install(&self, ver: &str) -> String;
    fn install_task_update(&self, from: &str, to: &str) -> String;
    fn install_note_label(&self) -> &str;
    fn install_skipped_label(&self) -> &str;
    fn install_step_done(&self) -> &str;
    fn install_step_failed(&self) -> &str;
    fn install_updated(&self, ver: &str) -> String;
    fn install_next_header(&self) -> &str;
    fn install_reopen_terminal(&self) -> &str;
    fn install_path_missing(&self, dir: &str) -> String;
    fn install_restart_agents(&self) -> &str;
    fn install_check_doctor(&self) -> &str;

    fn uninstall_nothing(&self) -> &str;
    fn uninstall_will(&self) -> &str;
    fn uninstall_left_header(&self) -> &str;
    fn uninstall_left_skill_installer(&self, path: &str) -> String;
    fn uninstall_left_config(&self, path: &str) -> String;
    fn uninstall_left_herdr_integrations(&self) -> &str;
    fn uninstall_left_codex_daemon(&self, path: &str) -> String;

    fn confirm_prompt(&self) -> &str;
    fn confirm_aborted(&self) -> &str;

    fn doctor_usage(&self) -> &str;
    fn doctor_all_passed(&self) -> &str;
    fn doctor_problems(&self, n: usize) -> String;
    fn doctor_section_install(&self, ver: &str, src: &str) -> String;
    fn doctor_section_daemon(&self) -> &str;
    fn doctor_section_backends(&self) -> &str;
    fn doctor_section_clis(&self) -> &str;

    fn up_deprecated(&self) -> &str;
    fn attach_deprecated(&self) -> &str;
}

/// Pick a language from the environment.
///
/// Priority order:
///   1. `HUDDLE_LANG` env var  (e.g. `zh-CN`, `zh_CN`, `zh`, `en`)
///   2. `LANG` / `LC_ALL` / `LC_MESSAGES` (Unix)
///   3. Windows system locale via `GetUserDefaultLocaleName` (windows only)
///   4. Fall back to English
pub fn detect() -> Box<dyn Lang> {
    // 1. Explicit override
    if let Ok(val) = env::var("HUDDLE_LANG") {
        return from_tag(&val);
    }

    // 2. POSIX locale variables
    for var in &["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = env::var(var) {
            let lang = from_tag(&val);
            // If we matched something other than the En fallback, use it.
            // We detect non-English by checking the type tag we encoded.
            if val.to_ascii_lowercase().starts_with("zh") {
                return lang;
            }
        }
    }

    // 3. Windows locale
    #[cfg(windows)]
    {
        if let Some(tag) = windows_locale() {
            if tag.to_ascii_lowercase().starts_with("zh") {
                return from_tag(&tag);
            }
        }
    }

    Box::new(En)
}

fn from_tag(tag: &str) -> Box<dyn Lang> {
    let lower = tag.to_ascii_lowercase();
    if lower.starts_with("zh") {
        Box::new(ZhCn)
    } else {
        Box::new(En)
    }
}

#[cfg(windows)]
fn windows_locale() -> Option<String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    // GetUserDefaultLocaleName returns a BCP-47 tag, e.g. "zh-CN"
    extern "system" {
        fn GetUserDefaultLocaleName(
            lp_locale_name: *mut u16,
            cch_locale_name: i32,
        ) -> i32;
    }
    let mut buf = [0u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len > 1 {
        let s = OsString::from_wide(&buf[..(len as usize - 1)]);
        return s.into_string().ok();
    }
    None
}

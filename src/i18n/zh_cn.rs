/// 简体中文字符串
pub struct ZhCn;

impl super::Lang for ZhCn {
    fn unknown_subcommand(&self, cmd: &str) -> String {
        format!("未知子命令 {cmd:?}\n")
    }
    fn codex_shared_server_msg(&self) -> &str {
        "huddle：此 Codex 会话的命令没有 herdr-app 终端（HC_TERMINAL_ID 未设置），\
huddle 无法识别你是哪个 agent。如果该 Codex 在 herdr-app 中运行，\
它的会话正跑在 Codex 的共享后台服务器上：请用 --no-daemon 启动 Codex\
（或让用户关闭 Codex 的后台服务器），然后重启该 Codex。"
    }
    fn give_text_on_stdin(&self) -> &str {
        "huddle：请将文本作为参数传入，或通过 stdin（heredoc）传入"
    }

    fn usage_text(&self) -> &str {
        "用法：huddle <命令> [参数]

命令：
  version                                           打印 huddle 版本
  install [--yes]                                   配置 huddle、daemon 服务、CLI 权限规则和桌面端 MCP
  uninstall [--yes] [--purge]                       撤销 huddle 安装（--purge 同时删除配置目录）
  doctor                                            检查安装、daemon、后端、CLI 和桌面端 MCP
  selftest [clis...] [--backend hc|herdr] [--keep]  对每个已安装的 CLI 跑一轮子 agent 测试
  daemon                                            在前台运行 huddle daemon
  status                                            查看 daemon 状态（未运行时自动启动）
  agents                                            列出所有活跃终端/agent
  me [--name X] [--charter X] [--doing X] [--json]  查看或设置你的名称、职责和当前任务
  rename <agent> <新名称>                             重命名主 agent（在你自己的终端里执行）
  peers [关键词...] [--json]                          列出主 agent 及其职责
  find <关键词...> [--json]                           按关键词查找主 agent
  tell [--replace] <对象> [文本...]                   向主 agent 发送单向消息
  ask <对象> [文本...] [--no-wait] [--timeout S] [--replace]
                                                    向主 agent 提问并等待回复
  reply <qid> [文本...]                               回答发给你的问题
  profiles [--json]                                 列出已安装的子 agent profile
  spawn <profile> -n 名称 [-d 描述] [-C 目录] [--no-wait] [--timeout S] [提示...]
                                                    启动子 agent 并运行第 1 轮
  send 名称 [--no-wait] [--timeout S] [提示...]       运行子 agent 的下一轮
  wait 名称 [--timeout S]                             等待子 agent 当前轮次完成
  result 名称 [N | --turn N]                          打印子 agent 保存的轮次输出
  steer 名称 [文本...]                                 向运行中的子 agent 注入说明
  stop 名称                                           中断子 agent 正在运行的轮次
  close 名称                                          结束并移除子 agent
  ls [--json]                                        列出你的活跃子 agent
  peek 名称 [-n 行数]                                  查看子 agent 的屏幕内容
  answer 名称 [按键...] [--text T]                     回答子 agent 的阻塞对话框
  <cli> [-C 目录] [-n 名称] [--profile P] [--session herdr-app|名称] [提示...]
                                                    启动主 agent（claude、codex、kimi、grok、agy）
  mcp-url                                           打印含认证 token 的 MCP 地址
  mcp                                               stdio 到 HTTP JSON-RPC 桥接（供桌面端 MCP 客户端使用）
"
    }

    fn status_pid(&self) -> &str { "进程ID：  " }
    fn status_version(&self) -> &str { "版本：    " }
    fn status_uptime(&self) -> &str { "运行时间：" }
    fn status_socket(&self) -> &str { "套接字：  " }
    fn status_mcp(&self) -> &str { "MCP：     " }

    fn col_address(&self) -> &str { "地址" }
    fn col_name(&self) -> &str { "名称" }
    fn col_program(&self) -> &str { "程序" }
    fn col_folder(&self) -> &str { "目录" }
    fn col_status(&self) -> &str { "状态" }
    fn col_doing(&self) -> &str { "当前任务" }
    fn col_parent(&self) -> &str { "父 agent" }

    fn no_live_agents(&self) -> &str { "没有活跃的 agent。" }
    fn no_main_agents(&self) -> &str { "（没有主 agent）" }
    fn no_profiles(&self) -> &str { "（没有 profile）" }
    fn no_subagents(&self) -> &str { "（没有子 agent）" }
    fn you_suffix(&self) -> &str { "（你）" }
    fn charter_label(&self) -> &str { "\n    职责：" }
    fn doing_label(&self) -> &str { "\n    当前：" }
    fn doing_short_label(&self) -> &str { "\n    当前：" }
    fn no_turn(&self) -> &str { "无轮次" }
    fn turn_label(&self) -> &str { "轮次" }

    fn renamed(&self, from: &str, to: &str) -> String {
        format!("[huddle] {from} 已改名为 {to}")
    }

    fn tell_usage(&self) -> &str { "用法：huddle tell [--replace] <对象> [文本...]" }
    fn tell_queued(&self, to: &str, replace_note: &str) -> String {
        format!("[huddle] 发给 {to} 的消息已排队{replace_note}；待 {to} 空闲且输入框为空时送达")
    }
    fn replace_note_replaced(&self) -> &str { "，已替换你之前的消息" }
    fn replace_note_no_earlier(&self) -> &str { "（你之前没有排队中的消息）" }
    fn replace_note_none(&self) -> &str { "" }

    fn ask_usage(&self) -> &str {
        "用法：huddle ask <对象> [文本...] [--no-wait] [--timeout S] [--replace]"
    }
    fn ask_replaced_by_empty(&self, id: &str, to: &str) -> String {
        format!(
            "[huddle] 问题 {id} 在 {to} 看到之前被你的后续消息替换了；不会收到回复"
        )
    }
    fn ask_replaced_by(&self, id: &str, by: &str, to: &str) -> String {
        format!(
            "[huddle] 问题 {id} 在 {to} 看到之前被 {by} 替换了；回复将发送给 {by}"
        )
    }
    fn ask_queued(&self, id: &str, to: &str, replace_note: &str) -> String {
        format!(
            "[huddle] 问题 {id} 已排队发给 {to}{replace_note}；回复会送达给你"
        )
    }
    fn ask_timed_out(&self, to: &str, id: &str) -> String {
        format!(
            "[huddle] {to} 暂无回复；回复到达时会送达给你（{id}）"
        )
    }
    fn ask_reply_header(&self, to: &str, id: &str) -> String {
        format!("[huddle] 来自 {to} 对 {id} 的回复：")
    }

    fn reply_usage(&self) -> &str { "用法：huddle reply <qid> [文本...]" }
    fn reply_sent(&self, id: &str, target: &str) -> String {
        format!("[huddle] 对 {id} 的回复已发送给 {target}")
    }

    fn spawn_usage(&self) -> &str {
        "用法：huddle spawn <profile> -n 名称 [-d 描述] [-C 目录] [--no-wait] [--timeout S] [提示...|stdin]"
    }
    fn spawn_queued(&self, name: &str) -> String {
        format!("[huddle] {name} 正在启动；答案将在完成后送达给你")
    }
    fn send_usage(&self) -> &str {
        "用法：huddle send 名称 [--no-wait] [--timeout S] [提示...|stdin]"
    }
    fn send_queued(&self, turn: i64, name: &str) -> String {
        format!("[huddle] {name} 的第 {turn} 轮已排队；答案将在完成后送达给你")
    }
    fn wait_usage(&self) -> &str { "用法：huddle wait 名称 [--timeout S]" }
    fn blocked(&self, name: &str, screen: &str) -> String {
        format!(
            "[huddle] {name} 被阻塞在对话框：\n{screen}\n\n\
用以下命令回答：huddle answer {name} <按键>   然后继续等待：huddle wait {name}"
        )
    }
    fn still_on_turn(&self, name: &str, turn: i64) -> String {
        format!("[huddle] {name} 仍在执行第 {turn} 轮；继续等待：huddle wait {name}")
    }
    fn turn_outcome(&self, name: &str, turn: i64, status: &str, took: &str) -> String {
        format!("[huddle] {name} 第 {turn} 轮：{status}，耗时 {took}。")
    }
    fn result_usage(&self) -> &str { "用法：huddle result 名称 [N | --turn N]" }
    fn steer_usage(&self) -> &str { "用法：huddle steer 名称 [文本...|stdin]" }
    fn stop_usage(&self) -> &str { "用法：huddle stop 名称" }
    fn interrupted(&self, name: &str) -> String {
        format!("[huddle] 已中断 {name}；它启动的 shell 命令可能仍在运行")
    }
    fn close_usage(&self) -> &str { "用法：huddle close 名称" }
    fn closed(&self, id: &str) -> String { format!("[huddle] 已关闭 {id}") }

    fn ls_usage(&self) -> &str { "用法：huddle ls [--json]" }
    fn peek_usage(&self) -> &str { "用法：huddle peek 名称 [-n|--lines 行数]" }
    fn answer_usage(&self) -> &str { "用法：huddle answer 名称 [按键...] [--text T]" }

    fn start_main_id(&self) -> &str { "id：     " }
    fn start_main_address(&self) -> &str { "地址：   " }

    fn install_usage(&self) -> &str { "用法：huddle install [--yes]" }
    fn uninstall_usage(&self) -> &str { "用法：huddle uninstall [--yes] [--purge]" }
    fn install_no_skill_dir(&self) -> &str {
        "huddle install：找不到包含 agents.json 的 skill 文件夹\
（请设置 HUDDLE_SKILL_DIR 或在 huddle skill 文件夹中运行）。"
    }
    fn install_missing_startup_exe(&self) -> &str {
        "huddle install：缺少 huddle-startup.exe。\
请解压 Windows release ZIP 或使用 --features windows-startup 编译。"
    }
    fn install_no_backend(&self) -> &str {
        "huddle install：未安装 hc（herdr-app）或 herdr。\
请先安装 herdr-app 或 herdr。"
    }
    fn install_no_cli(&self) -> &str {
        "huddle install：claude、codex、kimi、grok 和 agy 均未安装；\
请先安装一个 coding agent。"
    }
    fn install_newer_exists(&self, newer: &str, newer_ver: &str, this_ver: &str, launcher: &str) -> String {
        format!(
            "huddle install：{newer} 中有更新版本的 huddle（{newer_ver}），\
比当前版本（{this_ver}）新；请改用 {launcher} install。"
        )
    }
    fn install_already_done(&self, ver: &str) -> String {
        format!("huddle {ver} 已安装，无需操作。")
    }
    fn install_will(&self, task: &str) -> String {
        format!("huddle install 将{task}：")
    }
    fn install_task_install(&self, ver: &str) -> String { format!("安装 huddle {ver}") }
    fn install_task_update(&self, from: &str, to: &str) -> String {
        format!("将 huddle 从 {from} 升级到 {to}")
    }
    fn install_note_label(&self) -> &str { "注意：" }
    fn install_skipped_label(&self) -> &str { "已跳过（不适用）：" }
    fn install_step_done(&self) -> &str { "完成" }
    fn install_step_failed(&self) -> &str { "失败" }
    fn install_updated(&self, ver: &str) -> String {
        format!(
            "\nhuddle 已更新到 {ver}。你的 profile、职责和 MCP token 均已保留。\
运行 huddle doctor 检查。"
        )
    }
    fn install_next_header(&self) -> &str { "\n后续步骤：" }
    fn install_reopen_terminal(&self) -> &str {
        "  - 重新打开终端和 herdr 以继承更新后的用户 Path。"
    }
    fn install_path_missing(&self, dir: &str) -> String {
        format!(
            "  - {dir} 不在你的 PATH 中。请在 shell profile 中添加，例如：\n      \
echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> ~/.zshrc\n    然后打开新终端。"
        )
    }
    fn install_restart_agents(&self) -> &str {
        "  - 打开 herdr-app（或 herdr），重启所有已运行的 coding agent，使其加载更新后的 skill。"
    }
    fn install_check_doctor(&self) -> &str { "  - 运行 huddle doctor 检查。" }

    fn uninstall_nothing(&self) -> &str { "huddle 未安装，无需操作。" }
    fn uninstall_will(&self) -> &str { "huddle uninstall 将执行以下操作：" }
    fn uninstall_left_header(&self) -> &str { "\n保留内容：" }
    fn uninstall_left_skill_installer(&self, path: &str) -> String {
        format!("  - {path}：由你的 skill 安装程序创建，请用相同方式移除。")
    }
    fn uninstall_left_config(&self, path: &str) -> String {
        format!("  - {path}（你的 profile、职责和 MCP token）；使用 --purge 可删除。")
    }
    fn uninstall_left_herdr_integrations(&self) -> &str {
        "  - herdr 的 CLI 集成（使用 herdr integration uninstall <cli> 逐一移除）。"
    }
    fn uninstall_left_codex_daemon(&self, path: &str) -> String {
        format!(
            "  - {path} 中的 features.daemon_auto_start = false；删除该行可恢复 Codex 的默认设置。"
        )
    }

    fn confirm_prompt(&self) -> &str { "确认执行？[y/N] " }
    fn confirm_aborted(&self) -> &str { "已取消。" }

    fn doctor_usage(&self) -> &str { "用法：huddle doctor" }
    fn doctor_all_passed(&self) -> &str { "\n所有检查通过" }
    fn doctor_problems(&self, n: usize) -> String { format!("\n发现 {n} 个问题") }
    fn doctor_section_install(&self, ver: &str, src: &str) -> String {
        format!("安装状态（huddle {ver}，{src}）")
    }
    fn doctor_section_daemon(&self) -> &str { "daemon 与服务" }
    fn doctor_section_backends(&self) -> &str { "后端" }
    fn doctor_section_clis(&self) -> &str { "CLI" }

    fn up_deprecated(&self) -> &str {
        "huddle up 已不再需要；huddle daemon 会自动启动（运行：huddle status）"
    }
    fn attach_deprecated(&self) -> &str {
        "huddle attach 已不再需要；请打开 herdr-app 查看你的 agent\
（或运行：herdr session attach，适用于旧版 herdr）"
    }
}

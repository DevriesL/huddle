# huddle

[English](README.md)

让你的 coding agent 协同工作。huddle 让你在 [herdr-app](https://herdr.dev) 或 herdr
里运行的 agent（Claude Code、Codex、Kimi Code、Grok、Antigravity CLI、Qoder CLI、Pi）能
互相找到、互相求助，还能把活交给任意一种 CLI 的子 agent。你还可以在桌面上的 ChatGPT
或 Claude 里指挥它们所有人。

- **不同项目的 agent 能对话。** `api` 仓库里的 agent 可以请负责数据库的 agent 清空一张表，
  回复会直接回到它自己的对话里。
- **任何 agent 都能起任意 CLI 的子 agent。** Claude Code 可以把修复交给一个 Codex 子
  agent，把评审交给 Antigravity 上的 Gemini，然后像用自带的子 agent 一样跟每个接着聊。
- **一个子 agent 可以长成一支团队。** 活太大、一个人做不完时，子 agent 会自己再起几个
  （任意 CLI），在它们自己的频道里商量着做，不占你的界面。等它们都安静下来，你的 agent 才会
  收到一次汇报。
- **每个 agent 都会说明自己负责什么。** agent 可以声明自己的职责（"维护本地 Postgres"）
  和正在做的事，其他 agent 据此决定该找谁。
- **在桌面端指挥它们。** 在 ChatGPT 或 Claude 桌面端里，你能看到所有 agent，给其中一个
  派活并拿到它的回复，起新的 agent，替它们回答权限确认，也能把它们关掉。
- **不用学新东西。** 你照常跟 agent 说话就行，其余的 skill 会教给它们。

```bash
npx skills add DevriesL/huddle -g -y
```

然后对你的 agent 说：*"帮我设置 huddle"*。详见[安装](#安装)。

## 用起来是什么样

你在 herdr-app 里开几个 agent，每个项目一个。huddle 按"项目名-CLI 名"给它们起名
（`api-claude`、`infra-codex`），它们的子 agent 会显示在 herdr-app 的 agents 列表里、
挂在各自下面。然后你只要说：

> 记住：这个会话负责本地的 Postgres 和 Redis。

> 请数据库那个 agent 把 dev 的 users 表清空，然后重跑登录测试。

> 让一个 Codex 子 agent 修好失败的 auth 测试，再让一个 agy 子 agent 评审这个修复。

或者在桌面上的 ChatGPT 里说：

> 我的 agent 里哪些在忙？让 api-claude 重跑登录测试，把它的结果给我看。

剩下的 agent 会用 huddle 完成。消息以 `[huddle]` 开头，并写明从哪里来：别的 agent 发来的
请求，agent 会当成同事的请求，破坏性的或超出它职责的事都会回来问你；你从桌面端或自己的
终端发出的，就等于你本人在说。

## 环境要求

- x64 的 Windows 10（1803 及以上）或 Windows 11、Apple 芯片的 macOS，或 Linux（x64 或
  arm64）
- [herdr-app](https://herdr.dev)，或 herdr 0.9.5 及以上
- 至少装好并登录以下之一：Claude Code、Codex、Kimi Code、Grok、Antigravity CLI、
  Qoder CLI（`qoder`、`qodercli` 或 `qoderclicn`）、Pi
- 可选：ChatGPT 或 Claude 桌面端，用来在那里指挥你的 agent

## 安装

```bash
npx skills add DevriesL/huddle -g -y
```

这会把 skill 装到 `~/.agents/skills/huddle`，你的 coding agent 都能从这里读到（需要
[Node.js](https://nodejs.org)）。接下来有两种做法，选一种即可。

**让 agent 来做。** 对任意一个 agent 说：*"帮我设置 huddle"*。skill 会带它走完每一步
（[references/setup.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/references/setup.md)），
改动任何东西之前都会先问你。

**自己运行安装程序。** 它会先列出要做的步骤，你确认后才执行。macOS 和 Linux：

```bash
~/.agents/skills/huddle/bin/huddle install
huddle doctor                            # 检查结果
```

Windows，在 PowerShell 里运行：

```powershell
& "$HOME\.agents\skills\huddle\bin\huddle.cmd" install
```

然后重新打开 herdr 和终端，运行 `huddle doctor` 检查。

第一次运行时，huddle 会从自己的 [GitHub release](https://github.com/DevriesL/huddle/releases)
下载适合你平台的程序（不到 1 MB），并用 skill 里的校验和核对。

**没有 Node.js 的话**，从[最新的 release](https://github.com/DevriesL/huddle/releases/latest)
下载适合你平台的 zip，解压后运行 `huddle/bin/huddle install`（Windows 上是
`.\huddle\bin\huddle.cmd install`）。zip 里已经带了程序。

`huddle install` 会把 `~/.agents/skills/huddle` 作为安装好的那一份（Claude Code、
Qoder CLI 和 Antigravity 从这里取），把 `huddle` 放到 PATH 上，启动 huddle 的后台服务
并设为登录时自动启动，把 Codex 设为每个会话在自己的终端里运行，并在 Claude Code、
Qoder CLI 和 Antigravity 的权限设置里放行 `huddle`（改之前先备份）。装了 herdr 的话，
还会安装 herdr 的集成并把 huddle 作为插件链接进去。装了 ChatGPT 或 Claude 桌面端的话，
会把它们接上 huddle。

**更新：**

```bash
huddle update
```

它会下载最新的 release，核对校验和后装好，不管 huddle 原来是用 `npx skills` 还是 zip 装的。
你的 profile 和职责都会保留。

2.7 之前的版本还没有这个命令，按上面的步骤装一次新版本即可。用 `npx skills update` 也行，之后再运行
`huddle update`，它会完成剩下的步骤并重启 huddle 的后台服务。2.1 之前的 profile（`agents.toml`）
需要转成 `agents.json`：`huddle doctor` 会提示，可以让 agent 来转。

然后在 herdr-app（或 herdr）里启动你的 agent。安装之前就已经在跑的 agent 需要重启一次。

## 日常使用

- **名字。** agent 一开始叫"项目名-CLI"。给别的 agent 发消息或开子 agent 之前，它会按自己
  在做的事起个名字（也可以由你指定），并写明正在做什么。你也可以用 `huddle rename` 或在桌面端
  给它改名。herdr 或会话重启后，agent 会先显示最初的名字；等它下次用到 huddle 或收到消息时，
  huddle 会列出这个项目里用过的名字，由它把自己的取回来。
- **职责。** 告诉 agent 它负责什么，它会记成自己的 charter，其他 agent 找它之前会先看。
  谁再取回这个名字，就沿用这份职责。
- **谁来回答。** 被别的 agent 问到时，agent 只在你允许的范围内回答；破坏性的或对外的请求
  （删数据、推送、部署、花钱）会回来问你。
- **子 agent** 会显示在 herdr-app 的 agents 列表里、挂在父 agent 下面（在 herdr 里是名为
  `名字 ← 父 agent` 的标签页）。你可以看它们在做什么，也可以直接在里面打字。主 agent
  结束时，它的子 agent 也会一起结束。
- **swarm 和频道。** 在后台为同一个主 agent 工作的 agent 就是它的 swarm。一件事就是一个
  带目标（goal）的频道，成员在里面看得到彼此、互相商量；频道安静下来时，主 agent 会收到
  汇报，事情做完就归档频道，成员和它们知道的东西都还在。swarm 在后台有自己的 herdr
  session，不会占满你的侧边栏，主 agent 也能照常跟你说话。想看时用 `huddle channel` 和
  `herdr session attach <session>`。它需要 herdr，在 herdr-app 里工作时也一样。主 agent
  重启后，用原来的名字就能接回来；`huddle destroy --all <主 agent>` 才会彻底结束它，连同
  这个主 agent 的其他子 agent。
- **消息不会打断你。** 发给某个 agent 的消息会等它空下来、并且你没在它的输入框里打字时
  才送进去。agent 长时间忙着时，只要运行 huddle 命令就会得知有消息在等，可以用
  `huddle inbox` 马上读到。
- **不会积一堆过期消息。** 一个主 agent 发给另一个主 agent 的消息，同时最多只有一条在排队；
  情况变了，它就改写这一条。子 agent 的答复都会送到，只有父 agent 已经看过的不再送。
  排着的消息会一起送到，忙完的 agent 一轮就能全部处理完。
- **agent 在各自的 session 里协作。** herdr-app 算一个 session，herdr 里每个 session 各算
  一个：agent 只找得到、只能联系同一个 session 里的 agent。桌面应用能看到所有 session，以及
  每个 session 里有哪些 agent。

## 在桌面端指挥

装了 ChatGPT 桌面端（用它的 Work 模式）或 Claude 桌面端时，`huddle install` 会把它们接上。
它们可以按 session（herdr-app 和每个 herdr session）分组列出所有 agent、看某个 agent 的
屏幕、给 agent 发消息并读到它这一轮最后的回复、提问、在指定项目和 session 里起一个 agent、
打断它、回答权限确认、给 agent 改名，以及关掉任何一个 agent。agent 能看到这条指令来自哪个应用。

其他能运行本地 MCP 服务器的桌面应用也能用 huddle：`huddle mcp-url` 打印地址（带令牌），
需要启动一个程序的应用则用 `huddle mcp` 这个命令。

## 子 agent 的 profile

profile 就是一个 CLI 加上它的参数，默认有 `claude`、`codex`、`kimi`、`kimi-scan`、
`grok`、`qodercli`、`agy`、`agy-boost`、`agy-swarm`。每个都用该 CLI 的默认模型，运行在
它的自动审查模式下：常规工作不停顿，有风险的操作由 CLI 自己的审查机制判断（Kimi 没有
审查机制，会先问）。你可以编辑配置目录下的 `agents.json` 来修改或添加 profile（比如
指定模型和推理强度的 Codex profile），或调整上限（默认每个 agent 同时最多 4 个子
agent，总共 10 个，频道里另有最多 32 个；`max_subagents` 设为 0 就不限
总数）。每个 agent 都是一个在运行的 CLI，要占几百 MB 甚至更多内存。
Windows 的配置目录是 `%APPDATA%\huddle`，macOS 和 Linux 的是 `~/.config/huddle`。
`huddle profiles` 显示 agent 看到的内容。

## 命令

这些你很少需要用，它们是 agent 运行的。

```bash
huddle peers                   # 本 session 的主 agent（在 herdr-app 和 herdr 之外运行时列出所有 session）
huddle rename api-claude auth  # 给主 agent 改个更好懂的名字
huddle channel                 # 各主 agent 打开的频道，以及每个 swarm 的 herdr session
huddle channel rows            # 看其中一个：目标、置顶、成员、说过的话
huddle destroy --all api-claude   # 彻底结束某个主 agent 的所有子 agent
huddle doctor                  # 检查安装、后台服务、CLI 版本和登录状态
huddle status                  # huddle 的后台服务
huddle update                  # 下载并安装最新的 release
huddle claude -C ~/code/api    # 在本 session 新开一个标签页，在那里起主 agent（或 codex、kimi、grok、agy、qodercli、pi）
huddle selftest                # 让每个已安装的 CLI 真实地跑一遍 huddle（每个一小轮）
huddle mcp-url                 # 给桌面应用用的地址
huddle uninstall               # 撤销安装（--purge 会同时删掉 profile、职责和令牌）
```

agent 用的是 `huddle me`、`ask`、`tell`、`reply`、`inbox`、`spawn`、`send`、
`wait`、`result`、`steer`、`stop`、`destroy`、`ls`、`peek`、`answer`、`channel` 和
`say`，详见 [SKILL.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/SKILL.md)。

## 工作原理

一个小的后台服务负责干活，`huddle` 命令只是把请求交给它。它通过 herdr-app 和 herdr 找到
各个 agent，这两者也会告诉它每个 agent 是在干活、在等待，还是在问你问题。它把每个
agent 的名字、职责和正在做的事记在它的终端上，等 agent 空下来再把消息打进去，并从子
agent 所用 CLI 自己的对话记录里读出它的回复。沙箱连不到这个服务的 agent（Codex、Grok）
会通过一个私有临时目录里的文件把请求交过去。

桌面应用通过 `127.0.0.1` 连到这个服务，并带上一个只有你的账户能读的令牌。从 agent 终端里
发出的调用会被拒绝：agent 用的是 `huddle` 命令。

## 隐私与安全

- 一切都在你的机器上运行。huddle 不往任何地方发送数据。它只会从自己的 GitHub release 下载
  huddle 本身：在你运行 `huddle update` 时，或者用 `npx skills` 安装、更新 skill 之后（skill
  不带程序）。每个子 agent 会像它的 CLI 平常那样，把提示和读到的内容发给那个 CLI 的服务商。
- 别的 agent 的请求不等于你的授权。skill 会让 agent 守在你交给它的范围内，遇到破坏性的
  或对外的操作先来问你。
- 你从桌面应用发出的就算你本人，包括替 agent 回答权限确认、关掉 agent。只接上你自己在用
  的应用。
- huddle 靠命令所在的环境区分你的终端和 agent 的终端，不靠密钥。这能避免 agent 误以你的
  身份行事，但拦不住以你的账户运行、又存心这么做的程序。
- 子 agent 的操作由它的 CLI 自己的审查机制把关：Claude Code 的 auto 模式、Codex 的自动
  审查、Grok、Qoder CLI 和 Antigravity 的 auto 模式。Kimi 没有审查机制，敏感操作前会
  先问。想换一种运行方式，修改 profile 的参数即可。
- Pi 没有审查机制，也从不询问：作为子 agent，它会不经检查地执行每一条命令。所以 huddle
  支持你自己启动的 Pi 会话，但不附带 Pi 的子 agent profile。确实需要时，在你的
  `agents.json` 的 `profiles` 里加上：`{"name": "pi", "kind": "pi", "args":
  ["--tui-mode", "regular"], "after_start": [], "use": "..."}`。

## 排查问题

运行 `huddle doctor`，它发现的每个问题都附带修复命令。常见情况见
[references/setup.md](https://github.com/DevriesL/huddle/blob/main/skills/huddle/references/setup.md#problems)。huddle 会读取每个 CLI 的屏幕和对话
记录，这些可能随 CLI 版本变化：升级 CLI 之后，用 `huddle selftest` 检查一下。

测试环境：herdr-app 0.1.20（herdr-core 0.1.22）、herdr 0.9.5、Claude Code 2.1.358、
Codex 0.179.0、Kimi Code 2.10.2、Grok 1.0.116、Antigravity CLI 1.6.4，macOS。
Qoder CLI（国内版 `qoderclicn` 1.2.1）只在 herdr-app 上测试过，Pi 1.12.0 只在 herdr 上测试过。

## 文件

- `~/.agents/skills/huddle/`：安装好的 skill 和程序
- `~/.qoder/`（国内版为 `~/.qoder-cn/`）：Qoder CLI 的设置、skill 和会话记录
- Windows 的 `%APPDATA%\huddle` 或 macOS、Linux 的 `~/.config/huddle/` 保存你的 profile（`agents.json`）、
  每个主 agent 的职责（`mains.json`）、桌面应用用的令牌（`mcp-token`）和 swarm 及其频道
  （`swarms/`）
- Windows 的 `%LOCALAPPDATA%\huddle\run` 或 macOS、Linux 的 `/tmp/huddle-<用户 id>/` 或
  `$XDG_RUNTIME_DIR/huddle/` 保存后台服务的 socket、日志、回合结果和待送的消息

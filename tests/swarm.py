"""End-to-end test of swarms on macOS and Linux:

    python3 tests/swarm.py <huddle binary> [part...]

Runs the real daemon and the real herdr with tests/fake/claude in place of a
coding agent, so without model calls. The parts run side by side, each in a home
of its own. SIZE=32 fills the swarm of part "many"; KEEP=1 leaves everything.
"""

import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(sys.argv[1]).resolve()
SIZE = int(os.environ.get("SIZE", "6"))
# herdr's socket path must stay short.
T = Path(tempfile.mkdtemp(prefix="hs", dir="/tmp")).resolve()
SEEN = T / "seen.jsonl"


def set_up():
    for d in ("home/.config", "bin", "work"):
        (T / d).mkdir(parents=True)
    for name, target in {
        "claude": ROOT / "tests/fake/claude", "huddle": BINARY,
        "herdr": shutil.which("herdr"), "python3": sys.executable,
    }.items():
        (T / "bin" / name).symlink_to(target)
    for rc in (".zshrc", ".zprofile", ".bashrc", ".profile"):
        (T / "home" / rc).write_text(f"export PATH={PATH}\nexport FAKE_LOG={SEEN}\n")
    SEEN.touch()


PATH = f"{T}/bin:/usr/bin:/bin:/usr/sbin:/sbin"
ENV = {
    "HOME": f"{T}/home", "XDG_CONFIG_HOME": f"{T}/home/.config", "PATH": PATH,
    "TERM": "xterm-256color", "USER": os.environ.get("USER", "test"),
    "HUDDLE_CONFIG": f"{T}/cfg", "HUDDLE_RUNTIME": f"{T}/run", "HUDDLE_RELAY": f"{T}/relay",
    "HUDDLE_MCP_PORT": str(20000 + os.getpid() % 20000), "HUDDLE_SERVICE": "none", "HUDDLE_SKILL_DIR": str(ROOT / "skills/huddle"),
}


def sh(*args, env=None, ok=True, text=None):
    r = subprocess.run(args, env=env or ENV, cwd=T / "work", input=text or "", capture_output=True, text=True, timeout=200)
    out = (r.stdout + r.stderr).strip()
    if ok is not None and (r.returncode == 0) != ok:
        raise AssertionError(f"{' '.join(args)}: exit {r.returncode}\n{out}")
    return out


def pane(name):
    """The herdr session and pane of an agent, by its short name."""
    listed = json.loads(sh("herdr", "session", "list", "--json"))["sessions"]
    for s in listed:
        if not s["running"]:
            continue
        got = json.loads(sh("herdr", "--session", s["name"], "pane", "list"))
        for p in got["result"]["panes"]:
            if p.get("tokens", {}).get("huddle_id", "").split("/")[-1] == name:
                return s["name"], p["pane_id"]
    raise AssertionError(f"no pane of {name}")


def huddle(who, *args, **kw):
    """Runs a huddle command as agent `who` (None: the user's terminal)."""
    env = dict(ENV)
    if who:
        session, pane_id = pane(who)
        env.update(HERDR_PANE_ID=pane_id, HUDDLE_HERDR_SESSION=session)
    return sh("huddle", *args, env=env, **kw)


def notes(me=None, kind="prompt"):
    rows = [json.loads(l) for l in SEEN.read_text().splitlines()]
    return [r["text"] for r in rows if r["kind"] == kind and (me is None or r["me"].split("/")[-1] == me)]


def wait(what, f, limit=60):
    end = time.time() + limit
    while time.time() < end:
        got = f()
        if got:
            return got
        time.sleep(0.3)
    raise AssertionError(f"waited {limit}s for: {what}\n{log_tail()}")


def log_tail():
    f = T / "run/daemon.log"
    return "\n".join(f.read_text().splitlines()[-25:]) if f.exists() else ""


def got(me, part, limit=60):
    return wait(f"{me} to get {part!r}", lambda: next((p for p in notes(me) if part in p), None), limit)


def never(me, part, secs=6):
    time.sleep(secs)
    assert not [p for p in notes(me) if part in p], f"{me} got {part!r}"


def states(swarm):
    return dict(re.findall(r"^    (\S+)  \[\w*, ([^\]]+)\]", huddle(None, "swarm", "ls", swarm), re.M))


def all_idle(swarm):
    return wait(f"{swarm} idle", lambda: set(states(swarm).values()) == {"idle"}, 90)


def step(name):
    print(f"- {name}", flush=True)


def daemon_pid():
    return int(re.search(r"pid:\s+(\d+)", sh("huddle", "status")).group(1))


def main_agent():
    subprocess.Popen(["herdr", "--session", "t", "server"], env={**ENV, "SHELL": "/bin/sh", "FAKE_LOG": str(SEEN)},
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    wait("herdr", lambda: subprocess.run(["herdr", "--session", "t", "workspace", "list"], env=ENV, capture_output=True).returncode == 0)
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    sh("herdr", "--session", "t", "agent", "start", "boss", "--kind", "claude", "--pane", "w1:p1", "--timeout", "30000")
    sh("huddle", "agents")
    env = {**ENV, "HERDR_PANE_ID": "w1:p1", "HUDDLE_HERDR_SESSION": "t"}
    sh("huddle", "me", "--name", "boss", "--doing", "testing", env=env)


def team():
    """boss's subagent idx, which started gc and redis."""
    huddle("boss", "spawn", "claude", "-n", "idx", text="!answer hello")
    for n in ("gc", "redis"):
        huddle("idx", "spawn", "claude", "-n", n, "--no-wait", text="!sleep 1")
    got("gc", "Your task, from idx")
    got("redis", "Your task, from idx")
    all_idle("idx")


def grow():
    step("a plain subagent answers as before")
    out = huddle("boss", "spawn", "claude", "-n", "idx", "-d", "indexes", text="!answer read it all")
    assert "read it all" in out, out

    step("it grows into a swarm when it starts an agent, and keeps its own pane")
    huddle("boss", "send", "idx", "--no-wait", text=(
        "!sh huddle spawn claude -n gc -d 'garbage collection' --no-wait '!sleep 6'\n!answer waiting for gc"))
    got("gc", "Your task, from idx")
    assert pane("idx")[0] == "t" and pane("gc")[0] == "huddle-idx", (pane("idx"), pane("gc"))
    assert "huddle-idx" not in sh("herdr", "--session", "t", "workspace", "list")

    step("the starter gets the result; the main agent hears once, when all are quiet")
    got("idx", "subagent gc (claude) turn 1: done")
    report = got("main", "swarm idx is quiet")
    assert "idx (Claude Code), turn 3" in report, report
    assert len(notes("main")) == 1, notes("main")

    step("channels: a word in general reaches those who are idle and those who work")
    huddle("idx", "spawn", "claude", "-n", "redis", "--no-wait", text="!sleep 1")
    welcome = got("redis", "Your task, from idx")
    assert "- idx started gc (Claude Code): garbage collection" in welcome, welcome
    assert "With you in this swarm:\n- idx (Claude Code): indexes\n- gc (Claude Code): garbage collection\n" in welcome, welcome
    assert f"How you reach each other: section Swarms in {ROOT}/skills/huddle/SKILL.md" in welcome, welcome
    formed = next(n for n in notes("idx", "ran") if "huddle spawn claude -n gc" in n)
    assert "It runs in the background in swarm idx." in formed and "huddle wait gc" in formed, formed
    assert "You are in swarm idx with it now." in formed and "- gc (Claude Code): garbage collection" in formed, formed
    assert "section Swarms in" in formed, formed
    wait("gc idle", lambda: states("idx").get("gc") == "idle")
    huddle("gc", "tell", "redis", text="!sleep 8")
    wait("redis works", lambda: states("idx")["redis"] == "working")
    out = huddle("gc", "say", "general", "epochs move without facts")
    assert "It wakes idx." in out and "Working now, gets it afterwards: redis." in out, out
    msg = got("idx", "epochs move without facts")
    assert "gc (Claude Code) in channel general (3 members)." in msg and "boss gets the last final message you wrote" in msg, msg
    msg = got("redis", "epochs move without facts")
    assert "Nobody receives the final message" in msg, msg

    step("news wakes nobody and goes along with the next message")
    all_idle("idx")
    before = len(notes("redis"))
    out = huddle("gc", "channel", "new", "wal", "idx", "--pin", "one writer")
    assert "Invited idx." in out, out
    never("redis", "opened channel wal", 5)
    assert len(notes("redis")) == before
    huddle("gc", "tell", "redis", "ping")
    assert "gc opened channel wal" in got("redis", "ping")


def channels():
    team()
    huddle("gc", "channel", "new", "wal", "idx", "--pin", "one writer")

    step("an invitation is a message; joining is the answer")
    invite = got("idx", "invites you to channel wal")
    assert "Pin 1 (gc): one writer" in invite and "huddle channel join wal" in invite, invite
    assert "you are not in wal" in huddle("idx", "say", "wal", "hi", ok=False)
    out = huddle("idx", "channel", "join", "wal")
    assert "You are in wal: gc, idx." in out and "one writer" in out, out
    huddle("redis", "channel", "join", "wal")

    step("muted means nothing arrives; others see who muted; looking still works")
    huddle("redis", "channel", "mute", "wal")
    out = huddle("gc", "say", "wal", "secret of wal")
    assert "Muted, does not get it: redis." in out and "idx" in out, out
    got("idx", "secret of wal")
    never("redis", "secret of wal")
    assert "secret of wal" in huddle("redis", "channel", "log", "wal")
    assert "redis (muted)" in huddle("gc", "channel", "ls")
    huddle("redis", "channel", "unmute", "wal")

    step("pins belong to their author and the main agent")
    assert "only gc and the main agent" in huddle("idx", "channel", "pin", "wal", "--remove", "1", ok=False)
    huddle("idx", "channel", "pin", "wal", "second")
    huddle("boss", "channel", "pin", "wal", "--remove", "1")
    assert huddle("gc", "channel", "pin", "wal") == "Pin 2 (idx): second"

    step("text that looks like flags stays text; a wrong flag is refused")
    huddle("idx", "channel", "pin", "wal", "--replace", "2", "Use", "-n", "5", "retries")
    assert huddle("gc", "channel", "pin", "wal") == "Pin 2 (idx): Use -n 5 retries"
    huddle("idx", "channel", "pin", "wal", "--replace=2", "-", text="from stdin")
    assert "from stdin" in huddle("gc", "channel", "pin", "wal")
    huddle("idx", "channel", "pin", "wal", "- flag last", "--replace", "2")
    assert huddle("gc", "channel", "pin", "wal") == "Pin 2 (idx): - flag last"
    assert "unknown flag" in huddle("boss", "swarm", "new", "x", "--set", "y", ok=False)

    step("archiving")
    huddle("idx", "channel", "archive", "wal")
    assert "wal" not in huddle("gc", "channel", "ls").replace("general", "")
    assert "archived" in huddle("gc", "say", "wal", "x", ok=False)
    assert "archived" in huddle("gc", "channel", "invite", "wal", "redis", ok=False)
    huddle("gc", "channel", "unarchive", "wal")

    step("the goal: its creator and the main agent set it, everyone hears of it")
    huddle("redis", "channel", "mute", "general")
    assert "only idx and boss" in huddle("gc", "swarm", "goal", "--set", "mine", ok=False)
    huddle("boss", "swarm", "goal", "idx", "--set", "one storage format")
    for m in ("idx", "gc", "redis"):
        assert "from boss" in got(m, "one storage format")


def life():
    team()
    huddle("gc", "channel", "new", "wal")
    huddle("idx", "channel", "join", "wal")

    step("who can reach the main agent")
    assert "you were started by idx" in huddle("gc", "tell", "main", "hey", ok=False)
    huddle("idx", "tell", "main", "which format wins?")
    assert "private message from idx (Claude Code), your subagent in swarm idx" in got("main", "which format wins?")
    assert "cannot wait" in huddle("idx", "ask", "gc", "x", ok=False)

    step("a dialog goes to whoever started the agent, and is in the report")
    all_idle("idx")
    huddle("idx", "send", "gc", "--no-wait", text="!block")
    got("idx", "subagent gc is blocked at a dialog")
    assert "At a dialog: gc." in wait("report", lambda: next((p for p in notes("main") if "At a dialog" in p), None))
    huddle("boss", "answer", "gc", "1")
    wait("gc goes on", lambda: notes("gc", "key"))
    all_idle("idx")

    step("the swarm outlives the daemon, with its channels")
    sessions = sh("herdr", "session", "list")
    os.kill(daemon_pid(), 15)
    time.sleep(2)
    assert sh("herdr", "session", "list") == sessions
    assert set(states("idx")) == {"idx", "gc", "redis"}
    huddle("gc", "say", "wal", "after the restart")
    got("idx", "after the restart")

    step("whoever takes over hears of the agents of one that ended")
    all_idle("idx")
    huddle("gc", "spawn", "claude", "-n", "sweep", "--no-wait", text="!sleep 12\n!answer swept")
    got("sweep", "Your task, from gc")
    out = huddle("idx", "destroy", "gc")
    assert "started by it: sweep" in out, out
    assert "sweep  [claude, working]  from idx" in huddle(None, "swarm", "ls", "idx")
    got("idx", "subagent sweep (claude) turn 1: done")

    all_idle("idx")
    step("closing the swarm leaves the main agent's own subagent")
    out = huddle("boss", "swarm", "destroy", "idx")
    assert "idx still runs as your subagent" in out, out
    assert "huddle-idx" not in sh("herdr", "session", "list")
    assert huddle(None, "swarm", "ls") == "(no swarms)"
    assert "again" in huddle("boss", "send", "idx", text="!answer again")
    assert not list((T / "cfg/swarms").iterdir())



def alone():
    step("two agents started at the same moment make one swarm")
    huddle("boss", "spawn", "claude", "-n", "idx", text="!answer hello")
    session, pane_id = pane("idx")
    env = {**ENV, "HERDR_PANE_ID": pane_id, "HUDDLE_HERDR_SESSION": session}
    both = [subprocess.Popen(["huddle", "spawn", "claude", "-n", n, "--no-wait", "!sleep 1"], env=env,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) for n in ("a", "b")]
    assert [p.wait() for p in both] == [0, 0]
    assert len(json.loads(sh("herdr", "session", "list", "--json"))["sessions"]) == 3  # default, t, huddle-idx
    assert set(states("idx")) == {"idx", "a", "b"}
    got("main", "swarm idx is quiet")

    step("an agent that goes on by itself: the main agent hears its last word")
    before = len(notes("main"))
    sh("herdr", "--session", session, "pane", "send-keys", pane_id, "ctrl+g")
    report = wait("second report", lambda: next((p for p in notes("main")[before:] if "is quiet" in p), None))
    assert "went on by myself" in report, report

    step("what an agent said last is not lost when it ends")
    before = len(notes("main"))
    huddle("boss", "send", "idx", "--no-wait", text="!sleep 1\n!answer famous last words")
    wait("held", lambda: json.loads((T / "cfg/swarms/boss~idx/swarm.json").read_text())["unreported"])
    for n in ("a", "b", "idx"):
        sh("herdr", "--session", pane(n)[0], "pane", "close", pane(n)[1])
    wait("last words", lambda: any("famous last words" in p for p in notes("main")[before:]))
    wait("no swarm", lambda: huddle(None, "swarm", "ls") == "(no swarms)")


def gone():
    team()
    step("an agent whose CLI ends in the middle of a turn, and one that ends idle")
    huddle("idx", "send", "gc", "--no-wait", text="!exit")
    got("idx", "subagent gc (claude) turn 2: exited")
    wait("gc out", lambda: "gc" not in states("idx"))
    session, pane_id = pane("redis")
    sh("herdr", "--session", session, "pane", "close", pane_id)
    got("idx", "subagent redis ended")
    assert set(states("idx")) == {"idx"}, states("idx")
    got("main", "swarm idx is quiet")
    step("a swarm ends with its last agent")
    huddle("boss", "destroy", "idx")
    wait("no swarm", lambda: huddle(None, "swarm", "ls") == "(no swarms)")
    wait("its session deleted", lambda: "huddle-idx" not in sh("herdr", "session", "list"), 15)


def formed():
    step("a swarm the main agent forms, with a goal and a running subagent added")
    huddle("boss", "swarm", "new", "api", "ship v3")
    for n in ("one", "two"):
        huddle("boss", "spawn", "claude", "-n", n, "--in", "api", "--no-wait", text=f"!sleep 2\n!answer {n} is done")
    both = got("one", "Your task, from boss"), got("two", "Your task, from boss")
    assert "Its goal, from boss:\nship v3" in both[1], both
    # Started one right after the other, each knows of the other.
    assert "- two (Claude Code): !sleep 2 !answer two is done" in both[0] and "- one (" in both[1], both
    huddle("boss", "spawn", "claude", "-n", "idx", text="!answer hello")
    huddle("boss", "swarm", "add", "api", "idx")
    assert "You are in swarm api" in got("idx", "You are in swarm api")
    before = len(notes("main"))
    report = wait("report", lambda: next((p for p in notes("main")[before - 1:] if "swarm api is quiet" in p), None))
    assert "one is done" in report and "two is done" in report, report

    step("work given in a swarm runs in the background; wait is for one agent alone")
    before = len(notes("main"))
    t = time.time()
    out = huddle("boss", "spawn", "claude", "-n", "slow", "--in", "api", text="!sleep 14\n!answer slow is done")
    out += huddle("boss", "send", "one", text="!sleep 3\n!answer one again")
    assert time.time() - t < 3 and out.count("Once your turn has ended") == 2 and "huddle wait one" in out, out
    out = huddle("boss", "wait", "one")
    assert "one again" in out and time.time() - t < 12, (out, time.time() - t)
    report = wait("report", lambda: next((p for p in notes("main")[before:] if "swarm api is quiet" in p), None))
    assert "slow is done" in report and "one again" not in report, report  # the wait has shown that one

    step("the main agent can message its subagents, in a swarm or not")
    before = len(notes("main"))
    huddle("boss", "tell", "one", "!answer heard you")
    assert "message from boss, your main agent." in got("one", "heard you")
    wait("its answer", lambda: any("heard you" in p and "is quiet" in p for p in notes("main")[before:]))
    huddle("boss", "spawn", "claude", "-n", "plain", text="!answer hello")
    huddle("boss", "tell", "plain", "!answer plain heard you")
    assert "Your final message goes back to it." in got("plain", "plain heard you")
    got("main", "subagent plain (claude) turn 2: done")


def back():
    huddle("boss", "swarm", "new", "api")
    for n in ("one", "two", "three"):
        huddle("boss", "spawn", "claude", "-n", n, "--in", "api", "--no-wait", text="!sleep 1")
    got("main", "swarm api is quiet")

    step("an agent the main agent started: its dialog and its end are told at once")
    huddle("boss", "send", "one", "--no-wait", text="!block")
    huddle("boss", "send", "two", "--no-wait", text="!sleep 25\n!answer slow")
    got("main", "subagent one is blocked at a dialog")
    huddle("boss", "answer", "one", "1")
    huddle("boss", "send", "three", "--no-wait", text="!exit")
    end = got("main", "subagent three (claude) turn 2: exited")
    assert "The CLI exited" in end, end
    assert not [p for p in notes("main") if "slow" in p]

    step("a swarm whose main agent is gone waits for it, and goes back to its name")
    sh("herdr", "--session", "t", "pane", "close", pane("boss")[1])
    wait("boss gone", lambda: "gets the swarm back" in huddle(None, "swarm", "ls", "api"))
    all_idle("api")
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    p = json.loads(sh("herdr", "--session", "t", "pane", "list"))["result"]["panes"][-1]["pane_id"]
    sh("herdr", "--session", "t", "agent", "start", "boss2", "--kind", "claude", "--pane", p, "--timeout", "30000")
    sh("huddle", "agents")
    env = {**ENV, "HERDR_PANE_ID": p, "HUDDLE_HERDR_SESSION": "t"}
    before = len(notes("main"))
    sh("huddle", "me", "--name", "boss", "--doing", "testing", env=env)
    report = wait("what it missed", lambda: next((x for x in notes("main")[before:] if "slow" in x), None))
    assert "swarm api is quiet" in report, report
    assert "one" in huddle("boss", "swarm", "ls")
    huddle(None, "swarm", "new", "x", ok=False)

    step("another main agent may use the same names, and one name for two agents is refused")
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    q = json.loads(sh("herdr", "--session", "t", "pane", "list"))["result"]["panes"][-1]["pane_id"]
    sh("herdr", "--session", "t", "agent", "start", "other", "--kind", "claude", "--pane", q, "--timeout", "30000")
    sh("huddle", "agents")
    sh("huddle", "me", "--name", "one", "--doing", "testing", env={**ENV, "HERDR_PANE_ID": q, "HUDDLE_HERDR_SESSION": "t"})
    other = {**ENV, "HERDR_PANE_ID": q, "HUDDLE_HERDR_SESSION": "t"}
    sh("huddle", "swarm", "new", "api", env=other)
    assert "you have a swarm api already" in sh("huddle", "swarm", "new", "api", env=other, ok=False)
    assert "name one of these swarms: boss/api, one/api" in huddle(None, "swarm", "destroy", "api", ok=False)
    assert "main agent one" in huddle(None, "swarm", "ls", "one/api")
    out = huddle("boss", "tell", "one", "hi", ok=False)
    assert "huddle tell boss/one" in out, out
    huddle("boss", "tell", "boss/one", "by its full name")
    got("one", "by its full name")
    sh("huddle", "swarm", "destroy", "api", env=other)
    assert "boss" in huddle(None, "swarm", "ls", "api")

    step("destroy says what it means")
    assert "close is now called destroy" in huddle("boss", "close", "two", ok=False)

    step("no more swarms than allowed; a destroyed one makes room")
    for n in ("s2", "s3", "s4"):
        huddle("boss", "swarm", "new", n)
    assert "4 swarms are live" in huddle("boss", "swarm", "new", "s5", ok=False)
    for n in ("s2", "s3", "s4"):
        huddle("boss" if n != "s4" else None, "swarm", "destroy", n)
    got("main", "The user destroyed swarm s4")

    step("uninstalling huddle ends its swarms")
    out = sh("huddle", "uninstall", "--yes")
    assert "herdr sessions huddle-api" in out, out
    assert "huddle-api" not in sh("herdr", "session", "list")



def many():
    huddle("boss", "swarm", "new", "api")
    huddle("boss", "spawn", "claude", "-n", "one", "--in", "api", "--no-wait", text="!sleep 1")
    got("one", "Your task, from boss")

    step(f"{SIZE} agents")
    have = len(states("api"))
    t = time.time()
    for i in range(have, SIZE):
        huddle("one", "spawn", "claude", "-n", f"m{i}", "--no-wait", text="!sleep 1")
    wait("all up", lambda: list(states("api").values()).count("idle") == SIZE, 400)
    print(f"  {SIZE - have} more agents started and idle after {time.time() - t:.0f}s")
    if SIZE >= 32:
        assert "has 32 agents, the most" in huddle("one", "spawn", "claude", "-n", "extra", "--no-wait", text="x", ok=False)
    t = time.time()
    huddle("one", "say", "general", "to all of you")
    wait("everyone hears", lambda: len({n for n in states("api") if [p for p in notes(n) if "to all of you" in p]}) >= SIZE - 1, 200)
    print(f"  one word reached {SIZE - 1} agents in {time.time() - t:.1f}s")
    for cmd in (("peers",), ("swarm", "ls")):
        t = time.time()
        huddle("one", *cmd)
        print(f"  huddle {' '.join(cmd)}: {time.time() - t:.2f}s")
    all_idle("api")


def crash():
    huddle("boss", "swarm", "new", "api")
    step("what is said and set while an agent starts reaches it")
    huddle("boss", "spawn", "claude", "-n", "one", "--in", "api", "--no-wait", text="!sleep 1")
    huddle("boss", "swarm", "goal", "api", "--set", "changed at once")
    assert "changed at once" in got("one", "Your task, from boss")

    step("the daemon restarts while an agent starts")
    huddle("boss", "spawn", "claude", "-n", "two", "--in", "api", "--no-wait", text="!answer two is here")
    os.kill(daemon_pid(), 9)
    time.sleep(1)
    wait("two is settled", lambda: states("api").get("two") in (None, "idle"), 60)
    wait("it is told", lambda: any("two" in p.split("[huddle]")[-1] for p in notes("main")))

    step("the swarm's herdr session dies in the middle of a turn")
    huddle("boss", "send", "one", "--no-wait", text="!sleep 300")
    got("one", "!sleep 300")
    server = subprocess.run(["pgrep", "-f", "--", "--session huddle-api server"], capture_output=True, text=True).stdout.split()
    mine = [p for p in server if str(T) in subprocess.run(["ps", "eww", "-p", p], capture_output=True, text=True).stdout]
    assert len(mine) == 1, (server, mine)
    os.kill(int(mine[0]), 9)
    end = got("main", "subagent one (claude) turn 2: exited", 60)
    assert "The CLI exited" in end
    wait("no swarm", lambda: huddle(None, "swarm", "ls") == "(no swarms)", 40)


PARTS = {"grow": grow, "channels": channels, "life": life, "alone": alone, "gone": gone, "formed": formed, "back": back, "crash": crash, "many": many}


def run_part(name):
    set_up()
    try:
        main_agent()
        PARTS[name]()
        print("ok")
    except BaseException:
        print(log_tail())
        raise
    finally:
        if not os.environ.get("KEEP"):
            listed = subprocess.run(["herdr", "session", "list", "--json"], env=ENV, capture_output=True, text=True).stdout
            for s in json.loads(listed or '{"sessions":[]}')["sessions"]:
                sh("herdr", "session", "stop", s["name"], ok=None)
            log = T / "run/daemon.log"
            for pid in re.findall(r"daemon started pid=(\d+)", log.read_text() if log.exists() else "")[-1:]:
                subprocess.run(["kill", pid], capture_output=True)
            shutil.rmtree(T, ignore_errors=True)


def main():
    wanted = sys.argv[2:] or list(PARTS)
    if len(wanted) == 1:
        return run_part(wanted[0])
    t = time.time()
    runs = {p: subprocess.Popen([sys.executable, __file__, str(BINARY), p], stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True) for p in wanted}
    shutil.rmtree(T, ignore_errors=True)
    failed = []
    for name, r in runs.items():
        out = r.communicate()[0]
        print(f"== {name}\n{out}", flush=True)
        failed += [name] if r.returncode else []
    print(f"{len(runs) - len(failed)} of {len(runs)} parts passed in {time.time() - t:.0f}s", *failed)
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()

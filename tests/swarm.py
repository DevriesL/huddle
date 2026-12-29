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
import threading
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


def turn(name, owner="boss"):
    f = T / f"run/turns/{owner}~{name}.json"
    return json.loads(f.read_text()) if f.exists() else {}


def rest(*names):
    """Waits until these agents are idle, also for herdr's status, which comes late."""
    ended = ("done", "error", "interrupted")
    wait(f"{names} idle", lambda: all(turn(n).get("status") in ended for n in names), 90)
    time.sleep(3.5)


def saved(owner="boss"):
    return json.loads((T / f"cfg/swarms/{owner}/swarm.json").read_text())


def counts(name):
    """The channels the present or last turn of an agent counts for."""
    return sorted(next(m for m in saved()["members"] if m["id"] == f"boss/{name}")["channels"])


def view(ch, who=None):
    return huddle(who, "channel", ch)


def report(ch, after, part="", limit=60):
    """The next report of a channel to the main agent after `after` messages."""
    text = f"channel {ch} is quiet"
    return wait(f"report of {ch} {part!r}", lambda: next((p for p in notes("main")[after:] if text in p and part in p), None), limit)


def unheard(ch):
    return next(c for c in saved()["channels"] if c["name"] == ch)["unreported"]


def step(name):
    print(f"- {name}", flush=True)


def daemon_pid():
    return int(re.search(r"pid:\s+(\d+)", sh("huddle", "status")).group(1))


SERVER = []


def main_agent(name="boss"):
    SERVER.append(subprocess.Popen(["herdr", "--session", "t", "server"], env={**ENV, "SHELL": "/bin/sh", "FAKE_LOG": str(SEEN)},
                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True))
    wait("herdr", lambda: subprocess.run(["herdr", "--session", "t", "workspace", "list"], env=ENV, capture_output=True).returncode == 0)
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    sh("herdr", "--session", "t", "agent", "start", name, "--kind", "claude", "--pane", "w1:p1", "--timeout", "30000")
    sh("huddle", "agents")
    env = {**ENV, "HERDR_PANE_ID": "w1:p1", "HUDDLE_HERDR_SESSION": "t"}
    sh("huddle", "me", "--name", name, "--doing", "testing", env=env)


def work(ch="api", goal="ship v3", *names):
    """A channel with a goal and agents in it that have had their first turn."""
    huddle("boss", "channel", "new", ch, "--goal", goal)
    before = len(notes("main"))
    for n in names:
        huddle("boss", "spawn", "claude", "-n", n, "-d", f"does {n}", "--in", ch, text=f"!sleep 1\n!answer {n} is up")
    if names:
        report(ch, before)


def grow():
    step("a plain subagent answers as before")
    out = huddle("boss", "spawn", "claude", "-n", "idx", "-d", "indexes", text="!answer read it all")
    assert "read it all" in out, out
    assert "huddle channel new NAME" in huddle("boss", "channel", ok=False)

    step("what is refused leaves nothing behind")
    assert "no channel" in huddle("boss", "spawn", "claude", "-n", "x", "--in", "nosuch", "hi", ok=False)
    assert "no subagent" in huddle("boss", "channel", "new", "wal", "idx", "nobody", ok=False)
    assert not (T / "cfg/swarms").exists() or not list((T / "cfg/swarms").iterdir())

    step("it starts a helper: they are together from then on, and it keeps its own pane")
    out = huddle("boss", "send", "idx", text="!sh huddle spawn claude -n gc -d 'garbage collection' '!sleep 5'\n!answer waiting for gc")
    assert "waiting for gc" in out, out
    started = next(n for n in notes("idx", "ran") if "huddle spawn claude -n gc" in n)
    assert "It runs in the background. Its answer comes to you once your turn has ended." in started, started
    assert "In no other channel:" in started and "- idx (Claude Code): indexes" in started and "- gc (Claude Code): garbage collection" in started, started
    welcome = got("gc", "Your task, from idx")
    assert "You are in channel general." in welcome and "- idx (Claude Code): indexes" in welcome, welcome
    assert f"section Swarms in {ROOT}/skills/huddle/SKILL.md" in welcome, welcome
    assert pane("idx")[0] == "t" and pane("gc")[0] == "huddle-boss", (pane("idx"), pane("gc"))

    step("the helper's answer goes to who started it, and what that one makes of it to the main agent")
    got("idx", "subagent gc (claude) turn 1: done")
    assert "The final message of this turn goes to boss." in got("idx", "subagent gc (claude) turn 1: done")
    got("main", "subagent idx (claude) turn 3: done")

    step("who is there is seen in channels")
    assert "huddle channel lists them" in huddle("gc", "peers", ok=False)
    assert "boss" in huddle("boss", "peers")
    assert "idx" in huddle("boss", "ls") and "gc" not in huddle("boss", "ls").replace("garbage", "")
    lobby = view("general", "gc")
    assert "working" not in lobby and "idle" not in lobby, lobby

    step("the main agent takes a subagent that runs into a channel: by invitation")
    huddle("boss", "channel", "new", "wal", "--goal", "one writer", "idx")
    invite = got("idx", "invites you to channel wal")
    assert "Goal: one writer" in invite and "huddle channel join wal" in invite, invite
    assert "nobody" in view("wal")
    huddle("idx", "channel", "join", "wal")
    assert "- idx (Claude Code): indexes [" in view("wal")
    assert "idx" not in huddle("boss", "ls")


def channels():
    work("api", "ship v3", "one", "two")
    step("an agent comes into the view of its channel")
    w = got("two", "Your task, from boss")
    assert "[huddle] You are in channel api." in w and "Goal: ship v3" in w, w
    assert "- one (Claude Code): does one [" in w and "- two (Claude Code): does two [starting" in w or "- two (Claude Code): does two [" in w, w
    assert 'huddle say api "..."' in w, w
    assert "- two" in got("one", "Your task, from boss"), "one does not see two, which was still starting"

    step("the list, the lobby and a view")
    huddle("two", "channel", "new", "chat")
    listed = huddle("one", "channel")
    assert "api  [2 agents]  goal: ship v3" in listed and "chat  [1 agent]" in listed and "general  [2 agents]  everyone" in listed, listed
    lobby = view("general", "one")
    assert re.search(r"- api: ship v3\. In it: (one, two|two, one)\n", lobby) and "idle" not in lobby, lobby
    huddle("one", "me", "--charter", "Knows the epoch rules", "--doing", "resting")
    v = view("api", "two")
    assert "- one (Claude Code): Knows the epoch rules [idle, context 41k tokens] now: resting" in v, v

    step("said in a channel: whoever has not muted it hears it; the main agent may speak without being in it")
    rest("one", "two")
    out = huddle("one", "say", "api", "epochs move without facts")
    assert "It wakes two." in out, out
    got("two", "one (Claude Code) in channel api (2 members).")
    huddle("two", "channel", "mute", "api")
    assert ", muted" in view("api") and "Muted, does not get it: two." in huddle("one", "say", "api", "secret")
    out = huddle("boss", "say", "api", "freeze at noon")
    assert "one" in out and "Muted, does not get it: two." in out, out
    got("one", "boss, the main agent, in channel api")
    never("two", "freeze at noon", 4)
    assert "- boss: freeze at noon" in view("api", "two") and "secret" in view("api", "two")
    assert "you are not in chat" in huddle("one", "say", "chat", "x", ok=False)
    huddle("two", "channel", "unmute", "api")

    step("the goal is the main agent's; a new one reaches those who muted the channel, too")
    huddle("two", "channel", "mute", "api")
    assert "only the main agent sets" in huddle("one", "channel", "goal", "api", "--set", "mine", ok=False)
    assert "only the main agent gives" in huddle("one", "channel", "new", "x", "--goal", "mine", ok=False)
    assert "has no goal" in huddle("boss", "channel", "goal", "general", "--set", "x", ok=False)
    huddle("boss", "channel", "goal", "api", "--set", "ship v4")
    for m in ("one", "two"):
        got(m, "boss set the goal: ship v4")
    assert huddle("one", "channel", "goal", "api") == "ship v4"

    step("a channel with a goal keeps its agents, one without is theirs")
    assert "stay until the main agent archives it" in huddle("one", "channel", "leave", "api", ok=False)
    assert "only the main agent archives it" in huddle("one", "channel", "archive", "api", ok=False)
    assert "everyone stays" in huddle("one", "channel", "leave", "general", ok=False)
    huddle("two", "channel", "invite", "chat", "one")
    got("one", "invites you to channel chat")
    huddle("one", "channel", "join", "chat")
    huddle("two", "channel", "leave", "chat")
    huddle("two", "channel", "invite", "chat", "two", ok=False)
    huddle("one", "channel", "archive", "chat")
    assert "chat is archived" in huddle("two", "channel", "join", "chat", ok=False)
    assert "chat is archived" in huddle("one", "say", "chat", "x", ok=False) and "chat  [1 agent, archived]" in huddle("boss", "channel")
    huddle("one", "channel", "unarchive", "chat")

    step("pins belong to their author and the main agent; text that looks like flags stays text")
    huddle("one", "channel", "pin", "api", "one writer")
    assert "only one and the main agent" in huddle("two", "channel", "pin", "api", "--remove", "1", ok=False)
    huddle("one", "channel", "pin", "api", "--replace", "1", "Use", "-n", "5", "retries")
    assert "Pin 1 (one): Use -n 5 retries" in view("api")
    huddle("one", "channel", "pin", "api", "--replace=1", "-", text="from stdin")
    assert "Pin 1 (one): from stdin" in view("api")
    assert "goes before the text" in huddle("boss", "channel", "pin", "api", "Never", "pass", "--remove", "1", ok=False)
    assert "takes no text" in huddle("boss", "channel", "pin", "api", "--remove", "1", "x", ok=False)
    assert "Pin 1 (one): from stdin" in huddle(None, "channel", "--of", "boss", "-n", "5", "api")
    huddle("boss", "channel", "pin", "api", "--remove", "1")
    huddle("boss", "tell", "one", "-", text="dash means stdin")
    got("one", "dash means stdin")
    assert "all arrive" in huddle("boss", "tell", "--replace", "one", "x", ok=False)
    assert "only into channels of your own" in huddle("boss", "channel", "--of", "other", "api", ok=False)
    assert "unknown flag" in huddle("boss", "channel", "new", "y", "--pin", "z", ok=False)
    assert "cannot be a channel's name" in huddle("boss", "channel", "new", "archive", ok=False)


def quiet():
    work("api", "ship v3", "one", "two")
    work("docs", "write it up", "three")
    step("a channel is quiet on its own: one is told while the other works")
    before = len(notes("main"))
    huddle("boss", "send", "three", text="!sleep 22\n!answer docs at last")
    out = huddle("boss", "send", "one", text="!sleep 1\n!answer api again")
    assert "channel api is quiet" in out and "huddle wait one" in out, out
    r = report("api", before, "api again")
    assert "Its goal: ship v3" in r and "docs at last" not in r and "two is up" not in r, r
    assert turn("three")["status"] == "running"
    report("docs", before, "docs at last")

    step("one agent in two channels: a turn counts for the channel it is done for")
    huddle("boss", "channel", "invite", "docs", "one")
    got("one", "invites you to channel docs")
    huddle("one", "channel", "join", "docs")
    rest("one", "two", "three")
    before = len(notes("main"))
    huddle("boss", "say", "docs", "!sleep 16\n!answer for docs")
    got("one", "for docs")
    assert counts("one") == ["docs"], counts("one")
    huddle("boss", "send", "two", text="!answer two for api")
    r = report("api", before, "two for api", 14)
    assert "for docs" not in r and turn("one")["status"] == "running", r
    r = report("docs", before, "for docs")
    assert "two for api" not in r and "one (Claude Code)" in r and "three (Claude Code)" in r, r


def busy():
    work("api", "ship v3", "one", "two")
    work("docs", "write it up", "three")
    step("the main agent is busy: nothing it is told meanwhile takes the place of the rest")
    rest("one", "two", "three")
    before = len(notes("main"))
    huddle("boss", "send", "one", text="!sleep 1\n!answer first word")
    huddle(None, "tell", "boss", "!sleep 40\n!answer free again")
    got("main", "free again")
    wait("one is told", lambda: not unheard("api") and turn("one")["status"] == "done", 30)
    huddle("boss", "send", "two", text="!answer second word")
    wait("two is told", lambda: turn("two")["n"] == 2 and turn("two")["status"] == "done" and not unheard("api"), 30)
    huddle("three", "spawn", "claude", "-n", "sub", "-C", str(T / "work"), text="!sleep 1")
    huddle("boss", "channel", "archive", "docs")
    r = wait("both", lambda: next((p for p in notes("main")[before:] if "first word" in p), None))
    assert "second word" in r, r

    step("one that answered and then ended: both are told")
    huddle("boss", "channel", "archive", "api")
    rest("one")
    huddle(None, "tell", "boss", "!sleep 14\n!answer free once more")
    got("main", "free once more")
    huddle("boss", "send", "one", text="!answer all I know")
    wait("one is done", lambda: turn("one")["n"] == 3 and turn("one")["status"] == "done")
    session, pane_id = pane("one")
    sh("herdr", "--session", session, "pane", "close", pane_id)
    r = got("main", "all I know")
    assert "subagent one ended" in r, r


def reads():
    work("api", "ship v3", "one", "two")
    work("docs", "write it up", "three")
    huddle("boss", "channel", "invite", "docs", "one")
    got("one", "invites you to channel docs")
    huddle("one", "channel", "join", "docs")
    step("what an agent reads in the middle of a turn makes the turn count for that channel")
    rest("one", "two", "three")
    before = len(notes("main"))
    huddle("boss", "say", "api", "!sleep 5\n!sh huddle inbox\n!sleep 9\n!answer both")
    got("one", "huddle inbox")
    huddle("boss", "say", "docs", "look at the index")
    wait("inbox", lambda: [n for n in notes("one", "ran") if "look at the index" in n])
    assert counts("one") == ["api", "docs"], counts("one")
    time.sleep(6)
    assert not [p for p in notes("main")[before:] if "channel docs is quiet" in p], "docs was quiet too early"
    wait("both told", lambda: [p for p in notes("main")[before:] if "both" in p])
    time.sleep(7)
    told = [p for p in notes("main")[before:] if "one (Claude Code)" in p and "both" in p]
    assert len(told) == 1, told
    assert "channel api is quiet" in told[0] and "one (Claude Code), turn" in told[0], told[0]
    assert re.search(r"told with channel (api|docs)\.", "\n".join(notes("main")[before:])), notes("main")[before:]

    step("a private message counts for the work both share, one between strangers for none")
    rest("one", "two", "three")
    out = huddle("two", "tell", "one", "!sleep 4")
    assert "It is idle: this starts its turn" in out, out
    got("one", "private message from two")
    assert counts("one") == ["api"], counts("one")
    assert "It is working: it gets this when its turn ends" in huddle("two", "tell", "one", "later")
    huddle("two", "tell", "three", "hello stranger")
    got("three", "hello stranger")
    assert counts("three") == [], counts("three")


def waits():
    work("api", "ship v3", "one", "two")
    step("wait is for one agent alone, and what it showed is not told again")
    rest("one", "two")
    before = len(notes("main"))
    huddle("boss", "send", "two", text="!sleep 12\n!answer slow one")
    huddle("boss", "send", "one", text="!sleep 2\n!answer quick one")
    t = time.time()
    assert "quick one" in huddle("boss", "wait", "one") and time.time() - t < 9, time.time() - t
    r = report("api", before, "slow one")
    assert "quick one" not in r, r

    step("a helper's work counts for what it helps with, and so does what comes of it")
    rest("one", "two")
    before = len(notes("main"))
    huddle("boss", "send", "two", text="!sh printf '!sleep 9\\n!answer aid done' | huddle spawn claude -n aid\n!answer not yet")
    assert "You are in channel api." in got("aid", "Your task, from two")
    assert counts("aid") == ["api"], counts("aid")
    r = report("api", before, "two (Claude Code)")
    assert "not yet" not in r and "turn " in r, r
    assert any("aid done" in p for p in notes("two"))

    step("one who waits does not hide the answer from another who asked")
    rest("one", "two", "aid")
    before = len(notes("main"))
    huddle("boss", "tell", "aid", "!sleep 5\n!answer for the boss")
    got("aid", "for the boss")
    assert "for the boss" in huddle("two", "wait", "aid")
    report("api", before, "for the boss")
    rest("aid")
    before = len(notes("main"))
    huddle("two", "send", "aid", text="!sleep 5\n!answer for two")
    got("aid", "for two")
    assert "for two" in huddle("boss", "wait", "aid")
    got("two", "subagent aid (claude) turn 3: done")
    assert "for two" not in "\n".join(notes("main")[before:])


def finish():
    work("api", "ship v3", "one", "two")
    step("archived in the middle of a turn: its answer still comes; the agents stay")
    rest("one", "two")
    before = len(notes("main"))
    huddle("boss", "send", "one", text="!sleep 8\n!answer just in time")
    got("one", "just in time")
    out = huddle("boss", "channel", "archive", "api")
    assert "Still working for it: one" in out and "Its agents are still there" in out, out
    got("main", "just in time")
    assert not [p for p in notes("main")[before:] if "channel api is quiet" in p]
    assert "one" in huddle("boss", "send", "one", text="!answer still know it")

    step("the same when other agents' or channel messages started the turn, and when the goal goes")
    huddle("boss", "channel", "unarchive", "api")
    rest("one", "two")
    huddle("boss", "say", "api", "!sleep 7\n!answer said in time")
    got("one", "said in time")
    huddle("boss", "channel", "archive", "api")
    late = got("main", "said in time")
    assert "subagent one (claude)" in late or "subagent two (claude)" in late, late
    rest("one", "two")
    huddle("boss", "channel", "unarchive", "api")
    huddle("one", "tell", "two", "!sleep 7\n!answer a word from a peer")
    got("two", "a word from a peer")
    assert "Once channel api is quiet" in next(p for p in notes("two") if "a word from a peer" in p)
    asked = len(notes("one"))
    assert "no reports of it" in huddle("boss", "channel", "goal", "api", "--set", "")
    got("main", "a word from a peer")
    time.sleep(3)
    assert len(notes("one")) == asked, notes("one")[asked:]
    assert "do not come to you" in huddle("boss", "say", "api", "just so you know")
    got("one", "Nobody receives the final message of this turn.")
    huddle("boss", "tell", "one", "!answer to you alone")
    got("main", "to you alone")

    step("archived before it was told: it is told then")
    work("next", "ship v4")
    huddle("boss", "channel", "invite", "next", "two")
    got("two", "invites you to channel next")
    huddle("two", "channel", "join", "next")
    rest("one", "two")
    huddle("boss", "send", "two", text="!answer hurry")
    wait("hurried", lambda: turn("two").get("status") == "done" and "hurry" in Path(turn("two")["result"]).read_text())
    wait("held", lambda: unheard("next"))
    huddle("boss", "channel", "archive", "next")
    late = got("main", "hurry", 10)
    assert "channel next is archived." in late, late


def reach():
    work("api", "ship v3", "one", "two")
    step("who can reach the main agent")
    huddle("one", "spawn", "claude", "-n", "sub", text="!sleep 1")
    got("sub", "Your task, from one")
    assert "you were started by one" in huddle("sub", "tell", "main", "hey", ok=False)
    huddle("one", "tell", "main", "which format wins?")
    got("main", "private message from one (Claude Code), your subagent")
    assert "cannot wait" in huddle("one", "ask", "two", "x", ok=False)
    huddle("boss", "tell", "sub", "!answer sub heard you")
    got("main", "sub heard you")
    rest("one", "two", "sub")
    before = len(notes("main"))
    huddle("boss", "say", "api", "!answer all heard you")
    r = report("api", before, "all heard you")
    assert "sub (Claude Code), turn" in r, r

    step("a dialog goes to whoever started the agent, and is in the report")
    work("last", "ship v5")
    huddle("boss", "spawn", "claude", "-n", "asks", "--in", "last", text="!block\n!answer went on")
    got("main", "subagent asks is blocked at a dialog")
    assert "At a dialog: asks." in report("last", 0, "At a dialog")
    huddle("boss", "answer", "asks", "1")
    report("last", 0, "went on")

    step("whoever takes over hears of the agents of one that ended, also what that one had not heard yet")
    rest("one", "sub")
    huddle("boss", "send", "one", text="!sleep 60")
    huddle("one", "spawn", "claude", "-n", "late", "-d", "runs late", text="!answer nearly missed")
    wait("late is done", lambda: turn("late").get("status") == "done")
    assert not [p for p in notes("one") if "nearly missed" in p]
    huddle("one", "send", "sub", text="!sleep 9\n!answer swept")
    out = huddle("boss", "destroy", "one")
    assert "started by it: " in out and "sub" in out and "late" in out, out
    got("main", "nearly missed")
    assert "sub (Claude Code)" in got("main", "swept")
    assert "huddle channel archive" in huddle("boss", "close", "two", ok=False)


def life():
    work("api", "ship v3", "one", "two")
    step("the daemon restarts in the middle of a turn: what it counts for is kept")
    before = len(notes("main"))
    huddle("boss", "send", "one", text="!sleep 9\n!answer over the restart")
    got("one", "over the restart")
    sessions = sh("herdr", "session", "list")
    os.kill(daemon_pid(), 9)
    time.sleep(1)
    assert sh("herdr", "session", "list") == sessions
    assert counts("one") == ["api"]
    sh("huddle", "status")
    report("api", before, "over the restart")
    huddle("one", "say", "api", "after the restart")
    got("two", "after the restart")

    step("the main agent goes and comes back to its name: nothing that ended meanwhile is lost")
    huddle("boss", "channel", "new", "talk")
    huddle("boss", "spawn", "claude", "-n", "three", "--in", "talk", text="!sleep 30\n!answer of no channel's work")
    rest("one", "two")
    huddle(None, "tell", "boss", "!sleep 90")
    got("main", "!sleep 90")
    huddle("boss", "send", "one", text="!answer queued for the boss")
    wait("queued", lambda: turn("one")["status"] == "done" and not unheard("api"), 30)
    huddle("boss", "send", "two", text="!sleep 9\n!answer slow")
    sh("herdr", "--session", "t", "pane", "close", pane("boss")[1])
    wait("boss gone", lambda: "gets these back" in huddle(None, "channel"))
    assert "It is not running" in huddle("one", "tell", "main", "a word for later")
    huddle("two", "tell", "one", "!answer while you were out")
    rest("one", "two", "three")
    huddle(None, "channel", "archive", "api")
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    p = json.loads(sh("herdr", "--session", "t", "pane", "list"))["result"]["panes"][-1]["pane_id"]
    sh("herdr", "--session", "t", "agent", "start", "boss2", "--kind", "claude", "--pane", p, "--timeout", "30000")
    sh("huddle", "agents")
    before = len(notes("main"))
    sh("huddle", "me", "--name", "boss", "--doing", "testing", env={**ENV, "HERDR_PANE_ID": p, "HUDDLE_HERDR_SESSION": "t"})
    r = got("main", "while you were out")
    assert "channel api is archived" in r and "slow" in r, r
    for part in ("queued for the boss", "a word for later", "subagent three (claude) turn 1: done"):
        got("main", part)


def apart():
    work("api", "ship v3", "one", "two")
    huddle("one", "say", "api", "after the restart")
    step("another main agent has its own channels; one name for two agents is refused")
    sh("herdr", "--session", "t", "workspace", "create", "--cwd", f"{T}/work", "--no-focus")
    q = json.loads(sh("herdr", "--session", "t", "pane", "list"))["result"]["panes"][-1]["pane_id"]
    sh("herdr", "--session", "t", "agent", "start", "other", "--kind", "claude", "--pane", q, "--timeout", "30000")
    sh("huddle", "agents")
    other = {**ENV, "HERDR_PANE_ID": q, "HUDDLE_HERDR_SESSION": "t"}
    sh("huddle", "me", "--name", "one", "--doing", "testing", env=other)
    sh("huddle", "channel", "new", "api", "--goal", "other things", env=other)
    assert "ship v3" in huddle("boss", "channel") and "other things" not in huddle("boss", "channel")
    assert "add --of with one of: boss, one" in huddle(None, "channel", "api", ok=False)
    assert "other things" in huddle(None, "channel", "api", "--of", "one")
    assert "huddle tell boss/one" in huddle("boss", "tell", "one", "hi", ok=False)
    huddle("boss", "tell", "boss/one", "by its full name")
    got("one", "by its full name")

    step("the last agent goes: the herdr session ends, the channels stay for the next")
    huddle("boss", "destroy", "one")
    huddle("boss", "destroy", "two")
    wait("no session", lambda: "huddle-boss" not in sh("herdr", "session", "list"), 20)
    assert "api  [0 agents]" in huddle("boss", "channel") and "after the restart" in view("api", "boss")
    huddle("boss", "spawn", "claude", "-n", "new", "--in", "api", text="!answer here")
    assert "after the restart" in got("new", "Your task, from boss")

    step("only the user ends all agents at once; uninstalling does as well")
    huddle("boss", "spawn", "claude", "-n", "plain", text="!answer beside you")
    assert "only the user" in huddle("boss", "destroy", "--all", "boss", ok=False)
    assert "only the user" in huddle("new", "destroy", "--all", "one", ok=False)
    assert "only the user" in sh("huddle", "destroy", "--all", "boss", env=other, ok=False)
    assert "Destroyed 2 agents: new, plain" in huddle(None, "destroy", "--all", "boss")
    got("main", "The user destroyed all your agents")
    assert "other things" in huddle(None, "channel", "api")
    assert "one had no agents; its channels are gone" in huddle(None, "destroy", "--all", "one")
    assert "with agents or channels" in huddle(None, "destroy", "--all", "one", ok=False)
    huddle("boss", "channel", "new", "api", "--goal", "again")
    huddle("boss", "spawn", "claude", "-n", "new", "--in", "api", text="!answer here")
    assert "huddle-boss" in sh("herdr", "session", "list")
    assert "herdr sessions huddle-boss" in sh("huddle", "uninstall", "--yes")
    assert "huddle-boss" not in sh("herdr", "session", "list")


def edges():
    step("two agents started at the same moment share one session")
    huddle("boss", "spawn", "claude", "-n", "idx", text="!answer hello")
    session, pane_id = pane("idx")
    env = {**ENV, "HERDR_PANE_ID": pane_id, "HUDDLE_HERDR_SESSION": session}
    both = [subprocess.Popen(["huddle", "spawn", "claude", "-n", n, "!sleep 1"], env=env,
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) for n in ("a", "b")]
    assert [p.wait() for p in both] == [0, 0]
    assert len(json.loads(sh("herdr", "session", "list", "--json"))["sessions"]) == 3  # default, t, huddle-boss
    got("a", "Your task"), got("b", "Your task")

    step("an agent that goes on by itself: the main agent hears its last word")
    work("api", "ship v3", "one")
    rest("one")
    before = len(notes("main"))
    session, pane_id = pane("one")
    sh("herdr", "--session", session, "pane", "send-keys", pane_id, "ctrl+g")
    assert "went on by myself" in report("api", before)

    step("a status that only flickers brings nothing twice")
    rest("one")
    before = len(notes("main"))
    time.sleep(3)
    env = {**ENV, "HERDR_SOCKET_PATH": "", "HERDR_SESSION": session}
    for state in ("working", "idle"):
        sh("herdr", "--session", session, "pane", "report-agent", pane_id, "--source", "fake", "--agent", "claude", "--state", state)
        time.sleep(4)
    time.sleep(16)
    assert len(notes("main")) == before, notes("main")[before:]

    step("what an agent said last is not lost when it ends")
    before = len(notes("main"))
    huddle("boss", "send", "one", text="!answer famous last words")
    wait("held", lambda: unheard("api"))
    sh("herdr", "--session", session, "pane", "close", pane_id)
    report("api", before, "famous last words")

    step("an agent whose CLI ends in the middle of a turn, and one that ends idle")
    huddle("idx", "send", "a", text="!exit")
    end = got("idx", "subagent a (claude) turn 2: exited")
    assert "The CLI exited" in end, end
    rest("b")
    sh("herdr", "--session", pane("b")[0], "pane", "close", pane("b")[1])
    got("idx", "subagent b ended")


def crash():
    huddle("boss", "channel", "new", "api", "--goal", "ship v3")
    step("what is said and set while an agent starts reaches it")
    huddle("boss", "spawn", "claude", "-n", "one", "--in", "api", text="!sleep 1")
    huddle("boss", "channel", "goal", "api", "--set", "changed at once")
    assert "changed at once" in got("one", "Your task, from boss")

    step("the daemon restarts while an agent starts")
    huddle("boss", "spawn", "claude", "-n", "two", "--in", "api", text="!answer two is here")
    os.kill(daemon_pid(), 9)
    time.sleep(1)
    wait("two is settled", lambda: "two (Claude Code)" not in view("api") or "[idle" in view("api").split("two (Claude Code)")[1][:60], 60)
    wait("it is told", lambda: any("two" in p.split("[huddle]")[-1] for p in notes("main")))

    step("the herdr session dies in the middle of a turn; the channel stays")
    huddle("boss", "send", "one", text="!sleep 300")
    got("one", "!sleep 300")
    server = subprocess.run(["pgrep", "-f", "--", "--session huddle-boss server"], capture_output=True, text=True).stdout.split()
    mine = [p for p in server if str(T) in subprocess.run(["ps", "eww", "-p", p], capture_output=True, text=True).stdout]
    assert len(mine) == 1, (server, mine)
    os.kill(int(mine[0]), 9)
    assert "The CLI exited" in got("main", "subagent one (claude) turn 2: exited", 60)
    wait("nobody left", lambda: "api  [0 agents]" in huddle(None, "channel"), 40)
    huddle("boss", "spawn", "claude", "-n", "three", "--in", "api", text="!answer on we go")
    report("api", 0, "on we go")


def stranger():
    work("api", "ship v3", "one")
    step("herdr restarts, and another agent gets the pane of the main agent: it gets none of its messages")
    address = pane("boss")
    huddle(None, "tell", "boss", "!sleep 90")
    got("main", "!sleep 90")
    assert "It is working" in huddle("one", "tell", "main", "for the boss alone")
    sh("herdr", "session", "stop", "t")
    wait("boss gone", lambda: "gets these back" in huddle(None, "channel"))
    sh("herdr", "session", "delete", "t")
    main_agent("newcomer")
    assert pane("newcomer") == address, (pane("newcomer"), address)
    never("main", "for the boss alone", 4)
    huddle(None, "destroy", "--all", "boss")
    never("main", "for the boss alone", 8)


def empty():
    step("channels without agents: uninstalling has no herdr session to end")
    huddle("boss", "channel", "new", "api", "--goal", "ship v3")
    out = sh("huddle", "uninstall", "--yes")
    assert "remove the channels of your main agents" in out and "herdr sessions" not in out, out
    assert not (T / "cfg/swarms/boss").exists()


def many():
    huddle("boss", "channel", "new", "api", "--goal", "fill it")
    huddle("boss", "spawn", "claude", "-n", "one", "--in", "api", text="!sleep 1")
    got("one", "Your task, from boss")
    step(f"{SIZE} agents")
    t = time.time()
    for i in range(1, SIZE):
        huddle("one", "spawn", "claude", "-n", f"m{i}", text="!sleep 1")
    here = lambda word: len(re.findall(r"^- \S+ \(Claude Code\).*\[" + word, view("api"), re.M))
    wait("all up", lambda: here("idle") == SIZE, 400)
    print(f"  {SIZE - 1} more agents started and idle after {time.time() - t:.0f}s")
    if SIZE >= 32:
        assert "32 agents, the most" in huddle("one", "spawn", "claude", "-n", "extra", text="x", ok=False)
    t = time.time()
    huddle("one", "say", "api", "to all of you")
    wait("everyone hears", lambda: len({n for n in [f"m{i}" for i in range(1, SIZE)] if [p for p in notes(n) if "to all of you" in p]}) == SIZE - 1, 200)
    print(f"  one word reached {SIZE - 1} agents in {time.time() - t:.1f}s")
    for cmd in (("channel",), ("channel", "api"), ("channel", "general")):
        t = time.time()
        huddle("one", *cmd)
        print(f"  huddle {' '.join(cmd)}: {time.time() - t:.2f}s")


PARTS = {f.__name__: f for f in (grow, channels, quiet, busy, reads, waits, finish, reach, life, apart, edges, crash, stranger, empty, many)}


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
            # Where herdr's socket is out of reach, the list above is empty.
            for server in SERVER:
                server.terminate()
            log = T / "run/daemon.log"
            for pid in re.findall(r"daemon started pid=(\d+)", log.read_text() if log.exists() else "")[-1:]:
                subprocess.run(["kill", pid], capture_output=True)
                for _ in range(50):  # it still writes for a moment
                    if subprocess.run(["kill", "-0", pid], capture_output=True).returncode:
                        break
                    time.sleep(0.1)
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

    def show(name, r):
        out = r.communicate()[0]
        failed.extend([name] if r.returncode else [])
        print(f"== {name}, {time.time() - t:.0f}s\n{out}", flush=True)

    readers = [threading.Thread(target=show, args=run) for run in runs.items()]
    for reader in readers:
        reader.start()
    for reader in readers:
        reader.join()
    print(f"{len(runs) - len(failed)} of {len(runs)} parts passed in {time.time() - t:.0f}s", *failed)
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()

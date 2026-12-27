"""Exercise the shipped launcher, installer and daemon in a disposable Windows profile."""

from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import winreg
import zipfile


def user_path():
    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
        try:
            return winreg.QueryValueEx(key, "Path")
        except FileNotFoundError:
            return None


def check_package(package, root, check_user_path, old_build):
    with zipfile.ZipFile(package) as archive:
        archive.extractall(root / "unpacked skill")
    skill = root / "unpacked skill" / "huddle"
    launcher = skill / "bin" / "huddle.cmd"
    home = root / "profile"
    bin_dir = root / "commands"
    bin_dir.mkdir()
    # Satisfy the installer's backend/CLI prerequisites without a provider account.
    (bin_dir / "hc.cmd").write_text("@exit /b 1\n")
    (bin_dir / "codex.cmd").write_text("@exit /b 1\n")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]

    env = {k: v for k, v in os.environ.items()
           if not k.startswith(("HUDDLE_", "HERDR_", "HC_", "CODEX_"))}
    system = Path(env["SYSTEMROOT"]) / "System32"
    env.update(USERPROFILE=str(home), HOME=str(home),
               LOCALAPPDATA=str(home / "local"), APPDATA=str(home / "roaming"),
               HUDDLE_RUNTIME=str(root / "run"), HUDDLE_RELAY=str(root / "relay"),
               HUDDLE_MCP_PORT=str(port),
               PATH=os.pathsep.join(map(str, [bin_dir, system, system / "WindowsPowerShell/v1.0"])))
    installed = home / ".agents/skills/huddle/bin/windows-amd64/huddle.exe"
    if not check_user_path:
        env["HUDDLE_MANAGE_PATH"] = "0"
    before_path = user_path() if check_user_path else None
    startup = home / "roaming/Microsoft/Windows/Start Menu/Programs/Startup/huddle-daemon.lnk"
    gui = installed.with_name("huddle-startup.exe")
    previous = startup.with_suffix(".exe")
    legacy = startup.with_suffix(".cmd")
    legacy.parent.mkdir(parents=True)
    legacy.write_bytes(b'@echo off\r\n"%USERPROFILE%\\.agents\\skills\\huddle\\bin\\windows-amd64\\huddle.exe" status >nul\r\n')
    gui.parent.mkdir(parents=True)
    gui.write_bytes(b"previous installed launcher")
    previous.write_bytes(gui.read_bytes())

    powershell = system / "WindowsPowerShell/v1.0/powershell.exe"
    env["TEST_STARTUP_LINK"] = str(startup)
    open_link = "$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:TEST_STARTUP_LINK); "

    def run(exe, *args):
        result = subprocess.run([str(exe), *args], cwd=root, env=env, timeout=45,
                                capture_output=True, encoding="utf-8", errors="replace")
        if result.returncode:
            raise RuntimeError(f"{exe.name} {args} exited {result.returncode}: {result.stderr}")
        return result.stdout

    def status_pid():
        return int(re.search(r"^pid:\s+(\d+)", run(launcher, "status"), re.M)[1])

    try:
        with ThreadPoolExecutor(2) as workers:
            pids = list(workers.map(lambda _: status_pid(), range(2)))
        assert pids[0] == pids[1]
        run(launcher, "install", "--yes")
        assert installed.is_file()
        assert not legacy.exists() and not previous.exists()
        saved = run(powershell, "-NoProfile", "-NonInteractive", "-Command",
                    open_link + "$link.TargetPath")
        assert Path(saved.strip()).samefile(gui)
        startup_image = gui.read_bytes()
        pe = struct.unpack_from("<I", startup_image, 0x3c)[0]
        assert struct.unpack_from("<H", startup_image, pe + 24 + 68)[0] == 2  # Windows GUI
        if check_user_path:
            assert str(installed.parent) in user_path()[0].split(";")
        assert "nothing to do" in run(launcher, "install", "--yes")
        run(powershell, "-NoProfile", "-NonInteractive", "-Command",
            open_link + "$link.Arguments = 'stale'; $link.Save()")
        assert "sign-in shortcut" in run(launcher, "install", "--yes")
        assert "nothing to do" in run(launcher, "install", "--yes")
        assert any(p["name"] == "codex" for p in json.loads(run(installed, "profiles", "--json")))

        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=15)
        try:
            token = (home / "roaming/huddle/mcp-token").read_text().strip()
            body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
            conn.request("POST", "/mcp", body=body, headers={"Authorization": "Bearer " + token})
            response = conn.getresponse()
            assert response.status == 200, response.status
            assert "list_agents" in {t["name"] for t in json.load(response)["result"]["tools"]}
        finally:
            conn.close()
        run(installed, "uninstall", "--yes")
        assert not installed.exists()
        assert (home / "roaming/huddle/agents.json").is_file()
        assert not (root / "run/huddle.sock").exists()
        assert not startup.exists()
        if check_user_path:
            assert user_path() == before_path

        # Invoke the actual shortcut through the Windows shell with the daemon stopped.
        env["HUDDLE_SERVICE"] = "none"
        previous.write_bytes(b"unrelated executable")
        run(launcher, "install", "--yes")
        assert not (root / "run/huddle.sock").exists()
        run(powershell, "-NoProfile", "-NonInteractive", "-Command",
            "$info = New-Object System.Diagnostics.ProcessStartInfo; "
            "$info.FileName = $env:TEST_STARTUP_LINK; $info.UseShellExecute = $true; "
            "$p = [Diagnostics.Process]::Start($info); "
            "if (-not $p.WaitForExit(15000)) { throw 'sign-in launcher timed out' }; exit $p.ExitCode")
        assert (root / "run/huddle.sock").exists()
        assert status_pid() > 0
        run(launcher, "uninstall", "--yes")
        assert previous.read_bytes() == b"unrelated executable"
        assert not startup.exists()
        if check_user_path:
            assert user_path() == before_path

        # The skill as `npx skills` installs it has no program: its launcher
        # downloads the release that checksums.txt names.
        version = run(launcher, "version").strip()
        program = (skill / "bin/windows-amd64/huddle.exe").read_bytes()
        bare = root / "npx skill" / "huddle"
        shutil.copytree(Path(__file__).resolve().parent.parent / "skills/huddle", bare,
                        ignore=shutil.ignore_patterns("*-amd64", "*-arm64"))
        release = root / "releases/download" / f"v{version}"
        release.mkdir(parents=True)
        shutil.copy(package, release)
        digest = hashlib.sha256(package.read_bytes()).hexdigest()
        sums = bare / "bin/checksums.txt"
        env["HUDDLE_DOWNLOAD_BASE"] = (root / "releases/download").as_uri()
        downloaded = bare / "bin/windows-amd64/huddle.exe"
        bare_launcher = bare / "bin/huddle.cmd"

        sums.write_bytes(f"{'0' * 64}  {package.name}\n".encode())
        refused = subprocess.run([str(bare_launcher), "version"], cwd=root, env=env, timeout=45,
                                 capture_output=True, encoding="utf-8", errors="replace")
        assert refused.returncode == 127 and "does not match its checksum" in refused.stderr, refused
        assert not downloaded.exists()

        sums.write_bytes(f"{'0' * 64}  huddle-{version}-linux-x64.zip\n{digest}  {package.name}\n".encode())
        for _ in range(4):
            shutil.rmtree(downloaded.parent, ignore_errors=True)
            with ThreadPoolExecutor(6) as workers:
                versions = list(workers.map(lambda _: run(bare_launcher, "version").strip(), range(6)))
            assert versions == [version] * 6, versions
            assert downloaded.read_bytes() == program
            assert sorted(p.name for p in downloaded.parent.iterdir()) == ["huddle-startup.exe", "huddle.exe"]

        # Updating the skill cannot replace a program that is running; install does.
        downloaded.unlink()
        shutil.copy(system / "ping.exe", downloaded)
        running = subprocess.Popen([str(downloaded), "-n", "60", "127.0.0.1"],
                                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            run(bare_launcher, "install", "--yes")
        finally:
            running.kill()
            running.wait()
        assert downloaded.read_bytes() == program
        assert installed.read_bytes() == program
        run(installed, "uninstall", "--yes")

        # `huddle update` replaces an old install, while its own program and
        # the old daemon run from the folder it replaces.
        if old_build:
            old = root / "old" / "huddle"
            shutil.copytree(skill, old)
            manifest = old / "herdr-plugin.toml"
            manifest.write_text(manifest.read_text(encoding="utf-8").replace(f'"{version}"', '"0.0.1"'),
                                encoding="utf-8")
            for name in ("huddle.exe", "huddle-startup.exe"):
                shutil.copy(old_build / name, old / "bin/windows-amd64" / name)
            run(old / "bin/huddle.cmd", "install", "--yes")
            assert run(installed, "version").strip() == "0.0.1"
            assert re.search(r"^version:\s+0\.0\.1$", run(installed, "status"), re.M)
            latest = root / "releases/latest/download/checksums.txt"
            latest.parent.mkdir(parents=True)

            latest.write_bytes(f"{'0' * 64}  {package.name}\n".encode())
            refused = subprocess.run([str(installed), "update"], cwd=root, env=env, timeout=45,
                                     capture_output=True, encoding="utf-8", errors="replace")
            assert refused.returncode == 1 and "does not match its checksum" in refused.stderr, refused
            assert run(installed, "version").strip() == "0.0.1"

            latest.write_bytes(f"{digest}  {package.name}\n".encode())
            print(run(installed, "update"))
            assert installed.read_bytes() == program
            assert run(installed, "version").strip() == version
            assert re.search(rf"^version:\s+{re.escape(version)}$", run(installed, "status"), re.M)
            assert "is up to date" in run(installed, "update")
            run(installed, "uninstall", "--yes")
    finally:
        if installed.exists() or (root / "run/huddle.sock").exists():
            run(launcher, "uninstall", "--yes")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="huddle-") as temp:
        old_build = next((Path(a.split("=", 1)[1]).resolve() for a in sys.argv[2:] if a.startswith("--old-build=")), None)
        check_package(Path(sys.argv[1]).resolve(), Path(temp), "--check-user-path" in sys.argv[2:], old_build)
    print("Windows package smoke test passed")

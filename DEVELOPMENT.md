# Developing huddle

`skills/huddle/` is the skill, and what `npx skills add DevriesL/huddle`
installs from the main branch: `SKILL.md` for agents, `references/setup.md`
for setting it up, `agents.json` for the default profiles,
`herdr-plugin.toml`, and `bin/huddle` (`bin/huddle.cmd` on Windows), the
launcher that runs the platform's binary. The binary is not in the
repository: the release zips contain it, and otherwise the launcher downloads
the zip that `bin/checksums.txt` names from the GitHub release.
`README.md` and `README.zh-CN.md` are for users and also go into the zips.
The Rust source is at the repository root (`Cargo.toml`, `src/`).

```bash
export PATH="$HOME/.cargo/bin:$PATH"   # rustup's stable toolchain (has the musl targets)
cargo test                             # unit tests
cargo build --release --target aarch64-apple-darwin
target/aarch64-apple-darwin/release/huddle selftest   # every installed CLI for real, a short turn each
cargo build && HUDDLE_VERSION=0.0.1 cargo build --target-dir target/old
tests/launcher.sh target/debug/huddle target/old/debug/huddle   # the launcher's download and `huddle update`
python3 tests/swarm.py target/debug/huddle   # swarms in a real herdr, with a stand-in for the CLIs (SIZE=32: a full one)
./package.sh                           # the release zips for macOS and Linux
```

## Windows x64

On Windows 10 (1803 or later) or Windows 11, use the stable MSVC Rust
toolchain, Visual Studio C++ Build Tools with the Windows SDK, and Python 3.11+.
Run these commands in PowerShell at the repository root.

```powershell
cargo test --locked
python package-windows.py
python tests/windows_package.py (Get-Item "dist/huddle-$(Get-Content VERSION)-windows-x64.zip")
```

The package includes the skill, herdr plugin, CLI, and a GUI-subsystem sign-in
launcher. The installer creates a shortcut to the launcher in the user's
Startup folder. The smoke test uses a temporary profile and local MCP port.
CI adds `--check-user-path` on its disposable runner to verify the actual
user Path across installation and removal. Local unit tests use a private
registry subtree.

## Release

1. Bump the version in `VERSION`, `Cargo.toml` and
   `skills/huddle/herdr-plugin.toml`, run the selftest, commit and push, and
   run CI on that commit.
2. `./package.sh` builds `aarch64-apple-darwin`, `x86_64-unknown-linux-musl`
   and `aarch64-unknown-linux-musl` (stable Rust, linked with rust-lld) and
   writes one zip per platform to `dist/huddle-<version>-<platform>.zip`: the
   `huddle/` folder with that platform's binary at `bin/<os>-<arch>/huddle`.
   The Windows zip comes from the CI run's `huddle-windows-x64` artifact; put
   it in `dist/` too.
3. Name the four zips in the skill and commit that:

   ```bash
   (cd dist && shasum -a 256 huddle-"$(cat ../VERSION)"-*.zip) > skills/huddle/bin/checksums.txt
   ```

4. Publish those four zips and that `checksums.txt` as the GitHub release
   `v<version>` of that commit. `huddle update` finds the latest release
   through its `checksums.txt`. The notes, in English and Chinese, are the
   changelog.

Until step 3 is pushed, a new install still gets the previous release's
program. Push it and publish right after each other: in between, the launcher
looks for a release that is not there yet.

//! `huddle update`: installs the latest release, however huddle was installed.
//! It does what a user would do with a release zip: download it, unpack it and
//! run its own `install --yes`, so a new version brings its own install steps.

use super::{plan_install, run_install, run_quick_cmd, version_newer, Env};
use crate::util;
use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const RELEASES: &str = "https://github.com/DevriesL/huddle/releases";

/// The latest release's zip for this platform.
struct Release {
    version: String,
    zip: String,
    sha256: String,
    /// The release's checksums.txt, for the installed launcher.
    checksums: Vec<u8>,
}

pub fn run_update(env: &Env, stdin: &mut dyn BufRead, stdout: &mut dyn Write, stderr: &mut dyn Write) -> i32 {
    let work = env::temp_dir().join(format!("huddle-update-{}", util::random_hex(8)));
    let result = create_private_dir(&work).and_then(|()| update(env, &work, stdin, stdout, stderr));
    let _ = fs::remove_dir_all(&work);
    match result {
        Ok(code) => code,
        Err(e) => {
            let _ = writeln!(
                stderr,
                "huddle update: {e}\nhuddle {} stays installed. You can also download the zip for your platform from {RELEASES}, unzip it and run its bin/huddle install.",
                env.version
            );
            1
        }
    }
}

fn update(
    env: &Env,
    work: &Path,
    stdin: &mut dyn BufRead,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> Result<i32, String> {
    let base = env::var("HUDDLE_DOWNLOAD_BASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("{RELEASES}/download"));
    let base = base.trim().trim_end_matches('/');

    let release = latest(env, base, work)?;
    if !version_newer(&release.version, &env.version) {
        let _ = writeln!(stdout, "huddle {} is up to date (latest release: {}).", env.version, release.version);
        // `npx skills update` replaces the skill, but does not restart the
        // service or refresh the other copies.
        if plan_install(env).steps.is_empty() {
            return Ok(0);
        }
        return Ok(run_install(env, true, false, stdin, stdout, stderr));
    }

    let url = format!("{base}/v{}/{}", release.version, release.zip);
    let _ = writeln!(stdout, "updating huddle {} to {}: downloading {url}", env.version, release.version);
    let _ = stdout.flush();
    let zip = work.join("huddle.zip");
    download(&url, &zip)?;
    let got = util::sha256_hex(&fs::read(&zip).map_err(|e| format!("read {}: {e}", zip.display()))?);
    if got != release.sha256 {
        return Err(format!(
            "{} does not match its checksum (expected {}, got {got}); it was not installed",
            release.zip, release.sha256
        ));
    }
    unpack(&zip, work)?;
    let skill = work.join("huddle");
    let program = env.platform_binary_in(&skill);
    if !program.is_file() {
        return Err(format!("{} has no program for {}", release.zip, env.platform_dir_name()));
    }
    fs::write(skill.join("bin").join("checksums.txt"), &release.checksums).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    for exe in [&program, &env.launcher_in(&skill)] {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(exe, fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    install(env, &program)
}

/// Runs the new release's installer.
fn install(env: &Env, program: &Path) -> Result<i32, String> {
    // Windows cannot replace the folder of a running program, and this one
    // usually runs from the installed copy. Its file goes first, and comes
    // back if the installer leaves none.
    #[cfg(windows)]
    let own = {
        let home = env.skill_home();
        let exe = env::current_exe().and_then(fs::canonicalize).map_err(|e| e.to_string())?;
        if fs::canonicalize(&home).is_ok_and(|home| exe.starts_with(home)) {
            let data = fs::read(&exe).map_err(|e| e.to_string())?;
            self_replace::self_delete_outside_path(&home).map_err(|e| e.to_string())?;
            Some((exe, data))
        } else {
            None
        }
    };
    #[cfg(not(windows))]
    let _ = env;

    let status = Command::new(program)
        .args(["install", "--yes"])
        .env_remove(crate::paths::ENV_SKILL_DIR)
        .status();

    #[cfg(windows)]
    if let Some((exe, data)) = own {
        if !exe.is_file() {
            fs::write(&exe, data).map_err(|e| format!("write {}: {e}", exe.display()))?;
        }
    }
    let status = status.map_err(|e| format!("run {}: {e}", program.display()))?;
    Ok(status.code().unwrap_or(1))
}

fn latest(env: &Env, base: &str, work: &Path) -> Result<Release, String> {
    let slug = match env.platform_dir_name().as_str() {
        "darwin-arm64" => "macos-arm64",
        "linux-amd64" => "linux-x64",
        "linux-arm64" => "linux-arm64",
        "windows-amd64" => "windows-x64",
        other => return Err(format!("there is no huddle release for {other}")),
    };
    let url = format!("{}/latest/download/checksums.txt", base.strip_suffix("/download").unwrap_or(base));
    let file = work.join("checksums.txt");
    download(&url, &file)?;
    let checksums = fs::read(&file).map_err(|e| e.to_string())?;
    let suffix = format!("-{slug}.zip");
    String::from_utf8_lossy(&checksums)
        .lines()
        .find_map(|line| {
            let (sha256, zip) = line.split_once(char::is_whitespace)?;
            let zip = zip.trim();
            let version = zip.strip_prefix("huddle-")?.strip_suffix(&suffix)?;
            let numeric = !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            numeric.then(|| Release {
                version: version.to_string(),
                zip: zip.to_string(),
                sha256: sha256.to_ascii_lowercase(),
                checksums: checksums.clone(),
            })
        })
        .ok_or_else(|| format!("{url} names no release for {slug}"))
}

fn download(url: &str, to: &Path) -> Result<(), String> {
    let to_arg = to.to_string_lossy();
    let (code, out) = match system_tool("curl") {
        Some(curl) => run_quick_cmd(
            Duration::from_secs(320),
            None,
            &curl,
            &["-fsSL", "--retry", "2", "--connect-timeout", "15", "--max-time", "300", "-o", &to_arg, url],
        ),
        None => {
            let wget = system_tool("wget").ok_or("neither curl nor wget is installed")?;
            run_quick_cmd(Duration::from_secs(320), None, &wget, &["-q", "-O", &to_arg, url])
        }
    };
    if code != 0 {
        return Err(format!("could not download {url}: {}", out.trim()));
    }
    Ok(())
}

fn unpack(zip: &Path, into: &Path) -> Result<(), String> {
    let (zip, into) = (zip.to_string_lossy(), into.to_string_lossy());
    let timeout = Duration::from_secs(60);
    // The tar of macOS and Windows reads zips; the one of Linux does not.
    let (code, out) = if cfg!(target_os = "linux") {
        if let Some(unzip) = system_tool("unzip") {
            run_quick_cmd(timeout, None, &unzip, &["-q", &zip, "-d", &into])
        } else {
            let python = system_tool("python3").ok_or("neither unzip nor python3 is installed")?;
            run_quick_cmd(timeout, None, &python, &["-I", "-m", "zipfile", "-e", &zip, &into])
        }
    } else {
        let tar = system_tool("tar").ok_or("tar is not installed")?;
        run_quick_cmd(timeout, None, &tar, &["-xf", &zip, "-C", &into])
    };
    if code != 0 {
        return Err(format!("could not unpack the download: {}", out.trim()));
    }
    Ok(())
}

/// The system's own tool first: a PATH may put another `tar` or `curl` ahead.
fn system_tool(name: &str) -> Option<PathBuf> {
    let (dir, file) = if cfg!(windows) {
        let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
        (PathBuf::from(root).join("System32"), format!("{name}.exe"))
    } else {
        (PathBuf::from("/usr/bin"), name.to_string())
    };
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .fold(Some(dir.join(&file)).filter(|p| p.is_file()), |found, d| {
            found.or_else(|| Some(d.join(&file)).filter(|p| p.is_file()))
        })
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir).map_err(|e: io::Error| format!("create {}: {e}", dir.display()))
}

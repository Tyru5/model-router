//! Login-shell `$PATH` and runtime environment resolver for GUI launches.
//!
//! Ported from `pingdotgg/t3code`'s `DesktopShellEnvironment.ts` and
//! `packages/shared/src/shell.ts` (MIT), with one strict `model-router`
//! security invariant enforced:
//! - The `0600` startup cache stores **non-secret** runtime variables ONLY
//!   (`PATH`, `HOMEBREW_*`, `XDG_*`, `LANG`, `LC_*`, `DISPLAY`,
//!   `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`,
//!   `SSL_CERT_*`, `NODE_EXTRA_CA_CERTS`).
//! - Provider API keys (referenced by `api_key_env` in harness/provider
//!   configs) are NEVER persisted to disk and NEVER returned over IPC; they
//!   are resolved solely into in-memory process environment variables, once,
//!   in `main` before any thread starts (`init_process_env`).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::{Duration, Instant},
};

/// Non-secret variables safe to persist in the `0600` startup cache, used
/// when the startup probe of the login shell fails or times out.
pub const CACHEABLE_ENV_KEYS: &[&str] = &[
    "PATH",
    "HOMEBREW_PREFIX",
    "HOMEBREW_CELLAR",
    "HOMEBREW_REPOSITORY",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "NODE_EXTRA_CA_CERTS",
];

/// Per-session variables: a cached value outlives its session.
const SESSION_ENV_KEYS: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "DBUS_SESSION_BUS_ADDRESS",
    "SSH_AUTH_SOCK",
    "XDG_RUNTIME_DIR",
];

/// Fast initial probe budget before falling back to a slower retry for heavy
/// shell profiles (`pyenv`, `nvm`, `mise`).
const FAST_PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const SLOW_PROBE_TIMEOUT: Duration = Duration::from_secs(20);
const CACHE_FILE_NAME: &str = "desktop-env-cache.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShellEnvStatus {
    pub state: String,
    pub shell: Option<String>,
    pub path_entries: Vec<String>,
    pub from_cache: bool,
    pub updated_at: Option<String>,
    pub note: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CachedEnv {
    shell: Option<String>,
    vars: BTreeMap<String, String>,
    updated_at: String,
}

/// Status of the environment applied by [`init_process_env`].
static STARTUP_STATUS: OnceLock<ShellEnvStatus> = OnceLock::new();

/// Resolves the login-shell environment once and applies it to this process,
/// so harnesses launched from a GUI find their tools and provider keys.
///
/// # Safety
///
/// Call from `main` before any other thread starts. It calls
/// `std::env::set_var`, which is undefined behaviour while another thread may
/// read the environment (glibc, GTK, WebKit, and engine threads all do).
pub unsafe fn init_process_env(extra_runtime_keys: &[String]) -> ShellEnvStatus {
    let resolver = ShellEnvResolver::new();
    let cached = resolver.read_cache();
    let (probed, note) = probe_any(&probe_keys(extra_runtime_keys), &[FAST_PROBE_TIMEOUT]);
    let now = chrono::Utc::now().to_rfc3339();
    let mut status = ShellEnvStatus {
        state: "fallback".into(),
        shell: candidate_shells().first().cloned(),
        path_entries: Vec::new(),
        from_cache: false,
        updated_at: Some(now.clone()),
        note,
    };
    // SAFETY: the caller guarantees no other thread exists yet.
    unsafe {
        if let Some((shell, vars)) = probed {
            apply_env_map(&vars);
            let _ = resolver.write_cache(&CachedEnv {
                shell: Some(shell.clone()),
                vars: filter_cacheable(&vars),
                updated_at: now,
            });
            status.state = "ready".into();
            status.shell = Some(shell);
            status.note = None;
        } else if let Some(mut cached) = cached {
            // A cached session's sockets and displays are stale: keep the
            // ones this process inherited.
            cached.vars.retain(|k, _| {
                !SESSION_ENV_KEYS.contains(&k.as_str()) || std::env::var_os(k).is_none()
            });
            apply_env_map(&cached.vars);
            status.state = "cached".into();
            status.shell = cached.shell;
            status.from_cache = true;
            status.updated_at = Some(cached.updated_at);
        }
        apply_platform_fallbacks();
    }
    status.path_entries = split_path(&std::env::var("PATH").unwrap_or_default());
    let _ = STARTUP_STATUS.set(status.clone());
    status
}

/// Reports the startup environment and re-probes the login shell on request.
/// A refresh updates the non-secret cache and the reported status only: the
/// process environment is never changed after startup.
pub struct ShellEnvResolver {
    cache_path: PathBuf,
    status: Mutex<ShellEnvStatus>,
}

impl ShellEnvResolver {
    pub fn new() -> Arc<Self> {
        let cache_path = model_router::config::config_dir().join(CACHE_FILE_NAME);
        let status = STARTUP_STATUS
            .get()
            .cloned()
            .unwrap_or_else(|| ShellEnvStatus {
                state: "inherited".into(),
                shell: std::env::var("SHELL").ok(),
                path_entries: split_path(&std::env::var("PATH").unwrap_or_default()),
                from_cache: false,
                updated_at: None,
                note: None,
            });
        Arc::new(Self {
            cache_path,
            status: Mutex::new(status),
        })
    }

    /// Probes the login shell again and saves its non-secret variables for the
    /// next launch. Provider keys are not probed: they could not be applied.
    pub fn refresh_blocking(&self) -> Result<ShellEnvStatus> {
        let (probed, note) = probe_any(&probe_keys(&[]), &[FAST_PROBE_TIMEOUT, SLOW_PROBE_TIMEOUT]);
        let now = chrono::Utc::now().to_rfc3339();
        let mut st = self.status.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((shell, vars)) = probed {
            let cacheable = filter_cacheable(&vars);
            // Best effort, as at startup: the probe itself worked.
            let _ = self.write_cache(&CachedEnv {
                shell: Some(shell.clone()),
                vars: cacheable.clone(),
                updated_at: now.clone(),
            });
            // Platform fallbacks add entries the shell may not list: only
            // entries this process lacks are new.
            let new_path = cacheable
                .get("PATH")
                .is_some_and(|p| split_path(p).iter().any(|e| !st.path_entries.contains(e)));
            st.shell = Some(shell);
            st.updated_at = Some(now);
            // Provider keys and other variables are only read at startup.
            st.note = Some(if matches!(st.state.as_str(), "cached" | "fallback") {
                "Model Router started without your login shell's environment, so \
                 provider keys from it weren't loaded. Restart to try again."
                    .into()
            } else if new_path {
                "PATH has new entries. Restart Model Router to use them.".into()
            } else {
                "PATH is unchanged. Provider keys and other variables are read when \
                 Model Router starts; restart to pick up changes."
                    .into()
            });
        } else {
            st.note = note.clone();
            anyhow::bail!(
                "{}",
                note.unwrap_or_else(|| "Couldn't read your login shell".into())
            );
        }
        Ok(st.clone())
    }

    /// Returns redacted shell env status (PATH entries & shell only; zero secret values).
    pub fn status(&self) -> ShellEnvStatus {
        self.status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn read_cache(&self) -> Option<CachedEnv> {
        let raw = fs::read_to_string(&self.cache_path).ok()?;
        let mut parsed: CachedEnv = serde_json::from_str(&raw).ok()?;
        parsed.vars = filter_cacheable(&parsed.vars);
        sanitize_probed_vars(&mut parsed.vars);
        Some(parsed)
    }

    fn write_cache(&self, cached: &CachedEnv) -> Result<()> {
        if let Some(parent) = self.cache_path.parent() {
            fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(cached)?;
        model_router::storage::atomic_write(&self.cache_path, &body)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.cache_path, fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }
}

/// Filters a variable map down to strictly non-secret `CACHEABLE_ENV_KEYS`.
pub fn filter_cacheable(vars: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    vars.iter()
        .filter(|(k, _)| CACHEABLE_ENV_KEYS.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// Strips stale Linux AppImage mount paths (`/tmp/.mount_*`) from `PATH`.
pub fn strip_appimage_mount_paths(path_value: &str) -> String {
    path_value
        .split(':')
        .filter(|entry| {
            let trimmed = entry.trim();
            !trimmed.is_empty() && !trimmed.starts_with("/tmp/.mount_")
        })
        .collect::<Vec<_>>()
        .join(":")
}

fn sanitize_probed_vars(vars: &mut BTreeMap<String, String>) {
    if let Some(path) = vars.get_mut("PATH") {
        *path = strip_appimage_mount_paths(path);
    }
}

fn split_path(path: &str) -> Vec<String> {
    path.split(':')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn candidate_shells() -> Vec<String> {
    let mut list = Vec::new();
    if let Ok(shell) = std::env::var("SHELL")
        && !shell.trim().is_empty()
        && Path::new(&shell).exists()
    {
        list.push(shell);
    }
    #[cfg(target_os = "macos")]
    let defaults = ["/bin/zsh", "/bin/bash"];
    #[cfg(not(target_os = "macos"))]
    let defaults = ["/bin/bash", "/bin/zsh", "/bin/sh"];
    for d in defaults {
        if Path::new(d).exists() && !list.iter().any(|s| s == d) {
            list.push(d.to_owned());
        }
    }
    list
}

/// Builds a shell probe snippet using unique sentinel markers per variable so
/// noisy profile output (MOTD, Starship, warnings) cannot corrupt parsing.
pub fn build_probe_script(keys: &[String]) -> String {
    let mut script = String::new();
    for key in keys {
        if !is_valid_env_name(key) {
            continue;
        }
        script.push_str(&format!(
            "printf '__MR_ENV_{key}_START__%s__MR_ENV_{key}_END__\\n' \"${{{key}:-}}\"; "
        ));
    }
    script
}

/// Parses sentinel-delimited output produced by [`build_probe_script`].
pub fn parse_probe_output(stdout: &str, keys: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for key in keys {
        let start_marker = format!("__MR_ENV_{key}_START__");
        let end_marker = format!("__MR_ENV_{key}_END__");
        if let Some(start) = stdout.rfind(&start_marker) {
            let value_start = start + start_marker.len();
            if let Some(rel_end) = stdout[value_start..].find(&end_marker) {
                let value = &stdout[value_start..value_start + rel_end];
                if !value.is_empty() {
                    out.insert(key.clone(), value.to_owned());
                }
            }
        }
    }
    out
}

/// The shell that answered and the variables it reported.
type Probed = (String, BTreeMap<String, String>);

fn probe_keys(extra: &[String]) -> Vec<String> {
    let mut keys: Vec<String> = CACHEABLE_ENV_KEYS.iter().map(|k| (*k).to_owned()).collect();
    for key in extra {
        if is_valid_env_name(key) && !keys.contains(key) {
            keys.push(key.clone());
        }
    }
    keys
}

/// The first candidate shell that answers, giving each one every timeout in
/// turn; else the last error. A shell that only times out is slow, not
/// broken: the next candidate (often `/bin/bash`) would answer with the wrong
/// environment, so the probe stops there and the caller falls back.
fn probe_any(keys: &[String], timeouts: &[Duration]) -> (Option<Probed>, Option<String>) {
    let mut last_err = None;
    for shell in candidate_shells() {
        let mut timed_out = false;
        for &timeout in timeouts {
            match probe_shell(&shell, keys, timeout) {
                Ok(mut vars) => {
                    sanitize_probed_vars(&mut vars);
                    return (Some((shell, vars)), None);
                }
                Err(err) => {
                    timed_out = err.downcast_ref::<ProbeTimeout>().is_some();
                    last_err = Some(format!("{shell}: {err:#}"));
                    if !timed_out {
                        break;
                    }
                }
            }
        }
        if timed_out {
            break;
        }
    }
    (None, last_err)
}

#[derive(Debug)]
struct ProbeTimeout(Duration);

impl std::fmt::Display for ProbeTimeout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "login shell probe timed out after {}s", self.0.as_secs())
    }
}

impl std::error::Error for ProbeTimeout {}

/// Login profiles may print plenty; only this much output is kept.
const MAX_PROBE_OUTPUT: usize = 1024 * 1024;

fn probe_shell(
    shell: &str,
    keys: &[String],
    timeout: Duration,
) -> Result<BTreeMap<String, String>> {
    use std::{io::Read, os::fd::AsRawFd, os::unix::process::CommandExt};
    let script = build_probe_script(keys);
    let mut cmd = Command::new(shell);
    cmd.args(["-ilc", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // Its own session, not just its own group: an interactive shell in a
    // background group of the app's terminal stops on SIGTTOU/SIGTTIN.
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd
        .spawn()
        .with_context(|| format!("Spawn login shell {shell}"))?;
    let mut stdout = child.stdout.take().context("login shell stdout")?;
    let deadline = Instant::now() + timeout;
    let kill = |child: &mut std::process::Child| {
        // The shell leads its own group; end its profile's children too.
        // SAFETY: plain syscall on the group this probe created.
        unsafe {
            libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
        }
        let _ = child.wait();
    };
    let timed_out = |child: &mut std::process::Child| {
        kill(child);
        anyhow::Error::new(ProbeTimeout(timeout))
    };

    // Read on this thread, never past the deadline: `init_process_env` needs
    // no other thread alive, and a process the profile started in the
    // background may hold stdout open after the shell exits. The last key's
    // END marker ends the script's output.
    let last_marker = keys.last().map(|k| format!("__MR_ENV_{k}_END__"));
    let finished = |output: &[u8]| {
        last_marker
            .as_ref()
            .is_none_or(|m| output.windows(m.len()).any(|w| w == m.as_bytes()))
    };
    let mut output = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        if finished(&output) {
            break;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return Err(timed_out(&mut child));
        };
        let mut fd = libc::pollfd {
            fd: stdout.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let wait_ms = left.as_millis().clamp(1, 100) as libc::c_int;
        // SAFETY: one valid pollfd for an open descriptor.
        if unsafe { libc::poll(&mut fd, 1, wait_ms) } <= 0 {
            continue;
        }
        // Readable or hung up: this read returns without blocking.
        match stdout.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                output.extend_from_slice(&buf[..n]);
                // Keep the tail: the markers come after the profile's noise.
                if output.len() > MAX_PROBE_OUTPUT {
                    output.drain(..output.len() - MAX_PROBE_OUTPUT);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => {
                kill(&mut child);
                return Err(e).context("read login shell output");
            }
        }
    }
    drop(stdout);

    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            return Err(timed_out(&mut child));
        }
        thread::sleep(Duration::from_millis(10));
    };
    // Without the last marker the values may be cut short: don't cache them.
    if !finished(&output) {
        anyhow::bail!("login shell exited with {status} before printing its environment");
    }
    let parsed = parse_probe_output(&String::from_utf8_lossy(&output), keys);
    if parsed.is_empty() {
        anyhow::bail!("no environment markers captured");
    }
    Ok(parsed)
}

/// # Safety
///
/// No other thread may exist; see [`init_process_env`].
unsafe fn apply_env_map(vars: &BTreeMap<String, String>) {
    for (key, value) in vars {
        if !is_valid_env_name(key) || value.is_empty() {
            continue;
        }
        unsafe {
            std::env::set_var(key, value);
        }
    }
}

/// # Safety
///
/// No other thread may exist; see [`init_process_env`].
unsafe fn apply_platform_fallbacks() {
    let mut path_parts: Vec<String> = split_path(&strip_appimage_mount_paths(
        &std::env::var("PATH").unwrap_or_default(),
    ));

    #[cfg(target_os = "macos")]
    {
        if let Ok(out) = Command::new("/bin/launchctl")
            .args(["getenv", "PATH"])
            .output()
            && out.status.success()
        {
            for entry in split_path(String::from_utf8_lossy(&out.stdout).trim()) {
                if !path_parts.contains(&entry) {
                    path_parts.push(entry);
                }
            }
        }
        // Fix launchd MacRoman encoding for pbcopy/tools.
        if std::env::var("LC_CTYPE").unwrap_or_default().is_empty() {
            unsafe {
                std::env::set_var("LC_CTYPE", "en_US.UTF-8");
            }
        }
        for extra in ["/opt/homebrew/bin", "/usr/local/bin"] {
            if Path::new(extra).is_dir() && !path_parts.iter().any(|p| p == extra) {
                path_parts.push(extra.to_owned());
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Probe standard D-Bus session socket when launched outside desktop env.
        if std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .unwrap_or_default()
            .is_empty()
        {
            let candidate = std::env::var("XDG_RUNTIME_DIR")
                .map(|d| PathBuf::from(d).join("bus"))
                .ok()
                .filter(|p| p.exists())
                .or_else(|| {
                    let uid = unsafe { libc::geteuid() };
                    let p = PathBuf::from(format!("/run/user/{uid}/bus"));
                    p.exists().then_some(p)
                });
            if let Some(bus) = candidate {
                unsafe {
                    std::env::set_var(
                        "DBUS_SESSION_BUS_ADDRESS",
                        format!("unix:path={}", bus.display()),
                    );
                }
            }
        }
    }

    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
        for rel in [".local/bin", ".cargo/bin"] {
            let dir = home.join(rel);
            let s = dir.display().to_string();
            if dir.is_dir() && !path_parts.contains(&s) {
                path_parts.push(s);
            }
        }
    }

    if !path_parts.is_empty() {
        unsafe {
            std::env::set_var("PATH", path_parts.join(":"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinel_probe_ignores_noisy_profile_output() {
        let keys = vec!["PATH".into(), "ANTHROPIC_API_KEY".into(), "MISSING".into()];
        let noisy = "Welcome to zsh!\n__MR_ENV_PATH_START__/opt/homebrew/bin:/usr/bin__MR_ENV_PATH_END__\n\
                     warning: something\n__MR_ENV_ANTHROPIC_API_KEY_START__sk-ant-test__MR_ENV_ANTHROPIC_API_KEY_END__\n\
                     __MR_ENV_MISSING_START____MR_ENV_MISSING_END__\n";
        let parsed = parse_probe_output(noisy, &keys);
        assert_eq!(
            parsed.get("PATH").map(String::as_str),
            Some("/opt/homebrew/bin:/usr/bin")
        );
        assert_eq!(
            parsed.get("ANTHROPIC_API_KEY").map(String::as_str),
            Some("sk-ant-test")
        );
        assert!(!parsed.contains_key("MISSING"));

        // Strictly excludes API keys from disk cache allowlist.
        let cached = filter_cacheable(&parsed);
        assert!(cached.contains_key("PATH"));
        assert!(!cached.contains_key("ANTHROPIC_API_KEY"));
    }

    #[test]
    fn strips_appimage_mount_paths() {
        let raw = "/tmp/.mount_ModelR123/usr/bin:/usr/local/bin:/tmp/.mount_Other/bin:/usr/bin";
        assert_eq!(strip_appimage_mount_paths(raw), "/usr/local/bin:/usr/bin");
    }
}

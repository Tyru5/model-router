//! Optional OS-level filesystem sandbox around a stage's harness, independent
//! of the harness's own sandbox or permission modes (which still apply).
//!
//! `read-only` leaves the whole filesystem readable but writable only in the
//! attempt directory, the run's handoff directory, a private `/tmp`, the
//! harness's own state directories, and the stage's `sandbox_writable` paths.
//! `workspace-write` also makes the workspace and its Git directory writable.
//! Linux uses bubblewrap; macOS uses `sandbox-exec` with a generated profile.
//! When no backend works the stage fails, unless `sandbox_fallback = "warn"`.
use crate::config::{Sandbox, SandboxFallback, Stage, Workflow};
use anyhow::{Result, bail, ensure};
use serde::Serialize;
use std::{
    fs,
    path::{Component, Path, PathBuf},
    sync::OnceLock,
};

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Backend {
    Bubblewrap,
    SandboxExec,
}
impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bubblewrap => "bwrap",
            Self::SandboxExec => "sandbox-exec",
        }
    }
}

/// A usable backend and its executable, or why there is none.
pub type Detected = std::result::Result<(Backend, PathBuf), String>;

/// The effective sandbox of one attempt; recorded in its `command.json`.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Plan {
    pub mode: Sandbox,
    /// `None`: no backend works and the stage allowed running unsandboxed.
    pub backend: Option<Backend>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program: Option<PathBuf>,
    /// Writable paths that must exist.
    pub writable: Vec<PathBuf>,
    /// Writable when they exist: harness state and temporary directories.
    pub writable_if_present: Vec<PathBuf>,
    /// A private, empty `/tmp` (bubblewrap only).
    pub private_tmp: bool,
    /// The other paths the real `/tmp` is mounted at, emptied with it.
    #[serde(skip)]
    tmp_aliases: Vec<PathBuf>,
    pub network: bool,
    /// The stage kept the session bus (`sandbox_session_bus`).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub session_bus: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Read-only paths (a read-only stage's workspace and Git directories)
    /// that lie inside a writable directory, such as a workspace under
    /// `$TMPDIR`; they are made read-only again, with the attempt's own
    /// writable paths inside them re-allowed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub protected: Vec<PathBuf>,
    /// Read-only paths re-exposed under the private `/tmp`.
    #[serde(skip)]
    readable: Vec<PathBuf>,
    /// The attempt and handoff directories: writable inside, but never
    /// removed or replaced, since later stages are granted them again.
    /// Bubblewrap's bind mounts already pin them.
    #[serde(skip)]
    pinned: Vec<PathBuf>,
    /// Terminal-host socket directories, hidden last: a stage that reached
    /// another run's host could type into a harness outside its sandbox.
    /// On WSL, the interop socket directory as well, and the systemd user
    /// manager's directory unless the stage keeps the session bus. Each
    /// with the other paths its filesystem is mounted at.
    #[serde(skip)]
    hidden: Vec<PathBuf>,
    /// D-Bus session bus sockets, each covered with `/dev/null`: the runtime
    /// directory around them holds what a stage may use (Wayland, audio).
    /// Whoever reaches the bus can have a service outside the sandbox run a
    /// command (`systemd-run --user`). The systemd user manager's own
    /// directory is in `hidden`. Bubblewrap only.
    #[serde(skip)]
    masked: Vec<PathBuf>,
    /// Git config and hooks (and a linked worktree's `.git` file and
    /// `commondir`): read-only for every sandboxed stage. The router runs Git
    /// in the workspace outside the sandbox, and Git runs commands its
    /// config names (fsmonitor, filters, diff drivers) and hooks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub git_locked: Vec<PathBuf>,
    /// The workspace's `.git` directory under `workspace-write`: writable,
    /// but never renamed or replaced, so a stage cannot swap in a Git
    /// directory of its own (bubblewrap binds it onto itself; Seatbelt
    /// denies writes to the directory entry).
    #[serde(skip)]
    git_pinned: Vec<PathBuf>,
    /// A delegating turn's own socket, token file, and bridge program:
    /// reachable although every orchestration directory is hidden.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orch: Option<OrchAccess>,
}

/// What a delegating turn may reach of its broker.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OrchAccess {
    pub sock: PathBuf,
    pub token_file: PathBuf,
    pub program: PathBuf,
}

/// Paths of one attempt.
pub struct Paths<'a> {
    pub workspace: &'a Path,
    pub attempt_dir: &'a Path,
    pub handoff_dir: &'a Path,
    /// The harness executable as invoked; under a private `/tmp` it is re-exposed.
    pub program: &'a str,
}

/// The working backend on this machine; probed once per process.
pub fn detect() -> Detected {
    static DETECTED: OnceLock<Detected> = OnceLock::new();
    DETECTED.get_or_init(probe).clone()
}

#[cfg(target_os = "linux")]
fn probe() -> Detected {
    let Some(path) = crate::adapters::executable("bwrap") else {
        return Err("bubblewrap (bwrap) is not installed".into());
    };
    let output = std::process::Command::new(&path)
        .args([
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--die-with-parent",
            "--",
            "true",
        ])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{} could not run: {e}", path.display()))?;
    if output.status.success() {
        Ok((Backend::Bubblewrap, path))
    } else {
        Err(format!(
            "{} does not work here (unprivileged user namespaces may be disabled): {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(target_os = "macos")]
fn probe() -> Detected {
    let path = PathBuf::from("/usr/bin/sandbox-exec");
    let output = std::process::Command::new(&path)
        .args(["-p", "(version 1)(allow default)", "/usr/bin/true"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{} could not run: {e}", path.display()))?;
    if output.status.success() {
        Ok((Backend::SandboxExec, path))
    } else {
        Err(format!(
            "{} does not work here: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn probe() -> Detected {
    Err("no sandbox backend exists for this operating system".into())
}

/// One line for `doctor`.
pub fn doctor_line() -> String {
    match detect() {
        Ok((backend, path)) => {
            let version = (backend != Backend::SandboxExec)
                .then(|| {
                    std::process::Command::new(&path)
                        .arg("--version")
                        .stdin(std::process::Stdio::null())
                        .output()
                        .ok()
                        .filter(|o| o.status.success())
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
                        .filter(|v| !v.is_empty())
                })
                .flatten();
            format!(
                "Sandbox: {} available at {}{}",
                backend.label(),
                path.display(),
                version.map(|v| format!(" ({v})")).unwrap_or_default()
            )
        }
        Err(reason) => format!(
            "Sandbox: unavailable ({reason}); stages with sandbox enabled will refuse to start"
        ),
    }
}

/// The attempt's sandbox, or `None` when it is off. Fails when the mode
/// needs a backend that does not work, unless the stage falls back.
pub fn plan(workflow: &Workflow, stage: &Stage, paths: &Paths<'_>) -> Result<Option<Plan>> {
    // Probing spawns bwrap, so stages without a sandbox skip it.
    if stage.effective_sandbox(workflow) == Sandbox::Off {
        return Ok(None);
    }
    plan_with(workflow, stage, paths, detect(), home().as_deref())
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// Where WSL keeps its interop sockets. Whoever connects to one can start
/// a Windows program, which runs as the Windows user outside every mount
/// the sandbox set up. A directory only on WSL.
const WSL_INTEROP_DIR: &str = "/run/WSL";

pub fn plan_with(
    workflow: &Workflow,
    stage: &Stage,
    paths: &Paths<'_>,
    detected: Detected,
    home: Option<&Path>,
) -> Result<Option<Plan>> {
    // Only bubblewrap hides paths with mounts.
    let mounts = match &detected {
        Ok((Backend::Bubblewrap, _)) => fs::read("/proc/self/mountinfo").unwrap_or_default(),
        _ => vec![],
    };
    // SAFETY: getuid cannot fail.
    let uid = unsafe { libc::getuid() };
    let mut runtime = vec![PathBuf::from(format!("/run/user/{uid}"))];
    runtime.extend(
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute()),
    );
    let bus_address = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
    plan_at(
        workflow,
        stage,
        paths,
        detected,
        home,
        &Host {
            interop: Path::new(WSL_INTEROP_DIR),
            mounts: &mounts,
            runtime: &runtime,
            bus_address: bus_address.as_encoded_bytes(),
            tmp: Path::new("/tmp"),
        },
    )
}

/// What a plan reads from the machine it runs on.
struct Host<'a> {
    /// `WSL_INTEROP_DIR`: hidden when it is a directory.
    interop: &'a Path,
    /// `/proc/self/mountinfo`.
    mounts: &'a [u8],
    /// Runtime directories (`/run/user/<uid>`, `$XDG_RUNTIME_DIR`), where the
    /// session bus socket (`bus`) and the systemd user manager's directory
    /// (`systemd`) are.
    runtime: &'a [PathBuf],
    /// `$DBUS_SESSION_BUS_ADDRESS`.
    bus_address: &'a [u8],
    /// The directory the private `/tmp` empties.
    tmp: &'a Path,
}

fn plan_at(
    workflow: &Workflow,
    stage: &Stage,
    paths: &Paths<'_>,
    detected: Detected,
    home: Option<&Path>,
    host: &Host<'_>,
) -> Result<Option<Plan>> {
    let (interop, mounts) = (host.interop, host.mounts);
    let mode = stage.effective_sandbox(workflow);
    if mode == Sandbox::Off {
        return Ok(None);
    }
    let (backend, program, warning) = match detected {
        Ok((backend, program)) => (Some(backend), Some(program), None),
        Err(reason) if stage.sandbox_fallback == SandboxFallback::Warn => (
            None,
            None,
            Some(format!(
                "model-router: {} sandbox unavailable ({reason}); running stage {} unsandboxed because sandbox_fallback = \"warn\"",
                mode.label(),
                stage.id
            )),
        ),
        Err(reason) => bail!(
            "Stage {} needs a {} sandbox, but {reason}. Install bubblewrap (Linux), set the stage's sandbox to \"off\", or set sandbox_fallback = \"warn\" to run it unsandboxed.",
            stage.id,
            mode.label()
        ),
    };
    let private_tmp = backend == Some(Backend::Bubblewrap);
    // A second mount of the filesystem holding /tmp shows the real /tmp
    // again (WSLg mounts the distribution's root at /mnt/wslg/distro), with
    // every socket in it: another session bus, X11.
    let mut tmp_aliases: Vec<PathBuf> = mount_aliases(mounts, host.tmp)
        .into_iter()
        .filter(|alias| private_tmp && crate::storage::same_entry(alias, host.tmp))
        .collect();
    tidy(&mut tmp_aliases);
    let in_private_tmp =
        |p: &Path| p.starts_with(host.tmp) || tmp_aliases.iter().any(|alias| p.starts_with(alias));
    // A link here, left by an earlier stage, would grant wherever it leads.
    // Nothing is granted when no backend sandboxes the stage.
    for dir in [paths.attempt_dir, paths.handoff_dir]
        .into_iter()
        .filter(|_| backend.is_some())
    {
        ensure!(
            !fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()),
            "Stage {} cannot be sandboxed: {} is a symbolic link, so an earlier stage may have replaced it",
            stage.id,
            dir.display()
        );
    }
    let pinned = vec![canonical(paths.attempt_dir), canonical(paths.handoff_dir)];
    let mut writable = pinned.clone();
    let mut readable = vec![canonical(paths.workspace)];
    let git = git_dirs(paths.workspace);
    if mode == Sandbox::WorkspaceWrite {
        writable.push(canonical(paths.workspace));
        writable.extend(git);
    } else {
        readable.extend(git);
    }
    for extra in &stage.sandbox_writable {
        let path = expand(extra, home)?;
        ensure!(
            path.exists(),
            "Stage {} sandbox_writable path {} does not exist",
            stage.id,
            path.display()
        );
        writable.push(canonical(&path));
    }
    let mut optional: Vec<PathBuf> = vec![];
    if let Some(home) = home {
        optional.extend(
            harness_dirs(&stage.harness)
                .into_iter()
                .map(|d| home.join(d)),
        );
    }
    if let Some(tmp) = std::env::var_os("TMPDIR").filter(|t| !t.is_empty()) {
        let tmp = canonical(Path::new(&tmp));
        // The private /tmp already covers a TMPDIR under it.
        if !(private_tmp && tmp.starts_with("/tmp")) {
            optional.push(tmp);
        }
    }
    if backend == Some(Backend::SandboxExec) {
        optional.extend(["/private/tmp", "/private/var/folders"].map(PathBuf::from));
    }
    let mut optional: Vec<PathBuf> = optional
        .iter()
        .filter(|p| p.is_absolute())
        .map(|p| canonical(p))
        .collect();
    if let Some(path) = crate::adapters::executable(paths.program)
        && let Some(parent) = canonical(&path).parent()
    {
        readable.push(parent.to_path_buf());
    }
    tidy(&mut writable);
    tidy(&mut optional);
    optional.retain(|p| !writable.contains(p) && p != Path::new("/tmp"));
    let all: Vec<PathBuf> = writable.iter().chain(&optional).cloned().collect();
    // A read-only workspace inside a writable directory must not inherit it.
    let mut protected: Vec<PathBuf> = if mode == Sandbox::ReadOnly {
        readable
            .iter()
            .filter(|p| all.iter().any(|w| p.starts_with(w) && *p != w))
            .cloned()
            .collect()
    } else {
        // The router's own state (run.json, other runs, worktrees) is not the
        // harness's to edit: a rewritten run record would steer later replays.
        // The attempt and handoff directories inside it stay writable.
        // A link there could be replaced from inside the writable workspace,
        // whatever protects its target, so it is refused.
        let link = paths.workspace.join(".model-router");
        ensure!(
            backend.is_none()
                || !fs::symlink_metadata(&link).is_ok_and(|m| m.file_type().is_symlink()),
            "Stage {} cannot use the workspace-write sandbox while {} is a symbolic link: the stage could replace it. Make it a directory, or use a worktree run; while Git does not ignore the link, fan-out candidates and forks check it out too, so add `/.model-router` to .git/info/exclude (and untrack it if it is committed)",
            stage.id,
            link.display()
        );
        let metadata = canonical(&link);
        if metadata.is_dir() {
            vec![metadata]
        } else {
            vec![]
        }
    };
    // model-router's own config directory (trust, run and schedule
    // approvals) is never the stage's to write: created now so it can be
    // bound read-only, and refused as a grant.
    if backend.is_some() {
        let config = crate::config::config_dir();
        let _ = fs::create_dir_all(&config);
        let config = canonical(&config);
        ensure!(
            !all.iter().any(|w| w.starts_with(&config)),
            "Stage {} cannot be sandboxed: a writable path lies inside model-router's config directory {}",
            stage.id,
            config.display()
        );
        if config.is_dir() && all.iter().any(|w| config.starts_with(w) && *w != config) {
            protected.push(config);
        }
    }
    tidy(&mut protected);
    // Only paths hidden by the private /tmp need re-exposing.
    readable.retain(|p| private_tmp && in_private_tmp(p) && !all.iter().any(|w| p.starts_with(w)));
    tidy(&mut readable);
    // Create this mr's socket directory now, so a host started after the
    // stage cannot appear in it. Those under a private /tmp are hidden too:
    // `sandbox_writable` or a harness's directory can re-expose the real one.
    // Only real private directories hold sockets: a link planted at one of
    // these names (even by an earlier stage) must not hide where it leads.
    let _ = crate::process::host::socket_dir();
    let _ = crate::delegation::broker::orch_socket_dir();
    // Delegation sockets and token files too: only a delegating turn's own
    // are re-exposed (`Plan::allow_orch`).
    let mut hidden: Vec<PathBuf> = crate::process::host::socket_dirs()
        .into_iter()
        .chain(crate::delegation::broker::orch_socket_dirs())
        .collect::<Vec<_>>()
        .iter()
        .filter(|_| backend.is_some())
        .filter(|dir| crate::process::host::is_private_dir(dir))
        .filter_map(|dir| Some(canonical(dir.parent()?).join(dir.file_name()?)))
        .collect();
    // On WSL, the interop sockets too: with none to connect to, the stage
    // itself starts no Windows program, whatever `WSL_INTEROP` in its
    // environment names.
    if backend.is_some() && fs::symlink_metadata(interop).is_ok_and(|meta| meta.is_dir()) {
        hidden.push(interop.to_path_buf());
    }
    // A service outside the sandbox runs commands for whoever asks it: the
    // systemd user manager, on the session bus (`systemd-run --user`) and on
    // its own socket in `systemd/private` (`systemctl --user`). The bus also
    // starts any service it can activate. A stage keeps both only when it
    // asks to (a harness with its login in the desktop keyring needs the
    // bus). Mounts hide them, so bubblewrap only.
    let session_bus = stage.sandbox_session_bus && backend == Some(Backend::Bubblewrap);
    let mut masked: Vec<PathBuf> = vec![];
    if backend == Some(Backend::Bubblewrap) && !stage.sandbox_session_bus {
        use std::os::unix::fs::FileTypeExt;
        let runtime: Vec<PathBuf> = host.runtime.iter().map(|dir| canonical(dir)).collect();
        hidden.extend(
            runtime
                .iter()
                .map(|dir| dir.join("systemd"))
                .filter(|dir| fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir())),
        );
        // Wherever the name leads: covering a socket takes nothing else away.
        masked = runtime
            .iter()
            .map(|dir| dir.join("bus"))
            .chain(bus_sockets(host.bus_address))
            .map(|path| canonical(&path))
            .filter(|path| fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket()))
            .collect();
        let aliases: Vec<PathBuf> = masked
            .iter()
            .flat_map(|socket| {
                mount_aliases(mounts, socket)
                    .into_iter()
                    .filter(move |alias| crate::storage::same_entry(alias, socket))
            })
            .collect();
        masked.extend(aliases);
        tidy(&mut masked);
    }
    // A filesystem mounted twice gives a hidden directory a second path:
    // WSLg mounts the runtime directory at /mnt/wslg/run/user/<uid> too.
    // The mount table says where; only a path that is the same directory
    // is hidden, so a stale or shadowed entry hides nothing else.
    let aliases: Vec<PathBuf> = hidden
        .iter()
        .flat_map(|dir| {
            mount_aliases(mounts, dir)
                .into_iter()
                .filter(move |alias| crate::storage::same_entry(alias, dir))
        })
        .collect();
    hidden.extend(aliases);
    tidy(&mut hidden);
    let (mut git_pinned, mut git_locked) = if backend.is_some() {
        git_locks(stage, mode, paths.workspace)?
    } else {
        (vec![], vec![])
    };
    tidy(&mut git_pinned);
    tidy(&mut git_locked);
    let plan = Plan {
        mode,
        backend,
        program,
        writable,
        writable_if_present: optional,
        private_tmp,
        tmp_aliases,
        network: stage.sandbox_network,
        session_bus,
        warning,
        protected,
        readable,
        pinned,
        hidden,
        masked,
        git_locked,
        git_pinned,
        orch: None,
    };
    if plan.backend.is_some() {
        refuse_writable_git_config(&plan, stage, paths.workspace, home)?;
    }
    Ok(Some(plan))
}

/// The Git files a sandboxed stage must not change, and (under
/// `workspace-write`) the `.git` directory to pin: config, `config.worktree`
/// and hooks of the workspace's Git directories, and a linked worktree's
/// `.git` file, `commondir`, and `gitdir`. A missing hooks directory is
/// created so it can be locked; so is a missing `config.worktree` when the
/// repository enables per-worktree config.
fn git_locks(
    stage: &Stage,
    mode: Sandbox,
    workspace: &Path,
) -> Result<(Vec<PathBuf>, Vec<PathBuf>)> {
    let dot_git = workspace.join(".git");
    let Ok(meta) = fs::symlink_metadata(&dot_git) else {
        // Not a repository root; a repository above the workspace is
        // outside every writable path.
        return Ok((vec![], vec![]));
    };
    ensure!(
        !(meta.file_type().is_symlink() && mode == Sandbox::WorkspaceWrite),
        "Stage {} cannot use the workspace-write sandbox while {} is a symbolic link: the stage could point it at a Git directory of its own",
        stage.id,
        dot_git.display()
    );
    let (mut pinned, mut locked, dirs) = if meta.is_dir() {
        let gitdir = canonical(&dot_git);
        let pinned = if mode == Sandbox::WorkspaceWrite {
            vec![gitdir.clone()]
        } else {
            vec![]
        };
        (pinned, vec![], vec![gitdir])
    } else if meta.is_file() {
        let dirs = git_dirs(workspace);
        let mut locked = vec![canonical(&dot_git)];
        if let Some(gitdir) = dirs.first() {
            locked.extend(
                ["commondir", "gitdir"]
                    .iter()
                    .map(|name| gitdir.join(name))
                    .filter(|path| path.exists()),
            );
        }
        (vec![], locked, dirs)
    } else {
        (vec![], vec![], vec![])
    };
    for dir in &dirs {
        let config = dir.join("config");
        let hooks = dir.join("hooks");
        if !hooks.exists() && dir.join("HEAD").is_file() {
            fs::create_dir(&hooks).or_else(|e| {
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    Ok(())
                } else {
                    Err(e)
                }
            })?;
        }
        let worktree_config = dir.join("config.worktree");
        let enables_worktree_config = read_regular_file(&config, 64 * 1024)
            .is_some_and(|text| text.to_ascii_lowercase().contains("worktreeconfig"));
        if enables_worktree_config && !worktree_config.exists() {
            storage_create_empty(&worktree_config)?;
        }
        // Locks protect a link's target, not the link: a stage that can
        // write the Git directory could replace the link with its own file.
        if mode == Sandbox::WorkspaceWrite {
            for entry in [&config, &worktree_config, &hooks] {
                ensure!(
                    !fs::symlink_metadata(entry).is_ok_and(|m| m.file_type().is_symlink()),
                    "Stage {} cannot use the workspace-write sandbox while {} is a symbolic link: the stage could replace it with Git config or hooks of its own. Make it a regular file or directory",
                    stage.id,
                    entry.display()
                );
            }
        }
        locked.extend(
            [config, worktree_config, hooks]
                .into_iter()
                .filter(|path| path.exists())
                .map(|path| canonical(&path)),
        );
    }
    // A linked worktree's own Git directory holds its `config.worktree`.
    pinned.retain(|p| !locked.contains(p));
    Ok((pinned, locked))
}

fn storage_create_empty(path: &Path) -> Result<()> {
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Refuses a sandboxed stage that could write a Git config file the router
/// reads when it runs Git in the workspace after the stage: every file
/// `git config --list --show-origin` names, and every `include.path` and
/// `includeIf.*.path` target, which Git does not list when it is empty or
/// missing.
fn refuse_writable_git_config(
    plan: &Plan,
    stage: &Stage,
    workspace: &Path,
    home: Option<&Path>,
) -> Result<()> {
    let Ok(output) = crate::snapshot::git_command()
        .args(["config", "--list", "--show-origin", "-z"])
        .current_dir(workspace)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Ok(());
    };
    if !output.status.success() {
        return Ok(());
    }
    for path in git_config_sources(&output.stdout, workspace, home) {
        ensure!(
            !plan.stage_can_write(&path),
            "Stage {} cannot be sandboxed: Git reads config from {}, which the stage could write, and the router runs Git in the workspace outside the sandbox. Move that file or include out of the stage's writable paths",
            stage.id,
            path.display()
        );
    }
    Ok(())
}

/// Config files and include targets from `git config --list --show-origin -z`
/// output (`file:PATH\0KEY\nVALUE\0` entries; relative paths are relative
/// to `cwd`, include paths to their own file's directory).
fn git_config_sources(output: &[u8], cwd: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let text = String::from_utf8_lossy(output);
    let mut fields = text.split('\0');
    let mut sources = vec![];
    while let (Some(origin), Some(entry)) = (fields.next(), fields.next()) {
        let Some(file) = origin.strip_prefix("file:") else {
            continue;
        };
        let file = cwd.join(file);
        let (key, value) = entry.split_once('\n').unwrap_or((entry, ""));
        let key = key.to_ascii_lowercase();
        let include =
            key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path"));
        if include && !value.is_empty() {
            let target = match (value.strip_prefix("~/"), home) {
                (Some(rest), Some(home)) => home.join(rest),
                (Some(_), None) => continue,
                _ => file.parent().unwrap_or(cwd).join(value),
            };
            sources.push(target);
        }
        sources.push(file);
    }
    sources.sort();
    sources.dedup();
    sources
}

/// The socket paths in a D-Bus address list, such as
/// `unix:path=/run/user/7/bus,guid=0123;unix:path=/tmp/dbus%2Dab`. A bus on
/// an abstract socket (`unix:abstract=`) or TCP has no path to cover.
fn bus_sockets(address: &[u8]) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    address
        .split(|&b| b == b';')
        .filter_map(|server| server.strip_prefix(b"unix:"))
        .flat_map(|options| options.split(|&b| b == b','))
        .filter_map(|option| option.strip_prefix(b"path="))
        .map(|path| {
            let decoded: Vec<u8> = percent_encoding::percent_decode(path).collect();
            PathBuf::from(std::ffi::OsString::from_vec(decoded))
        })
        .filter(|path| path.is_absolute())
        .collect()
}

/// Where else `dir` appears, going by `mountinfo` (the contents of
/// `/proc/self/mountinfo`): the filesystem holding it may be mounted at
/// other points, whole or from a subdirectory. Candidates only; a later
/// mount may cover one.
fn mount_aliases(mountinfo: &[u8], dir: &Path) -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    // Spaces, tabs, newlines, and backslashes in a path are `\ooo`.
    fn unescape(field: &[u8]) -> PathBuf {
        let mut out = Vec::with_capacity(field.len());
        let mut rest = field;
        while let Some((&byte, tail)) = rest.split_first() {
            let octal = tail
                .get(..3)
                .filter(|_| byte == b'\\')
                .and_then(|digits| std::str::from_utf8(digits).ok())
                .and_then(|digits| u8::from_str_radix(digits, 8).ok());
            match octal {
                Some(decoded) => {
                    out.push(decoded);
                    rest = &tail[3..];
                }
                None => {
                    out.push(byte);
                    rest = tail;
                }
            }
        }
        PathBuf::from(std::ffi::OsString::from_vec(out))
    }
    // Per line: ID, parent ID, device, root within the filesystem, mount point.
    let mounts: Vec<(&[u8], PathBuf, PathBuf)> = mountinfo
        .split(|&b| b == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|&b| b == b' ').skip(2);
            Some((
                fields.next()?,
                unescape(fields.next()?),
                unescape(fields.next()?),
            ))
        })
        .collect();
    // The mount holding `dir` has the deepest mount point above it; of
    // several at one point, the last listed is on top.
    let Some((device, root, point)) = mounts
        .iter()
        .filter(|(_, _, point)| dir.starts_with(point))
        .max_by_key(|(_, _, point)| point.components().count())
    else {
        return vec![];
    };
    let Ok(below) = dir.strip_prefix(point) else {
        return vec![];
    };
    let inside = root.join(below);
    mounts
        .iter()
        .filter(|(other, _, _)| other == device)
        .filter_map(|(_, root, point)| Some(point.join(inside.strip_prefix(root).ok()?)))
        .filter(|alias| alias != dir)
        .collect()
}

fn tidy(paths: &mut Vec<PathBuf>) {
    paths.sort_by(|a, b| {
        a.components()
            .count()
            .cmp(&b.components().count())
            .then_with(|| a.cmp(b))
    });
    paths.dedup();
}

/// State and cache directories a harness writes, relative to the home
/// directory. Missing ones are skipped.
pub fn harness_dirs(harness: &str) -> Vec<String> {
    let mut dirs = vec![
        format!(".{harness}"),
        format!(".config/{harness}"),
        format!(".local/share/{harness}"),
        ".cache".into(),
        ".local/state".into(),
    ];
    let extra = crate::harness::get(harness).map_or(&[][..], |spec| spec.state_dirs);
    dirs.extend(extra.iter().map(|d| (*d).to_owned()));
    dirs
}

/// The stage's `sandbox_writable` grants as the sandbox resolves them; a
/// path that cannot be expanded is kept as written (the plan refuses it).
pub fn writable_grants(stage: &Stage) -> Vec<PathBuf> {
    let home = home();
    stage
        .sandbox_writable
        .iter()
        .map(|raw| match expand(raw, home.as_deref()) {
            Ok(path) => canonical(&path),
            Err(_) => PathBuf::from(raw),
        })
        .collect()
}

/// `~/x` against `home`; other paths must be absolute.
fn expand(path: &str, home: Option<&Path>) -> Result<PathBuf> {
    let expanded = match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        (Some(_), None) => bail!("Cannot expand {path}: HOME is not set"),
        _ if path == "~" => home
            .map(Path::to_path_buf)
            .ok_or_else(|| anyhow::anyhow!("Cannot expand ~: HOME is not set"))?,
        _ => PathBuf::from(path),
    };
    ensure!(
        expanded.is_absolute(),
        "sandbox_writable paths must be absolute or start with ~/: {path}"
    );
    Ok(expanded)
}

/// `path` with symlinks resolved in its longest existing prefix, so a
/// missing directory still maps to where it would be created.
pub fn canonical(path: &Path) -> PathBuf {
    let mut missing = vec![];
    let mut current = path.to_path_buf();
    loop {
        if let Ok(real) = fs::canonicalize(&current) {
            let mut out = real;
            for part in missing.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (current.file_name(), current.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name.to_os_string());
                current = parent.to_path_buf();
            }
            _ => return lexical(path),
        }
    }
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn read_regular_file(path: &Path, limit: u64) -> Option<String> {
    use std::io::Read;
    if !fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > limit || bytes.contains(&0) {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn config_has_worktree(config: &str, gitdir: &Path, workspace: &Path) -> bool {
    let mut in_core = false;
    for raw in config.lines() {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if trimmed.starts_with('[') {
            in_core = trimmed.eq_ignore_ascii_case("[core]");
            continue;
        }
        if in_core
            && let Some((key, val)) = trimmed.split_once('=')
            && key.trim().eq_ignore_ascii_case("worktree")
        {
            let target = val.trim().trim_matches('"');
            if !target.is_empty()
                && let Ok(resolved) = fs::canonicalize(gitdir.join(target))
                && resolved == workspace
            {
                return true;
            }
        }
    }
    false
}

/// A linked worktree's Git directory and the repository's common one.
pub fn git_dirs(workspace: &Path) -> Vec<PathBuf> {
    git_dirs_inner(workspace).unwrap_or_default()
}

fn git_dirs_inner(workspace: &Path) -> Option<Vec<PathBuf>> {
    let dot_git = workspace.join(".git");
    let text = read_regular_file(&dot_git, 4096)?;
    let raw_gitdir = text
        .lines()
        .find_map(|l| l.strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let gitdir = fs::canonicalize(workspace.join(raw_gitdir)).ok()?;
    if !gitdir.is_dir() {
        return None;
    }
    let ws = canonical(workspace);
    let meta = ws.join(".model-router");
    // Never grant the workspace root/ancestor (e.g., `/`) or router metadata.
    if ws.starts_with(&gitdir) || gitdir.starts_with(&meta) {
        return None;
    }
    if !fs::symlink_metadata(gitdir.join("HEAD"))
        .ok()
        .is_some_and(|m| m.is_file())
    {
        return None;
    }
    let has_back_pointer = fs::symlink_metadata(gitdir.join("gitdir")).is_ok();
    let has_commondir = fs::symlink_metadata(gitdir.join("commondir")).is_ok();
    if has_back_pointer {
        let back_raw = read_regular_file(&gitdir.join("gitdir"), 4096)?;
        let back_raw = back_raw.trim();
        if back_raw.is_empty() {
            return None;
        }
        let back = fs::canonicalize(gitdir.join(back_raw)).ok()?;
        if back != ws.join(".git") {
            return None;
        }
        if has_commondir {
            let common_raw = read_regular_file(&gitdir.join("commondir"), 4096)?;
            let common_raw = common_raw.trim();
            if common_raw.is_empty() {
                return None;
            }
            let common = fs::canonicalize(gitdir.join(common_raw)).ok()?;
            if !common.is_dir()
                || ws.starts_with(&common)
                || common.starts_with(&meta)
                || !fs::symlink_metadata(common.join("HEAD"))
                    .ok()
                    .is_some_and(|m| m.is_file())
                || !common.join("objects").is_dir()
                || !gitdir.starts_with(common.join("worktrees"))
            {
                return None;
            }
            return Some(vec![gitdir, common]);
        }
        return Some(vec![gitdir]);
    }
    if !has_commondir && gitdir.join("objects").is_dir() {
        let config = read_regular_file(&gitdir.join("config"), 64 * 1024)?;
        if config_has_worktree(&config, &gitdir, &ws) {
            return Some(vec![gitdir]);
        }
    }
    None
}

impl Plan {
    /// Keeps a linked worktree's own Git directory (HEAD, index) and the
    /// object store writable, so a worktree task can commit on its detached
    /// HEAD, but makes the rest of the repository's shared one (refs, other
    /// worktrees, packed-refs) read-only: a worktree task changes the main
    /// checkout only through `task_apply`.
    pub fn confine_shared_git(&mut self, workspace: &Path) {
        if let [_, common] = git_dirs(workspace).as_slice() {
            self.writable.retain(|p| p != common);
            let objects = common.join("objects");
            if objects.is_dir() && !self.writable.contains(&objects) {
                self.writable.push(objects);
            }
            if !self.protected.contains(common) {
                self.protected.push(common.clone());
            }
        }
    }

    /// Lets a delegating turn reach its own broker: the socket, the token
    /// file, and the bridge program, after every directory that hides them.
    pub fn allow_orch(&mut self, sock: &Path, token_file: &Path, program: &Path) {
        self.orch = Some(OrchAccess {
            sock: canonical(sock),
            token_file: canonical(token_file),
            program: canonical(program),
        });
    }

    /// Whether the sandboxed stage could change `path`: under a writable
    /// grant, and not under a Git lock or a deeper protected path.
    pub fn stage_can_write(&self, path: &Path) -> bool {
        let path = canonical(path);
        if self.git_locked.iter().any(|l| path.starts_with(l)) {
            return false;
        }
        let depth = |list: &[PathBuf]| {
            list.iter()
                .filter(|w| path.starts_with(w))
                .map(|w| w.components().count())
                .max()
        };
        let Some(granted) = depth(&self.writable).max(depth(&self.writable_if_present)) else {
            return false;
        };
        !self
            .protected
            .iter()
            .any(|p| path.starts_with(p) && p.components().count() > granted)
    }

    /// The program and arguments that run `program args` inside the sandbox.
    pub fn wrap(&self, program: &str, args: &[String]) -> (String, Vec<String>) {
        let (Some(backend), Some(sandbox)) = (self.backend, &self.program) else {
            return (program.to_owned(), args.to_vec());
        };
        let mut argv = match backend {
            Backend::Bubblewrap => self.bwrap_args(),
            Backend::SandboxExec => vec!["-p".into(), self.profile()],
        };
        argv.push(program.to_owned());
        argv.extend(args.iter().cloned());
        (sandbox.display().to_string(), argv)
    }

    /// bubblewrap options up to and including `--`. Later mounts win, so
    /// deeper paths come after their parents.
    pub fn bwrap_args(&self) -> Vec<String> {
        let mut args: Vec<String> = ["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]
            .map(String::from)
            .to_vec();
        if self.private_tmp {
            args.extend(["--tmpfs".into(), "/tmp".into()]);
            for alias in &self.tmp_aliases {
                args.extend(["--tmpfs".into(), alias.display().to_string()]);
            }
        }
        if !self.network {
            args.push("--unshare-net".into());
        }
        let mut binds: Vec<(&PathBuf, &str)> = self
            .readable
            .iter()
            .map(|p| (p, "--ro-bind"))
            .chain(
                self.protected
                    .iter()
                    .filter(|p| !self.readable.contains(p))
                    .map(|p| (p, "--ro-bind")),
            )
            .chain(self.writable.iter().map(|p| (p, "--bind")))
            .chain(self.writable_if_present.iter().map(|p| (p, "--bind-try")))
            .chain(self.git_pinned.iter().map(|p| (p, "--bind")))
            .collect();
        binds.sort_by_key(|(p, _)| p.components().count());
        for (path, flag) in binds {
            let path = path.display().to_string();
            args.extend([flag.to_owned(), path.clone(), path]);
        }
        // After every grant, so no writable parent re-exposes them; a bind
        // mount also cannot be renamed or replaced.
        for path in &self.git_locked {
            let path = path.display().to_string();
            args.extend(["--ro-bind".to_owned(), path.clone(), path]);
        }
        // After every grant, so none of them exposes these again; before
        // the directories hidden below, where a socket inside one would no
        // longer be there to cover.
        for path in &self.masked {
            args.extend([
                "--ro-bind".into(),
                "/dev/null".into(),
                path.display().to_string(),
            ]);
        }
        // After every bind, so none of them exposes these again.
        for path in &self.hidden {
            args.extend(["--tmpfs".into(), path.display().to_string()]);
        }
        // A delegating turn's own socket and token, after the tmpfs that hid
        // their directory; the bridge program too when a private /tmp hid it.
        if let Some(orch) = &self.orch {
            let sock = orch.sock.display().to_string();
            let token = orch.token_file.display().to_string();
            args.extend(["--bind".into(), sock.clone(), sock]);
            args.extend(["--ro-bind".into(), token.clone(), token]);
            if self.private_tmp
                && (orch.program.starts_with("/tmp")
                    || self.tmp_aliases.iter().any(|a| orch.program.starts_with(a)))
            {
                let program = orch.program.display().to_string();
                args.extend(["--ro-bind".into(), program.clone(), program]);
            }
        }
        args.extend(["--die-with-parent".into(), "--".into()]);
        args
    }

    /// A Seatbelt profile denying writes outside the writable paths.
    pub fn profile(&self) -> String {
        let mut text = String::from(
            "(version 1)\n(allow default)\n(deny file-write*)\n(allow file-write*\n    (subpath \"/dev\")",
        );
        for path in self.writable.iter().chain(&self.writable_if_present) {
            text.push_str(&format!(
                "\n    (subpath {})",
                sbpl_string(&path.display().to_string())
            ));
        }
        text.push_str(")\n");
        // Seatbelt's last matching rule wins: protect, then re-allow inside.
        if !self.protected.is_empty() {
            text.push_str("(deny file-write*");
            for path in &self.protected {
                text.push_str(&format!(
                    "\n    (subpath {})",
                    sbpl_string(&path.display().to_string())
                ));
            }
            text.push_str(")\n");
            let inside: Vec<&PathBuf> = self
                .writable
                .iter()
                .filter(|w| self.protected.iter().any(|p| w.starts_with(p)))
                .collect();
            if !inside.is_empty() {
                text.push_str("(allow file-write*");
                for path in inside {
                    text.push_str(&format!(
                        "\n    (subpath {})",
                        sbpl_string(&path.display().to_string())
                    ));
                }
                text.push_str(")\n");
            }
        }
        // After the re-allow above, so no grant reaches them.
        if !self.git_locked.is_empty() {
            text.push_str("(deny file-write*");
            for path in &self.git_locked {
                text.push_str(&format!(
                    "\n    (subpath {})",
                    sbpl_string(&path.display().to_string())
                ));
            }
            text.push_str(")\n");
        }
        if !self.git_pinned.is_empty() {
            text.push_str("(deny file-write*");
            for path in &self.git_pinned {
                text.push_str(&format!(
                    "\n    (literal {})",
                    sbpl_string(&path.display().to_string())
                ));
            }
            text.push_str(")\n");
        }
        // `subpath` also matches the directory itself, which could then be
        // removed and replaced with a link.
        if !self.pinned.is_empty() {
            text.push_str("(deny file-write*");
            for path in &self.pinned {
                text.push_str(&format!(
                    "\n    (literal {})",
                    sbpl_string(&path.display().to_string())
                ));
            }
            text.push_str(")\n");
        }
        for path in &self.hidden {
            text.push_str(&format!(
                "(deny file-read-data file-write* network-outbound (subpath {}))\n",
                sbpl_string(&path.display().to_string())
            ));
            // Seatbelt matches paths, so renaming a writable ancestor (such
            // as $TMPDIR) would give the sockets paths no rule names.
            let ancestors: Vec<&Path> = path
                .ancestors()
                .skip(1)
                .filter(|a| a.parent().is_some())
                .collect();
            if !ancestors.is_empty() {
                text.push_str("(deny file-write*");
                for ancestor in ancestors {
                    text.push_str(&format!(
                        "\n    (literal {})",
                        sbpl_string(&ancestor.display().to_string())
                    ));
                }
                text.push_str(")\n");
            }
        }
        if !self.network {
            text.push_str("(deny network*)\n");
        }
        // Last, so no deny above (hidden directories, no network) wins.
        if let Some(orch) = &self.orch {
            let sock = sbpl_string(&orch.sock.display().to_string());
            text.push_str(&format!(
                "(allow file-read-data (literal {}))\n(allow file-read-metadata (literal {sock}))\n(allow network-outbound (remote unix-socket (path-literal {sock})))\n",
                sbpl_string(&orch.token_file.display().to_string())
            ));
        }
        text
    }

    /// One line for previews and the stage panel.
    pub fn describe(&self) -> String {
        let mut text = format!(
            "{} via {}",
            self.mode.label(),
            self.backend.map_or("nothing (unsandboxed)", Backend::label)
        );
        if !self.network {
            text.push_str(", no network");
        }
        if self.session_bus {
            text.push_str(", session bus");
        }
        text
    }
}

fn sbpl_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The sandbox line `preview` shows for a stage, or `None` when it is off.
pub fn preview(workflow: &Workflow, stage: &Stage) -> Option<String> {
    let mode = stage.effective_sandbox(workflow);
    if mode == Sandbox::Off {
        return None;
    }
    let backend = match detect() {
        Ok((backend, _)) => backend.label().to_owned(),
        Err(reason) if stage.sandbox_fallback == SandboxFallback::Warn => {
            format!("nothing: {reason}; runs unsandboxed")
        }
        Err(reason) => format!("nothing: {reason}; the stage will refuse to start"),
    };
    let mut writable = vec!["<attempt>", "<handoff dir>"];
    if mode == Sandbox::WorkspaceWrite {
        writable.insert(0, "<workspace> + .git");
    }
    let mut text = format!(
        "sandbox: {} via {backend}; writable: {}, private /tmp, ~/{{{}}}",
        mode.label(),
        writable.join(", "),
        harness_dirs(&stage.harness).join(",")
    );
    for extra in &stage.sandbox_writable {
        text.push_str(&format!(", {extra}"));
    }
    if !stage.sandbox_network {
        text.push_str("; no network");
    }
    if stage.sandbox_session_bus && detect().is_ok_and(|(b, _)| b == Backend::Bubblewrap) {
        text.push_str("; session bus");
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Role;

    fn workflow(default: Sandbox) -> Workflow {
        Workflow {
            max_repair_passes: 0,
            sandbox_default: default,
            ..Workflow::new("w", vec![])
        }
    }

    fn bwrap() -> Detected {
        Ok((Backend::Bubblewrap, PathBuf::from("/usr/bin/bwrap")))
    }

    struct Dirs {
        _temp: tempfile::TempDir,
        root: PathBuf,
        workspace: PathBuf,
        attempt: PathBuf,
        handoff: PathBuf,
        home: PathBuf,
    }
    fn dirs() -> Dirs {
        let temp = tempfile::Builder::new()
            .prefix("sandbox test ")
            .tempdir()
            .unwrap();
        let base = fs::canonicalize(temp.path()).unwrap();
        // A writable workspace parent must not also contain ~/ Git includes.
        let root = base.join("workspaces");
        let workspace = root.join("work space");
        let attempt = workspace.join(".model-router/runs/r/01-a/attempt-001");
        let handoff = workspace.join(".model-router/handoffs/r");
        let home = base.join("home");
        for dir in [&attempt, &handoff, &home.join(".codex")] {
            fs::create_dir_all(dir).unwrap();
        }
        Dirs {
            _temp: temp,
            root,
            workspace,
            attempt,
            handoff,
            home,
        }
    }
    fn plan_for(
        d: &Dirs,
        stage: &Stage,
        default: Sandbox,
        detected: Detected,
    ) -> Result<Option<Plan>> {
        plan_with(
            &workflow(default),
            stage,
            &Paths {
                workspace: &d.workspace,
                attempt_dir: &d.attempt,
                handoff_dir: &d.handoff,
                program: "sh",
            },
            detected,
            Some(&d.home),
        )
    }

    #[test]
    fn modes_resolve_from_stage_then_workflow_then_role() {
        let research = Stage {
            role: Role::Research,
            ..Stage::default()
        };
        let implement = Stage {
            role: Role::Implementation,
            ..Stage::default()
        };
        assert_eq!(
            research.effective_sandbox(&workflow(Sandbox::Off)),
            Sandbox::Off
        );
        assert_eq!(
            research.effective_sandbox(&workflow(Sandbox::ByRole)),
            Sandbox::ReadOnly
        );
        assert_eq!(
            implement.effective_sandbox(&workflow(Sandbox::ByRole)),
            Sandbox::WorkspaceWrite
        );
        let pinned = Stage {
            sandbox: Some(Sandbox::Off),
            ..research.clone()
        };
        assert_eq!(
            pinned.effective_sandbox(&workflow(Sandbox::ReadOnly)),
            Sandbox::Off
        );
    }

    #[test]
    fn read_only_bwrap_argv_binds_only_state_paths_writable() {
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            sandbox_network: false,
            ..Stage::default()
        };
        let plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        assert_eq!(plan.writable, vec![d.handoff.clone(), d.attempt.clone()]);
        assert!(plan.writable_if_present.contains(&d.home.join(".codex")));
        assert!(plan.writable_if_present.contains(&d.home.join(".cache")));
        let (program, argv) = plan.wrap("codex", &["exec".into(), "a b".into()]);
        assert_eq!(program, "/usr/bin/bwrap");
        assert_eq!(
            &argv[..9],
            [
                "--ro-bind",
                "/",
                "/",
                "--dev",
                "/dev",
                "--proc",
                "/proc",
                "--tmpfs",
                "/tmp"
            ]
        );
        assert!(argv.contains(&"--unshare-net".to_owned()));
        let pair = |flag: &str, path: &Path| {
            let path = path.display().to_string();
            argv.windows(3)
                .any(|w| w[0] == flag && w[1] == path && w[2] == path)
        };
        assert!(pair("--bind", &d.attempt) && pair("--bind", &d.handoff));
        assert!(!pair("--bind", &d.workspace));
        // The workspace lives under /tmp here, so the private /tmp re-exposes it read-only.
        if d.workspace.starts_with("/tmp") {
            assert!(pair("--ro-bind", &d.workspace));
            let ro = argv
                .iter()
                .position(|a| *a == d.workspace.display().to_string())
                .unwrap();
            let rw = argv
                .iter()
                .position(|a| *a == d.attempt.display().to_string())
                .unwrap();
            assert!(ro < rw, "parents must mount before nested writable paths");
        }
        assert!(pair("--bind-try", &d.home.join(".codex")));
        let tail = argv.iter().position(|a| a == "--").unwrap();
        assert_eq!(
            &argv[tail - 1..],
            ["--die-with-parent", "--", "codex", "exec", "a b"]
        );
    }

    fn git_init(dir: &Path) {
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// The router runs Git in the workspace outside the sandbox after a
    /// stage, so a stage that wrote `.git/config` (fsmonitor, a filter) or a
    /// hook could run commands unsandboxed.
    #[test]
    fn git_config_and_hooks_stay_read_only_under_workspace_write() {
        let d = dirs();
        git_init(&d.workspace);
        fs::remove_dir_all(d.workspace.join(".git/hooks")).unwrap();
        let stage = Stage {
            role: Role::Implementation,
            ..Stage::default()
        };
        let plan = plan_for(&d, &stage, Sandbox::ByRole, bwrap())
            .unwrap()
            .unwrap();
        let git = d.workspace.join(".git");
        assert_eq!(plan.git_locked, vec![git.join("config"), git.join("hooks")]);
        assert!(
            git.join("hooks").is_dir(),
            "a missing hooks directory is created to lock it"
        );
        assert_eq!(plan.git_pinned, vec![git.clone()]);
        assert!(!plan.stage_can_write(&git.join("config")));
        assert!(!plan.stage_can_write(&git.join("hooks/pre-commit")));
        assert!(plan.stage_can_write(&git.join("index")));
        let argv = plan.bwrap_args();
        let at = |flag: &str, p: &Path| {
            argv.windows(3)
                .position(|w| w[0] == flag && w[1] == p.display().to_string())
                .unwrap_or_else(|| panic!("{flag} {p:?} in {argv:?}"))
        };
        // The locks come after every grant, including the workspace's.
        assert!(at("--bind", &d.workspace) < at("--bind", &git));
        assert!(at("--bind", &git) < at("--ro-bind", &git.join("config")));
        assert!(at("--bind", &d.attempt) < at("--ro-bind", &git.join("hooks")));
        let seatbelt = Plan {
            backend: Some(Backend::SandboxExec),
            ..plan.clone()
        };
        let profile = seatbelt.profile();
        let config = profile
            .find(&format!(
                "(subpath {})",
                sbpl_string(&git.join("config").display().to_string())
            ))
            .unwrap();
        let workspace = profile
            .find(&format!(
                "(subpath {})",
                sbpl_string(&d.workspace.display().to_string())
            ))
            .unwrap();
        assert!(workspace < config, "{profile}");
        assert!(
            profile.contains(&format!(
                "(literal {})",
                sbpl_string(&git.display().to_string())
            )),
            "{profile}"
        );
    }

    #[test]
    fn read_only_stages_lock_git_files_without_pinning_a_writable_git_dir() {
        let d = dirs();
        git_init(&d.workspace);
        let stage = Stage {
            role: Role::Research,
            ..Stage::default()
        };
        let plan = plan_for(&d, &stage, Sandbox::ByRole, bwrap())
            .unwrap()
            .unwrap();
        assert_eq!(plan.mode, Sandbox::ReadOnly);
        assert!(plan.git_pinned.is_empty());
        assert!(plan.git_locked.contains(&d.workspace.join(".git/config")));
        let git = d.workspace.join(".git").display().to_string();
        assert!(
            !plan
                .bwrap_args()
                .windows(2)
                .any(|w| w[0] == "--bind" && w[1] == git),
            "a read-only stage's Git directory is never bound writable"
        );
    }

    #[test]
    fn a_symlinked_git_config_refuses_workspace_write() {
        let d = dirs();
        git_init(&d.workspace);
        let config = d.workspace.join(".git/config");
        let outside = d.root.join("outside.gitconfig");
        fs::rename(&config, &outside).unwrap();
        std::os::unix::fs::symlink(&outside, &config).unwrap();
        let stage = Stage {
            id: "implement".into(),
            role: Role::Implementation,
            ..Stage::default()
        };
        let error = plan_for(&d, &stage, Sandbox::ByRole, bwrap()).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("is a symbolic link"), "{message}");
        // Read-only, the Git directory is not writable, so the link stays.
        let research = Stage {
            role: Role::Research,
            ..stage
        };
        assert!(plan_for(&d, &research, Sandbox::ByRole, bwrap()).is_ok());
    }

    #[test]
    fn a_git_include_the_stage_could_write_refuses_the_sandbox() {
        let d = dirs();
        git_init(&d.workspace);
        let config = d.workspace.join(".git/config");
        let mut text = fs::read_to_string(&config).unwrap();
        // Missing targets are not listed by `--show-origin`; still refused.
        text.push_str("[include]\n\tpath = ../planted.gitconfig\n");
        fs::write(&config, text).unwrap();
        let stage = Stage {
            id: "implement".into(),
            role: Role::Implementation,
            ..Stage::default()
        };
        let error = plan_for(&d, &stage, Sandbox::ByRole, bwrap()).unwrap_err();
        let message = format!("{error:#}");
        assert!(message.contains("planted.gitconfig"), "{message}");
        assert!(
            message.contains("Stage implement cannot be sandboxed"),
            "{message}"
        );
        // Read-only, the workspace is not writable, so the include is safe.
        let research = Stage {
            role: Role::Research,
            ..Stage::default()
        };
        assert!(plan_for(&d, &research, Sandbox::ByRole, bwrap()).is_ok());
    }

    #[test]
    fn git_config_sources_include_origins_and_include_targets() {
        let cwd = Path::new("/w");
        let home = Path::new("/h");
        let output =
            b"file:.git/config\0core.bare\nfalse\0file:.git/config\0include.path\nextra.cfg\0\
file:/h/.gitconfig\0includeIf.gitdir:/w/.path\n~/more.cfg\0command line:\0core.x\ny\0";
        assert_eq!(
            git_config_sources(output, cwd, Some(home)),
            vec![
                PathBuf::from("/h/.gitconfig"),
                PathBuf::from("/h/more.cfg"),
                PathBuf::from("/w/.git/config"),
                PathBuf::from("/w/.git/extra.cfg"),
            ]
        );
    }

    #[test]
    fn workspace_write_includes_a_linked_worktrees_git_dirs() {
        let d = dirs();
        let common = d.root.join("main repo/.git");
        let gitdir = common.join("worktrees/ws");
        fs::create_dir_all(&gitdir).unwrap();
        fs::create_dir_all(common.join("objects")).unwrap();
        fs::write(common.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/ws\n").unwrap();
        fs::write(
            gitdir.join("gitdir"),
            format!("{}\n", d.workspace.join(".git").display()),
        )
        .unwrap();
        fs::write(gitdir.join("commondir"), "../..\n").unwrap();
        fs::write(
            d.workspace.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .unwrap();
        let stage = Stage {
            role: Role::Implementation,
            ..Stage::default()
        };
        let plan = plan_for(&d, &stage, Sandbox::ByRole, bwrap())
            .unwrap()
            .unwrap();
        assert_eq!(plan.mode, Sandbox::WorkspaceWrite);
        for path in [&d.workspace, &gitdir, &common] {
            assert!(
                plan.writable.contains(path),
                "{path:?} in {:?}",
                plan.writable
            );
        }
        let (_, argv) = plan.wrap("x", &[]);
        let at = |p: &Path| {
            argv.iter()
                .position(|a| *a == p.display().to_string())
                .unwrap()
        };
        assert!(at(&d.workspace) < at(&d.attempt));

        // A worktree task: its own Git directory stays writable, re-bound
        // after the shared one is made read-only.
        let mut plan = plan;
        plan.confine_shared_git(&d.workspace);
        assert!(!plan.writable.contains(&common), "{:?}", plan.writable);
        assert!(plan.protected.contains(&common), "{:?}", plan.protected);
        let args = plan.bwrap_args();
        let bind = |flag: &str, p: &Path| {
            let p = p.display().to_string();
            args.windows(3)
                .position(|w| w[0] == flag && w[1] == p && w[2] == p)
                .unwrap_or_else(|| panic!("{flag} {p} missing: {args:?}"))
        };
        assert!(
            bind("--ro-bind", &common) < bind("--bind", &gitdir),
            "{args:?}"
        );
        let objects = common.join("objects");
        assert!(
            bind("--ro-bind", &common) < bind("--bind", &objects),
            "{args:?}"
        );
        let profile = plan.profile();
        let deny = profile
            .find(&format!("(subpath \"{}\")", common.display()))
            .expect(&profile);
        assert!(
            profile[deny..].contains(&format!("(subpath \"{}\")", gitdir.display())),
            "{profile}"
        );
    }

    #[test]
    fn forged_or_symlinked_dot_git_never_expands_writable_paths() {
        let d = dirs();
        let outside = d.root.join("outside");
        fs::create_dir_all(outside.join("objects")).unwrap();
        fs::write(outside.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let inside_meta = d.workspace.join(".model-router/fake-git");
        fs::create_dir_all(&inside_meta).unwrap();
        fs::write(inside_meta.join("HEAD"), "ref: refs/heads/main\n").unwrap();

        // Symlinked .git is ignored.
        let target_file = d.root.join("gitfile");
        fs::write(&target_file, format!("gitdir: {}\n", outside.display())).unwrap();
        std::os::unix::fs::symlink(&target_file, d.workspace.join(".git")).unwrap();
        assert!(git_dirs(&d.workspace).is_empty());
        fs::remove_file(d.workspace.join(".git")).unwrap();

        // Root, ancestor, router metadata, or unrelated Git dir are all rejected.
        for bad in [
            "/".to_owned(),
            d.root.display().to_string(),
            inside_meta.display().to_string(),
            outside.display().to_string(),
        ] {
            fs::write(d.workspace.join(".git"), format!("gitdir: {bad}\n")).unwrap();
            assert!(git_dirs(&d.workspace).is_empty(), "accepted {bad}");
        }

        // Forged commondir pointing at root/ancestor is rejected even with a back-pointer.
        let common = d.root.join("repo/.git");
        let worktree_git = common.join("worktrees/ws");
        fs::create_dir_all(&worktree_git).unwrap();
        fs::write(worktree_git.join("HEAD"), "ref: refs/heads/ws\n").unwrap();
        fs::write(
            worktree_git.join("gitdir"),
            format!("{}\n", d.workspace.join(".git").display()),
        )
        .unwrap();
        fs::write(worktree_git.join("commondir"), "../../..\n").unwrap();
        fs::write(
            d.workspace.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();
        assert!(git_dirs(&d.workspace).is_empty());

        // Valid submodule / separate-git-dir matching core.worktree is accepted.
        let sub_git = d.root.join("parent/.git/modules/sub");
        fs::create_dir_all(sub_git.join("objects")).unwrap();
        fs::write(sub_git.join("HEAD"), "0123456789abcdef\n").unwrap();
        fs::write(
            sub_git.join("config"),
            format!("[core]\n\tworktree = {}\n", d.workspace.display()),
        )
        .unwrap();
        fs::write(
            d.workspace.join(".git"),
            format!("gitdir: {}\n", sub_git.display()),
        )
        .unwrap();
        assert_eq!(git_dirs(&d.workspace), vec![sub_git]);
    }

    #[test]
    fn seatbelt_profile_with_empty_pinned_emits_no_bare_deny_block() {
        let plan = Plan {
            mode: Sandbox::ReadOnly,
            backend: Some(Backend::SandboxExec),
            program: Some(PathBuf::from("/usr/bin/sandbox-exec")),
            writable: vec![PathBuf::from("/tmp/a")],
            writable_if_present: vec![],
            private_tmp: false,
            tmp_aliases: vec![],
            session_bus: false,
            masked: vec![],
            network: true,
            warning: None,
            protected: vec![],
            readable: vec![],
            pinned: vec![],
            hidden: vec![],
            git_locked: vec![],
            git_pinned: vec![],
            orch: None,
        };
        let profile = plan.profile();
        assert!(!profile.contains("(deny file-write*)\n(deny network*)"));
        assert_eq!(profile.matches("(deny file-write*)").count(), 1);
    }

    #[test]
    fn paths_resolve_symlinks_and_missing_tails() {
        let d = dirs();
        let link = d.root.join("link to work");
        std::os::unix::fs::symlink(&d.workspace, &link).unwrap();
        assert_eq!(canonical(&link), d.workspace);
        assert_eq!(
            canonical(&link.join("new dir")),
            d.workspace.join("new dir")
        );
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            sandbox_writable: vec!["~/.codex".into(), link.display().to_string()],
            ..Stage::default()
        };
        let plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        assert!(plan.writable.contains(&d.home.join(".codex")));
        assert!(plan.writable.contains(&d.workspace));
        assert!(!plan.writable_if_present.contains(&d.home.join(".codex")));
        for bad in ["relative/path", "~/missing"] {
            let stage = Stage {
                sandbox: Some(Sandbox::ReadOnly),
                sandbox_writable: vec![bad.into()],
                ..Stage::default()
            };
            assert!(
                plan_for(&d, &stage, Sandbox::Off, bwrap()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn unavailable_backends_refuse_unless_the_stage_falls_back() {
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let error = plan_for(&d, &stage, Sandbox::Off, Err("no bwrap".into())).unwrap_err();
        assert!(
            error.to_string().contains("no bwrap")
                && error.to_string().contains("sandbox_fallback")
        );
        let warn = Stage {
            sandbox_fallback: SandboxFallback::Warn,
            ..stage.clone()
        };
        let plan = plan_for(&d, &warn, Sandbox::Off, Err("no bwrap".into()))
            .unwrap()
            .unwrap();
        assert!(plan.backend.is_none() && plan.warning.is_some());
        assert_eq!(
            plan.wrap("codex", &["x".into()]),
            ("codex".into(), vec!["x".into()])
        );
        let off = Stage::default();
        assert!(
            plan_for(&d, &off, Sandbox::Off, Err("no bwrap".into()))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn read_only_workspace_inside_a_writable_directory_stays_read_only() {
        let d = dirs();
        // Like a workspace under $TMPDIR: its parent is writable.
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            sandbox_writable: vec![d.root.display().to_string()],
            ..Stage::default()
        };
        let detected = Ok((Backend::SandboxExec, PathBuf::from("/usr/bin/sandbox-exec")));
        let plan = plan_for(&d, &stage, Sandbox::Off, detected)
            .unwrap()
            .unwrap();
        // Seatbelt grants $TMPDIR, so the test config directory under it is
        // protected too.
        let config = canonical(&crate::config::config_dir());
        let protected: Vec<&PathBuf> = plan.protected.iter().filter(|p| **p != config).collect();
        assert_eq!(protected, vec![&d.workspace]);
        let profile = plan.profile();
        let quoted = |p: &Path| format!("(subpath \"{}\")", p.display());
        let denied: String = plan
            .protected
            .iter()
            .map(|p| format!("\n    {}", quoted(p)))
            .collect();
        let deny = profile
            .rfind(&format!("(deny file-write*{denied})"))
            .expect(&profile);
        let reallow = profile[deny..].find("(allow file-write*").expect(&profile) + deny;
        assert!(
            profile[reallow..].contains(&quoted(&d.attempt)),
            "{profile}"
        );
        assert!(
            profile[reallow..].contains(&quoted(&d.handoff)),
            "{profile}"
        );

        let plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        let args = plan.bwrap_args();
        let at = |flag: &str, path: &Path| {
            let path = path.display().to_string();
            args.windows(3)
                .position(|w| w[0] == flag && w[1] == path && w[2] == path)
                .unwrap_or_else(|| panic!("{flag} {path} missing: {args:?}"))
        };
        let root = at("--bind", &d.root);
        let workspace = at("--ro-bind", &d.workspace);
        let attempt = at("--bind", &d.attempt);
        assert!(root < workspace && workspace < attempt, "{args:?}");

        // Workspace-write protects only the router's state, re-allowing the
        // attempt and handoff directories inside it.
        let stage = Stage {
            sandbox: Some(Sandbox::WorkspaceWrite),
            ..stage
        };
        let plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        let metadata = d.workspace.join(".model-router");
        // On macOS $TMPDIR is writable, so the test config directory under
        // it is protected too.
        let config = canonical(&crate::config::config_dir());
        let protected: Vec<&PathBuf> = plan.protected.iter().filter(|p| **p != config).collect();
        assert_eq!(protected, vec![&metadata]);
        let args = plan.bwrap_args();
        let at = |flag: &str, path: &Path| {
            let path = path.display().to_string();
            args.windows(3)
                .position(|w| w[0] == flag && w[1] == path && w[2] == path)
                .unwrap_or_else(|| panic!("{flag} {path} missing: {args:?}"))
        };
        let workspace = at("--bind", &d.workspace);
        let protected = at("--ro-bind", &metadata);
        assert!(workspace < protected, "{args:?}");
        assert!(protected < at("--bind", &d.attempt), "{args:?}");
        assert!(protected < at("--bind", &d.handoff), "{args:?}");
    }

    #[test]
    fn a_symlinked_metadata_directory_refuses_workspace_write() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let workspace = root.join("work");
        let target = root.join("elsewhere/meta");
        let attempt = target.join("runs/r/01-a/attempt-001");
        let handoff = target.join("handoffs/r");
        for dir in [&workspace, &attempt, &handoff] {
            fs::create_dir_all(dir).unwrap();
        }
        std::os::unix::fs::symlink(&target, workspace.join(".model-router")).unwrap();
        let stage = Stage {
            sandbox: Some(Sandbox::WorkspaceWrite),
            ..Stage::default()
        };
        let plan = plan_with(
            &workflow(Sandbox::Off),
            &stage,
            &Paths {
                workspace: &workspace,
                attempt_dir: &workspace.join(".model-router/runs/r/01-a/attempt-001"),
                handoff_dir: &workspace.join(".model-router/handoffs/r"),
                program: "sh",
            },
            bwrap(),
            None,
        )
        .expect_err("the link could be swapped from inside the workspace");
        assert!(format!("{plan:#}").contains("symbolic link"), "{plan:#}");
        // Unsandboxed by `sandbox_fallback = "warn"`, it runs as before.
        let fallback = Stage {
            sandbox_fallback: SandboxFallback::Warn,
            ..stage
        };
        let plan = plan_with(
            &workflow(Sandbox::Off),
            &fallback,
            &Paths {
                workspace: &workspace,
                attempt_dir: &workspace.join(".model-router/runs/r/01-a/attempt-001"),
                handoff_dir: &workspace.join(".model-router/handoffs/r"),
                program: "sh",
            },
            Err("no backend".into()),
            None,
        )
        .unwrap()
        .unwrap();
        assert_eq!(plan.backend, None);
    }

    #[test]
    fn a_handoff_directory_replaced_by_a_link_is_refused() {
        let temp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let workspace = root.join("work");
        let attempt = workspace.join(".model-router/runs/r/01-a/attempt-002");
        let handoff = workspace.join(".model-router/handoffs/r");
        fs::create_dir_all(&attempt).unwrap();
        fs::create_dir_all(handoff.parent().unwrap()).unwrap();
        // As an earlier stage could leave it, pointing at the run's records.
        std::os::unix::fs::symlink(workspace.join(".model-router/runs/r"), &handoff).unwrap();
        for mode in [Sandbox::ReadOnly, Sandbox::WorkspaceWrite] {
            let stage = Stage {
                sandbox: Some(mode),
                ..Stage::default()
            };
            let error = plan_with(
                &workflow(Sandbox::Off),
                &stage,
                &Paths {
                    workspace: &workspace,
                    attempt_dir: &attempt,
                    handoff_dir: &handoff,
                    program: "sh",
                },
                bwrap(),
                None,
            )
            .expect_err("the link would grant the run's records");
            assert!(format!("{error:#}").contains("symbolic link"), "{error:#}");
            // Nothing to protect when the stage runs unsandboxed anyway.
            let fallback = Stage {
                sandbox_fallback: SandboxFallback::Warn,
                ..stage
            };
            let plan = plan_with(
                &workflow(Sandbox::Off),
                &fallback,
                &Paths {
                    workspace: &workspace,
                    attempt_dir: &attempt,
                    handoff_dir: &handoff,
                    program: "sh",
                },
                Err("no backend".into()),
                None,
            )
            .unwrap()
            .unwrap();
            assert_eq!(plan.backend, None);
        }
    }

    #[test]
    fn seatbelt_profile_denies_writes_outside_quoted_subpaths() {
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            sandbox_network: false,
            ..Stage::default()
        };
        let mut plan = plan_for(
            &d,
            &stage,
            Sandbox::Off,
            Ok((Backend::SandboxExec, PathBuf::from("/usr/bin/sandbox-exec"))),
        )
        .unwrap()
        .unwrap();
        assert!(!plan.private_tmp);
        plan.writable.push(PathBuf::from("/odd \"quoted\\\" dir"));
        let profile = plan.profile();
        assert!(profile.starts_with("(version 1)\n(allow default)\n(deny file-write*)"));
        assert!(profile.contains(&format!("(subpath \"{}\")", d.attempt.display())));
        assert!(
            profile.contains(r#"(subpath "/odd \"quoted\\\" dir")"#),
            "{profile}"
        );
        assert!(profile.contains("(subpath \"/private/tmp\")"));
        assert!(profile.contains("(deny network*)"));
        // The workspace is never in the allowed set (on macOS a temporary
        // workspace may appear later, as a protected path).
        let allowed = &profile[..profile.find("))\n").unwrap()];
        assert!(!allowed.contains(&format!("(subpath \"{}\")", d.workspace.display())));
        let (program, argv) = plan.wrap("claude", &["-p".into()]);
        assert_eq!(program, "/usr/bin/sandbox-exec");
        assert_eq!(argv[0], "-p");
        assert_eq!(argv[1], profile);
        assert_eq!(&argv[2..], ["claude", "-p"]);
    }

    #[test]
    fn a_delegating_turn_reaches_only_its_own_socket_and_token() {
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            sandbox_network: false,
            ..Stage::default()
        };
        let orch = canonical(&crate::delegation::broker::orch_socket_dir().unwrap());
        let (sock, token) = (orch.join("orch-1.sock"), orch.join("orch-1.token"));
        let mut plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        assert!(plan.hidden.contains(&orch), "{:?}", plan.hidden);
        plan.allow_orch(&sock, &token, Path::new("/usr/bin/mr"));
        let argv = plan.bwrap_args();
        let hide = argv
            .windows(2)
            .position(|w| w[0] == "--tmpfs" && w[1] == orch.display().to_string())
            .unwrap();
        let bind = argv
            .windows(2)
            .position(|w| w[0] == "--bind" && w[1] == sock.display().to_string())
            .unwrap();
        assert!(
            hide < bind,
            "the socket comes back after its directory is hidden"
        );
        assert!(
            argv.windows(2)
                .any(|w| w[0] == "--ro-bind" && w[1] == token.display().to_string())
        );
        let seatbelt = Plan {
            backend: Some(Backend::SandboxExec),
            ..plan
        };
        let profile = seatbelt.profile();
        let deny = profile.find("(deny network*)").unwrap();
        let allow = profile
            .find("(allow network-outbound (remote unix-socket")
            .unwrap();
        assert!(
            deny < allow,
            "Seatbelt's last matching rule wins: {profile}"
        );
        assert!(profile.contains(&format!(
            "(allow file-read-data (literal {}))",
            sbpl_string(&token.display().to_string())
        )));
    }

    #[test]
    fn stages_cannot_reach_terminal_host_sockets() {
        // Another run's host accepts keystrokes for a harness outside the
        // sandbox, so every existing socket directory is denied or hidden.
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let seatbelt = Ok((Backend::SandboxExec, PathBuf::from("/usr/bin/sandbox-exec")));
        let plan = plan_for(&d, &stage, Sandbox::Off, seatbelt)
            .unwrap()
            .unwrap();
        let mine = canonical(&crate::process::host::socket_dir().unwrap());
        let deny = format!(
            "(deny file-read-data file-write* network-outbound (subpath {}))",
            sbpl_string(&mine.display().to_string())
        );
        let profile = plan.profile();
        assert!(profile.contains(&deny), "{profile}");
        // Delegation sockets and token files are hidden the same way.
        let orch = canonical(&crate::delegation::broker::orch_socket_dir().unwrap());
        assert!(
            profile.contains(&format!(
                "(deny file-read-data file-write* network-outbound (subpath {}))",
                sbpl_string(&orch.display().to_string())
            )),
            "{profile}"
        );
        let parent = mine.parent().unwrap().display().to_string();
        let pinned = format!("(literal {})", sbpl_string(&parent));
        assert!(
            profile[profile.find(&deny).unwrap()..].contains(&pinned),
            "a writable parent could be renamed: {profile}"
        );
        // Under a private /tmp too, which later binds can re-expose.
        let plan = plan_for(&d, &stage, Sandbox::Off, bwrap())
            .unwrap()
            .unwrap();
        assert!(plan.hidden.contains(&mine), "{:?}", plan.hidden);
        // bubblewrap, end to end, with a socket directory a private /tmp
        // would not hide.
        let Ok((Backend::Bubblewrap, program)) = detect() else {
            return;
        };
        let mut plan = plan_for(&d, &stage, Sandbox::Off, Ok((Backend::Bubblewrap, program)))
            .unwrap()
            .unwrap();
        plan.private_tmp = false;
        let sockets = d.root.join("sockets");
        fs::create_dir(&sockets).unwrap();
        let socket = sockets.join("0123456789abcdef.sock");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let connect = |plan: &Plan| {
            let script = format!(
                "import socket; socket.socket(socket.AF_UNIX).connect({:?})",
                socket.display().to_string()
            );
            let (program, args) = plan.wrap("python3", &["-c".into(), script]);
            std::process::Command::new(program)
                .args(args)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        assert!(connect(&plan), "the probe itself must work");
        plan.hidden = vec![sockets.clone()];
        assert!(!connect(&plan), "a stage reached a terminal host's socket");
    }

    #[test]
    fn stages_cannot_reach_wsl_interop_sockets() {
        // On WSL a socket in /run/WSL starts Windows programs for whoever
        // connects: a read-only stage ran cmd.exe, which wrote to C:\.
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let interop = d.root.join("run/WSL");
        let plan = |stage: &Stage, detected: Detected| {
            plan_at(
                &workflow(Sandbox::Off),
                stage,
                &Paths {
                    workspace: &d.workspace,
                    attempt_dir: &d.attempt,
                    handoff_dir: &d.handoff,
                    program: "sh",
                },
                detected,
                Some(&d.home),
                &Host {
                    interop: &interop,
                    mounts: &[],
                    runtime: &[],
                    bus_address: b"",
                    tmp: Path::new("/tmp"),
                },
            )
            .unwrap()
            .unwrap()
        };
        let hides = |plan: &Plan| {
            let argv = plan.bwrap_args();
            let hide = argv
                .windows(2)
                .position(|w| w[0] == "--tmpfs" && w[1] == interop.display().to_string());
            // After every bind, or a later one would bring the sockets back.
            let last_bind = argv
                .iter()
                .rposition(|arg| arg.starts_with("--") && arg.contains("bind"));
            hide.is_some_and(|hide| last_bind.is_none_or(|bind| bind < hide))
        };
        // Not WSL: there is nothing to hide.
        assert!(!hides(&plan(&stage, bwrap())));
        // A link at that name must not hide where it leads.
        fs::create_dir(d.root.join("run")).unwrap();
        std::os::unix::fs::symlink(&d.home, &interop).unwrap();
        assert!(!hides(&plan(&stage, bwrap())));
        fs::remove_file(&interop).unwrap();
        fs::create_dir(&interop).unwrap();
        let hiding = plan(&stage, bwrap());
        assert!(hides(&hiding), "{:?}", hiding.bwrap_args());
        // A stage that runs unsandboxed has no mounts to hide it with.
        let unsandboxed = Stage {
            sandbox_fallback: SandboxFallback::Warn,
            ..stage.clone()
        };
        assert!(
            plan(&unsandboxed, Err("no backend".into()))
                .hidden
                .is_empty()
        );
        // bubblewrap, end to end: the socket is there until the plan hides it.
        let Ok((Backend::Bubblewrap, program)) = detect() else {
            return;
        };
        let socket = interop.join("2_interop");
        let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let connect = |plan: &Plan| {
            let script = format!(
                "import socket; socket.socket(socket.AF_UNIX).connect({:?})",
                socket.display().to_string()
            );
            let (program, args) = plan.wrap("python3", &["-c".into(), script]);
            std::process::Command::new(program)
                .args(args)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        // Without the private /tmp, which would hide this test's directory.
        let mut hiding = plan(&stage, Ok((Backend::Bubblewrap, program)));
        hiding.private_tmp = false;
        let mut exposed = hiding.clone();
        exposed.hidden.retain(|dir| *dir != interop);
        assert!(connect(&exposed), "the probe itself must work");
        assert!(!connect(&hiding), "a stage reached a WSL interop socket");
    }

    #[test]
    fn mount_aliases_follow_the_mount_table() {
        let aliases = |table: &str, dir: &str| -> Vec<String> {
            mount_aliases(table.as_bytes(), Path::new(dir))
                .iter()
                .map(|p| p.display().to_string())
                .collect()
        };
        // WSLg: the runtime directory's tmpfs is mounted twice.
        let wslg = "\
20 1 8:32 / / rw,relatime - ext4 /dev/sdc rw
27 20 0:23 / /run rw,nosuid - tmpfs none rw
93 20 0:93 / /mnt/wslg/run/user/1000 rw,nosuid - tmpfs tmpfs rw
94 27 0:93 / /run/user/1000 rw,nosuid - tmpfs tmpfs rw
";
        assert_eq!(
            aliases(wslg, "/run/user/1000/model-router"),
            ["/mnt/wslg/run/user/1000/model-router"]
        );
        assert_eq!(
            aliases(wslg, "/mnt/wslg/run/user/1000/model-router"),
            ["/run/user/1000/model-router"]
        );
        // /run itself is another filesystem, mounted once.
        assert!(aliases(wslg, "/run/WSL").is_empty());
        // A subdirectory mounted elsewhere, in both directions; a mount of
        // an unrelated subdirectory, or of another device, is no alias.
        let subdirectory = "\
20 1 8:1 / / rw - ext4 /dev/root rw
27 20 0:23 / /run rw - tmpfs tmpfs rw
39 20 0:23 /user/7 /srv/run\\040time rw - tmpfs tmpfs rw
40 20 0:23 /lock /srv/lock rw - tmpfs tmpfs rw
41 20 0:24 / /srv/other rw - tmpfs tmpfs rw
";
        assert_eq!(
            aliases(subdirectory, "/run/user/7/model-router"),
            ["/srv/run time/model-router"]
        );
        assert_eq!(
            aliases(subdirectory, "/srv/run time/model-router"),
            ["/run/user/7/model-router"]
        );
        // Of two mounts at one point, the last listed holds the directory.
        let stacked = "\
20 1 8:1 / / rw - ext4 /dev/root rw
27 20 0:23 / /run rw - tmpfs tmpfs rw
28 20 0:23 / /srv/under rw - tmpfs tmpfs rw
29 27 0:29 / /run rw - tmpfs tmpfs rw
";
        assert!(aliases(stacked, "/run/model-router").is_empty());
        assert!(aliases("", "/run/user/7/model-router").is_empty());
        assert!(aliases("garbage\n1 2\n", "/run/user/7/model-router").is_empty());
    }

    #[test]
    fn stages_cannot_reach_hidden_sockets_through_another_mount() {
        // Under WSLg /mnt/wslg/run/user/<uid> is the runtime directory
        // again, so a terminal host's sockets had a path nothing hid.
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let sockets = d.root.join("run/WSL");
        fs::create_dir_all(&sockets).unwrap();
        let plan = |table: String| {
            plan_at(
                &workflow(Sandbox::Off),
                &stage,
                &Paths {
                    workspace: &d.workspace,
                    attempt_dir: &d.attempt,
                    handoff_dir: &d.handoff,
                    program: "sh",
                },
                bwrap(),
                Some(&d.home),
                &Host {
                    interop: &sockets,
                    mounts: table.as_bytes(),
                    runtime: &[],
                    bus_address: b"",
                    tmp: Path::new("/tmp"),
                },
            )
            .unwrap()
            .unwrap()
        };
        let escaped = |path: &Path| path.display().to_string().replace(' ', "\\040");
        // A mount table naming a directory that is not the hidden one
        // (stale, or covered by a later mount) hides nothing more.
        let elsewhere = d.home.join("mounted");
        fs::create_dir_all(elsewhere.join("WSL")).unwrap();
        let table = format!(
            "1 0 8:1 / / rw - ext4 /dev/root rw\n2 1 8:1 {} {} rw - ext4 /dev/root rw\n",
            escaped(sockets.parent().unwrap()),
            escaped(&elsewhere),
        );
        let hidden = plan(table).hidden;
        assert!(hidden.contains(&sockets), "{hidden:?}");
        assert!(!hidden.contains(&elsewhere.join("WSL")), "{hidden:?}");
        // /proc/self/root is the root directory again: a second path to
        // the same directory without a mount, which a test cannot make.
        if !cfg!(target_os = "linux") {
            return;
        }
        let table = "1 0 8:1 / / rw - ext4 /dev/root rw\n2 1 8:1 / /proc/self/root rw - ext4 /dev/root rw\n";
        let alias = Path::new("/proc/self/root").join(sockets.strip_prefix("/").unwrap());
        let plan = plan(table.to_owned());
        assert!(plan.hidden.contains(&alias), "{:?}", plan.hidden);
        let argv = plan.bwrap_args();
        let hide = argv
            .windows(2)
            .position(|w| w[0] == "--tmpfs" && w[1] == alias.display().to_string())
            .expect("the second path is hidden");
        let last_bind = argv
            .iter()
            .rposition(|arg| arg.starts_with("--") && arg.contains("bind"));
        assert!(last_bind.is_none_or(|bind| bind < hide), "{argv:?}");
    }

    #[test]
    fn bus_sockets_reads_d_bus_addresses() {
        let sockets = |address: &str| -> Vec<String> {
            bus_sockets(address.as_bytes())
                .iter()
                .map(|p| p.display().to_string())
                .collect()
        };
        assert_eq!(sockets("unix:path=/run/user/7/bus"), ["/run/user/7/bus"]);
        // Several servers, other keys, and escaped bytes.
        assert_eq!(
            sockets("unix:guid=01ab,path=/tmp/dbus%2Dab%20c;tcp:host=h,port=1;unix:path=/x,guid=2"),
            ["/tmp/dbus-ab c", "/x"]
        );
        // Nothing a mount can cover.
        for address in [
            "",
            "unix:abstract=/tmp/dbus-ab",
            "unix:path=relative",
            "autolaunch:",
        ] {
            assert!(sockets(address).is_empty(), "{address}");
        }
    }

    #[test]
    fn stages_cannot_reach_the_session_bus() {
        // The systemd user manager runs commands for whoever asks, on the
        // session bus (`systemd-run --user`) and on its own socket
        // (`systemctl --user`): a read-only stage ran a command outside its
        // sandbox through each. Covering only one leaves the other.
        use std::os::unix::net::UnixListener;
        let d = dirs();
        let runtime = d.root.join("run/user/7");
        let (bus, systemd) = (runtime.join("bus"), runtime.join("systemd"));
        // A second bus, known only from the address.
        let other = d.root.join("other bus");
        fs::create_dir_all(&systemd).unwrap();
        let _listeners =
            [&bus, &systemd.join("private"), &other].map(|path| UnixListener::bind(path).unwrap());
        let address = format!(
            "unix:path={},guid=01ab",
            other.display().to_string().replace(' ', "%20")
        );
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let plan = |stage: &Stage, detected: Detected, runtime: &Path, mounts: &str| {
            plan_at(
                &workflow(Sandbox::Off),
                stage,
                &Paths {
                    workspace: &d.workspace,
                    attempt_dir: &d.attempt,
                    handoff_dir: &d.handoff,
                    program: "sh",
                },
                detected,
                Some(&d.home),
                &Host {
                    interop: &d.root.join("no interop"),
                    mounts: mounts.as_bytes(),
                    runtime: &[runtime.to_path_buf()],
                    bus_address: address.as_bytes(),
                    tmp: Path::new("/tmp"),
                },
            )
            .unwrap()
            .unwrap()
        };
        let hiding = plan(&stage, bwrap(), &runtime, "");
        assert_eq!(hiding.masked, [other.clone(), bus.clone()]);
        assert!(hiding.hidden.contains(&systemd), "{:?}", hiding.hidden);
        assert!(!hiding.session_bus && !hiding.describe().contains("session bus"));
        // Each socket is covered after every grant and before the hidden
        // directories; the systemd directory is hidden after every bind.
        let argv = hiding.bwrap_args();
        let covers: Vec<usize> = [&bus, &other]
            .iter()
            .map(|socket| {
                argv.windows(3)
                    .position(|w| {
                        w[0] == "--ro-bind"
                            && w[1] == "/dev/null"
                            && w[2] == socket.display().to_string()
                    })
                    .expect("the socket is covered")
            })
            .collect();
        let last_grant = argv
            .windows(3)
            .rposition(|w| w[0].contains("bind") && w[1] != "/dev/null" && w[1] == w[2])
            .unwrap();
        let hide = argv
            .windows(2)
            .position(|w| w[0] == "--tmpfs" && w[1] == systemd.display().to_string())
            .expect("the systemd directory is hidden");
        assert!(
            covers
                .iter()
                .all(|&cover| last_grant < cover && cover < hide),
            "{argv:?}"
        );
        // A stage that asks keeps both, and its plan says so.
        let keeps = Stage {
            sandbox_session_bus: true,
            ..stage.clone()
        };
        let keeping = plan(&keeps, bwrap(), &runtime, "");
        assert!(keeping.masked.is_empty() && !keeping.hidden.contains(&systemd));
        assert!(keeping.session_bus && keeping.describe().ends_with(", session bus"));
        // Seatbelt has no mounts to hide them with, and an unsandboxed
        // stage has nothing.
        let seatbelt = plan(
            &stage,
            Ok((Backend::SandboxExec, PathBuf::from("/usr/bin/sandbox-exec"))),
            &runtime,
            "",
        );
        assert!(seatbelt.masked.is_empty() && !seatbelt.hidden.contains(&systemd));
        let unsandboxed = Stage {
            sandbox_fallback: SandboxFallback::Warn,
            ..stage.clone()
        };
        let unsandboxed = plan(&unsandboxed, Err("no backend".into()), &runtime, "");
        assert!(unsandboxed.masked.is_empty() && unsandboxed.hidden.is_empty());
        // Only a socket is covered, and a link named `systemd` does not
        // hide where it leads.
        let plain = d.root.join("run/user/8");
        fs::create_dir_all(&plain).unwrap();
        fs::write(plain.join("bus"), "").unwrap();
        std::os::unix::fs::symlink(&d.home, plain.join("systemd")).unwrap();
        let nothing = plan(&stage, bwrap(), &plain, "");
        assert_eq!(nothing.masked, std::slice::from_ref(&other));
        assert!(!nothing.hidden.iter().any(|dir| dir.starts_with(&plain)));
        // A second mount of the runtime directory (WSLg) is another path to
        // both. /proc/self/root is the root directory again: a second path
        // without a mount, which a test cannot make.
        if cfg!(target_os = "linux") {
            let table = "1 0 8:1 / / rw - ext4 /dev/root rw\n2 1 8:1 / /proc/self/root rw - ext4 /dev/root rw\n";
            let again =
                |path: &Path| Path::new("/proc/self/root").join(path.strip_prefix("/").unwrap());
            let twice = plan(&stage, bwrap(), &runtime, table);
            assert!(twice.masked.contains(&again(&bus)), "{:?}", twice.masked);
            assert!(
                twice.hidden.contains(&again(&systemd)),
                "{:?}",
                twice.hidden
            );
        }
        // bubblewrap, end to end: each socket answers until the plan hides it.
        let Ok((Backend::Bubblewrap, program)) = detect() else {
            return;
        };
        let connects = |plan: &Plan, socket: &Path| {
            let script = format!(
                "import socket; socket.socket(socket.AF_UNIX).connect({:?})",
                socket.display().to_string()
            );
            let (program, args) = plan.wrap("python3", &["-c".into(), script]);
            std::process::Command::new(program)
                .args(args)
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        };
        // Without the private /tmp, which would hide this test's directory.
        let detected = || Ok((Backend::Bubblewrap, program.clone()));
        let mut hiding = plan(&stage, detected(), &runtime, "");
        let mut keeping = plan(&keeps, detected(), &runtime, "");
        hiding.private_tmp = false;
        keeping.private_tmp = false;
        for socket in [&bus, &systemd.join("private"), &other] {
            assert!(connects(&keeping, socket), "the probe itself must work");
            assert!(!connects(&hiding, socket), "a stage reached {socket:?}");
        }
    }

    #[test]
    fn the_private_tmp_empties_other_mounts_of_tmp() {
        // WSLg mounts the distribution's root at /mnt/wslg/distro, where
        // the real /tmp showed under the private one: a session bus socket
        // in it answered a read-only stage.
        if !cfg!(target_os = "linux") {
            return;
        }
        let d = dirs();
        let stage = Stage {
            sandbox: Some(Sandbox::ReadOnly),
            ..Stage::default()
        };
        let tmp = d.root.join("tmp");
        let stale = d.home.join("mounted");
        fs::create_dir_all(&tmp).unwrap();
        fs::create_dir_all(stale.join(tmp.strip_prefix("/").unwrap())).unwrap();
        // /proc/self/root is the root directory again (a second path a
        // test can make); the other entry names a directory that is not
        // this one.
        let table = format!(
            "1 0 8:1 / / rw - ext4 /dev/root rw\n2 1 8:1 / /proc/self/root rw - ext4 /dev/root rw\n3 1 8:1 / {} rw - ext4 /dev/root rw\n",
            stale.display().to_string().replace(' ', "\\040"),
        );
        let plan = |detected: Detected| {
            plan_at(
                &workflow(Sandbox::Off),
                &stage,
                &Paths {
                    workspace: &d.workspace,
                    attempt_dir: &d.attempt,
                    handoff_dir: &d.handoff,
                    program: "sh",
                },
                detected,
                Some(&d.home),
                &Host {
                    interop: &d.root.join("no interop"),
                    mounts: table.as_bytes(),
                    runtime: &[],
                    bus_address: b"",
                    tmp: &tmp,
                },
            )
            .unwrap()
            .unwrap()
        };
        let alias = Path::new("/proc/self/root").join(tmp.strip_prefix("/").unwrap());
        let private = plan(bwrap());
        assert_eq!(private.tmp_aliases, std::slice::from_ref(&alias));
        // Emptied with /tmp, before the binds that put paths back.
        let argv = private.bwrap_args();
        let empty = argv
            .windows(2)
            .position(|w| w[0] == "--tmpfs" && w[1] == alias.display().to_string())
            .expect("the second path is emptied");
        assert_eq!(&argv[empty - 2..empty], ["--tmpfs", "/tmp"]);
        let first_bind = argv
            .iter()
            .skip(3)
            .position(|arg| arg.contains("bind"))
            .map(|at| at + 3);
        assert!(first_bind.is_none_or(|bind| empty < bind), "{argv:?}");
        // Seatbelt has no private /tmp.
        let seatbelt = plan(Ok((
            Backend::SandboxExec,
            PathBuf::from("/usr/bin/sandbox-exec"),
        )));
        assert!(seatbelt.tmp_aliases.is_empty());
    }
}

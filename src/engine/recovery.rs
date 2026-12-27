use super::*;
use crate::storage::same_entry;

/// Stops harness process groups left by an mr process that died while they
/// ran (no PR_SET_PDEATHSIG outside Linux, and background children survive
/// it everywhere), so a retry never runs two agents on one workspace. Holding
/// both locks means no live router owns them. Process group IDs are not
/// reused while any member lives; a stale ID whose group is gone is ignored.
/// A live group is stopped only if it is provably the recorded one (see
/// `process::group::verify`): after a reboot or a long gap its ID may name
/// one of the user's own groups, which is left running with a message. It
/// may as well still be the run's harness, so the run keeps it in
/// `retained_groups`, and `refuse_unproven` stops any launch while it is
/// alive. Retained groups that have ended, or can now be proven and are
/// stopped, are forgotten here without a word.
pub(super) fn stop_orphans(run: &mut Run, emit: &mut impl FnMut(Event)) -> Result<()> {
    let retained = std::mem::take(&mut run.retained_groups);
    let mut kept = Vec::new();
    for group in &retained {
        // Reported when it was retained; `refuse_unproven` names it again.
        let alive = match process::group::verify(group) {
            process::Verdict::Unverified(_) => true,
            process::Verdict::Ours => stop_recorded(group, "an interrupted execution", emit),
            process::Verdict::Gone | process::Verdict::Reused => false,
        };
        if alive {
            kept.push(group.clone());
        }
    }
    let mut groups = std::mem::take(&mut run.orphan_groups);
    // A harness in its own terminal host is not orphaned: mr reattaches.
    // After accepting its handoff, any recorded group is post-stage work.
    let detached = detached_terminal(run)
        .filter(|socket| socket.exists() && run.pending_terminal_finish().is_none())
        .map(|_| run.cursor);
    for (index, state) in run.stages.iter_mut().enumerate() {
        let kept = state
            .attempts
            .len()
            .checked_sub(1)
            .filter(|_| detached == Some(index));
        let candidates = state
            .fan_out
            .iter_mut()
            .flat_map(|f| &mut f.candidates)
            .flat_map(|c| &mut c.attempts);
        for (number, attempt) in state.attempts.iter_mut().enumerate() {
            if Some(number) == kept {
                continue;
            }
            if let Some(group) = attempt.take_group() {
                groups.push(group);
            }
        }
        for attempt in candidates {
            if let Some(group) = attempt.take_group() {
                groups.push(group);
            }
        }
        // Delegated tasks' turns run in their own groups.
        for turn in state
            .attempts
            .iter_mut()
            .flat_map(|a| &mut a.tasks)
            .flat_map(|t| &mut t.turns)
        {
            if let Some(group) = turn.take_group() {
                groups.push(group);
            }
        }
    }
    // Groups a scheduler worker started but the run never recorded.
    let journal = SpawnJournal::new(run);
    groups.extend(journal.read());
    for group in &groups {
        let alive = stop_recorded(group, "an interrupted execution", emit);
        if alive && kept.iter().all(|g| g.pgid != group.pgid) {
            kept.push(group.clone());
        }
    }
    let changed = !groups.is_empty() || kept != retained;
    run.retained_groups = kept;
    if changed {
        run.persist()?;
    }
    // Only now: an mr that dies while stopping them leaves the journal for
    // the next one, as run.json keeps the groups it recorded until saved.
    journal.clear();
    Ok(())
}

/// Refuses to launch anything for `run` while a group recovery left running
/// (`stop_orphans`) is alive: it may be one of the run's harnesses, still
/// editing the workspace. A run also waits for groups other runs left in
/// its checkout. Names each group, why it could not be
/// proven, and how to stop it or, if it is something else, release it.
pub fn refuse_unproven(run: &Run) -> Result<()> {
    let checkout = storage::git_worktree_root(&run.workspace);
    refuse_unproven_locked(run, checkout.as_deref())
}

pub(super) fn refuse_unproven_locked(run: &Run, checkout: Option<&Path>) -> Result<()> {
    let mut alive = unproven(&run.id, &run.retained_groups);
    alive.extend(unproven_in_checkout(
        &run.workspace,
        &run.project,
        Some(&run.id),
        checkout,
    ));
    refuse(&format!("run {}", run.id), &alive)
}

/// Refuses to start a run in `project`'s own checkout while a group
/// recovery left running for a run there is alive; see `refuse_unproven`.
pub fn refuse_unproven_in_checkout(project: &Path) -> Result<()> {
    let checkout = storage::git_worktree_root(project);
    refuse(
        "a new run in this checkout",
        &unproven_in_checkout(project, project, None, checkout.as_deref()),
    )
}

/// Refuses to launch anything for `run` while `run` itself holds an unproven
/// surviving group in `retained_groups`.
pub(crate) fn refuse_own_unproven(run: &Run) -> Result<()> {
    refuse(
        &format!("run {}", run.id),
        &unproven(&run.id, &run.retained_groups),
    )
}

/// Lines naming each of `groups`, retained by run `id`, still alive.
pub(super) fn unproven(id: &str, groups: &[process::Group]) -> Vec<String> {
    groups
        .iter()
        .filter_map(|group| {
            let pgid = group.pgid;
            let why = match process::group::verify(group) {
                process::Verdict::Unverified(why) => why,
                process::Verdict::Ours => "it is still the run's and outlived SIGKILL",
                process::Verdict::Gone | process::Verdict::Reused => return None,
            };
            Some(format!(
                "  process group {pgid}: {why}. Left by run {id}. Stop it with \
                 `kill -TERM -- -{pgid}`, or if it belongs to something else, release it with \
                 `model-router resume {id} --release-groups`"
            ))
        })
        .collect()
}

#[derive(Deserialize)]
struct RetainedMeta {
    version: u32,
    id: String,
    project: PathBuf,
    workspace: PathBuf,
    directory: PathBuf,
    worktree: bool,
    execution_checkout: Option<PathBuf>,
    #[serde(default)]
    retained_groups: Vec<process::Group>,
}

/// Check the checkout the harness will use, regardless of where it saves history.
fn unproven_in_checkout(
    workspace: &Path,
    project: &Path,
    except: Option<&str>,
    checkout: Option<&Path>,
) -> Vec<String> {
    let canonical = fs::canonicalize(project).ok();
    let project = canonical.as_deref().unwrap_or(project);
    let canonical_workspace = fs::canonicalize(workspace).ok();
    let workspace = canonical_workspace.as_deref().unwrap_or(workspace);
    let root = checkout.map_or_else(
        || workspace.to_owned(),
        |checkout| fs::canonicalize(checkout).unwrap_or_else(|_| checkout.to_owned()),
    );
    // The selected workspace is reachable even if an ancestor can't be
    // listed. Check it directly before searching for sibling histories.
    let mut lines = unproven_in_project(workspace, project, except, &root, true);
    // A router-created worktree has one owning record outside the checkout.
    if let Some(worktrees) = root.parent()
        && let Some(owner) = worktrees.parent().and_then(Path::parent)
        && (worktrees.ends_with(".model-router/worktrees")
            || same_entry(worktrees, &owner.join(".model-router/worktrees")))
        && let Some(id) = root
            .file_name()
            .and_then(|name| name.to_str())
            .map(str::to_ascii_lowercase)
        && !(owner == project && except == Some(id.as_str()))
        && let Ok(runs) = fs::canonicalize(owner.join(".model-router/runs"))
    {
        // Router-generated IDs are lowercase. An alternate spelling only
        // matches when the filesystem resolves it to the same worktree.
        let workspace = owner.join(".model-router/worktrees").join(&id);
        if workspace == root || same_entry(&workspace, &root) {
            lines.extend(unproven_in_record(
                &runs, owner, &id, &workspace, project, &root, true,
            ));
        }
    }
    if checkout.is_none() {
        return lines;
    }
    let discovery =
        std::env::var_os("GIT_WORK_TREE").is_none() && std::env::var_os("GIT_DIR").is_none();
    // Walk real directories, not Git internals or other router artifacts.
    // A saved checkout can differ from today's Git discovery.
    let mut pending = vec![(root.clone(), true)];
    while let Some((dir, mut legacy_matches)) = pending.pop() {
        if legacy_matches && dir != root && discovery {
            // For legacy records, recognize ordinary nested repos without
            // running Git on metadata in a directory the user did not select.
            let marker = dir.join(".git");
            let nested = match fs::metadata(&marker) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Ok(meta) if meta.is_file() => true,
                _ => {
                    marker.join("HEAD").is_file()
                        && marker.join("objects").is_dir()
                        && marker.join("refs").is_dir()
                }
            };
            legacy_matches = !nested;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut has_history = false;
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name == ".model-router"
                || (name.eq_ignore_ascii_case(".model-router")
                    && same_entry(&dir.join(".model-router"), &entry.path()))
            {
                has_history = true;
            } else if name != ".git" && entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push((entry.path(), legacy_matches));
            }
        }
        if has_history && dir != workspace {
            lines.extend(unproven_in_project(
                &dir,
                project,
                except,
                &root,
                legacy_matches,
            ));
        }
    }
    lines
}

fn unproven_in_project(
    project: &Path,
    current: &Path,
    except: Option<&str>,
    checkout: &Path,
    legacy_matches: bool,
) -> Vec<String> {
    // The router accepts relocated history. Open records beneath the resolved
    // runs directory, then verify their owner before using their groups.
    let Ok(runs) = fs::canonicalize(project.join(".model-router/runs")) else {
        return vec![];
    };
    let Ok(items) = fs::read_dir(&runs) else {
        return vec![];
    };
    let mut lines = Vec::new();
    for item in items.flatten() {
        if !item.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink()) {
            continue;
        }
        let id = item.file_name();
        let Some(id) = id.to_str() else { continue };
        // IDs are generated lowercase, but a case-insensitive filesystem
        // can list a different spelling for the same run directory.
        let lowercase = id.to_ascii_lowercase();
        let id = if lowercase != id && same_entry(&runs.join(&lowercase), &item.path()) {
            lowercase.as_str()
        } else {
            id
        };
        if project == current && except == Some(id) {
            continue;
        }
        lines.extend(unproven_in_record(
            &runs,
            project,
            id,
            project,
            current,
            checkout,
            legacy_matches,
        ));
    }
    lines
}

fn unproven_in_record(
    runs: &Path,
    owner: &Path,
    id: &str,
    workspace: &Path,
    current: &Path,
    checkout: &Path,
    legacy_matches: bool,
) -> Vec<String> {
    if storage::run_dir(owner, id).is_err() {
        return vec![];
    }
    let Ok(directory) = fs::canonicalize(runs.join(id)) else {
        return vec![];
    };
    // Accept a renamed record linked within its own run directory. Keep
    // the nonblocking, regular-file check on the resolved path.
    let Ok(record_path) = fs::canonicalize(directory.join("run.json")) else {
        return vec![];
    };
    let ancestor = if record_path.starts_with(&directory) {
        Some(directory.as_path())
    } else {
        // Some Unix realpath implementations preserve case aliases. Only
        // accept another spelling when it is the same directory entry.
        record_path
            .ancestors()
            .skip(1)
            .find(|parent| same_entry(parent, &directory))
    };
    let Some(relative) = ancestor.and_then(|base| record_path.strip_prefix(base).ok()) else {
        return vec![];
    };
    let Ok(file) = storage::open_beneath(&directory, relative) else {
        return vec![];
    };
    // Read the source of truth: a crash between atomic saves can leave an
    // empty summary beside a newer run record of the same size. Recovery
    // never replays attempts here; damaged attempt data cannot make a live
    // group safe to ignore when the record's owner and checkout still match.
    let Ok(run) = serde_json::from_reader::<_, RetainedMeta>(io::BufReader::new(file)) else {
        return vec![];
    };
    if run.retained_groups.is_empty() || run.version != 1 || run.id != id {
        return vec![];
    }
    let saved_base = run.project.join(".model-router");
    let saved_workspace = if run.worktree {
        saved_base.join("worktrees").join(id)
    } else {
        run.project.clone()
    };
    if run.directory != saved_base.join("runs").join(id)
        || run.workspace != saved_workspace
        || !fs::canonicalize(&run.project)
            .is_ok_and(|path| path == owner || same_entry(&path, owner))
    {
        return vec![];
    }
    let matches_layout = if run.worktree {
        owner.join(".model-router/worktrees").join(id) == workspace
    } else {
        owner == workspace
    };
    let matches_checkout =
        run.execution_checkout
            .as_deref()
            .map_or(matches_layout && legacy_matches, |saved| {
                saved == checkout
                    || fs::canonicalize(saved)
                        .is_ok_and(|path| path == checkout || same_entry(&path, checkout))
            });
    if !(matches_checkout || (matches_layout && workspace == current)) {
        return vec![];
    }
    let mut lines = unproven(id, &run.retained_groups);
    if owner != current {
        for line in &mut lines {
            line.push_str(&format!(" (run saved under {owner:?}; run resume there)"));
        }
    }
    lines
}

pub(super) fn refuse(what: &str, alive: &[String]) -> Result<()> {
    if alive.is_empty() {
        return Ok(());
    }
    bail!(
        "Not launching a harness for {what}: a harness an earlier mr started may still be \
         running in its workspace, and recovery could not prove these groups are it:\n{}",
        alive.join("\n")
    )
}

/// Forgets the groups recovery left running for `run` (see `stop_orphans`),
/// without signalling them, once the user has checked they are not its
/// harnesses. Returns them.
pub fn release_groups(run: &mut Run) -> Result<Vec<process::Group>> {
    let _lock = storage::lock_wait(&run.directory.join("run.lock"), LOCK_WAIT)?;
    run.check_revision()?;
    let released = std::mem::take(&mut run.retained_groups);
    if !released.is_empty()
        && let Err(err) = run.persist()
    {
        run.retained_groups = released;
        return Err(err);
    }
    Ok(released)
}

/// Stops `group`, recorded by `left_by`, if it is provably still that group,
/// and says what it did. Returns whether it is alive afterwards and may
/// still be that group: one it cannot prove is left running, and so is one
/// whose leader exited on SIGTERM leaving a member that proves nothing (no
/// SIGKILL then) or that outlived SIGKILL.
pub(super) fn stop_recorded(
    group: &process::Group,
    left_by: &str,
    emit: &mut impl FnMut(Event),
) -> bool {
    let pgid = group.pgid;
    match process::group::verify(group) {
        process::Verdict::Gone => false,
        process::Verdict::Ours => {
            emit(Event::Output(format!(
                "Stopping process group {pgid} left running by {left_by}\n"
            )));
            match process::group::end_recorded(group, process::GRACE) {
                process::Verdict::Gone | process::Verdict::Reused => false,
                process::Verdict::Unverified(why) => {
                    emit(Event::Output(format!(
                        "Process group {pgid} is still running after SIGTERM, but {why}, so it \
                         was not killed. If it is the one {left_by} left, stop it with \
                         `kill -KILL -- -{pgid}`\n"
                    )));
                    true
                }
                process::Verdict::Ours => {
                    emit(Event::Output(format!(
                        "Process group {pgid} is still running after SIGKILL\n"
                    )));
                    true
                }
            }
        }
        process::Verdict::Reused => {
            emit(Event::Output(format!(
                "Not stopping process group {pgid}: another process now has that ID\n"
            )));
            false
        }
        process::Verdict::Unverified(why) => {
            emit(Event::Output(format!(
                "Left process group {pgid} running: {why}, so it may not be the one {left_by} \
                 left. If it is, stop it with `kill -TERM -- -{pgid}`\n"
            )));
            true
        }
    }
}

/// Clean up an interrupted execution before checking replay approval. Recovery
/// must stop surviving work even when revocation refuses another launch.
/// Refuses, before any command changes the run, while a harness group it
/// could not stop may still be running (`refuse_unproven`).
pub fn authorize_replay(
    run: &mut Run,
    explicit: Option<&Path>,
    mut emit: impl FnMut(Event),
) -> Result<()> {
    // Its terminal host holds the locks. Reattaching needs no approval to
    // show, stop, or end the harness, and checks it before running the
    // stage's checks; this only lets a selected config approve a run that
    // has no receipt yet.
    if detached_terminal(run).is_some() {
        let _ = crate::trust::authorize_run_config(run, explicit);
        return Ok(());
    }
    let (_locks, checkout) = lock_run(run)?;
    run.check_revision()?;
    stop_orphans(run, &mut emit)?;
    refuse_unproven_locked(run, checkout.as_deref())?;
    crate::trust::authorize_run_config(run, explicit)
}

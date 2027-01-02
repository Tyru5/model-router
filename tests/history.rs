mod common;

use common::{drive, fixture, stage};
use model_router::{
    config::{Role, Settings},
    engine::{self, Action, Run, Status},
    history::{self, Criteria, Entry, StatusFilter},
    storage,
};
use std::{fs, path::Path, process::Command};

fn create(dir: &Path, settings: &Settings, task: &str) -> Run {
    Run::create(dir, settings, &settings.workflows[0], task.into(), false).unwrap()
}

fn summary(entry: &Entry) -> &history::RunSummary {
    match entry {
        Entry::Summary(summary) => summary,
        Entry::Damaged { error, .. } => panic!("damaged: {error}"),
    }
}

fn cli(dir: &Path, settings: &Settings, args: &[&str]) -> (bool, String) {
    let config = dir.join("config.toml");
    settings.save(&config).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_model-router"))
        .arg("-C")
        .arg(dir)
        .arg("--config")
        .arg(&config)
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    (output.status.success(), text)
}

#[test]
fn listing_reads_summaries_without_run_json() {
    let (dir, _, mut run) = fixture(vec![stage("research", Role::Research)]);
    assert_eq!(drive(&mut run), Action::Complete);
    let saved: history::RunSummary =
        storage::read_json(&run.directory.join("summary.json")).unwrap();
    let run_bytes = fs::metadata(run.directory.join("run.json")).unwrap().len();
    assert_eq!(saved.run_bytes, Some(run_bytes));
    assert_eq!(saved.revision, run.revision);
    let listed = history::RunSummary {
        run_bytes: None,
        ..saved.clone()
    };
    assert_eq!(listed, history::RunSummary::from(&run));
    assert_eq!(saved.status, Status::Complete);
    assert_eq!((saved.enabled_stages, saved.complete_stages), (1, 1));
    assert_eq!(saved.attempts, 1);
    assert!(saved.task.starts_with("Original task"));
    // Old runs without summary.json still list from run.json.
    fs::remove_file(run.directory.join("summary.json")).unwrap();
    let entries = history::list(dir.path()).unwrap();
    assert_eq!(summary(&entries[0]), &listed);
    assert!(
        !run.directory.join("summary.json").exists(),
        "listing wrote"
    );
    // With a summary, run.json is only checked for the size it recorded.
    run.persist().unwrap();
    let entries = history::list(dir.path()).unwrap();
    assert_eq!(summary(&entries[0]).revision, run.revision);
    // Listed tasks are excerpts without terminal controls whatever the
    // summary says: the TUI draws them as they are.
    let path = run.directory.join("summary.json");
    let mut raw: history::RunSummary = storage::read_json(&path).unwrap();
    raw.task = "\x1b]0;title\x07\x1b[31mred\x1b[0m task\nsecond line".into();
    storage::write_json(&path, &raw).unwrap();
    assert_eq!(
        summary(&history::list(dir.path()).unwrap()[0]).task,
        "red task"
    );
    // A run.json that broke after its summary was saved lists as damaged.
    fs::write(run.directory.join("run.json"), "{").unwrap();
    let entries = history::list(dir.path()).unwrap();
    assert!(matches!(&entries[0], Entry::Damaged { id, .. } if *id == run.id));
    // Loading on demand reports the broken record.
    assert!(engine::load(dir.path(), &run.id).is_err());
    assert!(engine::history(dir.path()).unwrap().is_empty());
}

#[test]
fn full_history_orders_by_record_timestamps_then_ids() {
    let (dir, settings, run) = fixture(vec![stage("research", Role::Research)]);
    let mut runs = [
        run,
        create(dir.path(), &settings, "Second"),
        create(dir.path(), &settings, "Third"),
    ];
    runs.sort_by(|a, b| a.id.cmp(&b.id));
    let time = runs[0].created_at;
    for (i, run) in runs.iter_mut().enumerate() {
        run.created_at = time + chrono::Duration::seconds(i64::from(i == 0));
        run.persist().unwrap();
        let path = run.directory.join("summary.json");
        let mut summary: history::RunSummary = storage::read_json(&path).unwrap();
        summary.created_at = time + chrono::Duration::seconds(i as i64 + 2);
        storage::write_json(&path, &summary).unwrap();
    }
    let ids =
        |order: &[usize]| -> Vec<&str> { order.iter().map(|&i| runs[i].id.as_str()).collect() };
    assert_eq!(
        history::list(dir.path())
            .unwrap()
            .iter()
            .map(Entry::id)
            .collect::<Vec<_>>(),
        ids(&[2, 1, 0])
    );
    assert_eq!(
        engine::history(dir.path())
            .unwrap()
            .iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>(),
        ids(&[0, 2, 1])
    );
}

#[test]
fn damaged_records_are_listed() {
    let (dir, settings, run) = fixture(vec![stage("research", Role::Research)]);
    let runs = dir.path().join(".model-router/runs");
    let json = fs::read_to_string(run.directory.join("run.json")).unwrap();
    let damage = |id: &str, run_json: Option<&str>| {
        fs::create_dir_all(runs.join(id)).unwrap();
        if let Some(text) = run_json {
            fs::write(runs.join(id).join("run.json"), text).unwrap();
        }
    };
    damage("20200101-000000-corrupt0", Some("{not json"));
    damage(
        "20200101-000001-invalid0",
        Some(&json.replacen("\"version\": 1", "\"version\": 9", 1)),
    );
    damage("20200101-000002-missing0", None);
    // A corrupt summary falls back to a valid run.json.
    let healthy = create(dir.path(), &settings, "Healthy");
    fs::write(healthy.directory.join("summary.json"), "[").unwrap();

    let entries = history::list(dir.path()).unwrap();
    assert_eq!(entries.len(), 5);
    let damaged: Vec<_> = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Damaged { id, path, error } => Some((id.as_str(), path, error.as_str())),
            Entry::Summary(_) => None,
        })
        .collect();
    assert_eq!(
        damaged.iter().map(|d| d.0).collect::<Vec<_>>(),
        [
            "20200101-000002-missing0",
            "20200101-000001-invalid0",
            "20200101-000000-corrupt0"
        ]
    );
    assert_eq!(damaged[0].1, &runs.join("20200101-000002-missing0"));
    assert!(damaged[1].2.contains("Invalid or unsupported"));
    assert!(
        entries
            .iter()
            .any(|e| e.id() == healthy.id && e.status_label() == "pending")
    );

    let (ok, out) = cli(dir.path(), &settings, &["history"]);
    assert!(ok, "{out}");
    assert!(out.contains("DAMAGED 20200101-000000-corrupt0"), "{out}");
    assert!(out.contains(&healthy.id));
    let (ok, out) = cli(
        dir.path(),
        &settings,
        &["history", "--status", "damaged", "--json"],
    );
    assert!(ok, "{out}");
    let values: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap();
    assert_eq!(values.len(), 3);
    assert!(values.iter().all(|v| v["status"] == "damaged"));
}

#[test]
fn filters_match_status_and_words() {
    let mut fail = stage("research", Role::Research);
    fail.model = "fail".into();
    let (dir, settings, mut failed) = fixture(vec![fail]);
    assert_eq!(drive(&mut failed), Action::Stopped);
    let pending = create(dir.path(), &settings, "Write the docs\nsecond line");
    fs::create_dir_all(dir.path().join(".model-router/runs/broken")).unwrap();
    let entries = history::list(dir.path()).unwrap();
    let ids = |statuses: &[StatusFilter], search: &str| -> Vec<String> {
        history::filter(&entries, statuses, search)
            .iter()
            .map(|e| e.id().to_owned())
            .collect()
    };
    let parse = |name: &str| name.parse::<StatusFilter>().unwrap();
    assert_eq!(ids(&[], "").len(), 3);
    assert_eq!(ids(&[parse("failed")], ""), [failed.id.as_str()]);
    assert_eq!(ids(&[parse("active")], ""), [pending.id.as_str()]);
    assert_eq!(ids(&[parse("damaged")], ""), ["broken"]);
    assert_eq!(ids(&[parse("Failed"), parse("damaged")], "").len(), 2);
    assert_eq!(ids(&[], "DOCS write"), [pending.id.as_str()]);
    assert!(
        ids(&[], "second").is_empty(),
        "only the first line is indexed"
    );
    assert_eq!(ids(&[], "test failed"), [failed.id.as_str()]);
    assert_eq!(ids(&[], &failed.id[16..]), [failed.id.as_str()]);
    assert!("unknown".parse::<StatusFilter>().is_err());

    let (ok, out) = cli(
        dir.path(),
        &settings,
        &[
            "history",
            "--status",
            "pending,failed",
            "--search",
            "docs",
            "--sizes",
        ],
    );
    assert!(ok, "{out}");
    assert!(
        out.contains(&pending.id) && !out.contains(&failed.id),
        "{out}"
    );
    assert!(out.contains("Total"), "{out}");
    let (_, out) = cli(dir.path(), &settings, &["history", "--limit", "1"]);
    assert_eq!(out.lines().count(), 1, "{out}");
}

#[test]
fn rerun_creates_a_new_run_from_the_snapshot() {
    let dir = common::tempdir();
    let workflow = common::workflow(vec![stage("research", Role::Research)]);
    let mut settings = common::settings(&workflow);
    // Provider definitions also come from the snapshot, not current settings.
    settings.providers.insert(
        "snapshot-proxy".into(),
        model_router::providers::Provider {
            base_url: "http://localhost:4000/v1".into(),
            ..Default::default()
        },
    );
    let mut source = common::create(dir.path(), &settings, &workflow);
    assert_eq!(drive(&mut source), Action::Complete);
    let before = fs::read(source.directory.join("run.json")).unwrap();
    // The saved adapter snapshot supplies the mock harness.
    let bare = Settings {
        adapters: Default::default(),
        ..settings.clone()
    };
    let mut rerun = history::rerun(dir.path(), &bare, &source.id, None).unwrap();
    assert_ne!(rerun.id, source.id);
    assert_eq!(rerun.providers, source.providers);
    assert_eq!(rerun.task, source.task);
    assert_eq!(rerun.rerun_of.as_deref(), Some(source.id.as_str()));
    assert_eq!(
        serde_json::to_value(&rerun.workflow).unwrap(),
        serde_json::to_value(&source.workflow).unwrap()
    );
    assert_eq!(rerun.status, Status::Pending);
    let loaded = engine::load(dir.path(), &rerun.id).unwrap();
    assert_eq!(loaded.rerun_of, rerun.rerun_of);
    assert_eq!(drive(&mut rerun), Action::Complete);
    assert_eq!(fs::read(source.directory.join("run.json")).unwrap(), before);
    let entries = history::list(dir.path()).unwrap();
    assert_eq!(
        summary(&entries[0]).rerun_of.as_deref(),
        Some(source.id.as_str())
    );
    assert!(history::rerun(dir.path(), &bare, "missing", None).is_err());

    let (ok, out) = cli(
        dir.path(),
        &settings,
        &["rerun", &source.id, "--unattended"],
    );
    assert!(ok, "{out}");
    assert!(out.contains(&format!("Rerun of: {}", source.id)), "{out}");
    assert!(out.contains("Completed"), "{out}");
    let entries = history::list(dir.path()).unwrap();
    assert_eq!(entries.len(), 3);
    // Already unattended: the CLI override should not add a revision.
    assert_eq!(summary(&entries[0]).revision, rerun.revision);
}

#[test]
fn compare_two_attempts_of_a_stage() {
    let mut research = stage("research", Role::Research);
    research.model = "fail-once".into();
    let (dir, settings, mut run) = fixture(vec![research]);
    assert_eq!(drive(&mut run), Action::Stopped);
    run.retry(false, None).unwrap();
    assert_eq!(drive(&mut run), Action::Complete);
    assert_eq!(history::retried_stage(&run), Some(0));

    let comparison = history::compare(&run, 0, 1, 2).unwrap();
    assert_eq!(comparison.stage, "research");
    assert_eq!(comparison.a.attempt.status, Status::Failed);
    assert_eq!(comparison.b.attempt.status, Status::Complete);
    assert!(comparison.a.handoff.is_none());
    assert!(comparison.b.handoff.is_some());
    let text = comparison.text();
    assert!(text.contains("* status        failed → complete"), "{text}");
    assert!(text.contains("* exit code     17 → 0"), "{text}");
    assert!(text.contains("  model         fail-once"), "{text}");
    assert!(
        text.contains("* handoff       missing → structured"),
        "{text}"
    );
    assert!(history::compare(&run, 0, 1, 3).is_err());
    assert!(history::compare(&run, 4, 1, 2).is_err());

    let (ok, out) = cli(dir.path(), &settings, &["compare", &run.id]);
    assert!(ok, "{out}");
    assert!(out.contains("research · attempt 1 vs attempt 2"), "{out}");
    let (ok, out) = cli(
        dir.path(),
        &settings,
        &[
            "compare",
            &run.id,
            "--stage",
            "research",
            "--attempts",
            "2",
            "1",
        ],
    );
    assert!(ok, "{out}");
    assert!(out.contains("complete → failed"), "{out}");
    let (ok, out) = cli(
        dir.path(),
        &settings,
        &["compare", &run.id, "--stage", "nope"],
    );
    assert!(!ok && out.contains("no stage nope"), "{out}");
}

#[test]
fn compare_across_a_rerun() {
    let mut research = stage("research", Role::Research);
    research.model = "fail-once".into();
    let (dir, settings, mut source) = fixture(vec![research]);
    assert_eq!(drive(&mut source), Action::Stopped);
    let mut rerun = history::rerun(dir.path(), &settings, &source.id, None).unwrap();
    assert_eq!(drive(&mut rerun), Action::Complete);
    let comparison = history::compare_rerun(&source, &rerun, "research").unwrap();
    assert_eq!(comparison.a.label, "source attempt 1");
    assert_eq!(comparison.b.run, rerun.id);
    assert!(history::compare_rerun(&rerun, &source, "research").is_err());
}

#[test]
fn size_does_not_follow_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    fs::create_dir_all(root.join("nested")).unwrap();
    fs::write(root.join("a"), "12345").unwrap();
    fs::write(root.join("nested/b"), "1234567").unwrap();
    fs::write(dir.path().join("big"), vec![0; 100_000]).unwrap();
    let mut expected = 12;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(dir.path().join("big"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("loop")).unwrap();
        expected += fs::symlink_metadata(root.join("link")).unwrap().len()
            + fs::symlink_metadata(root.join("loop")).unwrap().len();
    }
    assert_eq!(history::size(&root), expected);
    assert_eq!(history::size(&root.join("a")), 5);
    assert_eq!(history::size(&dir.path().join("missing")), 0);
    assert_eq!(history::human(512), "512 B");
    assert_eq!(history::human(4300), "4.2 KiB");
    assert_eq!(history::human(13 * 1024 * 1024), "13 MiB");
}

#[test]
fn cleanup_selects_and_removes_only_the_plan() {
    let mut fail = stage("research", Role::Research);
    fail.model = "fail".into();
    let (dir, settings, mut failed) = fixture(vec![fail]);
    assert_eq!(drive(&mut failed), Action::Stopped);
    let locked = create(dir.path(), &settings, "Locked");
    let newest = create(dir.path(), &settings, "Newest");
    let handoffs = dir.path().join(".model-router/handoffs").join(&failed.id);
    assert!(handoffs.is_dir());

    let everything = history::cleanup_plan(dir.path(), &Criteria::default()).unwrap();
    assert_eq!(everything.items.len(), 3);
    let kept = history::cleanup_plan(
        dir.path(),
        &Criteria {
            keep: 1,
            ..Criteria::default()
        },
    )
    .unwrap();
    assert!(kept.items.iter().all(|item| item.id != newest.id));
    let only_failed = Criteria {
        statuses: vec![StatusFilter::Is(Status::Failed)],
        ..Criteria::default()
    };
    let plan = history::cleanup_plan(dir.path(), &only_failed).unwrap();
    assert_eq!(plan.items.len(), 1);
    // Run creation canonicalizes the project; cleanup preserves its supplied path.
    // On macOS, the temporary directory can be under the /var -> /private/var symlink.
    assert_eq!(
        fs::canonicalize(&plan.items[0].paths[0].0).unwrap(),
        failed.directory
    );
    assert_eq!(plan.items[0].paths[1].0, handoffs);
    assert!(plan.bytes() > 0);
    let recent = Criteria {
        older_than_days: Some(1),
        ..Criteria::default()
    };
    assert!(
        history::cleanup_plan(dir.path(), &recent)
            .unwrap()
            .items
            .is_empty()
    );

    // A held run.lock skips the run, at planning and at removal.
    let lock = storage::lock(&locked.directory.join("run.lock")).unwrap();
    let plan = history::cleanup_plan(
        dir.path(),
        &Criteria {
            keep: 1,
            ..Criteria::default()
        },
    )
    .unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.skipped[0].0, locked.id);
    drop(lock);
    let plan = history::cleanup_plan(
        dir.path(),
        &Criteria {
            keep: 1,
            ..Criteria::default()
        },
    )
    .unwrap();
    assert_eq!(plan.items.len(), 2);
    let lock = storage::lock(&locked.directory.join("run.lock")).unwrap();
    let done = history::apply(&plan);
    drop(lock);
    assert_eq!(done.items.len(), 1);
    assert_eq!(done.items[0].id, failed.id);
    assert_eq!(done.skipped[0].0, locked.id);
    assert!(!failed.directory.exists() && !handoffs.exists());
    assert!(locked.directory.exists() && newest.directory.exists());
    assert!(done.text(true).starts_with("Removed 1 run,"));

    let protected = history::cleanup_plan(
        dir.path(),
        &Criteria {
            protect: vec![newest.id.clone()],
            ids: vec![newest.id.clone()],
            ..Criteria::default()
        },
    )
    .unwrap();
    assert!(protected.items.is_empty());
    assert_eq!(protected.skipped[0].0, newest.id);
}

#[test]
fn cleanup_ids_follow_history_order_and_keep_counts_all_runs() {
    let (dir, _, _newest) = fixture(vec![stage("research", Role::Research)]);
    let runs = dir.path().join(".model-router/runs");
    let older = "20000102-000000-damaged0";
    let oldest = "20000101-000000-damaged1";
    for id in [older, oldest, "unselected"] {
        fs::create_dir(runs.join(id)).unwrap();
    }
    std::os::unix::fs::symlink(dir.path(), runs.join("link")).unwrap();
    let mut criteria = Criteria {
        ids: [oldest, older, older, "missing", "link", ".."]
            .map(String::from)
            .into(),
        ..Criteria::default()
    };
    for (keep, expected) in [
        (0, vec![older, oldest]),
        (1, vec![older, oldest]),
        (2, vec![oldest]),
    ] {
        criteria.keep = keep;
        let plan = history::cleanup_plan(dir.path(), &criteria).unwrap();
        let ids: Vec<_> = plan.items.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, expected, "keep={keep}");
        assert!(plan.skipped.is_empty());
    }
}

#[cfg(target_os = "linux")]
#[test]
fn cleanup_by_lossy_id_keeps_the_damaged_directory_path() {
    use std::os::unix::ffi::OsStrExt;
    let dir = common::tempdir();
    let name = std::ffi::OsStr::from_bytes(b"bad-\xff");
    let path = dir.path().join(".model-router/runs").join(name);
    fs::create_dir_all(&path).unwrap();
    let criteria = Criteria {
        ids: vec![name.to_string_lossy().into_owned()],
        ..Criteria::default()
    };
    let plan = history::cleanup_plan(dir.path(), &criteria).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].status, "damaged");
    assert_eq!(plan.items[0].paths[0].0, path);
}

#[test]
fn cli_clean_previews_then_removes() {
    let (dir, settings, run) = fixture(vec![stage("research", Role::Research)]);
    let newest = create(dir.path(), &settings, "Newest");
    let (ok, out) = cli(dir.path(), &settings, &["clean", "--keep", "1"]);
    assert!(ok, "{out}");
    assert!(
        out.contains("Would remove 1 run") && out.contains(&run.id),
        "{out}"
    );
    assert!(out.contains("Add --yes"), "{out}");
    assert!(run.directory.exists());
    let (ok, out) = cli(dir.path(), &settings, &["clean", "--status", "complete"]);
    assert!(ok && out.contains("Nothing to clean."), "{out}");
    let (ok, out) = cli(dir.path(), &settings, &["clean", "--keep", "1", "--yes"]);
    assert!(ok, "{out}");
    assert!(out.contains("Removed 1 run"), "{out}");
    assert!(!run.directory.exists() && newest.directory.exists());
}

/// Implement writes made.txt; verify runs a passing required router check.
fn forkable(dir: &Path) -> Option<(Settings, Run)> {
    common::repository(dir)?;
    let mut implement = stage("implementation", Role::Implementation);
    implement.extra_args = vec!["--write-file".into(), "made.txt".into()];
    let mut verify = stage("verify", Role::Test);
    verify.checks = vec![model_router::config::Check {
        command: vec!["python3".into(), "-c".into(), "pass".into()],
        ..Default::default()
    }];
    let workflow = common::workflow(vec![implement, verify]);
    let settings = common::settings(&workflow);
    let mut run = common::create(dir, &settings, &workflow);
    assert_eq!(drive(&mut run), Action::Complete, "{:?}", run.error);
    Some((settings, run))
}

#[test]
fn fork_continues_from_a_stage_checkpoint_in_its_own_worktree() {
    let dir = common::tempdir();
    let Some((settings, source)) = forkable(dir.path()) else {
        return;
    };
    let made = fs::read_to_string(dir.path().join("made.txt")).unwrap();
    // Edits after the source run must not leak into the fork.
    fs::write(dir.path().join("made.txt"), "edited after the run\n").unwrap();
    let before = fs::read(
        storage::run_dir(dir.path(), &source.id)
            .unwrap()
            .join("run.json"),
    )
    .unwrap();
    // A user who diffs without a/ b/ prefixes can still fork.
    assert!(
        Command::new("git")
            .args(["config", "diff.noprefix", "true"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );

    let mut fork = history::fork(
        dir.path(),
        &settings,
        &source.id,
        "verify",
        Some("other".into()),
    )
    .unwrap();
    assert_ne!(fork.id, source.id);
    assert!(fork.worktree && fork.workspace != source.workspace);
    let origin = fork.fork_of.clone().unwrap();
    assert_eq!(
        (origin.run.as_str(), origin.stage.as_str(), origin.attempt),
        (source.id.as_str(), "verify", 1)
    );
    assert_eq!(
        origin.snapshot,
        source.stages[1].attempts[0].tree_before.clone().unwrap()
    );
    assert_eq!(origin.model.as_deref(), Some("other"));
    // The worktree holds the checkpoint: implement's output and the
    // uncommitted draft the source started with.
    assert_eq!(
        fs::read_to_string(fork.workspace.join("made.txt")).unwrap(),
        made
    );
    assert!(fork.workspace.join("draft.txt").is_file());
    // Upstream is reused, not rerun; the continuation uses the new model.
    assert_eq!(fork.cursor, 1);
    assert_eq!(fork.stages[0].status, Status::Complete);
    assert!(fork.stages[0].attempts.is_empty() && fork.stages[0].inherited.is_some());
    assert_eq!(
        fork.stages[0].handoff.as_ref().unwrap().summary,
        source.stages[0].handoff.as_ref().unwrap().summary
    );
    assert_eq!(fork.workflow.stages[1].model, "other");
    assert_eq!(drive(&mut fork), Action::Complete, "{:?}", fork.error);
    assert_eq!(common::count(&fork.workspace, "implementation"), 0);
    assert_eq!(common::count(&fork.workspace, "verify"), 1);
    let prompt =
        fs::read_to_string(fork.workspace.join(".model-router/mock/verify.prompt")).unwrap();
    assert!(prompt.contains("PRIOR STAGE: implementation"), "{prompt}");
    let argv =
        fs::read_to_string(fork.workspace.join(".model-router/mock/verify.argv.json")).unwrap();
    assert!(argv.contains("\"other\""), "{argv}");
    // Changes, and so what `ship` commits, include the inherited upstream
    // work, measured from where the source run started (the draft predates it).
    match model_router::report::changes(&fork) {
        model_router::report::Changes::Tracked { files } => {
            let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
            assert_eq!(paths, ["made.txt"]);
        }
        other => panic!("{other:?}"),
    }
    // A fork of the fork still points at the original artifacts.
    let again = history::fork(dir.path(), &settings, &fork.id, "verify", None).unwrap();
    assert_eq!(again.stages[0].inherited, fork.stages[0].inherited);
    assert_eq!(again.baseline, fork.baseline);
    // The source run, its record, and the user's checkout are untouched.
    assert_eq!(
        fs::read(
            storage::run_dir(dir.path(), &source.id)
                .unwrap()
                .join("run.json")
        )
        .unwrap(),
        before
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("made.txt")).unwrap(),
        "edited after the run\n"
    );
    assert_eq!(common::count(dir.path(), "verify"), 1);
    let rendered = model_router::report::render(&model_router::report::build(&fork), None);
    assert!(
        rendered.contains(&format!("Forked from: {} at stage verify", source.id)),
        "{rendered}"
    );
    assert!(
        rendered.contains("handoff reused from the fork's source run"),
        "{rendered}"
    );
    // compare --source works across a fork.
    let comparison = history::compare_rerun(&source, &fork, "verify").unwrap();
    assert!(comparison.text().contains("other"));
}

#[test]
fn fork_refuses_missing_snapshots_and_incompatible_histories() {
    let dir = common::tempdir();
    let Some((settings, source)) = forkable(dir.path()) else {
        return;
    };
    let error = |stage: &str| {
        history::fork(dir.path(), &settings, &source.id, stage, None)
            .unwrap_err()
            .to_string()
    };
    assert!(error("nope").contains("has no stage nope"));

    // Implement finished after verify started: verify's snapshot does not
    // hold the handoff the fork would reuse.
    let path = storage::run_dir(dir.path(), &source.id)
        .unwrap()
        .join("run.json");
    let saved = fs::read(&path).unwrap();
    let mut changed = engine::load(dir.path(), &source.id).unwrap();
    let late = changed.stages[1].attempts[0].started_at + chrono::Duration::seconds(5);
    changed.stages[0].attempts[0].finished_at = Some(late);
    changed.persist().unwrap();
    assert!(
        error("verify").contains("ran again after every attempt"),
        "{}",
        error("verify")
    );
    fs::write(&path, &saved).unwrap();

    // An upstream stage that did not complete has no handoff to reuse.
    let mut blocked = engine::load(dir.path(), &source.id).unwrap();
    blocked.stages[0].status = Status::Blocked;
    blocked.persist().unwrap();
    assert!(error("verify").contains("Upstream stage implementation is blocked"));
    fs::write(&path, &saved).unwrap();

    // Once the snapshot is pruned, nothing is created.
    model_router::snapshot::forget(dir.path(), &source.id);
    assert!(
        Command::new("git")
            .args(["gc", "-q", "--prune=now"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    let runs = history::list(dir.path()).unwrap().len();
    assert!(
        error("verify").contains("no longer in the repository"),
        "{}",
        error("verify")
    );
    assert_eq!(history::list(dir.path()).unwrap().len(), runs);
}

#[test]
fn fork_outside_git_explains_the_missing_snapshot() {
    let (dir, settings, mut run) = fixture(vec![
        stage("research", Role::Research),
        stage("implementation", Role::Implementation),
    ]);
    assert_eq!(drive(&mut run), Action::Complete);
    let error = history::fork(dir.path(), &settings, &run.id, "implementation", None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("has no workspace snapshot"), "{error}");
}

fn without_terminal_controls(shown: &str) {
    assert!(
        !shown
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t'),
        "{shown:?}"
    );
}

#[test]
fn inspection_printers_strip_terminal_sequences_but_keep_json_data() {
    let mut research = stage("research", Role::Research);
    research.model = "fail-once".into();
    let (dir, settings, mut run) =
        fixture(vec![research, stage("implement", Role::Implementation)]);
    assert_eq!(drive(&mut run), Action::Stopped);
    run.retry(false, None).unwrap();
    assert_eq!(drive(&mut run), Action::Complete);

    let injected = "unsafe\x1b]52;c;Zm9v\x07\x1b[2J\rtext";
    let path = run.directory.join("run.json");
    let mut saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    saved["workflow"]["name"] = injected.into();
    saved["task"] = injected.into();
    saved["workflow"]["stages"][0]["name"] = injected.into();
    saved["workflow"]["stages"][0]["harness"] = injected.into();
    saved["workflow"]["stages"][1]["name"] = injected.into();
    for attempt in saved["stages"][0]["attempts"].as_array_mut().unwrap() {
        attempt["model"] = injected.into();
        attempt["checks"] = serde_json::json!([{
            "command": ["echo", injected],
            "required": true,
            "status": "passed",
            "exit_code": 0,
            "started_at": attempt["started_at"],
            "finished_at": attempt["finished_at"],
            "directory": attempt["directory"],
            "error": null
        }]);
    }
    fs::write(&path, serde_json::to_vec(&saved).unwrap()).unwrap();
    let summary_path = run.directory.join("summary.json");
    let mut summary: history::RunSummary = storage::read_json(&summary_path).unwrap();
    summary.workflow = injected.into();
    summary.run_bytes = Some(fs::metadata(&path).unwrap().len());
    storage::write_json(&summary_path, &summary).unwrap();

    for args in [
        vec!["history"],
        vec!["cost"],
        vec!["compare", &run.id],
        vec!["handoffs", &run.id, "--stage", "implement", "--prompt"],
        vec!["stats"],
    ] {
        let (ok, shown) = cli(dir.path(), &settings, &args);
        assert!(ok, "{args:?}: {shown}");
        assert!(shown.contains("unsafetext"), "{args:?}: {shown:?}");
        without_terminal_controls(&shown);
    }

    let (ok, history_json) = cli(dir.path(), &settings, &["history", "--json"]);
    assert!(ok, "{history_json}");
    let values: Vec<serde_json::Value> = serde_json::from_str(&history_json).unwrap();
    assert_eq!(values[0]["workflow"], injected);

    let (ok, cost_json) = cli(dir.path(), &settings, &["cost", "--json"]);
    assert!(ok, "{cost_json}");
    let cost: serde_json::Value = serde_json::from_str(&cost_json).unwrap();
    assert!(
        cost["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["harness"] == injected && row["model"] == injected),
        "{cost}"
    );

    let (ok, handoffs_json) = cli(
        dir.path(),
        &settings,
        &["handoffs", &run.id, "--stage", "implement", "--json"],
    );
    assert!(ok, "{handoffs_json}");
    let handoffs: serde_json::Value = serde_json::from_str(&handoffs_json).unwrap();
    assert_eq!(handoffs["stage"], injected);
    assert_eq!(handoffs["handoffs"][0]["stage"], injected);
    assert!(
        handoffs["prompt"].as_str().unwrap().contains(injected),
        "{handoffs}"
    );

    let (ok, stats_json) = cli(dir.path(), &settings, &["stats", "--json"]);
    assert!(ok, "{stats_json}");
    let stats: serde_json::Value = serde_json::from_str(&stats_json).unwrap();
    assert!(
        stats["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|metric| metric["harness"] == injected && metric["model"] == injected),
        "{stats}"
    );
}

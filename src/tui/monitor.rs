use super::{
    actions::ActionId,
    app::App,
    completion::{draw_completion, draw_next, finished, next_height},
    handoff_view::HandoffView,
    modal::{Ask, Choice, InputTarget, Loading, Modal, PickValue},
    output_search::{Wrapped, format_search_status, visible_lines},
    run_slot::{RunSlot, SETTLE},
    theme::{Palette, Theme},
    widgets::{elapsed, empty_state, fit, key_chips, pad, textarea, wrapped_rows},
    workflow_page::{RAIL, StageList, draw_stage_list, name_column},
};
use crate::{
    adapters,
    config::Mode,
    engine::{self, Cmd, Status},
    storage,
};
use anyhow::{Context, Result, bail, ensure};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use std::{collections::VecDeque, rc::Rc};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

impl App {
    pub(super) fn perform_monitor(&mut self, id: ActionId) -> Result<()> {
        match id {
            ActionId::CancelStage => {
                let run = self.session.run().context("No run selected")?;
                self.ui.open(Modal::Ask(Box::new(Ask::CancelStage {
                    run: run.id.clone(),
                })));
            }
            ActionId::FinishStage => {
                let slot = self.session.focused().context("No run selected")?;
                let terminal = slot
                    .terminal()
                    .context("No live interactive stage is running")?;
                ensure!(
                    slot.ready_handoff.is_some(),
                    "No valid handoff file written yet. Press [t] to attach to the harness, or [C] to cancel."
                );
                terminal.finish_with_handoff();
                self.ui.message = format!(
                    "Finishing {} using its handoff file…",
                    slot.run.current_name()
                );
            }
            ActionId::TakeOver => {
                let slot = self.session.focused().context("No run selected")?;
                if slot.terminal().is_some() {
                    self.session.launch_interactive = true;
                    return Ok(());
                }
                let run = &slot.run;
                // A stage waiting for its terminal opens as it is.
                if slot.worker.is_none() && run.status == Status::Interactive {
                    self.session.launch_interactive = true;
                    return Ok(());
                }
                let stage = run
                    .workflow
                    .stages
                    .get(run.cursor)
                    .context("Run is complete")?;
                ensure!(
                    adapters::resumable(&stage.harness, &run.adapters),
                    "{} sessions cannot be resumed; [i] retries the stage interactively",
                    stage.harness
                );
                if slot.worker.is_some() {
                    ensure!(
                        stage.mode == Mode::Unattended,
                        "This stage is already interactive"
                    );
                    self.ui.open(Modal::Ask(Box::new(Ask::TakeOver {
                        run: run.id.clone(),
                    })));
                } else {
                    self.session
                        .run_mut()
                        .context("No run")?
                        .command(Cmd::TakeOver)?;
                    self.session.launch_interactive = true;
                }
            }
            ActionId::CloseRun => {
                self.session.dismiss()?;
                self.runs.stale = true;
                self.ui.message =
                    "Run closed here; it moves to Saved, where [Enter] reopens it.".into();
            }
            ActionId::ScrollUp if self.results_shown() => {
                self.view(|slot| slot.results_scroll = slot.results_scroll.saturating_sub(5))
            }
            ActionId::ScrollDown if self.results_shown() => self.view(|slot| {
                slot.results_scroll = slot
                    .results_scroll
                    .saturating_add(5)
                    .min(slot.results_limit.get())
            }),
            // Scrolling up pauses the output; reaching the end follows again.
            ActionId::ScrollUp => self.view(|slot| slot.scroll_output(-10)),
            ActionId::ScrollDown => self.view(|slot| slot.scroll_output(10)),
            ActionId::OutputTop if self.results_shown() => {
                self.view(|slot| slot.results_scroll = 0)
            }
            ActionId::OutputBottom if self.results_shown() => {
                self.view(|slot| slot.results_scroll = slot.results_limit.get())
            }
            ActionId::OutputTop => self.view(RunSlot::output_home),
            ActionId::OutputBottom => self.view(RunSlot::output_end),
            ActionId::FollowOutput if self.results_shown() => self.view(|slot| {
                slot.show_output = true;
                slot.output_end();
            }),
            ActionId::FollowOutput => {
                let message = self.session.focused_mut().and_then(RunSlot::toggle_follow);
                if let Some(message) = message {
                    self.ui.message = message;
                }
            }
            ActionId::FindOutput => self.view(RunSlot::start_output_search),
            ActionId::OpenLog => {
                let path = self.focused_log().context("No attempt has output yet")?;
                self.ui.external = Some(super::external::page_file(&path)?);
            }
            ActionId::Diff => self.show_diff()?,
            ActionId::ApplyWorktree => {
                let run = self.session.run().context("No run selected")?.clone();
                let loading = Loading::new("Planning worktree apply…");
                let ticket = loading.ticket;
                let id = run.id.clone();
                self.tasks.spawn(
                    "Planning worktree apply stopped unexpectedly",
                    move || engine::apply_worktree_plan(&run).map_err(|e| format!("{e:#}")),
                    move |result| super::tasks::Msg::ApplyPlan {
                        ticket,
                        run: id,
                        result,
                    },
                );
                self.ui.open(Modal::Loading(loading));
            }
            ActionId::ToggleResults => self.toggle_results()?,
            ActionId::Handoff => {
                let slot = self.session.focused().context("No run selected")?;
                let run = &slot.run;
                if let Some(handoff) = &slot.ready_handoff {
                    let stage = run.current_name().to_owned();
                    self.ui.open(Modal::Handoff(Box::new(HandoffView::new(
                        handoff.clone(),
                        stage,
                    ))));
                    return Ok(());
                }
                let index = run.cursor.min(run.stages.len().saturating_sub(1));
                let found = run
                    .stages
                    .get(index)
                    .and_then(|s| s.handoff.as_ref().map(|h| (index, h)))
                    .or_else(|| {
                        run.stages
                            .iter()
                            .enumerate()
                            .rev()
                            .find_map(|(i, s)| s.handoff.as_ref().map(|h| (i, h)))
                    });
                match found {
                    Some((index, handoff)) => {
                        let stage = run
                            .workflow
                            .stages
                            .get(index)
                            .map_or_else(String::new, |s| s.name.clone());
                        self.ui.open(Modal::Handoff(Box::new(HandoffView::new(
                            handoff.clone(),
                            stage,
                        ))));
                    }
                    None => {
                        let body = format!(
                            "No completed handoff yet.\n\n{}\n\nArtifacts: {}",
                            run.error.as_deref().unwrap_or(""),
                            run.directory.display()
                        );
                        self.text("Handoff · [↑↓] scroll · [Esc] closes", body);
                    }
                }
            }
            ActionId::Continue => {
                // `c` pressed as a stage stops was likely meant for the
                // running stage, so it must not start the next one.
                ensure!(
                    self.session
                        .focused()
                        .and_then(|slot| slot.stopped_at)
                        .is_none_or(|at| at.elapsed() >= SETTLE),
                    "The stage just stopped; press [c] again to continue"
                );
                self.start_driver()?
            }
            ActionId::Advance => {
                let explicit = self.editor.settings.explicit_config.clone();
                self.session
                    .focused_mut()
                    .context("No run")?
                    .authorize_replay(explicit.as_deref())?;
                self.session
                    .run_mut()
                    .context("No run")?
                    .command(Cmd::Confirm)?;
                self.start_driver()?;
            }
            ActionId::Retry => {
                self.session
                    .run_mut()
                    .context("No run")?
                    .command(Cmd::Retry {
                        interactive: false,
                        model: None,
                    })?;
                self.start_driver()?;
            }
            ActionId::RetryInteractive => {
                let run = self.session.run_mut().context("No run")?;
                // A stage already waiting for the terminal opens as it is.
                if run.status == Status::Interactive {
                    self.session.launch_interactive = true;
                } else {
                    run.command(Cmd::Retry {
                        interactive: true,
                        model: None,
                    })?;
                    self.start_driver()?;
                }
            }
            ActionId::RetryCandidate => {
                let run = self.session.run().context("No run selected")?;
                let items: Vec<Choice> = retryable_candidates(run)
                    .into_iter()
                    .map(|(index, candidate)| Choice {
                        label: format!(
                            "{} · {} · {} · {}",
                            run.workflow.stages[index].name,
                            candidate.id,
                            if candidate.model.is_empty() {
                                candidate.harness.clone()
                            } else {
                                format!("{} {}", candidate.harness, candidate.model)
                            },
                            candidate.status.label()
                        ),
                        value: PickValue::Candidate {
                            stage: run.workflow.stages[index].id.clone(),
                            candidate: candidate.id.clone(),
                        },
                    })
                    .collect();
                ensure!(
                    !items.is_empty(),
                    "No failed fan-out candidate to retry; [y] retries the whole stage"
                );
                self.ui.open(Modal::Picker {
                    title: "Retry a fan-out candidate".into(),
                    items,
                    selected: 0,
                    filter: textarea(""),
                    note: "Reruns the candidate from the fan-out base; the others keep their results and the judge chooses again.".into(),
                });
            }
            ActionId::AllowRepair => {
                let run = self.session.run().context("No run selected")?;
                ensure!(
                    run.repair_blocked(),
                    "Only a run stopped by its repair limit can get another repair pass"
                );
                self.ui.open(Modal::Ask(Box::new(Ask::AllowRepair {
                    run: run.id.clone(),
                    passes: run.repair_passes,
                    limit: run.repair_limit(),
                })));
            }
            ActionId::RaiseBudget => {
                let run = self.session.run().context("No run selected")?;
                match budget_raise_floor(run)? {
                    BudgetRaiseFloor::Usd { cap, spent } => self.input(
                        &format!(
                            "New USD budget (cap {}, spent {})",
                            crate::report::dollars(cap),
                            spent.amount()
                        ),
                        InputTarget::Budget,
                        "",
                    ),
                    BudgetRaiseFloor::Tokens { cap, spent } => self.input(
                        &format!(
                            "New token budget (cap {}, spent {} tokens)",
                            crate::report::tokens(cap),
                            crate::report::tokens(spent.tokens)
                        ),
                        InputTarget::BudgetTokens,
                        "",
                    ),
                }
            }
            ActionId::ReplaceModel => {
                let run = self.session.run().context("No run")?;
                let stage = run
                    .workflow
                    .stages
                    .get(run.cursor)
                    .context("Run is complete")?;
                self.input(
                    "Replace model / mode and retry this stage",
                    InputTarget::RetryModel,
                    &stage.model.clone(),
                );
            }
            ActionId::EditSummary => {
                let run = self.session.run().context("No run")?;
                ensure!(
                    run.status == Status::AwaitingConfirmation,
                    "Only interactive handoffs can be edited"
                );
                let summary = run
                    .stages
                    .get(run.cursor)
                    .and_then(|s| s.handoff.as_ref())
                    .map(|h| h.summary.clone())
                    .unwrap_or_default();
                self.input(
                    "Edit interactive handoff summary",
                    InputTarget::Handoff,
                    &summary,
                );
            }
            other => bail!("{other:?} is not a monitor action"),
        }
        Ok(())
    }
}

impl App {
    /// Changes the focused run's view; nothing without a run.
    fn view(&mut self, change: impl FnOnce(&mut RunSlot)) {
        if let Some(slot) = self.session.focused_mut() {
            change(slot);
        }
    }

    /// Keys for a search in the focused run's output; false passes the key on.
    pub(super) fn output_search_key(&mut self, key: crossterm::event::KeyEvent) -> bool {
        let handled = self
            .session
            .focused_mut()
            .and_then(|slot| slot.output_search_key(key));
        if let Some(Some(message)) = &handled {
            self.ui.message = message.clone();
        }
        handled.is_some()
    }

    /// stdout.log of the focused attempt: the current stage's latest, else
    /// the latest of any stage.
    pub(super) fn focused_log(&self) -> Option<std::path::PathBuf> {
        let run = self.session.run()?;
        let index = run.cursor.min(run.stages.len().saturating_sub(1));
        let attempt = run
            .stages
            .get(index)
            .and_then(|s| s.attempts.last())
            .or_else(|| {
                run.stages
                    .iter()
                    .flat_map(|s| &s.attempts)
                    .max_by_key(|a| a.started_at)
            })?;
        Some(attempt.directory.join("stdout.log"))
    }
}

/// Floor that a raised budget cap must exceed for a budget-blocked run.
pub(super) enum BudgetRaiseFloor {
    Usd {
        cap: f64,
        spent: crate::cost::CostTotal,
    },
    Tokens {
        cap: u64,
        spent: crate::cost::CostTotal,
    },
}

/// Computes the cap and spend floor for a run blocked by either a USD or token budget.
pub(super) fn budget_raise_floor(run: &engine::Run) -> Result<BudgetRaiseFloor> {
    ensure!(
        crate::cost::budget_blocked(run),
        "Only a run stopped by its budget can raise it"
    );
    if crate::cost::usd_budget_blocked(run) {
        let (cap, spent) = crate::cost::raise_floor(run)?;
        return Ok(BudgetRaiseFloor::Usd { cap, spent });
    }
    let pricing = crate::cost::Pricing::load(&run.project);
    let stages = crate::cost::stage_totals(run, &pricing);
    let mut total = crate::cost::CostTotal::default();
    let mut exceeded = None::<u64>;
    for (stage, spent) in run.workflow.stages.iter().zip(&stages) {
        total.merge(spent);
        if let Some(cap) = stage.budget.max_tokens.filter(|&cap| spent.tokens > cap) {
            exceeded = Some(exceeded.map_or(cap, |e| e.max(cap)));
        }
    }
    let run_cap = run.workflow.budget.max_tokens;
    if let Some(cap) = run_cap.filter(|&cap| total.tokens > cap) {
        exceeded = Some(exceeded.map_or(cap, |e| e.max(cap)));
    }
    if let Some(cap) = exceeded {
        let floor = run_cap.map_or(cap, |rc| rc.max(cap));
        return Ok(BudgetRaiseFloor::Tokens {
            cap: floor,
            spent: total,
        });
    }
    // Fall back to USD raise_floor if error text didn't start with $ but USD cap is exceeded.
    let (cap, spent) = crate::cost::raise_floor(run)?;
    Ok(BudgetRaiseFloor::Usd { cap, spent })
}

/// Stopped candidates the run can retry, with their stage's index: those of
/// its stopped fan-out stage, or of any stopped fan-out stage of a graph run.
fn retryable_candidates(run: &engine::Run) -> Vec<(usize, &engine::CandidateState)> {
    let stopped = |status| matches!(status, Status::Failed | Status::Blocked | Status::Cancelled);
    if !stopped(run.status) {
        return vec![];
    }
    run.stages
        .iter()
        .enumerate()
        .filter(|(index, state)| (run.graph() || *index == run.cursor) && stopped(state.status))
        .filter_map(|(index, state)| Some((index, state.fan_out.as_ref()?)))
        .flat_map(|(index, fan)| {
            fan.candidates
                .iter()
                .filter(|candidate| stopped(candidate.status))
                .map(move |candidate| (index, candidate))
        })
        .collect()
}

/// Output lines wrapped to `width` columns and coloured by what they show:
/// assistant text, tool calls, results, and errors, indented under a
/// heading for each stage attempt. `first` is the absolute number of the
/// first log line.
pub(super) fn output_lines(
    logs: &VecDeque<String>,
    first: u64,
    width: usize,
    palette: Palette,
) -> Wrapped {
    let width = width.max(10);
    let mut lines = Vec::new();
    let mut starts = Vec::with_capacity(logs.len());
    let mut style = Style::default().fg(palette.muted);
    for log in logs {
        starts.push(lines.len());
        if let Some(heading) = log.strip_prefix("── ") {
            // A blank row sets each stage apart from the one before.
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(stage_heading(heading, width, palette));
            style = Style::default().fg(palette.muted);
            continue;
        }
        style = if log.starts_with("● ") {
            Style::default().fg(palette.fg)
        } else if log.starts_with("⚙ ") || log.starts_with("$ ") || log.starts_with("⌕ ") {
            Style::default().fg(palette.blue)
        } else if log.starts_with("✎ ") {
            Style::default().fg(palette.warn)
        } else if log.starts_with("✓ ") {
            Style::default().fg(palette.success)
        } else if log.starts_with("✗ ") || log.starts_with("[stderr]") || log.contains("↳ ✗")
        {
            Style::default().fg(palette.red)
        } else if log.starts_with("∴ ") {
            Style::default()
                .fg(palette.muted)
                .add_modifier(Modifier::ITALIC)
        } else if log.starts_with("  ") && !log.starts_with("  ↳") {
            // A message's later lines keep its style.
            style
        } else {
            Style::default().fg(palette.muted)
        };
        for row in wrap(log, width - 2) {
            lines.push(Line::styled(format!("  {row}"), style));
        }
    }
    Wrapped {
        lines,
        starts,
        first,
    }
}

/// A `── Implement · attempt 2 · claude sonnet ──` log line as a feed
/// heading: the stage's name, then the rest faint.
fn stage_heading(text: &str, width: usize, palette: Palette) -> Line<'static> {
    let text = text.trim_end().trim_end_matches('─').trim_end();
    let (name, meta) = text.split_once(" · ").unwrap_or((text, ""));
    let name = fit(name, width);
    let room = width.saturating_sub(name.width() + 2);
    let mut spans = vec![Span::styled(
        name,
        Style::default().fg(palette.fg).add_modifier(Modifier::BOLD),
    )];
    if !meta.is_empty() && room >= 3 {
        spans.push(Span::styled(
            format!("  {}", fit(&meta.replace(" · ", "  "), room)),
            Style::default().fg(palette.muted),
        ));
    }
    Line::from(spans)
}

/// `text` in rows of at most `width` display columns; wide characters
/// (CJK, emoji) take two. An empty line is one empty row.
pub(super) fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut rows = vec![];
    let mut row = String::new();
    let mut used = 0;
    for c in text.chars() {
        let size = c.width().unwrap_or(0);
        if used + size > width && !row.is_empty() {
            rows.push(std::mem::take(&mut row));
            used = 0;
        }
        row.push(c);
        used += size;
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(row);
    }
    rows
}

/// "  ·  cost ~$0.42 table of $5.00": spend so far, updated as each attempt
/// records its usage; empty before any attempt without a budget.
fn running_cost(slot: &RunSlot) -> String {
    let report = super::completion::cached_report(slot);
    let (cost, budget) = (report.usage.cost, report.budget);
    if cost.attempts == 0 && budget.is_empty() {
        return String::new();
    }
    let mut text = format!("  ·  cost {}", cost.short());
    if cost.known() {
        text.push_str(&format!(" {}", cost.sources()));
    }
    if let Some(cap) = budget.max_usd {
        text.push_str(&format!(" of {}", crate::report::dollars(cap)));
    }
    if let Some(cap) = budget.max_tokens {
        text.push_str(&format!(
            " · {} of {} tokens",
            crate::report::tokens(cost.tokens),
            crate::report::tokens(cap)
        ));
    }
    text
}

/// Seconds from the run's start to its latest attempt's end, counting an
/// attempt still running up to now.
fn wall_seconds(run: &engine::Run) -> i64 {
    let now = chrono::Utc::now();
    let end = run
        .stages
        .iter()
        .flat_map(|s| &s.attempts)
        .map(|a| a.finished_at.unwrap_or(now))
        .max()
        .unwrap_or(run.updated_at);
    (end - run.created_at).num_seconds().max(0)
}

/// The run's title left; its status, time, and spend right. A narrow pane
/// cuts the title, not the status.
fn header(slot: &RunSlot, width: u16, palette: Palette) -> Line<'static> {
    let run = &slot.run;
    let muted = Style::default().fg(palette.muted);
    let mut right = vec![
        palette.status_span(run.status),
        Span::styled(
            format!("  {}{}", elapsed(wall_seconds(run)), running_cost(slot)),
            muted,
        ),
    ];
    if run.repair_passes > 0 {
        right.push(Span::styled(
            format!(
                "  ·  repairs {}/{}",
                run.repair_passes, run.workflow.max_repair_passes
            ),
            muted,
        ));
    }
    if let Some(terminal) = slot.terminal() {
        if terminal.finishing() {
            right.push(Span::styled(
                "  ·  finishing…",
                Style::default().fg(palette.accent),
            ));
        } else if slot.ready_handoff.is_some() {
            right.push(Span::styled(
                "  ·  handoff ready [e] / [t]",
                Style::default()
                    .fg(palette.warn)
                    .add_modifier(Modifier::BOLD),
            ));
        } else {
            right.push(Span::styled(
                "  ·  detached [t]",
                Style::default().fg(palette.accent),
            ));
        }
    }
    let right = Line::from(right);
    let width = usize::from(width);
    let title = fit(
        &super::history::title(&run.task, &run.workflow.name),
        width.saturating_sub(right.width() + 2),
    );
    let gap = width.saturating_sub(title.width() + right.width()).max(1);
    let mut spans = vec![
        Span::styled(
            title,
            Style::default().fg(palette.fg).add_modifier(Modifier::BOLD),
        ),
        Span::raw(" ".repeat(gap)),
    ];
    spans.extend(right.spans);
    Line::from(spans)
}

/// Seconds a stage's attempts have run, the last one up to now if it still
/// runs; None before its first attempt.
fn stage_seconds(state: &engine::StageState) -> Option<i64> {
    if state.attempts.is_empty() {
        return None;
    }
    let now = chrono::Utc::now();
    Some(
        state
            .attempts
            .iter()
            .map(|a| {
                (a.finished_at.unwrap_or(now) - a.started_at)
                    .num_seconds()
                    .max(0)
            })
            .sum(),
    )
}

/// The run's stages as a list, the current one opened: each stage's status,
/// name, and what it runs on, with its time on the right; ◆ marks a stage
/// waiting on the person. Returns the rows, and the current stage's glyph
/// and title.
fn stage_rows(
    slot: &RunSlot,
    width: u16,
    palette: Palette,
) -> (Vec<Line<'static>>, Span<'static>, Line<'static>) {
    let run = &slot.run;
    let name_width = name_column(&run.workflow.stages);
    let current = run.cursor.min(run.stages.len().saturating_sub(1));
    let muted = Style::default().fg(palette.muted);
    let mut title = Line::default();
    let mut marker = Span::raw(" ");
    let rows = run
        .stages
        .iter()
        .zip(&run.workflow.stages)
        .enumerate()
        .map(|(index, (state, stage))| {
            let waiting = index == run.cursor && slot.needs_input();
            let (glyph, color) = if waiting {
                ("◆", palette.warn)
            } else {
                (
                    Palette::status_glyph(state.status),
                    palette.status_color(state.status),
                )
            };
            let off = !stage.enabled || state.status == Status::Skipped;
            let opened = index == current;
            let name_style = if opened {
                Style::default().fg(palette.fg).add_modifier(Modifier::BOLD)
            } else if off {
                muted.add_modifier(Modifier::DIM)
            } else if state.attempts.is_empty() {
                muted
            } else {
                Style::default().fg(palette.fg)
            };
            // Off or skipped comes first, as on the Workflow page.
            let route = if off {
                if stage.enabled { "skipped" } else { "off" }.to_owned()
            } else if stage.checks_only() {
                "router checks".to_owned()
            } else if let Some(fan) = &stage.fan_out {
                format!("fan-out · {} candidates", fan.candidates.len())
            } else {
                let model = state
                    .attempts
                    .last()
                    .map(|a| a.model.as_str())
                    .filter(|m| !m.is_empty())
                    .unwrap_or(if stage.model.is_empty() {
                        "default"
                    } else {
                        &stage.model
                    });
                storage::clean_terminal(&format!("{} · {model}", stage.harness))
            };
            let mut spans = vec![
                Span::styled(glyph, Style::default().fg(color)),
                Span::raw(" ".repeat(usize::from(RAIL) - 1)),
                Span::styled(
                    pad(&storage::clean_terminal(&stage.name), name_width),
                    name_style,
                ),
                Span::raw("  "),
                Span::styled(
                    route,
                    if opened {
                        Style::default().fg(palette.fg)
                    } else if off {
                        muted.add_modifier(Modifier::DIM)
                    } else {
                        muted
                    },
                ),
            ];
            let mut right = vec![];
            if opened {
                if waiting {
                    right.push(Span::styled(
                        "needs you   ",
                        Style::default().fg(palette.warn),
                    ));
                } else if state.attempts.len() > 1 {
                    right.push(Span::styled(
                        format!("attempt {}   ", state.attempts.len()),
                        muted,
                    ));
                }
            }
            if let Some(seconds) = stage_seconds(state) {
                right.push(Span::styled(
                    elapsed(seconds),
                    if opened {
                        Style::default().fg(palette.fg)
                    } else {
                        muted
                    },
                ));
            }
            // The glyph column is the rail's when opened; the title starts after it.
            let row_width = usize::from(if opened {
                width.saturating_sub(RAIL)
            } else {
                width
            });
            let mut line = if opened {
                Line::from(spans.split_off(2))
            } else {
                Line::from(spans)
            };
            let used = line.width();
            let right_width = Line::from(right.clone()).width();
            if used + right_width + 2 <= row_width {
                line.spans
                    .push(Span::raw(" ".repeat(row_width - used - right_width)));
                line.spans.extend(right);
            }
            if opened {
                marker = Span::styled(
                    glyph,
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                );
                title = line.clone();
            }
            line
        })
        .collect();
    (rows, marker, title)
}

/// One line per fan-out stage: its candidates, ★ marking the judge's choice.
/// Models are left out when the line is wider than `width`, so every
/// candidate's harness and status show.
fn candidate_lines(run: &engine::Run, width: u16, palette: Palette) -> Vec<Line<'static>> {
    let muted = Style::default().fg(palette.muted);
    run.stages
        .iter()
        .zip(&run.workflow.stages)
        .filter_map(|(state, stage)| Some((state.fan_out.as_ref()?, stage)))
        .map(|(fan, stage)| {
            let full = candidate_line(fan, stage, true, muted, palette);
            if full.width() <= usize::from(width) {
                full
            } else {
                candidate_line(fan, stage, false, muted, palette)
            }
        })
        .collect()
}

/// One line per delegating stage with tasks: each task's target and status.
fn task_lines(run: &engine::Run, width: u16, palette: Palette) -> Vec<Line<'static>> {
    use crate::delegation::records::TaskStatus;
    let muted = Style::default().fg(palette.muted);
    run.stages
        .iter()
        .zip(&run.workflow.stages)
        .filter_map(|(state, stage)| Some((state.attempts.last()?, stage)))
        .filter(|(attempt, _)| !attempt.tasks.is_empty())
        .map(|(attempt, stage)| {
            let mut spans = vec![Span::styled(format!("  {} tasks ", stage.name), muted)];
            for task in &attempt.tasks {
                let status = match task.status {
                    TaskStatus::Queued | TaskStatus::Starting => engine::Status::Pending,
                    TaskStatus::Running => engine::Status::Running,
                    TaskStatus::Waiting => engine::Status::AwaitingConfirmation,
                    TaskStatus::Completed => engine::Status::Complete,
                    TaskStatus::Blocked => engine::Status::Blocked,
                    TaskStatus::Cancelled => engine::Status::Cancelled,
                    TaskStatus::Failed | TaskStatus::Interrupted => engine::Status::Failed,
                };
                let target = task
                    .target
                    .delegate
                    .clone()
                    .unwrap_or_else(|| task.target.harness.clone());
                spans.push(Span::styled(
                    format!("  ↳ {} · {target} ", task.id),
                    Style::default().fg(palette.fg),
                ));
                spans.push(Span::styled(
                    Palette::status_glyph(status),
                    Style::default().fg(palette.status_color(status)),
                ));
            }
            if !attempt.turns.is_empty() {
                spans.push(Span::styled(
                    format!("  · {} wake(s)", attempt.turns.len()),
                    muted,
                ));
            }
            let line = Line::from(spans);
            if line.width() > usize::from(width) {
                Line::from(format!(
                    "  {} tasks: {} ({} done)",
                    stage.name,
                    attempt.tasks.len(),
                    attempt
                        .tasks
                        .iter()
                        .filter(|t| t.status.is_terminal())
                        .count()
                ))
                .style(muted)
            } else {
                line
            }
        })
        .collect()
}

fn candidate_line(
    fan: &engine::FanOutState,
    stage: &crate::config::Stage,
    models: bool,
    muted: Style,
    palette: Palette,
) -> Line<'static> {
    let chosen = fan.selection.as_ref().map(|s| s.candidate.as_str());
    let mut spans = vec![Span::styled(format!("  {} fan-out ", stage.name), muted)];
    for candidate in &fan.candidates {
        let mark = if chosen == Some(candidate.id.as_str()) {
            "★"
        } else {
            "↳"
        };
        let harness = if candidate.model.is_empty() || !models {
            candidate.harness.clone()
        } else {
            format!("{} {}", candidate.harness, candidate.model)
        };
        spans.push(Span::styled(
            format!("  {mark} {} · {harness} ", candidate.id),
            Style::default().fg(palette.fg),
        ));
        spans.push(Span::styled(
            Palette::status_glyph(candidate.status),
            Style::default().fg(palette.status_color(candidate.status)),
        ));
    }
    Line::from(spans)
}

/// The selected run of this session: its title, then its stages with the
/// feed of its output under the current one (with a card when it waits on
/// the person), or the brief once it has finished.
pub(super) fn draw_run(
    frame: &mut Frame<'_>,
    app: &App,
    area: Rect,
    theme: Theme,
    palette: Palette,
) {
    let Some(slot) = app.session.focused() else {
        empty_state(
            frame,
            palette,
            area,
            palette.panel(" Run "),
            "No run selected",
            "Start one from Workflow [r], or open a saved run from the sidebar.",
        );
        return;
    };
    let results = app.results_shown();
    // While it runs; the brief lists candidates once it has finished.
    let candidates = if results {
        vec![]
    } else {
        let mut lines = candidate_lines(&slot.run, area.width, palette);
        lines.extend(task_lines(&slot.run, area.width, palette));
        lines
    };
    let [head, about, candidate_rows, _, body] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(candidates.len().min(4) as u16),
        Constraint::Length(1),
        Constraint::Min(1),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(candidates), candidate_rows);
    frame.render_widget(Paragraph::new(header(slot, head.width, palette)), head);
    frame.render_widget(
        Paragraph::new(Line::styled(
            fit(
                &format!(
                    "{} · {}",
                    storage::clean_terminal(&slot.run.workflow.name),
                    slot.run.id
                ),
                usize::from(about.width),
            ),
            Style::default().fg(palette.muted),
        )),
        about,
    );
    // A finished run's brief has its own stage table.
    if results {
        draw_completion(frame, slot, body, theme, palette);
    } else {
        let (rows, marker, title) = stage_rows(slot, body.width, palette);
        // A waiting run's card, one output row, the paused or search row,
        // and the title row come before the other stages' rows.
        let card = needs_card(slot, body.width.saturating_sub(RAIL + 4).into(), palette).map_or(
            0,
            |card| {
                card.height(body.width.saturating_sub(RAIL))
                    .saturating_add(2)
                    .saturating_add(u16::from(notice_shown(slot)))
            },
        );
        let feed = draw_stage_list(
            frame,
            body,
            StageList {
                rows,
                selected: slot.run.cursor.min(slot.run.stages.len().saturating_sub(1)),
                marker,
                detail: vec![title],
                fill: Some(card),
            },
            palette,
        );
        draw_feed(frame, slot, feed, theme, palette);
    }
}

/// Whether a row under the output says it is paused or shows the search.
fn notice_shown(slot: &RunSlot) -> bool {
    !slot.log_view.follow
        || slot
            .log_search
            .as_ref()
            .is_some_and(|s| s.typing || !slot.logs.is_empty())
}

/// The output of every stage in order, a paused or search line under it,
/// and the needs-you card at the bottom; a finished run's output keeps its
/// Next bar instead.
fn draw_feed(frame: &mut Frame<'_>, slot: &RunSlot, area: Rect, theme: Theme, palette: Palette) {
    let done = (slot.worker.is_none() && finished(&slot.run)).then(|| {
        key_chips(
            palette,
            &[("o", "brief"), ("d", "diff"), ("/", "search")],
            area.width.into(),
        )
    });
    let card = needs_card(slot, area.width.saturating_sub(4).into(), palette);
    // The output keeps at least one row; the stage list makes room for the
    // whole card when it can.
    let card_height = card.as_ref().map_or(0, |card| {
        card.height(area.width).min(area.height.saturating_sub(1))
    });
    let paused = !slot.log_view.follow;
    let search = slot.log_search.as_ref();
    let notice = notice_shown(slot);
    let bar_height = done
        .as_ref()
        .map_or(0, |keys| next_height(keys, area.width));
    let [output, notice_row, card_row] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(u16::from(notice)),
        Constraint::Length(card_height.max(bar_height)),
    ])
    .areas(area);
    if let Some(keys) = done {
        draw_next(frame, keys, false, card_row, palette);
    }
    let visible = usize::from(output.height);
    slot.log_visible.set(visible);
    let search_status = if slot.logs.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::styled(
                "Harness output appears here. Some harnesses emit their final response only when the stage finishes. Full logs are saved on disk.",
                Style::default().fg(palette.muted).add_modifier(Modifier::ITALIC),
            ))
            .wrap(Wrap { trim: false }),
            output,
        );
        search
            .filter(|s| s.typing)
            .map(|s| format_search_status(s, 0))
    } else {
        let width = usize::from(output.width);
        // Wrapped lines are kept until the log, width, or theme changes.
        let key = (width, slot.log_version, theme);
        let mut cache = slot.cache.borrow_mut();
        let lines = match &cache.output {
            Some((cached, lines)) if *cached == key => lines.clone(),
            _ => {
                let first = slot.log_version.saturating_sub(slot.logs.len() as u64);
                let lines = Rc::new(output_lines(&slot.logs, first, width, palette));
                cache.output = Some((key, lines.clone()));
                lines
            }
        };
        drop(cache);
        let matches = search
            .filter(|s| !s.query.is_empty())
            .map(|s| slot.cached_matches(&lines, width, slot.log_version, &s.query));
        // Paused output keeps its top line as new output arrives.
        let top = lines.top(slot.log_view, visible);
        frame.render_widget(
            Paragraph::new(visible_lines(
                &lines,
                top,
                visible,
                search,
                matches.as_deref().map(Vec::as_slice),
                palette,
            )),
            output,
        );
        search.map(|s| {
            let count = matches.as_ref().map_or(0, |m| m.len());
            format_search_status(s, count)
        })
    };
    if notice {
        let mut spans = vec![];
        if paused {
            spans.push(Span::styled(
                "▲ paused — End to follow   ",
                Style::default().fg(palette.warn),
            ));
        }
        if let Some(search_status) = search_status {
            spans.push(Span::styled(
                search_status,
                Style::default().fg(palette.accent),
            ));
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), notice_row);
    }
    if let Some(card) = card {
        let block = palette
            .panel(Span::styled(
                format!(" {} ", card.title),
                Style::default().fg(card.color).add_modifier(Modifier::BOLD),
            ))
            .border_style(Style::default().fg(card.color));
        let inside = block.inner(card_row);
        frame.render_widget(block, card_row);
        // The keys keep their rows; a long summary or error is cut instead.
        let key_rows =
            wrapped_rows(&card.keys, card_row.width.saturating_sub(4)).min(inside.height);
        let [text, keys] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(key_rows)]).areas(inside);
        frame.render_widget(
            Paragraph::new(card.body).wrap(Wrap { trim: false }),
            Rect {
                height: text.height.saturating_sub(1),
                ..text
            },
        );
        frame.render_widget(Paragraph::new(card.keys).wrap(Wrap { trim: false }), keys);
    }
}

/// What the run waits on: a title, its colour, what to know, and the keys
/// that answer it, which stay in view when the text does not fit.
struct Card {
    title: String,
    color: Color,
    body: Vec<Line<'static>>,
    keys: Vec<Line<'static>>,
}

impl Card {
    /// Its rows in a feed `width` wide: the text, a blank row, the keys, and
    /// two borders.
    fn height(&self, width: u16) -> u16 {
        let inner = width.saturating_sub(4);
        wrapped_rows(&self.body, inner)
            .saturating_add(1)
            .saturating_add(wrapped_rows(&self.keys, inner))
            .saturating_add(2)
    }
}

/// The card under the feed while the run waits on the person: its title,
/// colour, and lines, ending in the keys that answer it. None while the run
/// drives itself or once it has finished. Keys past `width` are left to the
/// Space menu.
fn needs_card(slot: &RunSlot, width: usize, palette: Palette) -> Option<Card> {
    let run = &slot.run;
    if finished(run) {
        return None;
    }
    if slot.worker.is_some() {
        let terminal = slot.terminal()?;
        let stage = run.current_name().to_owned();
        let harness = run
            .workflow
            .stages
            .get(run.cursor)
            .map_or("the harness", |s| s.harness.as_str());
        let fg = Style::default().fg(palette.fg);
        if let Some(handoff) = &slot.ready_handoff {
            let mut body = vec![Line::styled(
                if terminal.finishing() {
                    format!("Stopping {harness} and concluding the stage from its handoff file…")
                } else {
                    format!(
                        "{harness} wrote its handoff and is still open. Finish now to run checks and review, or attach to inspect or exit it (/exit)."
                    )
                },
                fg,
            )];
            body.extend(handoff_lines(handoff, palette));
            let keys = if terminal.finishing() {
                vec![key_chips(
                    palette,
                    &[("h", "handoff"), ("C", "cancel")],
                    width,
                )]
            } else {
                vec![key_chips(
                    palette,
                    &[
                        ("e", "finish stage"),
                        ("t", "attach (/exit)"),
                        ("h", "handoff"),
                        ("C", "cancel"),
                    ],
                    width,
                )]
            };
            return Some(Card {
                title: if terminal.finishing() {
                    format!("● Finishing {stage}…")
                } else {
                    format!("◆ {stage} wrote its handoff")
                },
                color: if terminal.finishing() {
                    palette.accent
                } else {
                    palette.warn
                },
                body,
                keys,
            });
        }
        return Some(Card {
            title: format!("● {stage} · live in {harness}"),
            color: palette.accent,
            body: vec![Line::styled(
                format!(
                    "This interactive session is running in {harness}'s terminal. Press [t] to attach; exit {harness} (/exit) when done to hand off."
                ),
                fg,
            )],
            keys: vec![key_chips(
                palette,
                &[("t", "attach"), ("C", "cancel")],
                width,
            )],
        });
    }
    let stage = run.current_name().to_owned();
    let fg = Style::default().fg(palette.fg);
    let muted = Style::default().fg(palette.muted);
    let more = Line::from(vec![
        Span::styled("More: ", muted),
        Span::styled(
            "[Space]",
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    let mut lines = vec![];
    let mut keys = vec![];
    // Keys the engine refuses at this stage: fan-out stages have no session
    // to reopen and run unattended; a review's verdict cannot be rewritten;
    // a ship plan has no session and its preview is not what ships; a
    // checks-only stage has no harness to reopen or give another model.
    let current = run.workflow.stages.get(run.cursor);
    let checks_only = current.is_some_and(|s| s.checks_only());
    let role = current.map(|s| s.role);
    let fan_out = current.is_some_and(|s| s.fan_out.is_some());
    let ship = role == Some(crate::config::Role::Ship);
    let review = role == Some(crate::config::Role::Review);
    // Harnesses without resume support have no session to reopen.
    let resumable = current.is_some_and(|s| crate::adapters::resumable(&s.harness, &run.adapters));
    let offered = |pairs: &[(&'static str, &'static str)]| -> Vec<(&'static str, &'static str)> {
        pairs
            .iter()
            .copied()
            .filter(|(key, _)| !((fan_out || ship || checks_only) && matches!(*key, "t" | "i")))
            .filter(|(key, _)| !(checks_only && *key == "m"))
            .filter(|(key, _)| !((review || ship) && *key == "e"))
            .filter(|(key, _)| resumable || *key != "t")
            .collect()
    };
    if let Some(error) = &run.error {
        lines.push(Line::styled(
            storage::clean_terminal(error),
            Style::default().fg(palette.red),
        ));
        lines.push(Line::raw(""));
    }
    if let Some(reason) = run.pending_waiver() {
        lines.push(Line::styled(
            "The test stage reported that no check applies:",
            fg,
        ));
        lines.push(Line::styled(
            storage::clean_terminal(reason),
            fg.add_modifier(Modifier::BOLD),
        ));
        keys.push(key_chips(
            palette,
            &[
                ("a", "accept without checks"),
                ("y", "retry"),
                ("h", "handoff"),
            ],
            width,
        ));
        return Some(Card {
            title: format!("◆ {stage}: verification not applicable"),
            color: palette.warn,
            body: lines,
            keys,
        });
    }
    let title = match run.status {
        Status::AwaitingConfirmation => {
            let next = run
                .workflow
                .stages
                .iter()
                .zip(&run.stages)
                .skip(run.cursor + 1)
                .find(|(stage, state)| {
                    stage.enabled && !matches!(state.status, Status::Skipped | Status::Complete)
                })
                .map(|(stage, _)| stage.name.clone());
            lines.push(Line::styled(
                match next {
                    // A graph's stages start as their inputs finish, so the
                    // next one is not simply the one after.
                    _ if run.graph() => {
                        "The stage handed off. Accept it to continue the run.".into()
                    }
                    Some(next) => format!("The stage handed off. Accept it to continue to {next}."),
                    None => "The stage handed off. Accept it to finish the run.".into(),
                },
                fg,
            ));
            let handoff = run.stages.get(run.cursor).and_then(|s| s.handoff.as_ref());
            if let Some(handoff) = handoff {
                lines.extend(handoff_lines(handoff, palette));
            }
            keys.push(key_chips(
                palette,
                &offered(&[
                    ("a", "accept"),
                    ("t", "reopen session"),
                    ("y", "retry"),
                    ("e", "edit summary"),
                    ("h", "handoff"),
                ]),
                width,
            ));
            keys.push(more);
            format!("◆ {stage} needs you")
        }
        Status::Interactive => {
            let harness = run
                .workflow
                .stages
                .get(run.cursor)
                .map_or("its harness", |s| s.harness.as_str());
            lines.push(Line::styled(
                format!(
                    "This stage runs in {harness}'s own terminal. You drive it, then exit to hand off."
                ),
                fg,
            ));
            keys.push(key_chips(
                palette,
                &[("i", "open the terminal"), ("h", "handoff")],
                width,
            ));
            format!("◆ {stage} is ready for you")
        }
        // Left running by an earlier execution: continuing would fail it, so
        // retrying leads.
        Status::Running => {
            lines.push(Line::styled(
                "An earlier execution of this stage was interrupted. Retry it to pick up here.",
                fg,
            ));
            keys.push(key_chips(
                palette,
                &offered(&[("y", "retry"), ("i", "interactive"), ("m", "model")]),
                width,
            ));
            keys.push(more);
            format!("◆ {stage} was interrupted")
        }
        // Stopped between stages before they ran.
        _ => {
            lines.push(Line::styled(
                "The run stopped here; continuing picks up at this stage.",
                fg,
            ));
            keys.push(key_chips(
                palette,
                &offered(&[
                    ("c", "continue"),
                    ("y", "retry"),
                    ("i", "interactive"),
                    ("m", "model"),
                ]),
                width,
            ));
            keys.push(more);
            if run.cursor < run.workflow.stages.len() {
                format!("◆ {stage} is paused")
            } else {
                "◆ Run is paused".into()
            }
        }
    };
    Some(Card {
        title,
        color: palette.warn,
        body: lines,
        keys,
    })
}

/// What a handoff claims, in a line, then the start of its summary.
fn handoff_lines(handoff: &crate::handoff::Handoff, palette: Palette) -> Vec<Line<'static>> {
    use crate::handoff::TestStatus;
    let mut lines = vec![];
    if !handoff.structured {
        lines.push(Line::styled(
            "Text handoff, not structured: inspect it before accepting.",
            Style::default().fg(palette.warn),
        ));
    }
    let mut facts: Vec<Span<'static>> = vec![];
    let mut fact = |text: String, color| {
        if !facts.is_empty() {
            facts.push(Span::raw("   "));
        }
        facts.push(Span::styled(text, Style::default().fg(color)));
    };
    match handoff.files_changed.len() {
        0 => {}
        1 => fact("1 file changed".into(), palette.fg),
        n => fact(format!("{n} files changed"), palette.fg),
    }
    let count = |status| handoff.tests.iter().filter(|t| t.status == status).count();
    let (passed, failed) = (count(TestStatus::Passed), count(TestStatus::Failed));
    if passed > 0 {
        fact(format!("✓ {passed} passed"), palette.success);
    }
    if failed > 0 {
        fact(format!("✗ {failed} failed"), palette.red);
    }
    if !handoff.unresolved.is_empty() {
        fact(
            format!("{} unresolved", handoff.unresolved.len()),
            palette.warn,
        );
    }
    if !facts.is_empty() {
        lines.push(Line::from(facts));
    }
    let summary = storage::clean_terminal(&handoff.summary);
    let mut text = summary.lines().filter(|line| !line.trim().is_empty());
    let shown: Vec<_> = text.by_ref().take(3).collect();
    if !shown.is_empty() {
        lines.push(Line::raw(""));
    }
    for line in shown {
        lines.push(Line::styled(
            line.to_owned(),
            Style::default().fg(palette.fg),
        ));
    }
    if text.next().is_some() {
        lines.push(Line::styled(
            "… [h] shows the rest",
            Style::default().fg(palette.muted),
        ));
    }
    lines
}

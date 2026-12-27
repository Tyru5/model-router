import { useEffect, useState } from "react";
import { CheckCircle2, CircleDashed, RefreshCw } from "lucide-react";
import { harnessLogo, ProviderLogo } from "../components/ProviderLogo";
import { useAppStore } from "../store/useAppStore";

type Tab = "harnesses" | "stats" | "schedules";

export function HarnessesView() {
  const { doctor, loadingHarnesses, catalogs, stats, schedules, loadHarnessesData, loadHarnessStats, refreshCatalog, approveSchedule } =
    useAppStore();
  const [tab, setTab] = useState<Tab>("harnesses");
  useEffect(() => {
    if (tab === "stats" && stats === "idle") void loadHarnessStats();
  }, [tab, stats, loadHarnessStats]);
  const reports = doctor?.reports ?? [];
  const installed = reports.filter((r) => r.path).length;

  return (
    <div className="mr-form" style={{ maxWidth: "none" }}>
      <header className="mr-head mr-head-bar">
        <h1>Harnesses</h1>
        <div className="mr-seg" role="tablist">
          {(
            [
              ["harnesses", doctor ? `Installed (${installed}/${reports.length})` : "Installed"],
              ["stats", "How models performed"],
              ["schedules", `Schedules${schedules.length ? ` (${schedules.length})` : ""}`],
            ] as const
          ).map(([id, label]) => (
            <button key={id} type="button" role="tab" aria-selected={tab === id} onClick={() => setTab(id)}>
              {label}
            </button>
          ))}
        </div>
        <button type="button" className="mr-btn is-ghost" onClick={() => void loadHarnessesData()} disabled={loadingHarnesses}>
          <RefreshCw size={15} className={loadingHarnesses ? "mr-spin" : undefined} /> Check again
        </button>
      </header>

      {tab === "harnesses" && (
        <div className="mr-harness-grid">
          <div className="mr-boxed">
            <table className="mr-table">
              <thead>
                <tr>
                  <th>Harness</th>
                  <th>Status</th>
                  <th>Version</th>
                  <th>Sign-in</th>
                  <th style={{ textAlign: "right" }}>Models</th>
                </tr>
              </thead>
              <tbody>
                {loadingHarnesses && !doctor ? (
                  <tr>
                    <td colSpan={5} className="mr-faint" style={{ padding: 28, textAlign: "center" }}>
                      Looking for installed harnesses…
                    </td>
                  </tr>
                ) : (
                  reports.map((r) => {
                    const cat = catalogs[r.harness];
                    const ok = Boolean(r.path);
                    return (
                      <tr key={r.harness}>
                        <td className="is-name">
                          <span className="mr-harness-name">
                            <ProviderLogo logo={harnessLogo(r.harness)} name={r.harness} size={16} />
                            {r.harness}
                            {!r.builtin && <span className="mr-tag">custom</span>}
                          </span>
                        </td>
                        <td>
                          {ok ? (
                            <span className="mr-pill is-ok">
                              <CheckCircle2 size={14} /> Installed
                            </span>
                          ) : (
                            <span className="mr-pill is-off">
                              <CircleDashed size={14} /> Not found on PATH
                            </span>
                          )}
                        </td>
                        <td>
                          {r.version ? (
                            <span className={r.version_tested === false ? "mr-pill is-warn" : undefined}>
                              <code>{r.version}</code>
                              {r.version_tested === false && " · untested"}
                            </span>
                          ) : (
                            <span className="mr-faint">—</span>
                          )}
                        </td>
                        <td title={r.auth_hint?.detail || undefined}>
                          {r.auth_hint ? (
                            r.auth_hint.status === "ready" ? (
                              r.auth_hint.signals.join(", ") || "Signed in"
                            ) : (
                              <span className="mr-pill is-warn">Not signed in</span>
                            )
                          ) : (
                            <span className="mr-faint">—</span>
                          )}
                        </td>
                        <td style={{ textAlign: "right" }}>
                          {cat ? (
                            <span className="mr-mono">{cat.models.length} models</span>
                          ) : (
                            <button
                              type="button"
                              className="mr-btn is-ghost is-small"
                              disabled={!ok}
                              onClick={() => void refreshCatalog(r.harness)}
                            >
                              List models
                            </button>
                          )}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
          {doctor && (
            <dl className="mr-boxed mr-facts">
              <div>
                <dt>Sandbox</dt>
                <dd>{doctor.sandbox_line}</dd>
              </div>
              <div>
                <dt>Tools</dt>
                <dd>{doctor.tools_line}</dd>
              </div>
              {doctor.providers_line && (
                <div>
                  <dt>Provider keys</dt>
                  <dd>{doctor.providers_line}</dd>
                </div>
              )}
            </dl>
          )}
        </div>
      )}

      {tab === "stats" &&
        (stats === "idle" || stats === "loading" ? (
          <p className="mr-slate">Loading model performance…</p>
        ) : stats && stats.rows.length > 0 ? (
          <div className="mr-boxed">
            <table className="mr-table">
              <thead>
                <tr>
                  <th>Stage role</th>
                  <th>Harness · model</th>
                  <th className="num">Runs</th>
                  <th className="num">Passed</th>
                  <th className="num">Avg cost</th>
                </tr>
              </thead>
              <tbody>
                {stats.rows.map((row, i) => (
                  <tr key={i}>
                    <td>{row.role}</td>
                    <td className="is-name">
                      {row.harness} · <code>{row.model}</code>
                    </td>
                    <td className="num">{row.runs}</td>
                    <td className="num">{(row.success_rate * 100).toFixed(0)}%</td>
                    <td className="num">{row.mean_usd != null ? `$${row.mean_usd.toFixed(3)}` : "—"}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ) : (
          <p className="mr-slate">Finish a few runs and the router shows which models pass most often here.</p>
        ))}

      {tab === "schedules" &&
        (schedules.length === 0 ? (
          <p className="mr-slate">
            No scheduled runs. Add one with <code>model-router schedules add</code>.
          </p>
        ) : (
          <div className="mr-boxed">
            <table className="mr-table">
              <thead>
                <tr>
                  <th>Schedule</th>
                  <th>Task</th>
                  <th>When</th>
                  <th />
                </tr>
              </thead>
              <tbody>
                {schedules.map((s) => (
                  <tr key={s.id}>
                    <td className="is-name">
                      {s.id} <span className="mr-faint">· {s.workflow}</span>
                    </td>
                    <td>{s.task}</td>
                    <td>
                      <code>{s.trigger}</code>
                      {s.next_due && <span className="mr-faint"> · next {s.next_due}</span>}
                    </td>
                    <td style={{ textAlign: "right" }}>
                      {s.approved ? (
                        <span className="mr-pill is-ok">
                          <CheckCircle2 size={14} /> Approved
                        </span>
                      ) : (
                        <button
                          type="button"
                          className="mr-btn is-warn is-small"
                          disabled={!s.digest}
                          title={s.digest ? undefined : "Trust the project config, and check the schedule's workflow"}
                          onClick={() => void approveSchedule(s.id)}
                        >
                          Approve
                        </button>
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        ))}
    </div>
  );
}

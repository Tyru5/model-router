import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Check, Search } from "lucide-react";
import type { StageConfig } from "../api/types";
import { harnessColor } from "../lanes";
import { useAppStore } from "../store/useAppStore";
import { closeOnFocusOut, PickerTrigger, usePopover } from "./Picker";
import { harnessLogo, modelLogo, ProviderLogo } from "./ProviderLogo";

/** Shown until `doctor` answers. */
const BUILTINS = ["codex", "claude", "pi", "omp", "cursor", "antigravity", "opencode", "aider", "goose", "amp", "copilot"];
const RAIL = 192;
const LIST = 340;
const EFFORT = 164;
const HEIGHT = 384;

type Zone = "rail" | "list" | "effort";

interface ModelRow {
  id: string;
  label: string;
  provider: string;
  efforts: string[];
  typed?: boolean;
}

interface AgentPickerProps {
  stage: StageConfig;
  onChange: (patch: Partial<StageConfig>) => void;
}

/** Harness, model, and effort for one stage, in one popover. */
export function AgentPicker({ stage, onChange }: AgentPickerProps) {
  const doctor = useAppStore((s) => s.doctor);
  const catalogs = useAppStore((s) => s.catalogs);
  const catalogState = useAppStore((s) => s.catalogState);
  const ensureDoctor = useAppStore((s) => s.ensureDoctor);
  const ensureCatalog = useAppStore((s) => s.ensureCatalog);

  const id = useId();
  const [open, setOpen] = useState(false);
  const [browse, setBrowse] = useState(stage.harness);
  const [query, setQuery] = useState("");
  const [zone, setZone] = useState<Zone>("list");
  const [activeModel, setActiveModel] = useState(0);
  const [activeEffort, setActiveEffort] = useState(0);
  const trigger = useRef<HTMLButtonElement>(null);
  const pop = useRef<HTMLDivElement>(null);
  const rail = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const effortList = useRef<HTMLDivElement>(null);

  const harnesses = useMemo(() => {
    const names = doctor ? doctor.reports.map((r) => r.harness) : [...BUILTINS];
    if (stage.harness && !names.includes(stage.harness)) names.unshift(stage.harness);
    return names;
  }, [doctor, stage.harness]);

  // The stage's own model decides the effort levels.
  const own = catalogs[stage.harness];
  // A model ID can be listed under several providers, as in Rust's `efforts_for`.
  const sameModel = (id: string, provider: string) => id === (stage.model ?? "") && provider === (stage.provider ?? "");
  const ownModel = own?.models.find((m) => sameModel(m.id, m.provider));
  const levels = ownModel?.efforts.length ? ownModel.efforts : (own?.efforts ?? []);
  if (!own && stage.effort && !levels.includes(stage.effort)) levels.push(stage.effort);
  const efforts = [{ value: "", label: "Harness default" }, ...levels.map((l) => ({ value: l, label: l }))];
  const effortValue = stage.effort ?? "";
  const browsingOwn = browse === stage.harness;
  const showEffort = browsingOwn ? levels.length > 0 : (catalogs[browse]?.efforts.length ?? 0) > 0;

  const catalog = catalogs[browse];
  const state = catalogState[browse];
  const q = query.trim();
  const rows = useMemo(() => {
    const all: ModelRow[] = (catalog?.models ?? []).map((m) => ({
      id: m.id,
      label: m.id === "" ? "Harness default" : m.label || m.id,
      provider: m.provider,
      efforts: m.efforts,
    }));
    // A custom model ID the catalog doesn't list is still the stage's choice.
    if (browsingOwn && stage.model && !all.some((r) => sameModel(r.id, r.provider))) {
      all.unshift({ id: stage.model, label: stage.model, provider: stage.provider ?? "", efforts: [] });
    }
    const needle = q.toLowerCase();
    const shown = needle
      ? all.filter((r) => r.id.toLowerCase().includes(needle) || r.label.toLowerCase().includes(needle))
      : all;
    if (q && !all.some((r) => r.id === q)) {
      shown.push({ id: q, label: `Use "${q}"`, provider: "", efforts: [], typed: true });
    }
    return shown;
  }, [catalog, browsingOwn, stage.model, stage.provider, q]);
  const isSelected = (r: ModelRow) => browsingOwn && !r.typed && sameModel(r.id, r.provider);
  // The model's lab; the harness default row shows the harness's maker.
  const rowLogo = (r: ModelRow, harness: string) => (r.id === "" ? harnessLogo(harness) : modelLogo(r.id, r.provider));
  const stageLogo = stage.model ? modelLogo(stage.model, stage.provider ?? "") : harnessLogo(stage.harness);

  const style = usePopover(open, () => setOpen(false), trigger, pop, {
    width: RAIL + LIST + (showEffort ? EFFORT : 0),
    height: HEIGHT,
  });

  useEffect(() => {
    if (!open) return;
    ensureCatalog(browse);
    const i = rows.findIndex(isSelected);
    setActiveModel(Math.max(0, i));
  }, [open, browse, catalog]); // eslint-disable-line react-hooks/exhaustive-deps
  // A hidden (not yet placed) popover can't take focus.
  const placed = open && style.visibility !== "hidden";
  useEffect(() => {
    if (placed) search.current?.focus({ preventScroll: true });
  }, [placed]);
  useEffect(() => {
    if (!open) return;
    for (const el of [`${id}-h-${browse}`, `${id}-m-${activeModel}`, `${id}-e-${activeEffort}`]) {
      document.getElementById(el)?.scrollIntoView({ block: "nearest" });
    }
  }, [open, browse, activeModel, activeEffort, id, harnesses]);

  const show = () => {
    setBrowse(stage.harness);
    setQuery("");
    setZone("list");
    setActiveEffort(Math.max(0, efforts.findIndex((e) => e.value === effortValue)));
    setOpen(true);
    void ensureDoctor();
  };
  const close = () => {
    setOpen(false);
    trigger.current?.focus();
  };
  const focusZone = (z: Zone) => {
    setZone(z);
    (z === "rail" ? rail : z === "list" ? search : effortList).current?.focus({ preventScroll: true });
  };
  const browseTo = (h: string) => {
    if (h !== browse) setBrowse(h);
  };

  const pickModel = (r: ModelRow) => {
    // Re-picking the current model changes nothing, so it mustn't mark the workflow dirty.
    if (!r.typed && browse === stage.harness && sameModel(r.id, r.provider)) return;
    const known = r.efforts.length ? r.efforts : (catalog?.efforts ?? []);
    const sameHarness = browse === stage.harness;
    // A typed ID keeps the stage's provider, as the TUI's model field does.
    const provider = r.typed && sameHarness ? (stage.provider ?? "") : r.provider || "";
    const patch: Partial<StageConfig> = { harness: browse, model: r.id, provider };
    if (!sameHarness) {
      // As the TUI does: another harness's settings and effort don't carry over.
      patch.effort = "";
      patch.harness_settings = {};
    } else if (stage.effort && known.length > 0 && !known.includes(stage.effort)) {
      // Unknown levels (an empty list) leave the effort alone.
      patch.effort = "";
    }
    onChange(patch);
    if (r.typed) setQuery("");
  };
  const pickEffort = (value: string) => {
    if (value !== effortValue) onChange({ effort: value });
  };

  const onKey = (e: KeyboardEvent) => {
    const k = e.key;
    if (k === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close();
      return;
    }
    const step = k === "ArrowDown" ? 1 : k === "ArrowUp" ? -1 : 0;
    if (zone === "rail") {
      const i = harnesses.indexOf(browse);
      if (step) {
        e.preventDefault();
        browseTo(harnesses[Math.min(harnesses.length - 1, Math.max(0, i + step))]);
      } else if (k === "Home" || k === "End") {
        e.preventDefault();
        browseTo(harnesses[k === "Home" ? 0 : harnesses.length - 1]);
      } else if (k === "ArrowRight" || k === "Enter") {
        e.preventDefault();
        focusZone("list");
      }
    } else if (zone === "list") {
      const input = search.current;
      const atStart = !input || (input.selectionStart === 0 && input.selectionEnd === 0);
      const atEnd = !input || input.selectionStart === input.value.length;
      if (step) {
        e.preventDefault();
        setActiveModel((a) => Math.min(rows.length - 1, Math.max(0, a + step)));
      } else if (k === "Enter") {
        e.preventDefault();
        const r = rows[activeModel];
        if (r) pickModel(r);
      } else if (k === "ArrowLeft" && atStart) {
        e.preventDefault();
        focusZone("rail");
      } else if (k === "ArrowRight" && atEnd && showEffort && browsingOwn) {
        e.preventDefault();
        focusZone("effort");
      }
    } else {
      if (step) {
        e.preventDefault();
        setActiveEffort((a) => Math.min(efforts.length - 1, Math.max(0, a + step)));
      } else if (k === "Enter" || k === " ") {
        e.preventDefault();
        const choice = efforts[activeEffort];
        if (choice) pickEffort(choice.value);
      } else if (k === "ArrowLeft") {
        e.preventDefault();
        focusZone("list");
      }
    }
  };

  const status =
    state && state !== "loading" ? (
      <div className="mr-agent-status">
        <p>Couldn't read {browse}'s models.</p>
        <p className="mr-agent-error">{state.error}</p>
        <button type="button" className="mr-btn is-ghost is-small" onClick={() => void ensureCatalog(browse)}>
          Retry
        </button>
      </div>
    ) : !catalog ? (
      <p className="mr-agent-status" aria-live="polite">
        Reading {browse}'s models…
      </p>
    ) : null;

  return (
    <div className="mr-picker is-agent">
      <PickerTrigger
        ref={trigger}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-label={`Harness and model: ${stage.harness}, ${stage.model || "harness default"}${stage.effort ? `, effort ${stage.effort}` : ""}`}
        icon={<ProviderLogo logo={stageLogo} name={stage.model || stage.harness} />}
        label={
          <>
            {stage.harness}
            <span className="mr-trigger-sep"> / </span>
            {stage.model || "Harness default"}
          </>
        }
        sub={stage.effort || undefined}
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" || e.key === "ArrowUp") {
            e.preventDefault();
            show();
          } else if (e.key === "Escape" && open) {
            e.preventDefault();
            setOpen(false);
          }
        }}
      />
      {open && (
        <div
          ref={pop}
          role="dialog"
          aria-label="Choose harness, model, and effort"
          className={`mr-pop mr-agent-pop${showEffort ? "" : " no-effort"}`}
          style={style}
          onKeyDown={onKey}
          onBlur={(e) => closeOnFocusOut(e, trigger, () => setOpen(false))}
        >
          <div
            ref={rail}
            role="listbox"
            tabIndex={0}
            aria-label="Harness"
            aria-activedescendant={`${id}-h-${browse}`}
            className="mr-agent-rail"
            onFocus={() => setZone("rail")}
          >
            {harnesses.map((h) => {
              const report = doctor?.reports.find((r) => r.harness === h);
              const missing = Boolean(report && !report.path);
              return (
                <div
                  key={h}
                  id={`${id}-h-${h}`}
                  role="option"
                  aria-selected={h === browse}
                  className={`mr-agent-h${missing ? " is-missing" : ""}`}
                  style={{ ["--bar" as string]: harnessColor({ harness: h }) }}
                  onClick={() => {
                    browseTo(h);
                    focusZone("list");
                  }}
                >
                  <ProviderLogo logo={harnessLogo(h)} name={h} size={18} />
                  <b>{h}</b>
                  <small>{!report ? (doctor ? "Not checked" : "\u00a0") : missing ? "Not installed" : report.version || "Installed"}</small>
                  {h === stage.harness && <Check size={13} className="mr-agent-here" aria-label="Current harness" />}
                </div>
              );
            })}
          </div>

          <div className="mr-agent-models">
            <label className="mr-agent-search">
              <Search size={14} aria-hidden />
              <input
                ref={search}
                value={query}
                placeholder={`Search ${browse} models…`}
                aria-label={`Search ${browse} models`}
                aria-controls={`${id}-models`}
                aria-activedescendant={rows.length ? `${id}-m-${activeModel}` : undefined}
                spellCheck={false}
                onFocus={() => setZone("list")}
                onChange={(e) => {
                  setQuery(e.target.value);
                  setActiveModel(0);
                }}
              />
            </label>
            <div id={`${id}-models`} role="listbox" aria-label={`${browse} models`} className="mr-agent-list">
              {status}
              {rows.map((r, i) => (
                <div
                  key={r.typed ? "\u0000typed" : `${r.provider}\u0000${r.id}`}
                  id={`${id}-m-${i}`}
                  role="option"
                  aria-selected={isSelected(r)}
                  className={`mr-model${i === activeModel ? " is-active" : ""}${r.typed ? " is-typed" : ""}`}
                  onMouseMove={() => setActiveModel(i)}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => pickModel(r)}
                >
                  <ProviderLogo logo={rowLogo(r, browse)} name={r.id === "" ? browse : r.provider || r.label} />
                  <span className="mr-model-label">{r.label}</span>
                  {!r.typed && r.id && r.label !== r.id && <code>{r.id}</code>}
                  {isSelected(r) && <Check size={14} aria-hidden />}
                </div>
              ))}
              {catalog && rows.length === 0 && <p className="mr-agent-status">No models match.</p>}
            </div>
            {catalog?.note && <p className="mr-agent-note">{catalog.note}</p>}
          </div>

          {showEffort && (
            <div className="mr-agent-effort">
              <div className="mr-agent-col-title" id={`${id}-effort-title`}>
                Effort
              </div>
              {browsingOwn ? (
                <div
                  ref={effortList}
                  role="listbox"
                  tabIndex={0}
                  aria-labelledby={`${id}-effort-title`}
                  aria-activedescendant={`${id}-e-${activeEffort}`}
                  className="mr-agent-effort-list"
                  onFocus={() => setZone("effort")}
                >
                  {efforts.map((o, i) => (
                    <div
                      key={o.value}
                      id={`${id}-e-${i}`}
                      role="option"
                      aria-selected={o.value === effortValue}
                      className={`mr-effort${i === activeEffort && zone === "effort" ? " is-active" : ""}`}
                      onMouseMove={() => setActiveEffort(i)}
                      onClick={() => {
                        setActiveEffort(i);
                        pickEffort(o.value);
                      }}
                    >
                      <span className={o.value ? "" : "mr-effort-default"}>{o.label}</span>
                      {o.value && o.value === ownModel?.default_effort && <small>default</small>}
                      {o.value === effortValue && <Check size={14} aria-hidden />}
                    </div>
                  ))}
                </div>
              ) : (
                <p className="mr-agent-status">Pick a {browse} model first.</p>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

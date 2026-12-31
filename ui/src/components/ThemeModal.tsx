import React, { useEffect, useState } from "react";
import { Check, Download, Palette, RotateCcw, ShieldCheck, Upload, X } from "lucide-react";
import {
  BUILT_IN_THEMES,
  contrastRatio,
  exportThemeJson,
  normalizeHex,
  parseImportedThemeJson,
  pickAccessibleOnColor,
  type ThemeId,
  type ThemeSeeds,
} from "../lib/themes";
import { useAppStore } from "../store/useAppStore";

const SEED_FIELDS: Array<{ key: keyof ThemeSeeds; label: string }> = [
  { key: "background", label: "Background" },
  { key: "surface", label: "Surface" },
  { key: "elevated", label: "Elevated" },
  { key: "border", label: "Border" },
  { key: "foreground", label: "Foreground" },
  { key: "muted", label: "Muted Text" },
  { key: "primary", label: "Primary" },
  { key: "accent", label: "Accent / GPS" },
  { key: "dirty", label: "Unsaved Amber" },
  { key: "danger", label: "Danger" },
];

const ContrastPill: React.FC<{ label: string; fg: string; bg: string }> = ({ label, fg, bg }) => {
  const ratio = contrastRatio(fg, bg);
  const grade = ratio >= 7 ? "AAA" : ratio >= 4.5 ? "AA" : "LOW";
  const ok = ratio >= 4.5;
  return (
    <div
      className="flex items-center justify-between gap-2 px-2 py-1 rounded border text-[11px]"
      style={{
        backgroundColor: "var(--bg)",
        borderColor: ok ? "var(--border-subtle)" : "var(--danger)",
      }}
    >
      <span style={{ color: "var(--muted)" }}>{label}</span>
      <span className="inline-flex items-center gap-1.5 font-mono-num">
        <span style={{ color: "var(--fg)" }}>{ratio.toFixed(2)}:1</span>
        <span
          className="px-1 py-0.2 rounded text-[10px] font-semibold"
          style={{
            backgroundColor: ok ? "var(--tagged-bg)" : "var(--danger-bg)",
            color: ok ? "var(--tagged)" : "var(--danger)",
          }}
        >
          {grade}
        </span>
      </span>
    </div>
  );
};

export const ThemeModal: React.FC = () => {
  const open = useAppStore((s) => s.showThemeModal);
  const setOpen = useAppStore((s) => s.setShowThemeModal);
  const themeId = useAppStore((s) => s.themeId);
  const setThemeId = useAppStore((s) => s.setThemeId);
  const customSeeds = useAppStore((s) => s.customSeeds);
  const setCustomSeeds = useAppStore((s) => s.setCustomSeeds);
  const pushToast = useAppStore((s) => s.pushToast);

  const [jsonInput, setJsonInput] = useState("");
  const [importError, setImportError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, setOpen]);

  if (!open) return null;

  const activeSeeds =
    themeId === "custom" ? customSeeds : BUILT_IN_THEMES[themeId].seeds;
  const onPrimary = pickAccessibleOnColor(activeSeeds.primary);

  const handleSeedChange = (key: keyof ThemeSeeds, value: string) => {
    const norm = normalizeHex(value);
    if (!norm) return;
    const base = themeId === "custom" ? customSeeds : BUILT_IN_THEMES[themeId].seeds;
    const updated: ThemeSeeds = {
      ...base,
      [key]: norm,
      ...(key === "accent" ? { tagged: norm } : {}),
    };
    setCustomSeeds(updated);
  };

  const handleExportJson = () => {
    const content = exportThemeJson(
      themeId === "custom" ? "Custom GeoRustSetter Theme" : BUILT_IN_THEMES[themeId].name,
      activeSeeds,
    );
    const blob = new Blob([content], { type: "application/json;charset=utf-8" });
    const a = document.createElement("a");
    a.href = URL.createObjectURL(blob);
    a.download = `georustsetter-theme-${themeId}.json`;
    a.click();
    URL.revokeObjectURL(a.href);
    pushToast("success", "Exported theme JSON");
  };

  const handleImportText = () => {
    if (!jsonInput.trim()) return;
    const res = parseImportedThemeJson(jsonInput);
    if (res.error) {
      setImportError(res.error);
      return;
    }
    setImportError(null);
    setCustomSeeds(res.seeds);
    setJsonInput("");
    pushToast("success", "Applied custom JSON theme");
  };

  const handleImportFile = (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    if (!file) return;
    const reader = new FileReader();
    reader.onload = () => {
      const text = String(reader.result ?? "");
      const res = parseImportedThemeJson(text);
      if (res.error) {
        setImportError(res.error);
      } else {
        setImportError(null);
        setCustomSeeds(res.seeds);
        pushToast("success", `Imported theme "${file.name}"`);
      }
    };
    reader.readAsText(file);
    e.target.value = "";
  };

  return (
    <div
      role="dialog"
      aria-modal="true"
      aria-label="Theme Engine"
      className="fixed inset-0 z-50 flex items-center justify-center p-4"
      style={{ backgroundColor: "rgba(0, 0, 0, 0.62)", backdropFilter: "blur(4px)" }}
    >
      <div
        className="w-full max-w-2xl rounded-lg border flex flex-col max-h-[88vh] overflow-hidden"
        style={{
          backgroundColor: "var(--surface)",
          borderColor: "var(--border)",
          boxShadow: "var(--shadow-lg)",
        }}
      >
        {/* Header */}
        <div
          className="px-4 py-3 border-b flex items-center justify-between"
          style={{ borderColor: "var(--border)" }}
        >
          <div className="flex items-center gap-2">
            <Palette
              className="w-4 h-4"
              strokeWidth={1.75}
              style={{ color: "var(--primary-text)" }}
              aria-hidden="true"
            />
            <h2 className="text-sm font-semibold">Photography Theme Engine & Custom JSON Tokens</h2>
          </div>
          <button
            type="button"
            onClick={() => setOpen(false)}
            aria-label="Close theme modal"
            className="p-1 rounded hover:bg-[var(--hover)]"
            style={{ color: "var(--muted)" }}
          >
            <X className="w-4 h-4" strokeWidth={2} aria-hidden="true" />
          </button>
        </div>

        {/* Body */}
        <div className="p-4 space-y-4 overflow-y-auto">
          {/* Built-in Presets */}
          <div>
            <h3 className="text-[11px] font-semibold uppercase tracking-wider mb-2" style={{ color: "var(--muted)" }}>
              Built-in Calibrated Themes
            </h3>
            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
              {(Object.keys(BUILT_IN_THEMES) as Array<Exclude<ThemeId, "custom">>).map((id) => {
                const t = BUILT_IN_THEMES[id];
                const active = themeId === id;
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => setThemeId(id)}
                    aria-pressed={active}
                    className="p-3 rounded-md border text-left grs-transition flex flex-col gap-2"
                    style={{
                      backgroundColor: "var(--bg)",
                      borderColor: active ? "var(--primary)" : "var(--border-subtle)",
                      boxShadow: active ? "0 0 0 1px var(--primary)" : "none",
                    }}
                  >
                    <div className="flex items-center justify-between">
                      <span className="text-xs font-semibold">{t.name}</span>
                      {active && (
                        <Check className="w-3.5 h-3.5" style={{ color: "var(--primary-text)" }} aria-hidden="true" />
                      )}
                    </div>
                    <div className="flex items-center gap-1">
                      {[t.seeds.background, t.seeds.surface, t.seeds.elevated, t.seeds.primary, t.seeds.tagged, t.seeds.dirty].map(
                        (hex, idx) => (
                          <span
                            key={idx}
                            className="h-4 flex-1 rounded-sm border"
                            style={{ backgroundColor: hex, borderColor: "rgba(128,128,128,0.28)" }}
                          />
                        ),
                      )}
                    </div>
                    <p className="text-[11px] leading-snug" style={{ color: "var(--muted)" }}>
                      {t.description}
                    </p>
                  </button>
                );
              })}
            </div>
          </div>

          {/* Live WCAG 2.1 Contrast Verification */}
          <div>
            <div className="flex items-center gap-1.5 text-[11px] font-semibold uppercase tracking-wider mb-2" style={{ color: "var(--muted)" }}>
              <ShieldCheck className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
              <span>Real-Time WCAG 2.1 Contrast Check</span>
            </div>
            <div className="grid grid-cols-2 gap-2">
              <ContrastPill label="Text / Background" fg={activeSeeds.foreground} bg={activeSeeds.background} />
              <ContrastPill label="Text / Surface" fg={activeSeeds.foreground} bg={activeSeeds.surface} />
              <ContrastPill label="Muted / Surface" fg={activeSeeds.muted} bg={activeSeeds.surface} />
              <ContrastPill label="Button / Primary" fg={onPrimary} bg={activeSeeds.primary} />
            </div>
          </div>

          {/* Live Seed Token Editor */}
          <div>
            <div className="flex items-center justify-between mb-2">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
                Custom Seed Colors {themeId === "custom" ? "(Active)" : "(Click any swatch to customize)"}
              </h3>
              <button
                type="button"
                onClick={() => {
                  setCustomSeeds({ ...BUILT_IN_THEMES.darkroom.seeds });
                  setThemeId("darkroom");
                }}
                className="inline-flex items-center gap-1 text-[11px] hover:underline"
                style={{ color: "var(--muted)" }}
              >
                <RotateCcw className="w-3 h-3" strokeWidth={1.75} aria-hidden="true" />
                <span>Reset Default</span>
              </button>
            </div>

            <div className="grid grid-cols-2 sm:grid-cols-5 gap-2">
              {SEED_FIELDS.map(({ key, label }) => {
                const value = activeSeeds[key];
                return (
                  <label
                    key={key}
                    className="p-2 rounded border flex flex-col gap-1 cursor-pointer"
                    style={{ backgroundColor: "var(--bg)", borderColor: "var(--border-subtle)" }}
                  >
                    <span className="text-[10px]" style={{ color: "var(--muted)" }}>
                      {label}
                    </span>
                    <div className="flex items-center gap-1.5">
                      <input
                        type="color"
                        value={value}
                        onChange={(e) => handleSeedChange(key, e.target.value)}
                        aria-label={`Pick ${label} color`}
                        className="w-6 h-5 rounded border-0 bg-transparent p-0 cursor-pointer"
                      />
                      <span className="font-mono-num text-[11px] uppercase">{value}</span>
                    </div>
                  </label>
                );
              })}
            </div>
          </div>

          {/* Import / Export JSON */}
          <div className="space-y-2">
            <div className="flex items-center justify-between">
              <h3 className="text-[11px] font-semibold uppercase tracking-wider" style={{ color: "var(--muted)" }}>
                Import / Export JSON Theme
              </h3>
              <div className="flex items-center gap-1.5">
                <label
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded text-xs font-medium border cursor-pointer grs-transition hover:bg-[var(--hover)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--fg)",
                  }}
                >
                  <Upload className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Import File</span>
                  <input
                    type="file"
                    accept="application/json,.json"
                    onChange={handleImportFile}
                    className="sr-only"
                  />
                </label>
                <button
                  type="button"
                  onClick={handleExportJson}
                  className="inline-flex items-center gap-1 px-2.5 py-1 rounded text-xs font-medium border grs-transition hover:bg-[var(--hover)]"
                  style={{
                    backgroundColor: "var(--elevated)",
                    borderColor: "var(--border)",
                    color: "var(--fg)",
                  }}
                >
                  <Download className="w-3.5 h-3.5" strokeWidth={1.75} aria-hidden="true" />
                  <span>Export JSON</span>
                </button>
              </div>
            </div>

            <div className="flex gap-2">
              <textarea
                rows={3}
                value={jsonInput}
                onChange={(e) => setJsonInput(e.target.value)}
                placeholder='Paste theme JSON e.g. {"background":"#111113","surface":"#18181B","foreground":"#F4F4F5","primary":"#0EA5E9","accent":"#10B981","border":"#323238"}'
                aria-label="Paste custom theme JSON"
                className="flex-1 px-2.5 py-1.5 rounded text-xs font-mono-num border resize-none"
                style={{
                  backgroundColor: "var(--bg)",
                  borderColor: importError ? "var(--danger)" : "var(--border)",
                  color: "var(--fg)",
                }}
              />
              <button
                type="button"
                onClick={handleImportText}
                disabled={!jsonInput.trim()}
                className="px-3 rounded text-xs font-semibold shrink-0"
                style={{
                  backgroundColor: "var(--primary)",
                  color: "var(--on-primary)",
                }}
              >
                Apply JSON
              </button>
            </div>
            {importError && (
              <p className="text-xs" style={{ color: "var(--danger)" }}>
                {importError}
              </p>
            )}
          </div>
        </div>
      </div>
    </div>
  );
};

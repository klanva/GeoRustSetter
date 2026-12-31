export type ThemeId = "darkroom" | "daylight" | "obsidian" | "custom";

export interface ThemeSeeds {
  background: string;
  surface: string;
  elevated: string;
  border: string;
  foreground: string;
  muted: string;
  primary: string;
  accent: string;
  tagged: string;
  dirty: string;
  danger: string;
}

export interface BuiltInTheme {
  id: Exclude<ThemeId, "custom">;
  name: string;
  description: string;
  mode: "dark" | "light";
  seeds: ThemeSeeds;
}

export interface ExportedThemeJson {
  schema: "georustsetter-theme-v1";
  name: string;
  seeds: ThemeSeeds;
}

export const BUILT_IN_THEMES: Record<Exclude<ThemeId, "custom">, BuiltInTheme> = {
  darkroom: {
    id: "darkroom",
    name: "Darkroom Neutral",
    description:
      "Color-neutral graphite workspace (zero purple cast) for accurate RAW & JPEG color evaluation.",
    mode: "dark",
    seeds: {
      background: "#111113",
      surface: "#18181B",
      elevated: "#222226",
      border: "#323238",
      foreground: "#F4F4F5",
      muted: "#A1A1AA",
      primary: "#0EA5E9",
      accent: "#10B981",
      tagged: "#10B981",
      dirty: "#F59E0B",
      danger: "#EF4444",
    },
  },
  daylight: {
    id: "daylight",
    name: "Daylight Studio",
    description:
      "High-contrast cool neutral studio light surface optimized for sunlit studio displays.",
    mode: "light",
    seeds: {
      background: "#F8FAFC",
      surface: "#FFFFFF",
      elevated: "#F1F5F9",
      border: "#CBD5E1",
      foreground: "#0F172A",
      muted: "#475569",
      primary: "#0369A1",
      accent: "#047857",
      tagged: "#047857",
      dirty: "#B45309",
      danger: "#DC2626",
    },
  },
  obsidian: {
    id: "obsidian",
    name: "OLED Obsidian",
    description:
      "True #000000 zero-glow blacks with crisp contrast for OLED reference monitors.",
    mode: "dark",
    seeds: {
      background: "#000000",
      surface: "#0C0C0C",
      elevated: "#18181B",
      border: "#3F3F46",
      foreground: "#FAFAFA",
      muted: "#A1A1AA",
      primary: "#38BDF8",
      accent: "#10B981",
      tagged: "#10B981",
      dirty: "#F59E0B",
      danger: "#F87171",
    },
  },
};

const STORAGE_THEME_ID = "grs.theme.id";
const STORAGE_CUSTOM_SEEDS = "grs.theme.custom.v1";

export function normalizeHex(input: string): string | null {
  const clean = input.trim();
  const m = /^#?([0-9a-fA-F]{6})$/.exec(clean);
  if (m) return `#${m[1].toUpperCase()}`;
  const m3 = /^#?([0-9a-fA-F]{3})$/.exec(clean);
  if (m3) {
    const [r, g, b] = m3[1].split("");
    return `#${r}${r}${g}${g}${b}${b}`.toUpperCase();
  }
  return null;
}

export function hexToRgb(hex: string): [number, number, number] {
  const norm = normalizeHex(hex) ?? "#000000";
  const r = parseInt(norm.slice(1, 3), 16);
  const g = parseInt(norm.slice(3, 5), 16);
  const b = parseInt(norm.slice(5, 7), 16);
  return [r, g, b];
}

export function relativeLuminance(hex: string): number {
  const [r, g, b] = hexToRgb(hex).map((v) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrastRatio(hexA: string, hexB: string): number {
  const lumA = relativeLuminance(hexA);
  const lumB = relativeLuminance(hexB);
  const lighter = Math.max(lumA, lumB);
  const darker = Math.min(lumA, lumB);
  return (lighter + 0.05) / (darker + 0.05);
}

export function pickAccessibleOnColor(bgHex: string): string {
  const darkCandidate = "#04131C";
  const lightCandidate = "#FFFFFF";
  return contrastRatio(bgHex, darkCandidate) >= contrastRatio(bgHex, lightCandidate)
    ? darkCandidate
    : lightCandidate;
}

function mixHex(hexA: string, hexB: string, weightA: number): string {
  const [r1, g1, b1] = hexToRgb(hexA);
  const [r2, g2, b2] = hexToRgb(hexB);
  const w2 = 1 - weightA;
  const r = Math.round(r1 * weightA + r2 * w2);
  const g = Math.round(g1 * weightA + g2 * w2);
  const b = Math.round(b1 * weightA + b2 * w2);
  return `#${r.toString(16).padStart(2, "0")}${g.toString(16).padStart(2, "0")}${b.toString(16).padStart(2, "0")}`.toUpperCase();
}

function hexToRgba(hex: string, alpha: number): string {
  const [r, g, b] = hexToRgb(hex);
  return `rgba(${r}, ${g}, ${b}, ${alpha})`;
}

const CUSTOM_CSS_VARS = [
  "--bg",
  "--surface",
  "--elevated",
  "--hover",
  "--border",
  "--border-subtle",
  "--fg",
  "--muted",
  "--primary",
  "--primary-hover",
  "--primary-text",
  "--on-primary",
  "--accent",
  "--tagged",
  "--tagged-bg",
  "--dirty",
  "--dirty-bg",
  "--danger",
  "--danger-bg",
  "--primary-bg",
  "--ring",
  "--map-icon-filter",
  "color-scheme",
];

export function isLightTheme(themeId: ThemeId, customSeeds: ThemeSeeds): boolean {
  if (themeId === "daylight") return true;
  if (themeId === "darkroom" || themeId === "obsidian") return false;
  return relativeLuminance(customSeeds.background) > 0.35;
}

export function applyThemeToDocument(themeId: ThemeId, customSeeds: ThemeSeeds): void {
  if (typeof document === "undefined") return;
  const root = document.documentElement;

  for (const prop of CUSTOM_CSS_VARS) {
    root.style.removeProperty(prop);
  }

  if (themeId !== "custom") {
    root.setAttribute("data-theme", themeId);
    return;
  }

  const light = relativeLuminance(customSeeds.background) > 0.35;
  root.setAttribute("data-theme", light ? "daylight" : "darkroom");

  const hover = mixHex(customSeeds.elevated, customSeeds.foreground, 0.9);
  const borderSubtle = mixHex(customSeeds.border, customSeeds.surface, 0.55);
  const onPrimary = pickAccessibleOnColor(customSeeds.primary);
  const primaryHover = light
    ? mixHex(customSeeds.primary, "#000000", 0.86)
    : mixHex(customSeeds.primary, "#FFFFFF", 0.84);
  const primaryText =
    contrastRatio(customSeeds.primary, customSeeds.surface) >= 4.5
      ? customSeeds.primary
      : light
        ? mixHex(customSeeds.primary, "#000000", 0.72)
        : mixHex(customSeeds.primary, "#FFFFFF", 0.72);

  root.style.setProperty("--bg", customSeeds.background);
  root.style.setProperty("--surface", customSeeds.surface);
  root.style.setProperty("--elevated", customSeeds.elevated);
  root.style.setProperty("--hover", hover);
  root.style.setProperty("--border", customSeeds.border);
  root.style.setProperty("--border-subtle", borderSubtle);
  root.style.setProperty("--fg", customSeeds.foreground);
  root.style.setProperty("--muted", customSeeds.muted);
  root.style.setProperty("--primary", customSeeds.primary);
  root.style.setProperty("--primary-hover", primaryHover);
  root.style.setProperty("--primary-text", primaryText);
  root.style.setProperty("--on-primary", onPrimary);
  root.style.setProperty("--accent", customSeeds.accent);
  root.style.setProperty("--tagged", customSeeds.tagged);
  root.style.setProperty("--tagged-bg", hexToRgba(customSeeds.tagged, 0.14));
  root.style.setProperty("--dirty", customSeeds.dirty);
  root.style.setProperty("--dirty-bg", hexToRgba(customSeeds.dirty, 0.15));
  root.style.setProperty("--danger", customSeeds.danger);
  root.style.setProperty("--danger-bg", hexToRgba(customSeeds.danger, 0.14));
  root.style.setProperty("--primary-bg", hexToRgba(customSeeds.primary, 0.14));
  root.style.setProperty("--ring", customSeeds.primary);
  root.style.setProperty("--map-icon-filter", light ? "none" : "invert(0.92)");
  root.style.setProperty("color-scheme", light ? "light" : "dark");
}

export function loadPersistedTheme(): { themeId: ThemeId; customSeeds: ThemeSeeds } {
  const defaultSeeds = { ...BUILT_IN_THEMES.darkroom.seeds };
  if (typeof window === "undefined") {
    return { themeId: "darkroom", customSeeds: defaultSeeds };
  }
  try {
    const rawId = window.localStorage.getItem(STORAGE_THEME_ID);
    const themeId: ThemeId =
      rawId === "darkroom" || rawId === "daylight" || rawId === "obsidian" || rawId === "custom"
        ? rawId
        : "darkroom";

    const rawCustom = window.localStorage.getItem(STORAGE_CUSTOM_SEEDS);
    if (rawCustom) {
      const parsed = JSON.parse(rawCustom) as Partial<ThemeSeeds>;
      const merged: ThemeSeeds = { ...defaultSeeds };
      for (const key of Object.keys(defaultSeeds) as Array<keyof ThemeSeeds>) {
        const val = parsed[key];
        if (typeof val === "string") {
          const norm = normalizeHex(val);
          if (norm) merged[key] = norm;
        }
      }
      return { themeId, customSeeds: merged };
    }
    return { themeId, customSeeds: defaultSeeds };
  } catch {
    return { themeId: "darkroom", customSeeds: defaultSeeds };
  }
}

export function persistTheme(themeId: ThemeId, customSeeds: ThemeSeeds): void {
  if (typeof window === "undefined") return;
  try {
    window.localStorage.setItem(STORAGE_THEME_ID, themeId);
    window.localStorage.setItem(STORAGE_CUSTOM_SEEDS, JSON.stringify(customSeeds));
  } catch {
    // Ignore storage quota errors
  }
}

export function exportThemeJson(name: string, seeds: ThemeSeeds): string {
  const payload: ExportedThemeJson = {
    schema: "georustsetter-theme-v1",
    name,
    seeds,
  };
  return JSON.stringify(payload, null, 2);
}

export function parseImportedThemeJson(raw: string): { seeds: ThemeSeeds; error?: string } {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    const source =
      parsed.seeds && typeof parsed.seeds === "object"
        ? (parsed.seeds as Record<string, unknown>)
        : parsed;

    const base: ThemeSeeds = { ...BUILT_IN_THEMES.darkroom.seeds };
    const requiredKeys: Array<keyof ThemeSeeds> = [
      "background",
      "surface",
      "foreground",
      "primary",
      "border",
    ];
    for (const key of requiredKeys) {
      if (typeof source[key] !== "string" || !normalizeHex(source[key] as string)) {
        return { seeds: base, error: `Missing or invalid hex color for "${key}"` };
      }
    }
    for (const key of Object.keys(base) as Array<keyof ThemeSeeds>) {
      const candidate = source[key];
      if (typeof candidate === "string") {
        const norm = normalizeHex(candidate);
        if (norm) base[key] = norm;
      }
    }
    if (!source.elevated) {
      base.elevated = mixHex(base.surface, base.foreground, 0.92);
    }
    if (!source.muted) {
      base.muted = mixHex(base.foreground, base.surface, 0.68);
    }
    if (!source.tagged && source.accent) {
      base.tagged = base.accent;
    }
    return { seeds: base };
  } catch (e) {
    return {
      seeds: { ...BUILT_IN_THEMES.darkroom.seeds },
      error: e instanceof Error ? e.message : "Invalid JSON",
    };
  }
}

// Self-contained browser utilities used by the Ghostty WASM terminal surface,
// replacing @t3tools/* workspace helpers so terminal/ghostty/ has zero external
// framework dependencies.

export const SELECTION_MULTI_CLICK_INTERVAL_MS = 500;

export function isMacPlatform(platform?: string): boolean {
  const p = (platform ?? (typeof navigator !== "undefined" ? navigator.platform : "")).toLowerCase();
  return p.includes("mac");
}

export const US_SHIFTED_TO_UNSHIFTED_KEYS = new Map<string, string>([
  ["~", "`"],
  ["!", "1"],
  ["@", "2"],
  ["#", "3"],
  ["$", "4"],
  ["%", "5"],
  ["^", "6"],
  ["&", "7"],
  ["*", "8"],
  ["(", "9"],
  [")", "0"],
  ["_", "-"],
  ["+", "="],
  ["{", "["],
  ["}", "]"],
  ["|", "\\"],
  [":", ";"],
  ['"', "'"],
  ["<", ","],
  [">", "."],
  ["?", "/"],
]);

export function resolveEventKeys(event: Pick<KeyboardEvent, "key" | "code">): Set<string> {
  const keys = new Set<string>();
  if (event.key) {
    keys.add(event.key.toLowerCase());
  }
  if (event.code) {
    const code = event.code.toLowerCase();
    keys.add(code);
    if (code.startsWith("key") && code.length === 4) {
      keys.add(code[3]!);
    } else if (code.startsWith("digit") && code.length === 6) {
      keys.add(code[5]!);
    }
  }
  return keys;
}

export function isMonospaceFamily(family: string): boolean {
  const lower = family.toLowerCase();
  return (
    lower.includes("mono") ||
    lower.includes("code") ||
    lower.includes("consolas") ||
    lower.includes("menlo") ||
    lower.includes("courier") ||
    lower.includes("hack") ||
    lower.includes("iosevka") ||
    lower.includes("fira") ||
    lower.includes("jetbrains") ||
    lower.includes("cascadia")
  );
}

export function observeResize(element: HTMLElement, onResize: () => void): () => void {
  if (typeof ResizeObserver === "undefined") {
    return () => {};
  }
  const observer = new ResizeObserver(() => onResize());
  observer.observe(element);
  return () => observer.disconnect();
}

export interface WrappedLineSegment {
  bufferLineNumber: number;
  startIndex: number;
  endIndex: number;
}

export interface WrappedTerminalLinkLine {
  text: string;
  segments: WrappedLineSegment[];
}

export interface TerminalBufferLineLike {
  isWrapped: boolean;
  translateToString: (trimRight?: boolean) => string;
}

export function collectWrappedTerminalLinkLine(
  lineNumber: number,
  getLine: (index: number) => TerminalBufferLineLike | null,
): WrappedTerminalLinkLine | null {
  let start = lineNumber - 1;
  const current = getLine(start);
  if (!current) return null;
  while (start > 0) {
    const line = getLine(start);
    if (!line?.isWrapped) break;
    start -= 1;
  }
  let text = "";
  const segments: WrappedLineSegment[] = [];
  for (let idx = start; ; idx += 1) {
    const line = getLine(idx);
    if (!line) break;
    if (idx > start && !line.isWrapped) break;
    const next = getLine(idx + 1);
    const chunk = line.translateToString(!(next?.isWrapped ?? false));
    const startIndex = text.length;
    text += chunk;
    segments.push({
      bufferLineNumber: idx + 1,
      startIndex,
      endIndex: text.length,
    });
  }
  return segments.length > 0 ? { text, segments } : null;
}

export interface ExtractedTerminalLink {
  text: string;
  start: number;
  end: number;
  fallback?: { text: string; end: number };
}

const LINK_PATTERN = /\bhttps?:\/\/[^\s<>"{}|\\^`[\]]+/g;

export function extractTerminalLinks(text: string): ExtractedTerminalLink[] {
  const results: ExtractedTerminalLink[] = [];
  LINK_PATTERN.lastIndex = 0;
  let match: RegExpExecArray | null;
  while ((match = LINK_PATTERN.exec(text)) !== null) {
    let raw = match[0];
    while (raw.length > 0 && /[.,;:!?)]$/.test(raw)) {
      raw = raw.slice(0, -1);
    }
    if (raw.length > 0) {
      results.push({
        text: raw,
        start: match.index,
        end: match.index + raw.length,
      });
    }
  }
  return results;
}

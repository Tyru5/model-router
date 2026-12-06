// Provider and harness logos from Lobe Icons (MIT, assets/providers/LICENSE),
// copied unchanged from @lobehub/icons-static-svg 1.107.0.
const SVGS = import.meta.glob<string>("../assets/providers/*.svg", { query: "?raw", import: "default", eager: true });
const LOGOS: Record<string, string> = Object.fromEntries(
  Object.entries(SVGS).map(([path, svg]) => [path.replace(/^.*\/|\.svg$/g, ""), svg]),
);

/** Lab names, matched as whole words in a model ID first, then its provider. */
const MODEL_LOGOS: [string, RegExp][] = [
  ["claude", /(^|[^a-z])(claude|opus|sonnet|haiku|fable|mythos|anthropic)/],
  ["openai", /(^|[^a-z])(gpt|o[1-9]|codex|chatgpt|openai|davinci)([^a-z]|$)/],
  ["gemini", /(^|[^a-z])(gemini|gemma|google|vertex)/],
  ["xai", /(^|[^a-z])(grok|xai|x-ai)([^a-z]|$)/],
  ["meta", /(^|[^a-z])(llama|meta|muse)([^a-z]|$)/],
  ["mistral", /(^|[^a-z])(mistral|mixtral|codestral|devstral|magistral|ministral|pixtral)/],
  ["deepseek", /(^|[^a-z])deepseek/],
  ["qwen", /(^|[^a-z])(qwen|qwq|alibaba|dashscope)/],
  ["kimi", /(^|[^a-z])(kimi|moonshot)/],
  ["zhipu", /(^|[^a-z])(glm|chatglm|zhipu|z-ai|zai)([^a-z]|$)/],
  ["minimax", /(^|[^a-z])minimax/],
  ["nvidia", /(^|[^a-z])(nemotron|nvidia)/],
  ["cohere", /(^|[^a-z])(cohere|command-[ra])/],
  ["cursor", /(^|[^a-z])(cursor|composer)([^a-z]|$)/],
  ["openrouter", /(^|[^a-z])openrouter/],
];

/** The logo for a model's lab, or null when neither its ID nor provider names one. */
export function modelLogo(id: string, provider = ""): string | null {
  for (const text of [id.toLowerCase(), provider.toLowerCase()]) {
    if (!text) continue;
    for (const [logo, re] of MODEL_LOGOS) if (re.test(text)) return logo;
  }
  return null;
}

const HARNESS_LOGOS: Record<string, string> = {
  codex: "openai",
  claude: "claude",
  cursor: "cursor",
  antigravity: "antigravity",
  gemini: "gemini",
  opencode: "opencode",
  goose: "goose",
  amp: "amp",
  copilot: "githubcopilot",
};

/** The logo of the harness's maker; whole words, so a wrapper such as `mock-codex` gets Codex's. */
export function harnessLogo(harness: string): string | null {
  for (const word of harness.toLowerCase().split(/[^a-z0-9]+/)) {
    if (HARNESS_LOGOS[word]) return HARNESS_LOGOS[word];
  }
  return null;
}

/** A logo, or the name's first letter in a tile when there is no known logo. */
export function ProviderLogo({ logo, name, size = 16 }: { logo: string | null; name: string; size?: number }) {
  const svg = logo ? LOGOS[logo] : undefined;
  if (svg) {
    // Bundled files from this repo, not user input.
    return <span className="mr-logo" style={{ width: size, height: size }} aria-hidden dangerouslySetInnerHTML={{ __html: svg }} />;
  }
  return (
    <span className="mr-logo is-letter" style={{ width: size, height: size, fontSize: size * 0.62 }} aria-hidden>
      {(name.replace(/[^a-z0-9]/gi, "")[0] ?? "?").toUpperCase()}
    </span>
  );
}

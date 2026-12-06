// Builds the site into dist/: copies the landing page and its assets, and
// renders ../docs/*.md into /docs pages. Vercel runs this (`npm run build`).
import { execFileSync } from "node:child_process";
import { cpSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, posix } from "node:path";
import { fileURLToPath } from "node:url";
import { Marked } from "marked";
import GithubSlugger from "github-slugger";
import hljs from "highlight.js/lib/core";
import bash from "highlight.js/lib/languages/bash";
import ini from "highlight.js/lib/languages/ini";
import json from "highlight.js/lib/languages/json";
import markdown from "highlight.js/lib/languages/markdown";

// The fence languages docs/*.md use (aliases cover sh and toml). Other fences,
// including `text` and unlabeled ones, render plain.
for (const [name, lang] of Object.entries({ bash, ini, json, markdown })) hljs.registerLanguage(name, lang);

const site = dirname(fileURLToPath(import.meta.url));
const docsDir = join(site, "..", "docs");
const out = join(site, "dist");
const repo = "https://github.com/Tyru5/model-router";

// Sidebar order. Every docs/*.md must appear here, so a new page is not
// silently left off the site.
const groups = [
  ["Use", ["workflows", "tui", "desktop", "harnesses", "configuration", "delegation", "cost", "themes"]],
  ["Reference", ["automation", "serve", "safety", "adapters"]],
];

const names = readdirSync(docsDir).filter((f) => f.endsWith(".md")).map((f) => f.slice(0, -3));
const listed = new Set(groups.flatMap(([, pages]) => pages));
const missing = names.filter((n) => n !== "index" && !listed.has(n));
const stale = [...listed].filter((n) => !names.includes(n));
if (missing.length || stale.length) {
  throw new Error(`site/build.mjs groups out of date: missing ${missing}, stale ${stale}`);
}

const sources = Object.fromEntries(names.map((n) => [n, readFileSync(join(docsDir, `${n}.md`), "utf8")]));
// Sidebar and <title> labels where a page's H1 is too long or too vague.
const labels = { index: "Documentation", serve: "Serve (MCP and HTTP)" };
const titles = Object.fromEntries(names.map((n) => [n, labels[n] ?? stripMd(sources[n].match(/^# (.+)$/m)[1])]));

// Pages whose first paragraph is missing or does not describe the page.
const descriptions = {
  index:
    "Model Router documentation: workflows, the TUI, harnesses and models, configuration, delegation, cost, the CLI, serve, safety, and adapters.",
};

// Plain text from inline Markdown. Emphasis markers go; code spans keep their
// text as is, so names like `timeout_seconds` survive.
function stripMd(s) {
  return s
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .split(/(`[^`]*`)/)
    .map((part, i) =>
      i % 2
        ? part.slice(1, -1)
        : part.replace(/(\*\*|__|\*)(\S(?:.*?\S)?)\1/g, "$2").replace(/(^|\W)_(\S(?:.*?\S)?)_(?=\W|$)/g, "$1$2"),
    )
    .join("");
}

function esc(s) {
  return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

// docs/foo.md#x -> /docs/foo#x; other repo paths -> GitHub.
function rewrite(href) {
  if (/^[a-z]+:|^#/i.test(href)) return href;
  const [path, hash] = href.split("#");
  const page = path.match(/^([\w-]+)\.md$/)?.[1];
  if (page && names.includes(page)) {
    return (page === "index" ? "/docs" : `/docs/${page}`) + (hash ? `#${hash}` : "");
  }
  return `${repo}/blob/main/${posix.normalize(posix.join("docs", path))}${hash ? `#${hash}` : ""}`;
}

function render(name) {
  // GitHub's heading ids, so existing docs/foo.md#anchor links keep working.
  const slugger = new GithubSlugger();
  const toc = [];
  const marked = new Marked({
    walkTokens(token) {
      if (token.type !== "link") return;
      const page = token.href.match(/^([\w-]+)\.md(#|$)/)?.[1];
      // "[configuration.md](configuration.md)" reads better as the page title.
      if (page && titles[page] && token.text === `${page}.md`) {
        token.tokens = [{ type: "text", raw: titles[page], text: esc(titles[page]) }];
      }
      token.href = rewrite(token.href);
    },
    renderer: {
      heading({ tokens, depth }) {
        const text = this.parser.parseInline(tokens);
        const plain = text.replace(/<[!/a-z].*?>/gi, "").replace(/&(#\d+|#x[0-9a-f]+|\w+);/gi, (m, e) =>
          ({ amp: "&", lt: "<", gt: ">", quot: '"', "#39": "'" })[e.toLowerCase()] ?? m,
        );
        // The title takes a slug too, as on GitHub, so a later heading with the same text gets "-1".
        const id = slugger.slug(plain.trim().toLowerCase());
        if (depth === 1) return `<h1 id="${id}">${text}</h1>\n`;
        if (depth <= 3) toc.push({ depth, id, text });
        return `<h${depth} id="${id}"><a class="anchor" href="#${id}" aria-hidden="true" tabindex="-1">#</a>${text}</h${depth}>\n`;
      },
      code({ text, lang }) {
        const language = lang?.split(/\s/)[0];
        const body = language && hljs.getLanguage(language) ? hljs.highlight(text, { language }).value : esc(text);
        return `<pre><code${language ? ` class="language-${esc(language)}"` : ""}>${body}</code></pre>\n`;
      },
    },
  });
  const html = marked.parse(sources[name]).replace(/<table>/g, '<div class="table"><table>').replace(/<\/table>/g, "</table></div>");
  const first = marked.lexer(sources[name]).find((t) => t.type === "paragraph");
  const description = descriptions[name] ?? (first ? stripMd(first.text).replace(/\s+/g, " ").slice(0, 200) : titles[name]);
  return { html, toc, description };
}

function page(name) {
  const { html, toc, description } = render(name);
  const title = name === "index" ? "Model Router documentation" : `${titles[name]} · Model Router docs`;
  const url = name === "index" ? "/docs" : `/docs/${name}`;
  const nav = [["", [["index", "Overview"]]], ...groups.map(([g, pages]) => [g, pages.map((p) => [p, titles[p]])])]
    .map(
      ([g, pages]) =>
        (g ? `<p>${g}</p>` : "") +
        `<ul>${pages
          .map(([p, t]) => {
            const href = p === "index" ? "/docs" : `/docs/${p}`;
            return `<li><a href="${href}"${p === name ? ' aria-current="page"' : ""}>${esc(t)}</a></li>`;
          })
          .join("")}</ul>`,
    )
    .join("\n");
  const tocList = `<ul>${toc
    .map((h) => `<li class="l${h.depth}"><a href="#${h.id}">${h.text.replace(/<\/?a\b[^>]*>/g, "")}</a></li>`)
    .join("")}</ul>`;
  // Wide screens get a sticky column; narrower ones a collapsible list under the title.
  const onThisPage = toc.length ? `<aside class="toc"><p>On this page</p>${tocList}</aside>` : "";
  const tocMenu = toc.length ? `<details class="toc-menu"><summary>On this page</summary>${tocList}</details>\n` : "";
  const values = {
    title: esc(title),
    description: esc(description),
    url,
    source: `${repo}/blob/main/docs/${name}.md`,
    nav,
    toc: onThisPage,
    content: html.replace("</h1>\n", () => `</h1>\n${tocMenu}`),
  };
  // One pass with a function, so `$` in the docs is never read as a replacement pattern.
  return template.replace(/\{\{(\w+)\}\}/g, (_, k) => values[k]);
}

const template = readFileSync(join(site, "docs.html"), "utf8");

rmSync(out, { recursive: true, force: true });
mkdirSync(join(out, "docs"), { recursive: true });
for (const f of readdirSync(site, { withFileTypes: true })) {
  if (f.isFile() && /\.(html|jpg|png|ico|svg|webmanifest)$/.test(f.name) && f.name !== "docs.html") {
    cpSync(join(site, f.name), join(out, f.name));
  }
}
// The hero's interactive app: the real desktop frontend on a recorded run
// (desktop/demo/README.md), built into dist/app.
// pnpm 10, as desktop CI uses: Vercel picks a pnpm version only for a project
// root with a pnpm-lock.yaml, and site/ has npm's. CI=true lets it replace a
// node_modules another pnpm version made instead of prompting.
const pnpm = (args) =>
  execFileSync("npx", ["--yes", "pnpm@10", ...args], {
    cwd: join(site, "..", "desktop"),
    stdio: "inherit",
    env: { ...process.env, CI: "true" },
  });
pnpm(["install", "--frozen-lockfile"]);
pnpm(["build:demo"]);
for (const name of names) {
  writeFileSync(join(out, "docs", name === "index" ? "index.html" : `${name}.html`), page(name));
}
console.log(`dist/: ${names.length} docs pages`);

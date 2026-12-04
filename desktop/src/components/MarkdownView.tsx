import { useEffect, useState } from "react";
import rehypeSanitize from "rehype-sanitize";
import rehypeStringify from "rehype-stringify";
import remarkGfm from "remark-gfm";
import remarkParse from "remark-parse";
import remarkRehype from "remark-rehype";
import { unified } from "unified";
import { transport } from "../api/transport";

const processor = unified()
  .use(remarkParse)
  .use(remarkGfm)
  .use(remarkRehype)
  .use(rehypeSanitize)
  .use(rehypeStringify);

export function MarkdownView({ content }: { content: string }) {
  const [html, setHtml] = useState<string>("");

  useEffect(() => {
    let cancelled = false;
    void processor.process(content).then((file) => {
      if (!cancelled) setHtml(String(file));
    });
    return () => {
      cancelled = true;
    };
  }, [content]);

  // A followed link would replace the whole app in its window: open web
  // links outside it, and nothing else.
  const onClick = (e: React.MouseEvent<HTMLDivElement>) => {
    const link = (e.target as Element).closest?.("a[href]");
    if (!link) return;
    e.preventDefault();
    const href = link.getAttribute("href") ?? "";
    if (href.startsWith("http://") || href.startsWith("https://")) {
      transport.openExternal(href);
    }
  };

  return <div className="mr-markdown text-sm" onClick={onClick} dangerouslySetInnerHTML={{ __html: html }} />;
}

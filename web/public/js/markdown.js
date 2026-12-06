// Markdown preview: rendered natively in Rust (pulldown-cmark, CommonMark + GFM tables, task lists,
// strikethrough, footnotes). Raw HTML is shown as text and script URLs are neutralised server-side.
import { api } from "./core.js";

export async function renderMarkdown(src) {
  const r = await api("/md/render", { body: { text: src } });
  return r.html;
}

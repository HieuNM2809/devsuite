// Mermaid diagrams (flowchart, sequence, class, state, ER, Gantt, pie, mindmap, git graph, …).
// The library (vendor/mermaid/mermaid.min.js, ~5 MB) is loaded only when a diagram is first shown.
// securityLevel "strict": diagram text cannot run scripts or add HTML.

let loading = null;
let seq = 0;

export function loadMermaid() {
  return (loading ||= new Promise((resolve, reject) => {
    if (window.mermaid) return resolve(window.mermaid);
    const s = document.createElement("script");
    s.src = "vendor/mermaid/mermaid.min.js";
    s.onload = () => (window.mermaid ? resolve(window.mermaid) : reject(new Error("Mermaid không tải được")));
    s.onerror = () => { loading = null; reject(new Error("Không tải được vendor/mermaid/mermaid.min.js")); };
    document.head.append(s);
  }));
}

export const mermaidTheme = () => (document.documentElement.dataset.theme === "light" ? "default" : "dark");

/** Renders Mermaid source to an SVG string. Throws with Mermaid's parse error on bad input. */
export async function renderMermaid(code, theme = mermaidTheme()) {
  const m = await loadMermaid();
  m.initialize({ startOnLoad: false, securityLevel: "strict", theme, fontFamily: "Segoe UI, sans-serif" });
  const id = "mmd-" + ++seq;
  try {
    const { svg } = await m.render(id, code);
    return svg;
  } finally {
    document.getElementById(id)?.remove(); // mermaid leaves a temp node behind on errors
    document.getElementById("d" + id)?.remove();
  }
}

/** Replaces ```mermaid code blocks inside rendered Markdown with diagrams. */
export async function renderMermaidBlocks(root) {
  const blocks = root.querySelectorAll("pre > code.language-mermaid");
  for (const code of blocks) {
    const pre = code.parentElement;
    const box = document.createElement("div");
    box.className = "mermaid-block";
    try {
      box.innerHTML = await renderMermaid(code.textContent);
    } catch (e) {
      box.className = "mermaid-block error";
      box.textContent = "Mermaid: " + (e.message || e);
    }
    pre.replaceWith(box);
  }
}

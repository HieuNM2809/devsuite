// Loads Monaco Editor (AMD build vendored in /vendor/monaco) once.
let loading = null;
export function loadMonaco() {
  if (loading) return loading;
  loading = new Promise((resolve, reject) => {
    const base = new URL("vendor/monaco/", location.href).href;
    window.MonacoEnvironment = {
      getWorkerUrl() {
        const src = `self.MonacoEnvironment={baseUrl:${JSON.stringify(base)}};importScripts(${JSON.stringify(base + "vs/base/worker/workerMain.js")});`;
        return URL.createObjectURL(new Blob([src], { type: "text/javascript" }));
      },
    };
    const s = document.createElement("script");
    s.src = "vendor/monaco/vs/loader.js";
    s.onload = () => {
      window.require.config({ paths: { vs: base + "vs" } });
      window.require(["vs/editor/editor.main"], () => resolve(window.monaco), reject);
    };
    s.onerror = () => reject(new Error("Không tải được Monaco Editor (vendor/monaco). Chạy scripts\\vendor.ps1"));
    document.head.append(s);
  });
  return loading;
}

/** Monaco language id for a file path. */
export function languageFor(monaco, path) {
  const name = path.split(/[\\/]/).pop().toLowerCase();
  const ext = name.includes(".") ? "." + name.split(".").pop() : "";
  const extra = { ".vue": "html", ".svelte": "html", ".toml": "ini", ".env": "ini", ".gradle": "java", ".mjs": "javascript", ".cjs": "javascript", ".jsonc": "json", ".lock": "json" };
  for (const l of monaco.languages.getLanguages()) {
    if ((l.filenames || []).some((f) => f.toLowerCase() === name)) return l.id;
  }
  if (name === "dockerfile" || name.startsWith("dockerfile.")) return "dockerfile";
  if (name === "makefile") return "plaintext";
  for (const l of monaco.languages.getLanguages()) {
    if ((l.extensions || []).some((e) => e.toLowerCase() === ext)) return l.id;
  }
  return extra[ext] || "plaintext";
}

// Adds the bar that ends a review in the difit viewer: send feedback or approve.
(() => {
  const css = `
:root { --hr-h: 48px; }
@media (max-width: 767px) { :root { --hr-h: calc(96px + env(safe-area-inset-bottom, 0px)); } }

/* The viewer fills the viewport and scrolls inside, so body padding cannot keep the bar
   off its content; the second rule lifts the viewer's own bottom bar on narrow screens. */
#root > .h-screen { height: calc(100dvh - var(--hr-h)); }
#root .fixed.bottom-0.left-0.right-0 { bottom: var(--hr-h); }

.hr-bar {
  --hr-bg: var(--color-github-bg-secondary, #f6f8fa);
  --hr-btn-bg: var(--color-github-bg-tertiary, #f1f3f4);
  --hr-btn-hover: var(--color-github-bg-primary, #ffffff);
  --hr-line: var(--color-github-border, #d1d9e0);
  --hr-text: var(--color-github-text-primary, #24292f);
  --hr-muted: var(--color-github-text-secondary, #656d76);
  --hr-accent: var(--color-github-accent, #1f883d);
  position: fixed; left: 0; right: 0; bottom: 0; z-index: 25;
  box-sizing: border-box; height: var(--hr-h);
  display: flex; align-items: center; gap: 12px; padding: 0 16px;
  background: var(--hr-bg); border-top: 1px solid var(--hr-line); color: var(--hr-text);
  font: 13px/16px var(--app-font-family, system-ui, sans-serif);
  transition: background-color .3s, color .3s, border-color .3s;
}
@media (prefers-color-scheme: dark) {
  .hr-bar {
    --hr-bg: var(--color-github-bg-secondary, #161b22);
    --hr-btn-bg: var(--color-github-bg-tertiary, #21262d);
    --hr-btn-hover: var(--color-github-bg-primary, #0d1117);
    --hr-line: var(--color-github-border, #30363d);
    --hr-text: var(--color-github-text-primary, #f0f6fc);
    --hr-muted: var(--color-github-text-secondary, #8b949e);
    --hr-accent: var(--color-github-accent, #238636);
  }
}
.hr-text { flex: 1 1 auto; min-width: 0; display: flex; align-items: baseline; gap: 12px; }
.hr-label { font-weight: 600; white-space: nowrap; }
.hr-hint { font-size: 12px; color: var(--hr-muted); }
.hr-actions { display: flex; gap: 8px; margin: 0; flex: none; }
.hr-btn {
  box-sizing: border-box; height: 32px; padding: 0 12px; border-radius: 6px;
  border: 1px solid var(--hr-muted); background: var(--hr-btn-bg); color: var(--hr-text);
  font: 500 13px/1 var(--app-font-family, system-ui, sans-serif); cursor: pointer; white-space: nowrap;
}
.hr-btn:hover { background: var(--hr-btn-hover); }
.hr-btn--primary { background: var(--hr-accent); border-color: var(--hr-accent); color: #ffffff; }
.hr-btn--primary:hover { background: var(--hr-accent) linear-gradient(rgb(0 0 0 / .12), rgb(0 0 0 / .12)); }
.hr-btn:active { translate: 0 1px; }
.hr-btn:focus-visible { outline: 2px solid var(--hr-text); outline-offset: 2px; }
@media (max-width: 767px) {
  .hr-bar { flex-direction: column; align-items: stretch; gap: 8px; padding: 8px 12px calc(8px + env(safe-area-inset-bottom, 0px)); }
  .hr-text { display: block; height: 32px; overflow: hidden; }
  .hr-label { margin-right: 8px; }
  .hr-actions > .hr-btn { flex: 1 1 0; height: 40px; }
}
@media (prefers-reduced-motion: reduce) { .hr-bar { transition: none; } .hr-btn:active { translate: none; } }
`;

  const el = (tag, className, text) => {
    const e = document.createElement(tag);
    e.className = className;
    if (text) e.textContent = text;
    return e;
  };
  const button = (className, value, text) => {
    const b = el("button", className, text);
    b.setAttribute("type", "submit");
    b.setAttribute("name", "verdict");
    b.setAttribute("value", value);
    b.setAttribute("aria-describedby", "hr-hint");
    return b;
  };

  const style = document.createElement("style");
  style.textContent = css;
  document.head.append(style);

  const hint = el("span", "hr-hint", "Press Submit on each comment first. Unsubmitted text is not sent.");
  hint.id = "hr-hint";
  const text = el("div", "hr-text");
  text.append(el("span", "hr-label", "human review"), hint);
  const form = el("form", "hr-actions");
  form.setAttribute("method", "post");
  form.setAttribute("action", "/__hr/finish");
  form.append(
    button("hr-btn", "feedback", "Send feedback"),
    button("hr-btn hr-btn--primary", "approve", "Approve"),
  );
  const bar = el("div", "hr-bar");
  bar.setAttribute("role", "region");
  bar.setAttribute("aria-label", "human review");
  bar.append(text, form);
  document.body.append(bar);
})();

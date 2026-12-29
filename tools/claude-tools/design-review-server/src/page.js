"use strict";
(() => {
  const SIZES = { desktop: [1280, 800], phone: [390, 844] };
  const MOCKUP = /\.html?$/i;
  const MAX_AREAS = 20;
  const PUBLIC = location.protocol === "https:";
  // The characters the server refuses in mockup-written text, and lone surrogates.
  const REFUSED =
    /[\p{Cs}\p{Cc}\u00AD\u061C\u180E\u200B-\u200F\u2028-\u202E\u2060-\u2069\uFE00-\uFE0F\uFEFF\uFFF9-\uFFFB\u{E0000}-\u{E007F}\u{E0100}-\u{E01EF}]/gu;
  const $ = (id) => document.getElementById(id);
  const main = $("dr-main");
  const decide = $("dr-decide");
  const decideHead = $("dr-decide-h");
  const side = document.querySelector(".dr-side");
  const index = $("dr-index");
  const indexList = $("dr-index-list");
  const indexToggle = $("dr-index-toggle");
  const narrow = matchMedia("(max-width: 1099px)");
  const specText = $("dr-spec-text");
  const specToggle = $("dr-spec-toggle");
  const specEmpty = el("p", "dr-spec-empty", "This revision has no spec.");
  const ui = {
    width: matchMedia("(max-width: 767px)").matches ? "phone" : "desktop",
    theme: matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light",
    scale: "fit",
  };
  const dockObserver = new ResizeObserver(setDockHeight);

  let view = "loading";
  let state = null;
  let shown = 0;
  let viewing = 0;
  let drafts = emptyDrafts();
  let sending = false;
  let ended = false;
  let fails = 0;
  let failingSince = null;
  let timer = 0;
  let inflight = null;
  let locked = false;
  let lockTimer = 0;
  let announced = 0;
  let revKey = "";
  let viewKey = "";
  let frames = [];
  let picked = new Map();
  let badges = [];
  let context = null;
  let items = [];
  let at = 0;
  let shownFile = null;
  let viewer = null;
  let commentSeq = 0;
  let sentHere = 0;
  let awaitingOn = 0;
  let marking = null;
  let requestSeq = 0;

  function el(tag, cls, text) {
    const node = document.createElement(tag);

    if (cls) node.className = cls;
    if (text != null) node.textContent = text;

    return node;
  }

  function cap(word) {
    return word.charAt(0).toUpperCase() + word.slice(1);
  }

  function emptyDrafts() {
    return { overall: "", files: new Map(), variant: null, areas: new Map() };
  }

  function hasText() {
    return (
      drafts.overall.trim() !== "" ||
      [...drafts.files.values()].some((t) => t.trim() !== "") ||
      [...drafts.areas.values()].some((list) => list.length > 0)
    );
  }

  function areaList(file) {
    if (context.editable) return drafts.areas.get(file) ?? [];

    return context.rev.verdict?.comments.filter((c) => c.file === file && c.area) ?? [];
  }

  function find(n) {
    return state.revisions.find((r) => r.revision === n);
  }

  function stageVariants(rev) {
    const m = rev.manifest;

    return [...new Set(m.artifacts.filter((a) => a.stage === m.stage && a.variant != null).map((a) => a.variant))];
  }

  function artifactUrl(revision, file) {
    return `${state.frame}/r/${revision}/${file.split("/").map(encodeURIComponent).join("/")}`;
  }

  function announce(text) {
    $("dr-live").textContent = text;
  }

  function setView(next) {
    view = next;
    document.body.dataset.view = next;
    $("dr-skip").hidden = next !== "review";
  }

  function message(text) {
    const p = el("p", "dr-msg", text);

    p.setAttribute("role", "alert");

    return p;
  }

  function focusStage() {
    $("dr-stage-0")?.focus();
  }

  function poll() {
    if (ended) return Promise.resolve();
    clearTimeout(timer);
    inflight ??= fetch("__dr/state", { cache: "no-store", signal: AbortSignal.timeout(5000) })
      .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`HTTP ${r.status}`))))
      .then(
        (data) => {
          if (ended) return;
          fails = 0;
          failingSince = null;
          apply(data);

          if (data.ending) end();
        },
        () => {
          fails += 1;
          failingSince ??= performance.now();

          // A relay that restarts answers nothing useful for a while, which does not end the review.
          if (PUBLIC ? fails >= 6 && performance.now() - failingSince >= 60_000 : fails >= 2) end();
        },
      )
      .catch(reportError)
      .finally(() => {
        inflight = null;
        schedule();
      });

    return inflight;
  }

  function schedule() {
    clearTimeout(timer);

    if (!ended && !document.hidden) timer = setTimeout(poll, Math.min(2000 * 2 ** Math.max(fails - 1, 0), 10_000));
  }

  function apply(data) {
    state = data;

    if (view === "loading") dropSkeleton();

    if (data.current === 0) {
      setView("empty");
      $("dr-title").textContent = data.task;
      $("dr-empty-title").textContent = "Nothing to review yet";
      $("dr-empty-text").textContent =
        `The design pipeline has not published a revision for ${data.task}. This page shows it as soon as it does.`;
      document.title = `${data.task} · design review`;
      return;
    }

    if (shown === 0) {
      if (view === "empty") announce(`Revision ${data.current} is ready.`);
      setView("review");
      shown = viewing = data.current;
      lock();
    } else if (!find(shown)) {
      const old = shown;

      keepFocus(() => switchTo(data.current));
      announce(`Revision ${old} is no longer kept. Showing revision ${shown}.${hasText() ? " Your comments were kept." : ""}`);
      return;
    } else if (data.current > shown && viewing === shown && !hasText() && !sending) {
      keepFocus(() => switchTo(data.current));
      announce(`Revision ${shown} loaded.`);
      return;
    }

    if (!find(viewing)) viewing = shown;
    keepFocus(render);
  }

  function keepFocus(rebuild) {
    const field = document.activeElement;
    const art = field?.tagName === "TEXTAREA" ? field.closest(".dr-art") : null;
    const nth = art ? [...art.querySelectorAll("textarea")].indexOf(field) : -1;
    const wasOverall = field?.id === "dr-overall";

    rebuild();

    if (wasOverall) $("dr-overall")?.focus();
    else if (art) {
      const fields = [...main.querySelectorAll(".dr-art")].find((a) => a.dataset.file === art.dataset.file)?.querySelectorAll("textarea");

      fields?.[nth]?.focus();
    } else if (field && !field.isConnected) {
      if (field.id === "dr-prev" || field.id === "dr-next") {
        [$(field.id), $("dr-prev"), $("dr-next")].find((b) => b && !b.disabled)?.focus();
      } else if (field.classList.contains("dr-chip")) {
        items[at]?.chip.focus();
      }
    }
  }

  function dropSkeleton() {
    for (const group of document.querySelectorAll(".dr-skel-group")) group.remove();
    main.replaceChildren();
    main.setAttribute("aria-busy", "false");
    specText.after(specEmpty);
  }

  function switchTo(n) {
    const files = new Set(find(n).manifest.artifacts.map((a) => a.file));

    for (const map of [drafts.files, drafts.areas]) {
      for (const file of map.keys()) {
        if (!files.has(file)) map.delete(file);
      }
    }

    // A pick names a design the user saw on another revision, so it never carries over.
    drafts.variant = null;
    shown = viewing = n;
    lock();
    render();
  }

  function lock() {
    locked = true;
    clearTimeout(lockTimer);
    lockTimer = setTimeout(() => {
      locked = false;
      syncButtons();
    }, 1000);
  }

  function syncButtons() {
    for (const b of decide.querySelectorAll(".dr-actions .dr-btn")) b.disabled = locked || sending;
  }

  function render() {
    const title = find(state.current).manifest.title || state.task;
    const rev = find(viewing);
    const key = `${viewing}:${Boolean(rev.verdict)}`;

    $("dr-title").textContent = title;
    $("dr-title").title = title;
    $("dr-task-id").textContent = state.task;
    document.title = `${ended ? "Ended · " : ""}${rev.manifest.title || state.task} · revision ${viewing} · design review`;

    if (!find(shown).verdict) {
      awaitingOn = shown;
    } else {
      if (awaitingOn === shown && sentHere !== shown) {
        const unsent = hasText() ? " Your unsent text was not sent." : "";

        announce(`A verdict was already sent on revision ${shown}.${unsent}`);
      }

      awaitingOn = 0;
      drafts = emptyDrafts();
    }

    renderRevisions();

    if (key !== viewKey) {
      viewKey = key;
      renderMain(rev);
      renderSpec(rev);
      renderDecide(rev);
    }

    for (const b of badges) b.hidden = viewing !== state.current;
    if (viewing !== state.current) decide.querySelector(".dr-wait")?.remove();
    syncNotice();
    syncButtons();

    if (ended) showEnded();
  }

  function renderRevisions() {
    const list = $("dr-rev-list");
    const key = JSON.stringify([
      state.current,
      state.revisions.map((r) => [r.revision, r.verdict?.verdict, r.verdict?.variant]),
    ]);

    if (key !== revKey) {
      revKey = key;
      list.replaceChildren(...state.revisions.slice(0, 10).map(revisionRow));
    }

    for (const b of list.querySelectorAll(".dr-rev")) {
      if (Number(b.value) === viewing) b.setAttribute("aria-current", "true");
      else b.removeAttribute("aria-current");
    }
  }

  function revisionRow(rev) {
    const isCurrent = rev.revision === state.current;
    const b = el("button", "dr-rev");
    const status = el("span", "dr-rev-status", revisionStatus(rev.verdict, isCurrent));
    const li = el("li");

    b.type = "button";
    b.value = rev.revision;

    if (!isCurrent) b.classList.add("dr-rev--superseded");
    if (isCurrent && !rev.verdict) status.classList.add("dr-rev-status--await");
    b.append(el("span", "dr-rev-num", `Revision ${rev.revision}`), status);
    b.addEventListener("click", () => showRevision(rev.revision));
    li.append(b);

    return li;
  }

  function revisionStatus(v, isCurrent) {
    if (isCurrent) {
      if (!v) return "Awaiting verdict";
      if (v.verdict === "feedback") return "Feedback sent";

      return v.variant != null ? `Approved · variant ${v.variant}` : "Approved";
    }

    if (!v) return "Superseded";

    return v.verdict === "feedback" ? "Superseded · feedback sent" : "Superseded · approved";
  }

  function showRevision(n) {
    if (n === viewing) return;

    if (n === state.current && n > shown) {
      switchTo(n);
      focusStage();
      return;
    }

    viewing = n;
    render();
    announce(n === shown ? `Back on revision ${n}.` : `Viewing superseded revision ${n}.`);
  }

  function renderMain(rev) {
    const m = rev.manifest;
    const editable = viewing === shown && !rev.verdict;
    const arts = el("div", "dr-arts");

    stopMarking();
    context = { rev, editable, pick: rev.verdict ? rev.verdict.variant : editable ? drafts.variant : null };
    frames = [];
    picked = new Map();
    badges = [];
    commentSeq = 0;
    items = order(m);
    shownFile ??= items[0]?.a.file ?? null;
    viewer = viewHead();
    main.replaceChildren();

    if (viewing !== shown) main.append(supersededBanner());
    main.append(viewer.box);

    for (const item of items) {
      item.art = artifact(context, item.a, item.variant == null ? "h3" : "h4");
      arts.append(item.art);
    }

    if (items.length) main.append(viewer.variant, arts);
    else main.append(el("p", "dr-ro-empty", "This revision has no artifacts."));
    renderIndex();
    placeIndex();
    show(Math.max(0, items.findIndex((item) => item.a.file === shownFile)));
  }

  function order(m) {
    const list = [];

    for (const stage of new Set([m.stage, ...m.artifacts.map((a) => a.stage)])) {
      const arts = m.artifacts.filter((a) => a.stage === stage);

      for (const variant of [...new Set(arts.filter((a) => a.variant != null).map((a) => a.variant)), null]) {
        const groups = new Map();

        for (const a of arts.filter((a) => (a.variant ?? null) === variant)) {
          const group = a.group || null;
          const titles = groups.get(group) ?? new Map();

          groups.set(group, titles);

          if (!titles.has(a.title)) titles.set(a.title, []);
          titles.get(a.title).push(a);
        }

        for (const [group, titles] of groups) {
          for (const titled of titles.values()) {
            const seen = new Map();

            for (const a of titled) {
              const name = chipName(a);
              const k = (seen.get(name) ?? 0) + 1;

              seen.set(name, k);
              list.push({ a, stage, variant, group, name: k > 1 ? `${name} ${k}` : name, art: null, chip: null });
            }
          }
        }
      }
    }

    return list;
  }

  function chipName(a) {
    if (MOCKUP.test(a.file)) return "Mockup";

    return cap([a.viewport, a.theme].filter(Boolean).join(" ")) || "Screenshot";
  }

  function viewHead() {
    const box = el("div", "dr-view-head");
    const stage = el("div", "dr-stage-head");
    const title = el("h2", "dr-stage-title");
    const variant = el("div", "dr-variant-head");
    const variantTitle = el("h3", "dr-variant-title");
    const mark = el("span", "dr-picked", "Picked");
    const pager = el("div", "dr-pager");
    const prev = el("button", "dr-btn", "Previous");
    const pos = el("span", "dr-pager-pos");
    const next = el("button", "dr-btn", "Next");
    const badge = stageBadge(context.rev.verdict);

    title.id = "dr-stage-0";
    title.tabIndex = -1;
    stage.append(title);
    box.append(stage);
    variant.append(variantTitle, mark);
    pager.setAttribute("role", "group");
    pager.setAttribute("aria-label", "Artifacts");
    prev.type = "button";
    prev.id = "dr-prev";
    prev.addEventListener("click", () => step(-1));
    pos.id = "dr-pos";
    next.type = "button";
    next.id = "dr-next";
    next.addEventListener("click", () => step(1));
    pager.append(prev, pos, next);
    badges.push(badge);

    if (items.length) box.append(pager);

    return { box, stage, title, badge, variant, variantTitle, mark, prev, pos, next };
  }

  function show(i) {
    const item = items[i];
    const awaited = context.rev.manifest.stage;
    const stage = item ? item.stage : awaited;

    stopMarking();
    at = i;
    viewer.title.textContent = `${cap(stage)} stage`;

    if (stage === awaited) viewer.stage.append(viewer.badge);
    else viewer.badge.remove();

    if (!item) return;
    const head = [item.variant != null ? `Variant ${item.variant}` : null, item.group].filter(Boolean).join(" · ");

    viewer.variant.hidden = !head;
    viewer.variantTitle.textContent = head;
    viewer.pos.textContent = `${i + 1} of ${items.length}`;
    viewer.prev.disabled = i === 0;
    viewer.next.disabled = i === items.length - 1;

    for (const other of items) {
      other.art.hidden = other !== item;

      if (other === item) other.chip.setAttribute("aria-current", "true");
      else other.chip.removeAttribute("aria-current");
    }

    syncPicked();
    applyFrames();
    scrollIndex(item.chip);
  }

  function announceShown() {
    const item = items[at];

    announce(`${item.a.title}, ${item.name}. ${at + 1} of ${items.length}.`);
  }

  function step(delta) {
    const [pressed, other] = delta < 0 ? [viewer.prev, viewer.next] : [viewer.next, viewer.prev];

    show(at + delta);
    shownFile = items[at].a.file;
    toShown();
    announceShown();

    if (pressed.disabled) other.focus();
  }

  function toShown() {
    const lead = viewer.variant.hidden ? items[at].art : viewer.variant;

    if (lead.getBoundingClientRect().top < viewer.box.getBoundingClientRect().bottom) lead.scrollIntoView({ block: "start" });
  }

  function choose(i) {
    const fromMain = index.parentElement === main;

    show(i);
    shownFile = items[i].a.file;

    if (fromMain) {
      openIndex(false);
      items[i].art.querySelector(".dr-art-title").focus();
    } else {
      toShown();
    }

    announceShown();
  }

  function syncPicked() {
    const item = items[at];

    for (const [variant, mark] of picked) mark.hidden = variant !== context.pick;
    viewer.mark.hidden = item?.stage !== context.rev.manifest.stage || item.variant == null || item.variant !== context.pick;
  }

  function renderIndex() {
    let last = null;
    let list = null;
    let groups = 0;

    index.hidden = !items.length;
    side.classList.toggle("dr-side--index", items.length > 0);
    indexList.replaceChildren();

    for (const [i, item] of items.entries()) {
      const awaiting = item.stage === context.rev.manifest.stage;
      const newStage = item.stage !== last?.stage;
      const newVariant = newStage || item.variant !== last.variant;
      const newGroup = newVariant || item.group !== last.group;
      const li = el("li");

      if (newStage) {
        const label = el("p", "dr-index-stage", `${cap(item.stage)} stage`);

        if (awaiting) {
          const badge = stageBadge(context.rev.verdict);

          badges.push(badge);
          label.append(badge);
        }

        indexList.append(label);
      }

      if (newVariant && item.variant != null) {
        const label = el("p", "dr-index-stage", `Variant ${item.variant}`);

        if (awaiting) {
          const mark = el("span", "dr-picked", "Picked");

          picked.set(item.variant, mark);
          label.append(mark);
        }

        indexList.append(label);
      }

      if (newGroup && item.group != null) indexList.append(el("p", "dr-index-stage", item.group));

      if (newGroup || item.a.title !== last.a.title) {
        const group = el("div", "dr-index-group");
        const title = el("h3", "dr-index-title", item.a.title);

        title.id = `dr-ig-${groups++}`;
        group.setAttribute("role", "group");
        group.setAttribute("aria-labelledby", title.id);
        list = el("ul", "dr-index-items");
        group.append(title, list);
        indexList.append(group);
      }

      item.chip = el("button", "dr-chip");
      item.chip.type = "button";
      item.chip.addEventListener("click", () => choose(i));
      li.append(item.chip);
      list.append(li);
      last = item;
    }
    syncCounts();
  }

  function syncCounts() {
    const rev = context.rev;
    let commented = 0;

    for (const item of items) {
      const file = item.a.file;
      const text = context.editable
        ? drafts.files.get(file)
        : rev.verdict?.comments.find((c) => c.file === file && !c.area)?.text;
      const n = (text?.trim() ? 1 : 0) + areaList(file).length;

      item.chip.replaceChildren(item.name);

      if (n > 0) {
        const count = el("span", "dr-count");

        count.append(el("span", "dr-vh", ", "), String(n), el("span", "dr-vh", n === 1 ? " comment" : " comments"));
        item.chip.append(count);
        commented += 1;
      }
    }

    for (const meta of index.querySelectorAll(".dr-h2-meta")) {
      meta.textContent = commented ? `${items.length} · ${commented} commented` : `${items.length}`;
    }
  }

  // scrollIntoView would also scroll the page where the side panel is not sticky.
  function scrollIndex(chip) {
    const l = indexList.getBoundingClientRect();
    const c = chip.getBoundingClientRect();

    if (c.top >= l.top && c.bottom <= l.bottom) return;

    const group = chip.closest(".dr-index-group");
    let label = group;

    while (label.previousElementSibling?.classList.contains("dr-index-stage")) label = label.previousElementSibling;

    const fits = (anchor) => c.bottom - (anchor.getBoundingClientRect().top - l.top) <= l.bottom;
    const anchor = [label, group].find(fits) ?? chip;

    indexList.scrollTop += anchor.getBoundingClientRect().top - l.top;
  }

  function placeIndex() {
    if (narrow.matches) viewer?.box.before(index);
    else side.insertBefore(index, specText.parentElement);
  }

  function openIndex(open) {
    indexToggle.setAttribute("aria-expanded", String(open));
    indexList.hidden = !open;

    if (open && items[at]) scrollIndex(items[at].chip);
  }

  function banner(title, text, cls) {
    const box = el("div", cls);
    const body = el("div", "dr-banner-body");

    body.append(el("p", "dr-banner-title", title), el("p", "dr-banner-text", text));
    box.append(body);

    return box;
  }

  function supersededBanner() {
    const box = banner(
      `Revision ${viewing} is superseded`,
      "Read-only. It shows the artifacts and the verdict as they were.",
      "dr-banner",
    );
    const back = el("button", "dr-btn", `Back to revision ${shown}`);

    back.type = "button";
    back.addEventListener("click", () => {
      showRevision(shown);
      focusStage();
    });
    box.append(back);

    return box;
  }

  function stageBadge(v) {
    if (!v) return el("span", "dr-badge dr-badge--await", "Awaiting verdict");

    return el("span", "dr-badge", v.verdict === "approve" ? "Approved" : "Feedback sent");
  }

  function artifact(ctx, a, level) {
    const art = el("article", "dr-art");
    const head = el("div", "dr-art-head");
    const title = el(level, "dr-art-title", a.title);
    const meta = el("p", "dr-art-meta");
    const url = artifactUrl(ctx.rev.revision, a.file);

    art.dataset.file = a.file;
    title.tabIndex = -1;
    meta.append("", el("span", "dr-art-file", a.file));
    head.append(title, meta);
    art.append(head);

    const f = MOCKUP.test(a.file)
      ? mockup(a, art, meta.firstChild, url)
      : screenshot(ctx, a, art, meta.firstChild, url);

    if (a.note) art.append(el("p", "dr-art-note", a.note));
    areaParts(f, level === "h3" ? "h4" : "h5");
    art.append(f.box, f.section);

    const comment = commentField(ctx, a);

    if (comment) art.append(comment);

    return art;
  }

  function mockup(a, art, meta, url) {
    const box = el("div", "dr-frame");
    const iframe = el("iframe", "dr-iframe");
    const tools = el("div", "dr-art-tools");
    const status = el("p", "dr-art-status");
    const back = el("button", "dr-btn dr-art-back", "Back to start page");
    const f = { a, art, box, iframe, meta, url, theme: a.theme || ui.theme, loads: 0, tools, status };

    iframe.setAttribute("sandbox", "allow-scripts");
    iframe.setAttribute("referrerpolicy", "no-referrer");
    iframe.setAttribute("loading", "lazy");
    iframe.title = `Mockup: ${a.title}`;
    // Set before the iframe is inserted, so no initial about:blank load is counted.
    start(f);
    iframe.addEventListener("load", () => {
      const said = [];

      f.loads += 1;

      if (marking === f) {
        stopMarking();
        said.push("Marking cancelled: the mockup reloaded.");
      }

      if (f.loads === 2) {
        tools.classList.add("dr-art-tools--away");
        syncStatus(f);
        said.push(`${a.title} left its start page.`);
      }

      if (said.length) announce(said.join(" "));
    });
    back.type = "button";
    back.addEventListener("click", () => {
      start(f);
      (f.mark && !f.mark.disabled ? f.mark : iframe).focus();
      announce(`${a.title} is back on its start page.`);
    });
    tools.append(status, back);
    art.append(tools);
    box.append(iframe);

    return f;
  }

  function frameWidth(f) {
    return Object.hasOwn(SIZES, f.a.viewport) ? f.a.viewport : ui.width;
  }

  function frameSize(f) {
    return f.iframe ? SIZES[frameWidth(f)] : f.size;
  }

  function usable(f) {
    return !f.img || (f.loaded && f.size.every((v) => v >= 1 && v <= 1_000_000));
  }

  function start(f) {
    f.loads = 0;
    f.iframe.src = `${f.url}?theme=${encodeURIComponent(f.theme)}`;
    f.tools.classList.remove("dr-art-tools--away");

    if (f.pending) finish(f, null);
    if (marking === f) stopMarking("Marking cancelled: the mockup reloaded.");
    syncStatus(f);
  }

  function screenshot(ctx, a, art, meta, url) {
    const parts = ["Screenshot"];
    const box = el("div", "dr-shot-box");
    const img = el("img", "dr-shot");
    const f = { a, art, box, img, meta, loaded: false };

    if (a.viewport === "phone") art.classList.add("dr-art--phone");
    if (a.viewport) parts.push(`${cap(a.viewport)} (fixed)`);
    if (a.theme) parts.push(`${cap(a.theme)} (fixed)`);
    meta.nodeValue = `${parts.join(" · ")} · `;
    f.label = parts.slice(1).join(" · ") || "Screenshot";

    // Screenshots have no back control, so the tools row exists only to mark areas.
    if (ctx.editable) {
      f.tools = el("div", "dr-art-tools");
      f.status = el("p", "dr-art-status");
      f.tools.append(f.status);
      art.append(f.tools);
    }

    img.alt = a.title;
    img.setAttribute("loading", "lazy");
    img.decoding = "async";
    img.addEventListener("load", () => {
      f.size = [img.naturalWidth, img.naturalHeight];
      f.loaded = true;
      syncStatus(f);
      applyFrames();
    });
    img.addEventListener("error", () => {
      box.replaceWith(el("p", "dr-load-error", `Could not load ${a.file}.`));
      f.tools?.remove();
    });
    img.src = url;
    box.append(img);

    return f;
  }

  function areaParts(f, level) {
    const head = el(level, "dr-label dr-areas-head", "Areas ");

    f.layer = el("div", "dr-areas-layer");
    f.overlay = el("div", "dr-overlay");
    f.section = el("section", "dr-areas");
    f.count = el("span", "dr-h2-meta");
    f.list = el("ol", "dr-area-list");
    f.markers = [];
    f.lines = new Map();
    f.layer.setAttribute("aria-hidden", "true");
    f.box.append(f.layer, f.overlay);
    head.id = `dr-ah-${++commentSeq}`;
    head.append(f.count);
    f.section.setAttribute("aria-labelledby", head.id);
    f.section.append(head);

    if (f.iframe) {
      f.section.append(
        el("p", "dr-areas-note", "Outlines stay where you drew them in the frame; they do not follow scrolling inside the mockup."),
      );
    }

    f.section.append(f.list);

    if (context.editable) markTool(f);
    frames.push(f);
    renderList(f);
    syncStatus(f);
  }

  function markTool(f) {
    const mark = el("button", "dr-btn", "Mark area");
    const overlay = f.overlay;

    f.mark = mark;
    f.status.id = `dr-st-${++commentSeq}`;
    mark.type = "button";
    mark.setAttribute("aria-pressed", "false");
    mark.setAttribute("aria-describedby", f.status.id);
    mark.addEventListener("click", () => {
      if (marking === f) stopMarking("Marking cancelled.");
      else startMarking(f);
    });
    f.tools.append(mark);
    overlay.addEventListener("pointerdown", (event) => {
      if (marking !== f || !event.isPrimary || event.button !== 0) return;
      overlay.setPointerCapture(event.pointerId);
      f.drag = { id: event.pointerId, from: point(f, event), draft: el("div", "dr-draft") };
      place(f.drag.draft, [...f.drag.from, 0, 0]);
      overlay.append(f.drag.draft);
    });
    overlay.addEventListener("pointermove", (event) => {
      if (f.drag?.id === event.pointerId) place(f.drag.draft, dragRect(f.drag.from, point(f, event)));
    });
    overlay.addEventListener("pointerup", (event) => {
      if (f.drag?.id !== event.pointerId) return;

      const rect = dragRect(f.drag.from, point(f, event));

      dropDraft(f);

      if (rect[2] < 4 && rect[3] < 4) return;
      addArea(f, rect.map((v) => v / f.s));
    });
    overlay.addEventListener("pointercancel", () => dropDraft(f));
    overlay.addEventListener("keydown", (event) => {
      if (marking !== f || (event.key !== "Enter" && event.key !== " ")) return;
      event.preventDefault();
      addArea(f, wholeRect(f));
    });
  }

  function point(f, event) {
    const r = f.overlay.getBoundingClientRect();

    return [
      Math.min(Math.max(event.clientX - r.left, 0), r.width),
      Math.min(Math.max(event.clientY - r.top, 0), r.height),
    ];
  }

  function dragRect([x0, y0], [x1, y1]) {
    return [Math.min(x0, x1), Math.min(y0, y1), Math.abs(x1 - x0), Math.abs(y1 - y0)];
  }

  function place(node, [x, y, w, h]) {
    node.style.left = `${x}px`;
    node.style.top = `${y}px`;
    node.style.width = `${w}px`;
    node.style.height = `${h}px`;
  }

  function dropDraft(f) {
    f.drag?.draft.remove();
    f.drag = null;
  }

  function wholeRect(f) {
    const [w, h] = frameSize(f);
    const b = f.box;

    if (!b.classList.contains("dr-frame--actual")) return [0, 0, w, h];

    return [b.scrollLeft, b.scrollTop, Math.min(w, b.clientWidth), Math.min(h, b.clientHeight)];
  }

  function startMarking(f) {
    const kind = f.iframe ? "mockup" : "screenshot";
    const whole = f.iframe ? "whole visible frame" : "whole screenshot";

    stopMarking();
    marking = f;
    f.mark.setAttribute("aria-pressed", "true");
    f.tools.classList.add("dr-art-tools--marking");
    f.box.classList.add("dr-frame--marking");
    f.overlay.tabIndex = 0;
    f.overlay.setAttribute("role", "button");
    f.overlay.setAttribute("aria-label", `Area on the ${kind}. Enter marks the ${whole}. Escape cancels.`);

    if (f.iframe) f.iframe.inert = true;
    syncStatus(f);
    // Focusing may not scroll the frame box, or the visible part Enter marks would move.
    f.overlay.focus({ preventScroll: true });
    announce(`Marking an area on ${f.a.title}. Drag with the pointer, or press Enter to mark the ${whole}. Escape cancels.`);
  }

  function stopMarking(say) {
    const f = marking;

    if (!f) return;

    const focused = document.activeElement === f.overlay;

    marking = null;
    dropDraft(f);
    f.mark.setAttribute("aria-pressed", "false");
    f.tools.classList.remove("dr-art-tools--marking");
    f.box.classList.remove("dr-frame--marking");
    f.overlay.removeAttribute("tabindex");
    f.overlay.removeAttribute("role");
    f.overlay.removeAttribute("aria-label");

    if (f.iframe) f.iframe.inert = false;
    syncStatus(f);

    if (focused) f.mark.focus();
    if (say) announce(say);
  }

  function clampRect(rect, [maxW, maxH]) {
    const [x, y, w, h] = rect.map(Math.round);
    const cw = Math.min(Math.max(w, 1), maxW);
    const ch = Math.min(Math.max(h, 1), maxH);

    return [Math.min(Math.max(x, 0), maxW - cw), Math.min(Math.max(y, 0), maxH - ch), cw, ch];
  }

  function addArea(f, rect) {
    const list = drafts.areas.get(f.a.file) ?? [];
    const size = frameSize(f);
    const area = { revision: context.rev.revision, rect: clampRect(rect, size), size: [...size] };
    const entry = { text: "", area };
    const k = list.length + 1;

    if (f.iframe) {
      area.theme = f.theme;
      area.navigated = f.loads > 1;
    }

    list.push(entry);
    drafts.areas.set(f.a.file, list);
    stopMarking();

    if (f.iframe) ask(f, entry);
    refreshAreas(f);
    clearOverallError();
    f.list.lastElementChild.querySelector("textarea").focus();
    announce(
      `Area ${k} added on ${f.a.title}.${k === MAX_AREAS ? ` ${f.a.title} has 20 areas, the most for one artifact.` : ""}`,
    );
  }

  function removeArea(f, entry) {
    const list = drafts.areas.get(f.a.file);
    const i = list.indexOf(entry);

    list.splice(i, 1);
    refreshAreas(f);

    const next = f.list.children[i] ?? f.list.children[i - 1];

    (next ? next.querySelector("textarea") : f.mark).focus();
    announce(`Area ${i + 1} removed.${i < list.length ? " Later areas were renumbered." : ""}`);
  }

  function refreshAreas(f) {
    renderList(f);
    drawMarkers(f);
    syncStatus(f);
    syncCounts();
  }

  function ask(f, entry) {
    const id = ++requestSeq;
    const [x, y, w, h] = entry.area.rect;

    if (f.pending) finish(f, null);
    f.pending = { id, entry, count: 0, timer: setTimeout(() => finish(f, null), 1000) };
    f.iframe.contentWindow?.postMessage({ dr: "area", id, x, y, w, h }, "*");
  }

  // The data of a message is mockup-written: it is never serialised, enumerated or walked,
  // only read at fixed keys, and a frame without a pending request is not read at all.
  function onMessage(event) {
    const f = event.source ? frames.find((x) => x.iframe?.contentWindow === event.source) : undefined;
    const p = f?.pending;

    if (!p) return;
    p.count += 1;

    if (p.count > 8) {
      finish(f, null);
      return;
    }

    const d = event.data;

    if (typeof d !== "object" || d === null || d.dr !== "area" || d.id !== p.id) return;
    finish(f, report(d));
  }

  function report(d) {
    const scroll = [d.sx, d.sy].map((v) => (typeof v === "number" ? Math.round(v) : NaN));
    const els = d.els;
    const elements = [];

    if (!scroll.every((v) => v >= 0 && v <= 10_000_000) || !Array.isArray(els)) return null;

    // Only the kept elements are read: a cloned array can be sparse with a length near 2^32.
    for (let i = 0; i < Math.min(els.length, 4); i += 1) {
      const e = els[i];

      if (typeof e !== "object" || e === null || typeof e.sel !== "string" || typeof e.text !== "string") return null;
      elements.push({ selector: clean(e.sel, 100), text: clean(e.text, 80) });
    }

    const path = plainPath(d.path);

    return path ? { scroll, path, elements } : { scroll, elements };
  }

  function clean(s, n) {
    return [...s.slice(0, 2 * n).replace(REFUSED, " ")].slice(0, n).join("");
  }

  function plainPath(path) {
    const base = new URL(state.frame).pathname.replace(/\/$/, "");
    const prefix = `${base}/r/${context.rev.revision}/`;

    if (typeof path !== "string" || !path.startsWith(prefix) || path.length > prefix.length + 200) return null;

    const rest = path.slice(prefix.length);

    return rest.endsWith(".html") && rest.split("/").every((s) => /^[\w-][\w.-]*$/.test(s)) ? rest : null;
  }

  function finish(f, found) {
    const { entry, timer } = f.pending;
    const line = f.lines.get(entry);

    clearTimeout(timer);
    f.pending = null;

    if (found && areaList(f.a.file).includes(entry)) entry.area.reported_by_mockup = found;

    if (line) {
      const next = reportLine(f, entry);

      line.replaceWith(next);
      f.lines.set(entry, next);
    }
  }

  function drawn(f, area) {
    return !f.iframe || area.size[0] === frameSize(f)[0];
  }

  function widthKey(px) {
    return Object.keys(SIZES).find((k) => SIZES[k][0] === px);
  }

  function widthName(px) {
    const key = widthKey(px);

    return key ? cap(key) : `${px} px`;
  }

  function renderList(f) {
    const list = areaList(f.a.file);

    f.lines = new Map();
    f.listWidth = frameWidth(f);
    f.section.hidden = list.length === 0;
    f.count.textContent = String(list.length);
    f.list.replaceChildren(...list.map((entry, i) => areaRow(f, entry, i + 1)));
  }

  function areaRow(f, entry, k) {
    const area = entry.area;
    const row = el("li", "dr-area");
    const num = el("span", "dr-area-num", String(k));
    const head = el("div", "dr-area-head");
    const meta = el("span", "dr-area-meta", areaMeta(f, area));
    const id = ++commentSeq;

    num.setAttribute("aria-hidden", "true");
    meta.id = `dr-am-${id}`;
    row.append(num, head);

    if (context.editable) {
      const label = el("label", "dr-label", `Area ${k}`);
      const text = el("textarea", "dr-textarea");
      const remove = el("button", "dr-link-btn", "Remove");

      label.htmlFor = `dr-a-${id}`;
      label.append(el("span", "dr-vh", ` on ${f.a.title}`));
      text.id = label.htmlFor;
      text.rows = 2;
      text.value = entry.text;
      text.readOnly = ended;
      text.setAttribute("aria-describedby", meta.id);
      text.addEventListener("input", () => {
        entry.text = text.value;
      });
      remove.type = "button";
      remove.disabled = ended;
      remove.setAttribute("aria-label", `Remove area ${k} on ${f.a.title}`);
      remove.addEventListener("click", () => removeArea(f, entry));
      head.append(label, meta, remove);
      row.append(text);
    } else {
      head.append(el("span", "dr-label", `Area ${k}`), meta);
      row.tabIndex = -1;
      row.append(entry.text ? el("p", "dr-ro-text", entry.text) : el("p", "dr-ro-empty", "No text."));
    }

    if (f.iframe) {
      const line = reportLine(f, entry);

      f.lines.set(entry, line);
      row.append(line);
    }

    if (!drawn(f, area)) {
      const key = widthKey(area.size[0]);
      const note = el("p", "dr-area-note", `Outline not drawn: this area was drawn at ${widthName(area.size[0])} width.`);

      if (key && !Object.hasOwn(SIZES, f.a.viewport)) {
        const show = el("button", "dr-link-btn", `Show at ${cap(key)}`);

        show.type = "button";
        show.disabled = ended;
        show.addEventListener("click", () => showAt(f, row, key));
        note.append(show);
      }

      row.classList.add("dr-area--hidden");
      row.append(note);
    }

    if (area.navigated) row.append(el("p", "dr-area-note", "Taken after the mockup left its start page."));

    for (const type of ["pointerenter", "pointerleave", "focusin", "focusout"]) {
      row.addEventListener(type, () => {
        const on = row.matches(":hover, :focus-within");

        row.classList.toggle("dr-area--active", on);
        f.markers[k - 1]?.classList.toggle("dr-marker--active", on);
      });
    }

    return row;
  }

  function areaMeta(f, area) {
    const parts = f.iframe ? [widthKey(area.size[0]) ? `${widthName(area.size[0])} ${area.size[0]} px` : widthName(area.size[0]), cap(area.theme)] : [f.label];

    if (area.revision !== context.rev.revision) parts.push(`drawn on revision ${area.revision}`);

    return parts.join(" · ");
  }

  function reportLine(f, entry) {
    const r = entry.area.reported_by_mockup;
    const label = el("span", "dr-area-from-label", "Reported by the mockup:");

    if (!r?.elements.length) {
      const box = el("p", "dr-area-from");
      const line = el("span", "dr-area-from-line");
      const waiting = f.pending?.entry === entry;

      line.append(label, el("span", "dr-area-from-none", waiting ? "waiting for an answer" : "nothing"));
      box.append(line);

      return box;
    }

    const box = el("details", "dr-area-from");
    const line = el("summary", "dr-area-from-line");
    const first = el("span", "dr-area-from-first");
    const more = el("span", "dr-area-from-more");
    const list = el("ul", "dr-area-els");
    const k = r.elements.length;

    first.append(...quoted(r.elements[0]));
    more.append(el("span", "dr-more-closed", k > 1 ? `All ${k}` : "Full text"), el("span", "dr-more-open", "Hide"));
    line.append(label, first, more);

    for (const e of r.elements) {
      const li = el("li");

      li.append(...quoted(e));
      list.append(li);
    }

    box.append(line, list);

    return box;
  }

  function quoted(e) {
    const sel = el("code", "dr-area-sel dr-q", e.selector);

    return e.text ? [sel, " ", el("q", "dr-q", e.text)] : [sel];
  }

  function drawMarkers(f) {
    f.markers = areaList(f.a.file).map(({ area }, i) => {
      if (!f.s || !drawn(f, area)) return null;

      const scale = (f.s * frameSize(f)[0]) / area.size[0];
      const rect = area.rect.map((v) => v * scale);
      const marker = el("div", "dr-marker");

      place(marker, rect);
      marker.classList.toggle("dr-marker--flip", rect[0] < 22);
      marker.classList.toggle("dr-marker--active", f.list.children[i]?.classList.contains("dr-area--active") ?? false);
      marker.append(el("span", "dr-marker-num", String(i + 1)));

      return marker;
    });
    f.layer.replaceChildren(...f.markers.filter(Boolean));
  }

  function showAt(f, row, key) {
    const i = [...f.list.children].indexOf(row);

    ui.width = key;
    document.querySelector(`input[name='dr-width'][value='${key}']`).checked = true;
    applyFrames();

    const target = f.list.children[i];

    (target.querySelector("textarea") ?? target).focus();
    announce(`Width set to ${cap(key)}.`);
  }

  function syncStatus(f) {
    if (!f.status) return;

    const list = areaList(f.a.file);
    const full = context.editable && list.length >= MAX_AREAS;
    const hidden = list.filter((e) => !drawn(f, e.area));
    const status = f.status;

    if (f.mark) f.mark.disabled = ended || full || !usable(f);

    if (marking === f) {
      status.replaceChildren(
        el("strong", null, "Marking an area."),
        f.iframe
          ? " Drag over the mockup; it gets no clicks now. Enter marks the whole visible frame. Esc cancels."
          : " Drag over the screenshot. Enter marks the whole screenshot. Esc cancels.",
      );
    } else if (full) {
      status.replaceChildren("20 areas is the most for one artifact. Remove one to mark another.");
    } else if (f.loads > 1) {
      status.replaceChildren(
        el("strong", null, "The mockup left its start page."),
        f.mark ? " Areas marked now are noted as taken on another page." : "",
      );
    } else if (f.mark && !usable(f)) {
      status.replaceChildren(
        f.loaded ? "Mark area does not work on this screenshot." : "Mark area works once the screenshot has loaded.",
      );
    } else if (hidden.length) {
      const from = widthName(hidden[0].area.size[0]);
      const to = cap(frameWidth(f));

      status.replaceChildren(
        hidden.length === 1
          ? `1 area was drawn at ${from} width. Its outline is not drawn at ${to} width.`
          : `${hidden.length} areas were drawn at ${from} width. Their outlines are not drawn at ${to} width.`,
      );
    } else {
      status.replaceChildren();
    }
  }

  function commentField(ctx, a) {
    if (ctx.editable) {
      const field = el("div", "dr-field");
      const id = `dr-c-${++commentSeq}`;
      const label = el("label", "dr-label", `Comment on ${a.title}`);
      const text = el("textarea", "dr-textarea");

      label.htmlFor = id;
      text.id = id;
      text.rows = 2;
      text.value = drafts.files.get(a.file) || "";
      text.addEventListener("input", () => {
        drafts.files.set(a.file, text.value);
        clearOverallError();
        syncCounts();
      });
      field.append(label, text);

      return field;
    }

    const c = ctx.rev.verdict?.comments.find((x) => x.file === a.file && !x.area);

    if (!c) return null;

    const field = el("div", "dr-field dr-comment-ro");

    field.append(el("p", "dr-label", "Your comment"), el("p", "dr-ro-text", c.text));

    return field;
  }

  function clearOverallError() {
    const err = $("dr-overall-err");

    if (!err) return;
    err.hidden = true;
    $("dr-overall").removeAttribute("aria-invalid");
  }

  function applyFrames() {
    for (const f of frames) {
      if (f.box.clientWidth === 0 || !usable(f)) continue;

      if (f.img) f.s = f.img.clientWidth / f.size[0];
      else fitFrame(f);

      const [w, h] = frameSize(f);
      // The image's border sits inside the box, so the layers start at its content.
      const origin = f.img ? [f.img.clientLeft, f.img.clientTop] : [0, 0];

      for (const node of [f.layer, f.overlay]) place(node, [...origin, w * f.s, h * f.s]);
      drawMarkers(f);
    }
  }

  function fitFrame(f) {
    const pinned = Object.hasOwn(SIZES, f.a.viewport);
    const width = frameWidth(f);
    // After the end the frame host is gone, so a frame keeps the document it has.
    const theme = ended ? f.theme : f.a.theme || ui.theme;
    const [w, h] = SIZES[width];
    const fit = ui.scale === "fit";

    f.art.classList.toggle("dr-art--phone", width === "phone");
    f.box.classList.toggle("dr-frame--actual", !fit);
    f.iframe.style.width = `${w}px`;
    f.iframe.style.height = `${h}px`;
    f.iframe.style.colorScheme = theme;

    // Changing src reloads the mockup, so only a real theme change may do it.
    if (f.theme !== theme) {
      f.theme = theme;
      start(f);
    }

    const s = fit ? Math.min(1, f.box.clientWidth / w) : 1;
    const parts = [
      "Mockup",
      `${cap(width)} ${w} px${pinned ? " (fixed)" : ""}`,
      `${cap(theme)}${f.a.theme ? " (fixed)" : ""}`,
    ];

    f.iframe.style.transform = s < 1 ? `scale(${s})` : "";
    f.box.style.height = fit ? `${Math.round(h * s) + 2}px` : "";

    if (s < 1) parts.push(`${Math.round(s * 100)}%`);
    f.meta.nodeValue = `${parts.join(" · ")} · `;

    f.s = s;

    if (f.listWidth !== width) renderList(f);
    syncStatus(f);
  }

  function renderSpec(rev) {
    $("dr-spec-name").textContent = rev.manifest.spec || "";
    specText.textContent = rev.spec || "";
    specToggle.hidden = !rev.spec;
    specEmpty.hidden = Boolean(rev.spec);
    syncSpec();
  }

  function syncSpec() {
    const open = !specToggle.hidden && specToggle.getAttribute("aria-expanded") === "true";

    specText.hidden = !open;
    side.classList.toggle("dr-side--spec-open", open);
  }

  function renderDecide(rev) {
    decideHead.textContent = `Verdict on revision ${rev.revision}`;

    if (rev.verdict || viewing !== shown) decide.replaceChildren(decideHead, readOnly(rev), el("div", "dr-dock"));
    else decide.replaceChildren(decideHead, verdictForm(rev));
    dockObserver.disconnect();
    dockObserver.observe(decide.querySelector(".dr-dock"));
  }

  function readOnly(rev) {
    const box = el("div", "dr-ro");
    const v = rev.verdict;

    if (!v) {
      box.append(el("p", "dr-ro-empty", `No verdict was given on revision ${rev.revision}.`));
      return box;
    }

    box.append(el("p", "dr-ro-title", v.verdict === "approve" ? "Approved" : "Feedback sent"));

    if (v.variant != null) box.append(el("p", "dr-ro-meta", `Variant ${v.variant} picked`));
    else if (v.verdict === "feedback") box.append(el("p", "dr-ro-meta", "No variant picked"));
    box.append(v.comment ? el("p", "dr-ro-text", v.comment) : el("p", "dr-ro-empty", "No overall comment."));

    if (rev.revision === state.current) {
      const wait = el("p", "dr-wait", "Waiting for the next revision");

      wait.setAttribute("role", "status");
      box.append(wait);
    }

    return box;
  }

  function verdictForm(rev) {
    const form = el("form", "dr-verdict");
    const variants = stageVariants(rev);
    const field = el("div", "dr-field");
    const label = el("label", "dr-label", "Overall comment");
    const text = el("textarea", "dr-textarea");
    const hint = el("p", "dr-hint", "Both buttons send every comment and area on this page.");
    const err = el("p", "dr-error", "Write a comment before sending feedback.");
    const dock = el("div", "dr-dock");

    form.id = "dr-verdict";
    form.noValidate = true;

    if (variants.length >= 2) form.append(picker(rev, variants));
    label.htmlFor = "dr-overall";
    text.id = "dr-overall";
    text.rows = 4;
    text.value = drafts.overall;
    text.setAttribute("aria-describedby", "dr-overall-hint dr-overall-err");
    text.addEventListener("input", () => {
      drafts.overall = text.value;
      clearOverallError();
    });
    hint.id = "dr-overall-hint";
    err.id = "dr-overall-err";
    err.hidden = true;
    field.append(label, text, hint, err);
    dock.append(actions(rev.revision));
    form.append(field, dock);
    form.addEventListener("submit", (event) => submit(event, rev.revision));

    return form;
  }

  function actions(n) {
    const box = el("div", "dr-actions");

    box.append(
      submitButton(`Send feedback on revision ${n}`, "feedback", "dr-btn"),
      submitButton(`Approve revision ${n}`, "approve", "dr-btn dr-btn--primary"),
    );

    return box;
  }

  function submitButton(text, value, cls) {
    const b = el("button", cls, text);

    b.type = "submit";
    b.name = "verdict";
    b.value = value;

    return b;
  }

  function picker(rev, variants) {
    const m = rev.manifest;
    const set = el("fieldset", "dr-pick");
    const err = el("p", "dr-error", "Pick a variant before approving.");

    set.setAttribute("aria-describedby", "dr-pick-err");
    set.setAttribute("aria-invalid", "false");
    set.append(el("legend", "dr-label", "Variant to approve"));
    err.id = "dr-pick-err";
    err.setAttribute("role", "alert");
    err.hidden = true;

    for (const v of variants) {
      const first = m.artifacts.find((a) => a.stage === m.stage && a.variant === v);
      const label = el("label", "dr-pick-opt");
      const input = el("input", "dr-pick-input");

      input.type = "radio";
      input.name = "variant";
      input.value = v;
      input.checked = drafts.variant === v;
      input.addEventListener("change", () => {
        drafts.variant = v;
        context.pick = v;
        set.setAttribute("aria-invalid", "false");
        err.hidden = true;
        syncPicked();
      });
      label.append(input, el("span", "dr-pick-name", `Variant ${v}`), el("span", "dr-pick-sub", first.title));
      set.append(label);
    }

    set.append(err);

    return set;
  }

  async function submit(event, n) {
    event.preventDefault();

    const form = event.currentTarget;
    const button = event.submitter;
    const verdict = button?.value;
    const pick = form.querySelector(".dr-pick");

    if (!verdict || sending) return;
    form.querySelector(".dr-msg")?.remove();

    if (pick) {
      pick.setAttribute("aria-invalid", "false");
      $("dr-pick-err").hidden = true;
    }

    clearOverallError();

    if (verdict === "approve" && pick && drafts.variant == null) {
      pick.setAttribute("aria-invalid", "true");
      $("dr-pick-err").hidden = false;
      pick.querySelector("input").focus();
      return;
    }

    if (verdict === "feedback" && !hasText()) {
      $("dr-overall-err").hidden = false;
      $("dr-overall").setAttribute("aria-invalid", "true");
      $("dr-overall").focus();
      return;
    }

    const comments = [
      ...[...drafts.files].filter(([, t]) => t.trim()).map(([file, t]) => ({ file, text: t.trim() })),
      ...[...drafts.areas].flatMap(([file, list]) => list.map(({ text, area }) => ({ file, text: text.trim(), area: structuredClone(area) }))),
    ];
    const body = { revision: n, verdict, variant: pick ? drafts.variant : null, comment: drafts.overall.trim(), comments };
    let response = null;

    sending = true;
    syncButtons();
    form.setAttribute("aria-busy", "true");

    try {
      response = await fetch("__dr/verdict", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
    } catch {
      response = null;
    }

    if (ended) {
      if (response?.ok) {
        form.setAttribute("aria-busy", "false");
        announce(`Your verdict on revision ${n} was sent.`);
      }

      return;
    }

    sending = false;
    form.setAttribute("aria-busy", "false");

    if (response?.ok) {
      sent(n, body);
      return;
    }

    try {
      if (!response) {
        showMessage(form, "Not sent: the server did not answer. Your comments are still here.");
      } else if (response.status === 409) {
        showMessage(
          form,
          `Not sent. Revision ${n} no longer takes a verdict: a newer revision exists or a verdict was already sent.`,
        );
        await poll();
      } else {
        const reason = await response.text().catch(() => "");

        showMessage(form, `Not sent: ${reason.trim().slice(0, 300)}`);
      }
    } finally {
      syncButtons();

      if (document.activeElement === document.body) {
        (button.isConnected && !button.disabled ? button : decideHead).focus();
      }
    }
  }

  function sent(n, body) {
    const rev = find(n);

    sentHere = n;

    if (rev) rev.verdict = body;
    render();
    decideHead.focus();
    announce(body.verdict === "approve" ? `Revision ${n} approved.` : `Feedback sent on revision ${n}.`);
  }

  function showMessage(form, text) {
    const dock = form.querySelector(".dr-dock");

    dock.insertBefore(message(text), dock.querySelector(".dr-actions"));
  }

  function syncNotice() {
    const dock = decide.querySelector(".dr-dock");
    const old = dock.querySelector(".dr-notice");
    const text = `Revision ${state.current} available`;

    if (ended || state.current <= shown) {
      old?.remove();
      return;
    }

    // A verdict on the shown revision would be refused once a newer one exists.
    dock.querySelector(".dr-actions")?.remove();

    if (old?.firstChild.textContent === text) return;

    const notice = el("button", "dr-notice");

    notice.type = "button";
    notice.append(el("span", null, text), el("span", "dr-notice-action", "Switch, keep comments"));
    notice.addEventListener("click", () => {
      switchTo(state.current);
      focusStage();
    });

    if (old) old.replaceWith(notice);
    else dock.prepend(notice);

    if (announced !== state.current) {
      announced = state.current;
      announce(`${text}.`);
    }
  }

  function setDockHeight() {
    const dock = decide.querySelector(".dr-dock");

    document.documentElement.style.setProperty("--dr-dock-h", `${dock ? dock.offsetHeight : 0}px`);
  }

  function end() {
    if (ended) return;
    ended = true;
    clearTimeout(timer);
    announce("This review has ended.");

    if (view !== "review") {
      if (view === "loading") dropSkeleton();
      setView("empty");
      $("dr-empty-title").textContent = "This review has ended";
      $("dr-empty-text").textContent =
        "The design-review server stopped before a revision was published. You can close this tab.";
      $("dr-empty-wait").hidden = true;
      document.title = `Ended · ${state ? `${state.task} · ` : ""}design review`;
      return;
    }

    render();
  }

  function showEnded() {
    if (main.querySelector(".dr-banner--ended")) return;

    const unsent = hasText() ? "Your unsent text stays here to copy. " : "";
    const endedBanner = banner(
      "This review has ended",
      `The design-review server stopped, so this page no longer updates. ${unsent}You can close this tab.`,
      "dr-banner dr-banner--ended",
    );

    endedBanner.setAttribute("role", "alert");
    main.prepend(endedBanner);
    stopMarking();
    decide.querySelector(".dr-notice")?.remove();
    decide.querySelector(".dr-wait")?.remove();
    $("dr-verdict")?.querySelector(".dr-dock").replaceChildren(message("This review has ended. Nothing more can be sent."));

    for (const text of document.querySelectorAll("textarea")) text.readOnly = true;

    // A theme change or the back control reloads the mockups from a server that is gone.
    for (const control of document.querySelectorAll(
      ".dr-pick-input, .dr-rev, input[name='dr-theme'], .dr-art-back, .dr-art-tools [aria-pressed], .dr-link-btn",
    )) {
      control.disabled = true;
    }
  }

  for (const [name, value] of Object.entries(ui)) {
    document.querySelector(`input[name='dr-${name}'][value='${value}']`).checked = true;
  }

  document.querySelector(".dr-switches").addEventListener("change", (event) => {
    ui[event.target.name.slice(3)] = event.target.value;
    applyFrames();
  });
  openIndex(!narrow.matches);
  indexToggle.addEventListener("click", () => openIndex(indexToggle.getAttribute("aria-expanded") !== "true"));
  narrow.addEventListener("change", () => {
    placeIndex();
    openIndex(!narrow.matches);
  });
  specToggle.addEventListener("click", () => {
    const open = specToggle.getAttribute("aria-expanded") !== "true";

    specToggle.setAttribute("aria-expanded", String(open));
    specToggle.textContent = open ? "Hide spec" : "Show spec";
    syncSpec();

    if (items[at]) scrollIndex(items[at].chip);
  });
  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !marking) return;

    const mark = marking.mark;

    stopMarking("Marking cancelled.");
    mark.focus();
  });
  window.addEventListener("message", onMessage);
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) {
      clearTimeout(timer);
      return;
    }

    // Nothing polls in a hidden tab, so that time must not count as unanswered.
    failingSince = null;
    void poll();
  });
  // Deferred to the next frame so resizing the frames inside the observer does not loop.
  new ResizeObserver(() => requestAnimationFrame(applyFrames)).observe(main);
  void poll();
})();

// Appended to every served mockup to report the elements under a drawn area. Its reports are
// mockup-written, since a mockup can replace it.
(() => {
  const part = (el) => {
    const same = el.parentElement
      ? [...el.parentElement.children].filter((c) => c.localName === el.localName)
      : [];
    let s = el.localName;

    if (el.id) s += `#${CSS.escape(el.id)}`;

    for (const c of el.classList) s += `.${CSS.escape(c)}`;

    if (same.length > 1) s += `:nth-of-type(${same.indexOf(el) + 1})`;

    return s;
  };

  const selector = (el) => {
    const parts = [];

    for (let e = el; e && parts.length < 5; e = e.parentElement) parts.unshift(part(e));

    return parts.join(" > ");
  };

  addEventListener("message", (event) => {
    if (event.source !== parent || event.data?.dr !== "area") return;

    const { id, x, y, w, h } = event.data;
    const ix = Math.min(4, w / 2);
    const iy = Math.min(4, h / 2);
    const points = [
      [x + w / 2, y + h / 2],
      [x + ix, y + iy],
      [x + w - ix, y + iy],
      [x + ix, y + h - iy],
      [x + w - ix, y + h - iy],
    ];
    const hits = [];

    for (const [px, py] of points) {
      const hit = document.elementsFromPoint(px, py)[0];

      if (hit && !hits.includes(hit)) hits.push(hit);
    }

    const els = hits.slice(0, 4).map((el) => ({
      sel: selector(el).slice(0, 100),
      text: (el.textContent ?? "").replace(/\s+/g, " ").trim().slice(0, 80),
    }));

    parent.postMessage({ dr: "area", id, sx: scrollX, sy: scrollY, path: location.pathname, els }, "*");
  });
})();

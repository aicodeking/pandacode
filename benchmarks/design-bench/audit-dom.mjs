// Functions serialized into the scriptless artboard frame (`frame.evaluate`): they must stay self-contained and
// may not reference module scope. Also Studio's offline CSP meta and the gallery shell's attribute escaping.
import { buildInertArtboardDocument } from "../../src/design-tokens.ts";


/** Studio's offline CSP `<meta>`, read from the document Studio builds rather than restated here. */
export const OFFLINE_CSP_META = /^<!doctype html>\n<html[^>]*><head>(<meta data-pandacode-policy [^>]*>)/
  .exec(buildInertArtboardDocument("", "", "light"))[1];

/** A value already decoded once, for the gallery shell's `srcdoc`: every `&`, `"` and `<` is escaped, so the parser
 *  hands the iframe exactly the document that was sanitized. */
export function escapeDecodedAttribute(value) {
  return value.replace(/&/g, "&amp;").replace(/"/g, "&quot;").replace(/</g, "&lt;");
}

export function collectDom() {
  const getter = (proto, prop) => {
    for (let cur = proto; cur; cur = Object.getPrototypeOf(cur)) {
      const desc = Object.getOwnPropertyDescriptor(cur, prop);
      if (desc?.get) return desc.get;
    }
    return undefined;
  };
  const docProto = typeof HTMLDocument !== "undefined" ? HTMLDocument.prototype : Document.prototype;
  const root = getter(Document.prototype, "documentElement").call(document);
  const body = getter(docProto, "body").call(document);
  const getOwnerDocument = getter(Node.prototype, "ownerDocument");
  const getDefaultView = getter(Document.prototype, "defaultView");
  const getParentElement = getter(Node.prototype, "parentElement");
  const getChildNodes = getter(Node.prototype, "childNodes");
  const getNodeType = getter(Node.prototype, "nodeType");
  const getTextContent = getter(Node.prototype, "textContent");
  const getTagName = getter(Element.prototype, "tagName");
  const getLocalName = getter(Element.prototype, "localName");
  const getNamespaceURI = getter(Element.prototype, "namespaceURI");
  const getId = getter(Element.prototype, "id");
  const getChildren = getter(Element.prototype, "children");
  const getClientWidth = getter(Element.prototype, "clientWidth");
  const getClientHeight = getter(Element.prototype, "clientHeight");
  const getClientLeft = getter(Element.prototype, "clientLeft");
  const getClientTop = getter(Element.prototype, "clientTop");
  const getScrollWidth = getter(Element.prototype, "scrollWidth");
  const getScrollHeight = getter(Element.prototype, "scrollHeight");
  const getOffsetWidth = getter(HTMLElement.prototype, "offsetWidth");
  const getOffsetHeight = getter(HTMLElement.prototype, "offsetHeight");
  const getInnerText = getter(HTMLElement.prototype, "innerText");
  const getInputValue = getter(HTMLInputElement.prototype, "value");
  const getInputType = getter(HTMLInputElement.prototype, "type");
  const getInputPlaceholder = getter(HTMLInputElement.prototype, "placeholder");
  const getTextareaValue = getter(HTMLTextAreaElement.prototype, "value");
  const getTextareaPlaceholder = getter(HTMLTextAreaElement.prototype, "placeholder");
  const getSelectSelectedOptions = getter(HTMLSelectElement.prototype, "selectedOptions");
  const docQuerySelectorAll = Document.prototype.querySelectorAll;
  const elQuerySelectorAll = Element.prototype.querySelectorAll;
  const docCreateElement = Document.prototype.createElement;
  const docCreateTreeWalker = Document.prototype.createTreeWalker;
  const docCreateRange = Document.prototype.createRange;
  const elGetBoundingClientRect = Element.prototype.getBoundingClientRect;
  const elMatches = Element.prototype.matches;
  const elClosest = Element.prototype.closest;
  const elGetAttribute = Element.prototype.getAttribute;
  const offsetWidthOf = (el) => (el instanceof HTMLElement && getOffsetWidth ? getOffsetWidth.call(el) : 0);
  const offsetHeightOf = (el) => (el instanceof HTMLElement && getOffsetHeight ? getOffsetHeight.call(el) : 0);

  const styles = new Map(),
    style = (el) => {
      if (!styles.has(el)) styles.set(el, getComputedStyle(el));
      return styles.get(el);
    };
  const siblingIndices = new WeakMap();
  const selector = (el) => {
    const id = getId.call(el);
    if (
      id &&
      docQuerySelectorAll.call(document, `#${CSS.escape(id)}`).length === 1
    )
      return `#${CSS.escape(id)}`;
    if (el === body) return "body";
    const parent = getParentElement.call(el);
    const localName = getLocalName.call(el);
    if (!parent) return localName;
    if (!siblingIndices.has(el)) {
      const counts = new Map();
      for (const child of getChildren.call(parent)) {
        const childLocal = getLocalName.call(child);
        const index = (counts.get(childLocal) ?? 0) + 1;
        counts.set(childLocal, index);
        siblingIndices.set(child, index);
      }
    }
    return `${selector(parent)} > ${localName}:nth-of-type(${siblingIndices.get(el)})`;
  };
  const visible = (el) => {
    const r = elGetBoundingClientRect.call(el);
    return (
      r.width > 0 &&
      r.height > 0 &&
      style(el).visibility === "visible" &&
      [el, ...ancestors(el)].every(
        (x) => Number(style(x).opacity) > 0 && style(x).display !== "none",
      )
    );
  };
  function ancestors(el) {
    const a = [];
    let parent = getParentElement.call(el);
    while (parent) {
      a.push(parent);
      parent = getParentElement.call(parent);
    }
    return a;
  }
  const canvas = docCreateElement.call(document, "canvas"),
    ctx = canvas.getContext("2d", { willReadFrequently: true });
  canvas.width = canvas.height = 1;
  const color = (value) => {
    const m = /^rgba?\(([^)]+)\)$/.exec(value);
    if (m) {
      const p = m[1]
        .trim()
        .split(/[\s,/]+/)
        .map(Number);
      return [p[0], p[1], p[2], p[3] ?? 1];
    }
    const srgb = /^color\(srgb\s+([^)]+)\)$/.exec(value);
    if (srgb) {
      const p = srgb[1]
        .trim()
        .split(/[\s/]+/)
        .map(Number);
      return [p[0] * 255, p[1] * 255, p[2] * 255, p[3] ?? 1];
    }
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = value;
    ctx.fillRect(0, 0, 1, 1);
    const p = [...ctx.getImageData(0, 0, 1, 1).data];
    return [p[0], p[1], p[2], p[3] / 255];
  };
  const over = (f, b) => {
    const a = f[3] + b[3] * (1 - f[3]);
    return a
      ? [0, 1, 2]
          .map((i) => (f[i] * f[3] + b[i] * b[3] * (1 - f[3])) / a)
          .concat(a)
      : [0, 0, 0, 0];
  };
  const frame = window.frameElement;
  const white = [255, 255, 255, 1];
  const frameDoc = frame ? getOwnerDocument.call(frame) : null;
  const frameView = frameDoc ? getDefaultView.call(frameDoc) : null;
  const paper = frame && frameView
    ? over(color(frameView.getComputedStyle(frame).backgroundColor), white)
    : white;
  const textSamples = [],
    issues = [],
    snapshots = {},
    palette = new Map(),
    radii = new Set(),
    fonts = new Set(),
    gradients = [],
    shadows = [];
  const elements = body ? [...elQuerySelectorAll.call(body, "*")].filter(visible) : [];
  const bodySizes = [],
    bodyLines = [],
    headingSizes = [];
  const clips = overflow => overflow === "hidden" || overflow === "clip";
  function establishesFixedBlock(el) {
    const s = style(el);
    return [s.transform, s.filter, s.backdropFilter, s.perspective].some(value => value && value !== "none") ||
      /paint|layout|strict|content/.test(s.contain) || /transform|filter|perspective/.test(s.willChange);
  }
  function clipsDescendant(container, nodeElement) {
    if (container === root) return true;
    let cur = nodeElement;
    while (cur && cur !== container) {
      const position = style(cur).position;
      cur = getParentElement.call(cur);
      if (position !== "fixed" && position !== "absolute") continue;
      // Out-of-flow boxes skip intervening overflow ancestors up to their containing block.
      while (cur && cur !== root && !establishesFixedBlock(cur) &&
          !(position === "absolute" && style(cur).position !== "static")) {
        if (cur === container) return false;
        cur = getParentElement.call(cur);
      }
    }
    return cur === container;
  }
  function innerClipBox(el, rect = elGetBoundingClientRect.call(el)) {
    // Root overflow clips at the viewport. Body overflow propagates there
    // when both overflow axes on the HTML element are visible.
    if (el === root || (el === body && style(root).overflowX === "visible" &&
        style(root).overflowY === "visible" && style(el).contain === "none" && style(root).contain === "none"))
      return { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
    const ow = offsetWidthOf(el), oh = offsetHeightOf(el);
    const sx = ow > 0 ? rect.width / ow : 1;
    const sy = oh > 0 ? rect.height / oh : 1;
    const css = style(el);
    const bl = parseFloat(css.borderLeftWidth), br = parseFloat(css.borderRightWidth);
    const bt = parseFloat(css.borderTopWidth), bb = parseFloat(css.borderBottomWidth);
    const scrollbarX = Math.max(0, ow - getClientWidth.call(el) - bl - br);
    const scrollbarY = Math.max(0, oh - getClientHeight.call(el) - bt - bb);
    const leadingX = Math.min(scrollbarX, Math.max(0, getClientLeft.call(el) - bl));
    const leadingY = Math.min(scrollbarY, Math.max(0, getClientTop.call(el) - bt));
    return { left: rect.left + (bl + leadingX) * sx, right: rect.right - (br + scrollbarX - leadingX) * sx,
      top: rect.top + (bt + leadingY) * sy, bottom: rect.bottom - (bb + scrollbarY - leadingY) * sy };
  }
  if (body) {
    const walker = docCreateTreeWalker.call(document, body, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const node = walker.currentNode,
        el = getParentElement.call(node),
        text = (getTextContent.call(node) ?? "").trim();
      if (
        !el ||
        !text ||
        [
          "STYLE",
          "SCRIPT",
          "NOSCRIPT",
          "TEMPLATE",
          "TEXTAREA",
          "OPTION",
        ].includes(getTagName.call(el)) ||
        !visible(el)
      )
        continue;
      const range = docCreateRange.call(document);
      range.selectNodeContents(node);
      const rects = [...range.getClientRects()].filter(r => r.width && r.height);
      if (!rects.length) continue;
      const clipped = { left: 0, right: 0, top: 0, bottom: 0 };
      for (const rect of rects) {
        let { left, right, top, bottom } = rect;
        if (left >= -1 && right <= innerWidth + 1 && top >= -1 && bottom <= innerHeight + 1) continue;
        for (let owner = el; owner; owner = getParentElement.call(owner)) {
          if (!clipsDescendant(owner, el)) continue;
          const st = style(owner), box = innerClipBox(owner);
          const isRoot = owner === root;
          if (isRoot ? clips(st.overflowX) : st.overflowX !== "visible") {
            left = Math.max(left, box.left);
            right = Math.min(right, box.right);
          }
          if (isRoot ? clips(st.overflowY) : st.overflowY !== "visible") {
            top = Math.max(top, box.top);
            bottom = Math.min(bottom, box.bottom);
          }
        }
        if (right > left && bottom > top) {
          clipped.left = Math.max(clipped.left, -left);
          clipped.right = Math.max(clipped.right, right - innerWidth);
          clipped.top = Math.max(clipped.top, -top);
          clipped.bottom = Math.max(clipped.bottom, bottom - innerHeight);
        }
      }
      const edges = Object.keys(clipped).filter(edge => clipped[edge] > 1);
      if (edges.length) issues.push({ type: "frame-text-clip", selector: selector(el), edges,
        pixels: Math.ceil(Math.max(...Object.values(clipped))) });
      recordText(el, text);
    }
  }
  for (const el of elements.filter((el) =>
    elMatches.call(
      el,
      "input:not([type=hidden]):not([type=checkbox]):not([type=radio]):not([type=range]):not([type=color]),textarea,select",
    ),
  )) {
    const tag = getTagName.call(el);
    const text =
      tag === "SELECT"
        ? [...getSelectSelectedOptions.call(el)].map((o) => getTextContent.call(o) ?? "").join(" ")
        : tag === "TEXTAREA"
          ? getTextareaValue.call(el)
          : getInputValue.call(el);
    if (text?.trim()) recordText(el, text.trim());
    else {
      const placeholder = tag === "TEXTAREA"
        ? getTextareaPlaceholder.call(el)
        : ["text", "search", "email", "url", "number", "password"].includes(getInputType.call(el))
          ? getInputPlaceholder.call(el)
          : "";
      if (placeholder?.trim()) recordText(el, placeholder.trim(), getComputedStyle(el, "::placeholder"));
    }
  }
  function recordText(el, text, placeholder) {
    const s = placeholder ?? style(el),
      layers = [...ancestors(el).reverse(), el];
    let bg = paper,
      opacity = 1,
      unsupported = false;
    for (const layer of layers) {
      const st = style(layer);
      opacity *= Number(st.opacity);
      const c = color(st.backgroundColor);
      c[3] *= opacity;
      bg = over(c, bg);
      unsupported ||=
        st.backgroundImage !== "none" ||
        st.mixBlendMode !== "normal" ||
        st.filter !== "none" ||
        st.backdropFilter !== "none" ||
        Number(st.opacity) < 1;
    }
    const foreground = color(s.color);
    foreground[3] *= opacity * (placeholder ? Number(placeholder.opacity) : 1);
    textSamples.push({
      selector: selector(el),
      text: text.slice(0, 160),
      foreground: over(foreground, bg),
      background: bg,
      fontSize: parseFloat(s.fontSize),
      fontWeight: parseFloat(s.fontWeight) || 400,
      unsupported,
    });
    const size = parseFloat(s.fontSize);
    if (elClosest.call(el, "h1,h2,h3,h4,h5,h6")) headingSizes.push(size);
    else {
      bodySizes.push(size);
      bodyLines.push(parseFloat(s.lineHeight) / size);
    }
  }
  function textClipping(el, s, r) {
    const result = { x: 0, y: 0 };
    if ((!clips(s.overflowX) && !clips(s.overflowY)) ||
        (r.width <= 1 && r.height <= 1) || elMatches.call(el, "input,select,textarea")) return result;
    const { left, right, top, bottom } = innerClipBox(el, r);
    const texts = docCreateTreeWalker.call(document, el, NodeFilter.SHOW_TEXT);
    while (texts.nextNode()) {
      const node = texts.currentNode, parent = getParentElement.call(node);
      if (!parent || !(getTextContent.call(node) ?? "").trim() || !visible(parent) || !clipsDescendant(el, parent)) continue;
      // Intersect with inner overflow boxes before attributing clipping to el.
      let innerLeft = -Infinity, innerRight = Infinity, innerTop = -Infinity, innerBottom = Infinity;
      for (let owner = parent; owner && owner !== el; owner = getParentElement.call(owner)) {
        if (!clipsDescendant(owner, parent)) continue;
        const st = style(owner), box = innerClipBox(owner);
        if (st.overflowX !== "visible") {
          innerLeft = Math.max(innerLeft, box.left);
          innerRight = Math.min(innerRight, box.right);
        }
        if (st.overflowY !== "visible") {
          innerTop = Math.max(innerTop, box.top);
          innerBottom = Math.min(innerBottom, box.bottom);
        }
      }
      const range = docCreateRange.call(document);
      range.selectNodeContents(node);
      for (const box of range.getClientRects()) {
        const x1 = Math.max(box.left, innerLeft), x2 = Math.min(box.right, innerRight);
        const y1 = Math.max(box.top, innerTop), y2 = Math.min(box.bottom, innerBottom);
        if (x1 >= x2 || y1 >= y2) continue;
        if (clips(s.overflowX) && !(s.whiteSpace === "nowrap" && s.textOverflow === "ellipsis")) result.x = Math.max(result.x, left - x1, x2 - right);
        if (clips(s.overflowY)) result.y = Math.max(result.y, top - y1, y2 - bottom);
      }
    }
    return result;
  }
  const rootScrollWidth = getScrollWidth.call(root), rootClientWidth = getClientWidth.call(root);
  if (rootScrollWidth > rootClientWidth)
    issues.push({
      type: "horizontal-overflow",
      selector: "html",
      pixels: rootScrollWidth - rootClientWidth,
    });
  for (const el of [root, ...(body ? [body] : []), ...elements]) {
    const s = style(el);
    if (!clips(s.overflowX) && !clips(s.overflowY)) continue;
    const hiddenText = textClipping(el, s, elGetBoundingClientRect.call(el));
    if (hiddenText.x > 2)
      issues.push({ type: "clipped-text", selector: selector(el), pixels: Math.ceil(hiddenText.x) });
    if (hiddenText.y > 2)
      issues.push({ type: "vertical-text-clip", selector: selector(el), pixels: Math.ceil(hiddenText.y) });
  }
  const overlapBoxes = new Map();
  for (const el of elements) {
    const s = style(el),
      r = elGetBoundingClientRect.call(el),
      sel = selector(el),
      direct = [...getChildNodes.call(el)]
        .filter((n) => getNodeType.call(n) === 3)
        .map((n) => getTextContent.call(n) ?? "")
        .join("")
        .trim();
    const rect = {
      x: Math.round(r.x * 10) / 10,
      y: Math.round(r.y * 10) / 10,
      width: Math.round(r.width * 10) / 10,
      height: Math.round(r.height * 10) / 10,
    };
    if (getNamespaceURI.call(el) === "http://www.w3.org/1999/xhtml" && !["STYLE", "SCRIPT"].includes(getTagName.call(el)))
      overlapBoxes.set(el, { selector: sel, r });
    snapshots[sel] = {
      ...rect,
      text: direct,
      color: s.color,
      background: s.backgroundColor,
      font: s.fontFamily,
      fontSize: s.fontSize,
      lineHeight: s.lineHeight,
      radius: s.borderRadius,
      padding: s.padding,
      border: ["Top", "Right", "Bottom", "Left"]
        .map((side) =>
          s[`border${side}Style`] === "none" ||
          parseFloat(s[`border${side}Width`]) === 0
            ? "none"
            : `${s[`border${side}Width`]} ${s[`border${side}Style`]} ${s[`border${side}Color`]}`,
        )
        .join(" | "),
      shadow: s.boxShadow,
    };
    if (
      innerWidth <= 480 &&
      elMatches.call(
        el,
        'button,a[href],input:not([type=hidden]),select,textarea,[role=button],[tabindex="0"]',
      ) &&
      (r.width < 44 || r.height < 44)
    )
      issues.push({
        type: "small-touch-target",
        selector: sel,
        width: r.width,
        height: r.height,
      });
    if (direct || elMatches.call(el, "input,textarea,select")) fonts.add(s.fontFamily);
    for (const c of [s.color, s.backgroundColor])
      if (color(c)[3] > 0) palette.set(c, (palette.get(c) || 0) + 1);
    if (s.borderRadius !== "0px") radii.add(s.borderRadius);
    if (/gradient\(/.test(s.backgroundImage)) gradients.push(s.backgroundImage);
    if (s.boxShadow !== "none") shadows.push(s.boxShadow);
  }
  let comparisons = 0;
  overlap: for (const parent of [...(body ? [body] : []), ...elements]) {
    const children = [];
    for (const el of getChildren.call(parent)) {
      const box = overlapBoxes.get(el);
      if (!box) continue;
      children.push(box);
      if (children.length === 128) break;
    }
    for (let i = 0; i < children.length; i++)
      for (let j = i + 1; j < children.length; j++) {
        if (++comparisons > 8_000) break overlap;
        const a = children[i],
          b = children[j],
          w = Math.min(a.r.right, b.r.right) - Math.max(a.r.left, b.r.left),
          h = Math.min(a.r.bottom, b.r.bottom) - Math.max(a.r.top, b.r.top);
        if (
          w > 8 &&
          h > 8 &&
          (w * h) / Math.min(a.r.width * a.r.height, b.r.width * b.r.height) >
            0.3
        )
          issues.push({
            type: "sibling-overlap",
            selector: a.selector,
            other: b.selector,
            area: Math.round(w * h),
          });
      }
  }
  const median = (values) => {
    const v = values.filter(Number.isFinite).sort((a, b) => a - b);
    return v.length ? v[Math.floor(v.length / 2)] : 0;
  };
  const bodySize = median(bodySizes),
    lineHeight = median(bodyLines),
    headingRatio = bodySize ? Math.max(0, ...headingSizes) / bodySize : 0;
  const bodyText = body ? getInnerText.call(body) : "";
  const typographyChecks = {
    headingHierarchy: headingRatio >= 1.6,
    fontRestraint: fonts.size <= 3,
    readableBody: bodySize >= 14 && bodySize <= 18,
    bodyLineHeight: lineHeight >= 1.35 && lineHeight <= 1.75,
    noPlaceholder: !/lorem\s+ipsum/i.test(bodyText),
  };
  return {
    textSamples,
    issues,
    snapshots,
    signature: {
      palette: [...palette]
        .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))
        .slice(0, 12)
        .map((x) => x[0]),
      radii: [...radii].sort(),
      fonts: [...fonts].sort(),
    },
    typographyChecks,
    typographyEvidence: {
      bodySize,
      lineHeight,
      headingRatio,
      fontCount: fonts.size,
    },
    text: bodyText,
    gradients,
    shadows,
    authoredCss:
      [...docQuerySelectorAll.call(document, "style:not([data-benchmark]):not([data-pandacode-tokens])")]
        .map((e) => getTextContent.call(e) ?? "")
        .join("\n") +
      "\n" +
      [...docQuerySelectorAll.call(document, "[style]")]
        .map((e) => `x{${elGetAttribute.call(e, "style")}}`)
        .join("\n"),
    height: Math.max(body ? getScrollHeight.call(body) : 0, getScrollHeight.call(root)),
    nodeCount: elements.length,
    customProperties: Object.fromEntries(
      [...style(root)]
        .filter((k) => k.startsWith("--") && k !== "--pandacode-vh")
        .map((k) => [k, style(root).getPropertyValue(k).trim()]),
    ),
  };
}

/** Runs in the scriptless frame. Sample its paint and resolve its CSS text tokens in Chromium. */
export function collectThemeEvidence(captureHeightLimit) {
  const getter = (proto, prop) => {
    for (let cur = proto; cur; cur = Object.getPrototypeOf(cur)) {
      const desc = Object.getOwnPropertyDescriptor(cur, prop);
      if (desc?.get) return desc.get;
    }
    return undefined;
  };
  const docProto = typeof HTMLDocument !== "undefined" ? HTMLDocument.prototype : Document.prototype;
  const root = getter(Document.prototype, "documentElement").call(document);
  const body = getter(docProto, "body").call(document);
  const getClientWidth = getter(Element.prototype, "clientWidth");
  const getScrollHeight = getter(Element.prototype, "scrollHeight");
  const getChildren = getter(Element.prototype, "children");
  const elMatches = Element.prototype.matches;
  const elGetBoundingClientRect = Element.prototype.getBoundingClientRect;
  const elGetAttribute = Element.prototype.getAttribute;
  const elSetAttribute = Element.prototype.setAttribute;
  const elRemoveAttribute = Element.prototype.removeAttribute;
  const docQuerySelector = Document.prototype.querySelector;
  const getStyleSheets = getter(Document.prototype, "styleSheets");
  const getStyleSheet = getter(HTMLStyleElement.prototype, "sheet");
  const getMetaContent = getter(HTMLMetaElement.prototype, "content");

  const ctx = new OffscreenCanvas(1, 1).getContext("2d");
  const paint = (value) => {
    ctx.fillStyle = "transparent";
    ctx.fillStyle = value;
    ctx.fillRect(0, 0, 1, 1);
  };
  const read = ({ data: [r, g, b, a] } = ctx.getImageData(0, 0, 1, 1)) => [r, g, b, a / 255];
  paint(getComputedStyle(root).backgroundColor);
  if (body) paint(getComputedStyle(body).backgroundColor);
  const pageBackdrop = ctx.getImageData(0, 0, 1, 1);
  const pageBackground = read(pageBackdrop);
  const pagePainted = pageBackground[3] > 0;
  const viewportWidth = getClientWidth.call(root);
  const bodyScrollHeight = body ? getScrollHeight.call(body) : 0;
  const captureBottom = Math.min(captureHeightLimit, Math.max(getScrollHeight.call(root), bodyScrollHeight));
  const bodyRect = body ? elGetBoundingClientRect.call(body) : { top: 0, bottom: 0 };
  const bodyTop = Math.max(0, bodyRect.top);
  const bodyBottom = Math.min(captureBottom, Math.max(bodyRect.bottom, bodyRect.top + bodyScrollHeight));
  // Match Studio and native CDP: measure the union of painted intervals for each tone.
  const luminanceOnPaper = ([r, g, b, alpha]) => {
    const [red, green, blue] = [r, g, b].map(channel => {
      const srgb = 1 + (channel / 255 - 1) * alpha;
      return srgb <= .04045 ? srgb / 12.92 : ((srgb + .055) / 1.055) ** 2.4;
    });
    return red * .2126 + green * .7152 + blue * .0722;
  };
  const dark = [], light = [];
  let remaining = 96;
  const visitWrappers = (parent, depth) => {
    const children = getChildren.call(parent);
    for (let i = 0; i < Math.min(children.length, 16) && remaining > 0; i++) {
      const wrapper = children[i];
      if (!elMatches.call(wrapper, 'main, section, article, div, [role="main"], #app, #root')) continue;
      remaining--;
      const style = getComputedStyle(wrapper);
      if (style.visibility !== "visible" || Number(style.opacity) === 0) continue;
      if (style.display === "contents") {
        if (depth < 6) visitWrappers(wrapper, depth + 1);
        continue;
      }
      const rect = elGetBoundingClientRect.call(wrapper);
      const width = Math.min(viewportWidth, rect.right) - Math.max(0, rect.left);
      const top = pagePainted ? Math.max(bodyTop, rect.top) : rect.top;
      const bottom = pagePainted ? Math.min(bodyBottom, rect.bottom) : rect.bottom;
      if (width < viewportWidth * .8 || bottom <= top) continue;
      ctx.clearRect(0, 0, 1, 1);
      paint(style.backgroundColor);
      if (!read()[3]) {
        if (depth < 6) visitWrappers(wrapper, depth + 1);
        continue;
      }
      ctx.putImageData(pageBackdrop, 0, 0);
      paint(style.backgroundColor);
      const color = read();
      const surfaces = luminanceOnPaper(color) < .5 ? dark : light;
      surfaces.push({ top, bottom, area: width * (bottom - top), color });
    }
  };
  if (body) visitWrappers(body, 0);
  const coverage = surfaces => {
    let span = 0, end = -Infinity, largest;
    for (const surface of surfaces.sort((a, b) => a.top - b.top)) {
      span += Math.max(0, surface.bottom - Math.max(surface.top, end));
      end = Math.max(end, surface.bottom);
      if (!largest || surface.area > largest.area) largest = surface;
    }
    return { span, largest };
  };
  const { span: darkSpan, largest: largestDark } = coverage(dark);
  const { span: lightSpan, largest: largestLight } = coverage(light);
  let background = pageBackground;
  if (pagePainted) {
    const half = (bodyBottom - bodyTop) * .5;
    if (largestDark && darkSpan > half && darkSpan >= lightSpan) background = largestDark.color;
    else if (largestLight && lightSpan > half) background = largestLight.color;
  } else {
    const darkWins = darkSpan > lightSpan || (darkSpan === lightSpan && (largestDark?.area ?? 0) >= (largestLight?.area ?? 0));
    background = (darkWins ? largestDark : largestLight)?.color ?? pageBackground;
  }

  const tokenStyleEl = docQuerySelector.call(document, "style[data-pandacode-tokens]");
  const tokenSheet = tokenStyleEl ? getStyleSheet.call(tokenStyleEl) : null;
  if (!background[3]) {
    // Read the authored color scheme with the benchmark's injected rule disabled.
    const rule = tokenSheet?.cssRules?.[0];
    const injected = rule ? rule.style.removeProperty("color-scheme") : "";
    const metaScheme = docQuerySelector.call(document, 'meta[name="color-scheme"]');
    const scheme = [
      body ? getComputedStyle(body).colorScheme : undefined,
      getComputedStyle(root).colorScheme,
      metaScheme ? getMetaContent.call(metaScheme) : undefined,
    ].find(value => /^(?:light|dark)\b/.test(value?.trim()));
    if (rule && injected) rule.style.setProperty("color-scheme", injected, "important");
    return { scheme: scheme?.trim().startsWith("dark") ? "dark" : "light" };
  }

  // Match Studio and native ThemePalette: evaluate contrast against the Design System token sheet
  // (or default light/dark inks), never against artboard-authored CSS variable overrides.
  const scopedText = new Set();
  for (const rule of tokenSheet?.cssRules ?? []) {
    if (rule.type !== CSSRule.STYLE_RULE || !rule.style.getPropertyValue("--color-text").trim()) continue;
    for (const selector of rule.selectorText.split(",")) {
      const match = /^\[data-theme=(?:"(light|dark)"|'(light|dark)'|(light|dark))\]$/.exec(selector.trim());
      if (match) scopedText.add(match[1] || match[2] || match[3]);
    }
  }
  const authoredSheets = [];
  for (const sheet of getStyleSheets.call(document)) {
    if (sheet !== tokenSheet) {
      authoredSheets.push([sheet, sheet.disabled]);
      sheet.disabled = true;
    }
  }
  const original = elGetAttribute.call(root, "data-theme"), rootStyle = elGetAttribute.call(root, "style");
  let inks;
  try {
    if (rootStyle !== null) elRemoveAttribute.call(root, "style");
    const ink = ([theme, fallback]) => {
      let token = "";
      if (scopedText.has(theme)) {
        elSetAttribute.call(root, "data-theme", theme);
        token = getComputedStyle(root).getPropertyValue("--color-text").trim();
      }
      ctx.clearRect(0, 0, 1, 1);
      paint(CSS.supports("color", token) ? token : fallback);
      const color = read();
      if (!color[3]) {
        ctx.clearRect(0, 0, 1, 1);
        paint(fallback);
        return read();
      }
      return color;
    };
    inks = [["light", "#111827"], ["dark", "#f9fafb"]].map(ink);
  } finally {
    if (original === null) elRemoveAttribute.call(root, "data-theme");
    else elSetAttribute.call(root, "data-theme", original);
    if (rootStyle !== null) elSetAttribute.call(root, "style", rootStyle);
    for (const [sheet, disabled] of authoredSheets) sheet.disabled = disabled;
  }
  return { background, inks };
}

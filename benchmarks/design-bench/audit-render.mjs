// One artboard render: Studio's inert document in a sandboxed srcdoc frame, theme resolution, DOM collection and the
// screenshot, either in-process or through the private supervisor (`runBrowserSupervisor`).
import { writeSafeFile } from "./fs-safe.mjs";
import { explicitAuthoredTheme } from "../../src/design-board-theme.ts";
import { artboardHeight, artboardWidth, buildInertArtboardDocument } from "../../src/design-tokens.ts";
import { compositeAlpha, computeContrastRatio } from "./audit-scoring.mjs";
import { collectDom, collectThemeEvidence, escapeDecodedAttribute } from "./audit-dom.mjs";
import {
  BROWSER_CLOSE_MS,
  browserServers,
  checkBrowserMemory,
  closeAfterFailure,
  closeWithTimeout,
  MAX_AUDIT_SCREENSHOT_BYTES,
  MAX_BROWSER_RSS_BYTES,
  MAX_PNG_BYTES,
  posixProcessSnapshot,
  readMessages,
  REQUEST_LIMIT,
  RESPONSE_LIMIT,
  sendMessage,
  startChromium,
  waitForEmptyGroup,
} from "./audit-browser.mjs";
export async function renderBoard(browser, html, tokensCss, theme, screenshot, canonicalWidth, timeoutMs = 30_000, outDir, maxMemoryBytes = MAX_BROWSER_RSS_BYTES, remainingScreenshotBytes = MAX_AUDIT_SCREENSHOT_BYTES) {
  const owner = browserServers.get(browser);
  if (!owner?.renderBoard)
    return renderLocal(browser, html, tokensCss, theme, screenshot, canonicalWidth, timeoutMs, outDir, maxMemoryBytes, remainingScreenshotBytes);
  let timer, watchdog, sampling = false;
  const aborted = new Promise((_, reject) => {
    timer = setTimeout(() => reject(new Error("Render deadline exceeded")), timeoutMs);
    const sample = async () => {
      if (sampling) return;
      sampling = true;
      try { await checkBrowserMemory(browser, maxMemoryBytes, reject); }
      catch (error) { reject(error); }
      finally { sampling = false; }
    };
    watchdog = setInterval(sample, 200);
  });
  const render = async () => {
    await checkBrowserMemory(browser, maxMemoryBytes);
    const dom = await owner.renderBoard(html, tokensCss, theme, screenshot, canonicalWidth, timeoutMs, outDir, null, remainingScreenshotBytes);
    await checkBrowserMemory(browser, maxMemoryBytes);
    return dom;
  };
  try {
    return await Promise.race([render(), aborted]);
  } catch (error) {
    if (!error.recoverable) await closeAfterFailure(browser, error);
    throw error;
  } finally { clearTimeout(timer); clearInterval(watchdog); }
}
const clampArtboardWidth = (width) => Math.min(Math.max(width, 200), 3840);

function firstScreenHeight(width) {
  return Math.max(760, Math.round(width * (width < 600 ? 2.2 : .85)));
}

function declaredTheme(value) {
  const word = value?.trim().toLowerCase().split(/\s/, 1)[0];
  return word === "light" || word === "dark" ? word : undefined;
}

function captureShell(artboardDocument, theme) {
  return `<!doctype html><style>
    html,body{margin:0;overflow:hidden}
    iframe{display:block;width:100vw;height:100vh;border:0;background:Canvas;color-scheme:${theme}}
  </style><iframe sandbox="allow-same-origin" referrerpolicy="no-referrer" scrolling="no" srcdoc="${escapeDecodedAttribute(artboardDocument)}"></iframe>`;
}


function measuredTheme({ background, inks, scheme }) {
  if (!background) return scheme;
  const paper = compositeAlpha(background, [255, 255, 255, 1]);
  const [light, dark] = inks.map(ink => computeContrastRatio(compositeAlpha(ink, paper), paper));
  return dark > light ? "dark" : "light";
}

async function renderLocal(browser, html, tokensCss, requestedTheme, screenshot, canonicalWidth, timeoutMs, outDir, maxMemoryBytes, remainingScreenshotBytes) {
  const width = canonicalWidth == null ? artboardWidth(html) : clampArtboardWidth(canonicalWidth);
  const declaredHeight = artboardHeight(html);
  const viewportHeight = declaredHeight ?? firstScreenHeight(width);
  const explicitTheme = declaredTheme(requestedTheme);
  const selectedTheme = explicitTheme ?? explicitAuthoredTheme(html);
  let theme = selectedTheme ?? "light";
  const openContext = (height) => {
    const opening = browser.newContext({
      viewport: { width, height },
      deviceScaleFactor: 2,
      colorScheme: theme,
      javaScriptEnabled: false,
      serviceWorkers: "block",
      locale: "en-US",
      timezoneId: "UTC",
      reducedMotion: "reduce",
    });
    let closing;
    return { opening, close: () => closing ??= closeWithTimeout(async () => (await opening).close()) };
  };
  const initialHeight = 200;
  const captureHeightLimit = 6000;
  let activeContext = openContext(initialHeight);
  const renderDeadline = Date.now() + timeoutMs;
  let rssChecking = false, renderError = null, stopped = false, sample, rejectRender;
  const aborted = new Promise((_, reject) => { rejectRender = reject; });
  const abortRender = (error) => {
    if (stopped || renderError) return;
    renderError = error;
    rejectRender(error);
    void activeContext.close();
  };
  const timer = setTimeout(() => abortRender(new Error("Render deadline exceeded")), timeoutMs);
  const sampleMemory = () => {
    if (maxMemoryBytes == null || rssChecking || renderError) return sample;
    rssChecking = true;
    sample = checkBrowserMemory(browser, maxMemoryBytes, abortRender)
      .catch(abortRender)
      .finally(() => { rssChecking = false; });
    return sample;
  };
  const watchdog = setInterval(sampleMemory, 200);
  const render = async () => {
    const shellForTheme = () => {
      // A root declaration alone cannot override a scheme declared on a control.
      const controlsScheme = explicitTheme ? `input,select,textarea,button{color-scheme:${theme}!important;}\n` : "";
      const css = `:root{color-scheme:${theme}!important;}\n${controlsScheme}${tokensCss}`;
      return captureShell(buildInertArtboardDocument(html, css, theme, { viewportHeight }), theme);
    };
    let shell = shellForTheme();
    async function preparePage() {
      const context = await activeContext.opening;
      if (renderError) throw renderError;
      context.setDefaultTimeout(Math.max(1, Math.min(30_000, renderDeadline - Date.now())));
      await context.route("**/*", (route) => route.abort());
      const page = await context.newPage();
      await page.setContent(shell, { waitUntil: "load" });
      await sampleMemory();
      if (renderError) throw renderError;
      const frame = page.frames().find(frame => frame.url() === "about:srcdoc");
      if (!frame) throw new Error("Artboard iframe did not load");
      // Benchmark-only: freeze motion after parsing so captures are deterministic.
      await frame.evaluate(
        () => {
          const desc = (proto, prop) => {
            for (let cur = proto; cur; cur = Object.getPrototypeOf(cur)) {
              const d = Object.getOwnPropertyDescriptor(cur, prop);
              if (d) return d;
            }
            return undefined;
          };
          const docProto = typeof HTMLDocument !== "undefined" ? HTMLDocument.prototype : Document.prototype;
          const freeze = Document.prototype.createElement.call(document, "style");
          Element.prototype.setAttribute.call(freeze, "data-benchmark", "freeze");
          desc(Node.prototype, "textContent").set.call(
            freeze,
            "*,*::before,*::after{animation:none!important;transition:none!important;caret-color:transparent!important}",
          );
          const head = desc(docProto, "head")?.get?.call(document)
            ?? desc(Document.prototype, "documentElement")?.get?.call(document);
          if (head) Element.prototype.append.call(head, freeze);
        },
      );
      await frame.evaluate(() => {
        for (let cur = Document.prototype; cur; cur = Object.getPrototypeOf(cur)) {
          const d = Object.getOwnPropertyDescriptor(cur, "fonts");
          if (d?.get) return d.get.call(document).ready;
        }
        return Promise.resolve();
      });
      return { page, frame };
    }
    async function reopen(height) {
      if (!(await activeContext.close())) throw new Error("Browser context cleanup timed out");
      if (renderError) throw renderError;
      activeContext = openContext(height);
      return preparePage();
    }
    let { page, frame } = await preparePage();
    if (!selectedTheme) {
      const resolved = measuredTheme(await frame.evaluate(collectThemeEvidence, captureHeightLimit));
      if (resolved !== theme) {
        theme = resolved;
        shell = shellForTheme();
        ({ page, frame } = await reopen(initialHeight));
      }
    }
    const contentHeight = await frame.evaluate(() => {
      const getter = (proto, prop) => {
        for (let cur = proto; cur; cur = Object.getPrototypeOf(cur)) {
          const d = Object.getOwnPropertyDescriptor(cur, prop);
          if (d?.get) return d.get;
        }
        return undefined;
      };
      const docProto = typeof HTMLDocument !== "undefined" ? HTMLDocument.prototype : Document.prototype;
      const root = getter(Document.prototype, "documentElement").call(document);
      const body = getter(docProto, "body").call(document);
      const getScrollHeight = getter(Element.prototype, "scrollHeight");
      return Math.max(root ? getScrollHeight.call(root) : 0, body ? getScrollHeight.call(body) : 0);
    });
    const height = Math.min(captureHeightLimit, Math.max(initialHeight, contentHeight, declaredHeight ?? 0));
    // A new context avoids duplicate paint from Chromium after a viewport resize.
    if (height !== initialHeight) ({ page, frame } = await reopen(height));
    const declared = await frame.evaluate(() => {
      const meta = Document.prototype.querySelector.call(document, 'meta[name="artboard-width"]');
      return meta ? Element.prototype.getAttribute.call(meta, "content") : null;
    });
    const actualMetadataWidth = declared !== null && /^\d+$/.test(declared) ? Number(declared) : null;
    const finalDom = await frame.evaluate(collectDom);
    const pngBytes = screenshot
      ? await page.screenshot({ fullPage: false, animations: "disabled", type: "png" })
      : null;
    const finalHeight = await frame.evaluate(() => {
      const getter = (proto, prop) => {
        for (let cur = proto; cur; cur = Object.getPrototypeOf(cur)) {
          const d = Object.getOwnPropertyDescriptor(cur, prop);
          if (d?.get) return d.get;
        }
        return undefined;
      };
      const docProto = typeof HTMLDocument !== "undefined" ? HTMLDocument.prototype : Document.prototype;
      const root = getter(Document.prototype, "documentElement").call(document);
      const body = getter(docProto, "body").call(document);
      const getScrollHeight = getter(Element.prototype, "scrollHeight");
      const rootHeight = root ? Element.prototype.getBoundingClientRect.call(root).height : 0;
      return Math.ceil(Math.max(root ? getScrollHeight.call(root) : 0, body ? getScrollHeight.call(body) : 0, rootHeight));
    });
    if (finalHeight > height + 2) finalDom.issues.push({
      type: "vertical-clip", selector: "html", pixels: finalHeight - height,
      message: `Document height ${finalHeight}px exceeds captured frame ${height}px`,
    });
    await sampleMemory();
    if (renderError) throw renderError;
    return { dom: { ...finalDom, theme, width, height, metadataWidth: actualMetadataWidth }, pngBytes };
  };
  let result, failure;
  try {
    result = await Promise.race([render(), aborted]);
  } catch (error) {
    failure = error;
    throw error;
  } finally {
    stopped = true;
    clearInterval(watchdog);
    clearTimeout(timer);
    const closed = await activeContext.close();
    if (!closed || renderError) {
      if (browserServers.has(browser)) await closeAfterFailure(browser, failure);
      if (maxMemoryBytes == null) {
        const error = failure ?? new Error("Browser context cleanup timed out");
        error.fatal = true;
        throw error;
      }
    }
  }
  if (screenshot) {
    const bytes = result.pngBytes.length;
    if (bytes > MAX_PNG_BYTES) throw new Error("PNG byte limit exceeded");
    if (bytes > remainingScreenshotBytes) throw new Error("Aggregate audit screenshot byte limit exceeded");
    await writeSafeFile(screenshot, result.pngBytes, outDir);
    result.dom.screenshotBytes = bytes;
  }
  return result.dom;
}

export async function runBrowserSupervisor(workDir) {
  const posix = process.platform !== "win32";
  // Verify ownership before launching Chromium or signaling any group members.
  if (posix) {
    const members = (await posixProcessSnapshot()).filter(row => row.pgid === process.pid);
    if (members.length !== 1 || members[0].pid !== process.pid)
      throw new Error("Browser supervisor requires its own empty process group");
  }
  let browser;
  try {
    browser = await startChromium(workDir);
    if (posix) {
      const session = await browser.newBrowserCDPSession();
      const { processInfo } = await session.send("SystemInfo.getProcessInfo");
      await session.detach();
      const pid = processInfo.find(row => row.type === "browser")?.id;
      if (!(await posixProcessSnapshot()).some(row => row.pid === pid && row.pgid === process.pid))
        throw new Error("Chromium did not inherit its supervisor process group");
    }
    async function respond(request) {
      let response;
      try {
        if (request.method === "version") response = { version: browser.version(), pgid: process.pid };
        else if (request.method === "renderBoard") response = await renderLocal(browser, ...request.args);
        else throw new Error("Unknown browser request");
        await sendMessage(process.stdout, { response }, RESPONSE_LIMIT);
      } catch (error) {
        await sendMessage(process.stdout, { error: error.message.slice(0, 2048), fatal: !!error.fatal }, RESPONSE_LIMIT);
      }
    }
    let active;
    for await (const request of readMessages(process.stdin, REQUEST_LIMIT)) {
      if (request.method === "close") break;
      if (active) throw new Error("Concurrent browser request");
      active = respond(request).finally(() => { active = null; });
      active.catch(() => process.stdin.destroy());
    }
  } finally {
    if (browser) await closeWithTimeout(() => browser.close(), BROWSER_CLOSE_MS);
    if (posix) {
      for (const signal of ["SIGTERM", "SIGKILL"]) {
        const members = (await posixProcessSnapshot()).filter(row => row.pgid === process.pid && row.pid !== process.pid);
        for (const { pid } of members) {
          try { process.kill(pid, signal); }
          catch (error) { if (error.code !== "ESRCH") throw error; }
        }
        if (await waitForEmptyGroup(process.pid, true, signal === "SIGTERM" ? 250 : BROWSER_CLOSE_MS)) {
          await sendMessage(process.stdout, { groupEmpty: true }, RESPONSE_LIMIT);
          break;
        }
        if (signal === "SIGKILL") throw new Error("Chromium helpers survived supervisor teardown");
      }
    }
  }
}

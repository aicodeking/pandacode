//! Driving one capture over the Chrome DevTools Protocol.
use super::*;

#[cfg(not(any(unix, windows)))]
pub(super) struct CaptureChannel;
#[cfg(not(any(unix, windows)))]
impl CaptureChannel {
    pub(super) fn send(&mut self, _: &Value, _: std::time::Instant) -> Result<()> {
        Err("Screenshot pipes are unsupported on this platform.".into())
    }
    pub(super) fn receive(&mut self, _: std::time::Instant) -> Result<Value> {
        Err("Screenshot pipes are unsupported on this platform.".into())
    }
}
/// The CDP transport a capture drives: Chrome's private pipes, or a scripted peer in tests.
pub(super) trait CdpChannel {
    fn send(&mut self, value: &Value, deadline: std::time::Instant) -> Result<()>;
    fn receive(&mut self, deadline: std::time::Instant) -> Result<Value>;
}
impl CdpChannel for CaptureChannel {
    fn send(&mut self, value: &Value, deadline: std::time::Instant) -> Result<()> {
        CaptureChannel::send(self, value, deadline)
    }
    fn receive(&mut self, deadline: std::time::Instant) -> Result<Value> {
        CaptureChannel::receive(self, deadline)
    }
}
/// The trusted capture shell is written into a blank top-level document.
pub(super) const CAPTURE_URL: &str = "about:blank";
const ARTBOARD_URL: &str = "about:srcdoc";
const CAPTURE_HEIGHT: u32 = 1800;

fn capture_shell(html: &str, theme: &str, viewport_height: u32) -> String {
    let srcdoc = super::super::escape_html(html);
    format!(
        r#"<!doctype html><style>
            html,body{{margin:0;overflow:hidden}}
            iframe{{display:block;width:100vw;height:{viewport_height}px;border:0;background:Canvas;color-scheme:{theme}}}
        </style><iframe id="artboard" sandbox="allow-same-origin" referrerpolicy="no-referrer"
            scrolling="no" srcdoc="{srcdoc}"></iframe>"#
    )
}

#[cfg(test)]
#[test]
fn chrome_capture_shell_contains_the_artboard_as_one_sandboxed_srcdoc() {
    let shell = capture_shell(r#"<main title='"quoted"'><input></main>"#, "dark", 760);
    assert!(shell.contains(r#"sandbox="allow-same-origin" referrerpolicy="no-referrer""#));
    assert!(shell
        .contains(r#"srcdoc="&lt;main title='&quot;quoted&quot;'&gt;&lt;input&gt;&lt;/main&gt;""#));
    assert!(!shell.contains("<input>"));
    assert!(shell.contains("border:0") && shell.contains("color-scheme:dark"));
}

pub(super) struct CaptureProtocol<C: CdpChannel = CaptureChannel> {
    pub(super) channel: C,
    /// Chrome's process group, whose memory every read checks (`None` only in tests).
    #[cfg(unix)]
    pub(super) pgid: Option<i32>,
    /// When [`Self::receive`] last sampled memory (see [`RSS_CHECK_INTERVAL`]).
    #[cfg(unix)]
    pub(super) last_rss_check: Option<std::time::Instant>,
    pub(super) deadline: std::time::Instant,
    pub(super) id: u64,
    pub(super) loaded: std::collections::BTreeSet<String>,
    /// The frame whose `load` lifecycle events [`Self::frame_loads`] counts.
    pub(super) watch_frame: Option<String>,
    pub(super) frame_loads: u64,
    color_scheme: &'static str,
    automatic_theme: bool,
    artboard_palette: Option<ThemePalette>,
    viewport: (u32, bool),
    /// Whether [`Self::capture`] also reads the preview hit map (phone previews only).
    pub(super) collect_hit_map: bool,
    /// The hit map read by the last capture, when [`Self::collect_hit_map`] asked for it.
    pub(super) hit_map: Option<Vec<super::hit_map::HitElement>>,
}
impl<C: CdpChannel> CaptureProtocol<C> {
    pub(super) fn new(channel: C, deadline: std::time::Instant) -> Self {
        Self {
            channel,
            #[cfg(unix)]
            pgid: None,
            #[cfg(unix)]
            last_rss_check: None,
            deadline,
            id: 0,
            loaded: Default::default(),
            watch_frame: None,
            frame_loads: 0,
            color_scheme: "light",
            automatic_theme: false,
            artboard_palette: None,
            viewport: (CAPTURE_HEIGHT, false),
            collect_hit_map: false,
            hit_map: None,
        }
    }
    pub(super) fn receive(&mut self) -> Result<Value> {
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            enforce_process_group_rss_throttled(
                pgid,
                MAX_CHROME_RSS_BYTES,
                &mut self.last_rss_check,
            )?;
        }
        let value = self.channel.receive(self.deadline)?;
        if value["method"] == "Page.lifecycleEvent" && value["params"]["name"] == "load" {
            if let Some(loader) = value["params"]["loaderId"].as_str() {
                if self.loaded.len() < 32 {
                    self.loaded.insert(loader.into());
                }
            }
            if self.watch_frame.is_some()
                && value["params"]["frameId"].as_str() == self.watch_frame.as_deref()
            {
                self.frame_loads += 1;
            }
        }
        Ok(value)
    }
    pub(super) fn command(
        &mut self,
        method: &str,
        params: Value,
        session: Option<&str>,
    ) -> Result<Value> {
        self.id += 1;
        let id = self.id;
        let mut request = json!({"id":id,"method":method,"params":params});
        if let Some(session) = session {
            request["sessionId"] = json!(session);
        }
        self.channel.send(&request, self.deadline)?;
        loop {
            let reply = self
                .receive()
                .map_err(|error| format!("{method}: {error}"))?;
            if reply["id"].as_u64() == Some(id) {
                if reply.get("error").is_some() {
                    return Err(format!("Renderer {method} failed: {}", reply["error"]));
                }
                return Ok(reply["result"].clone());
            }
        }
    }
    /// Only the blank outer document and its one trusted srcdoc frame may render.
    fn require_capture_frames(&mut self, frame: &str, session: &str, loaded: bool) -> Result<()> {
        let tree = self.command("Page.getFrameTree", json!({}), Some(session))?;
        let root = &tree["frameTree"];
        let no_children = |node: &Value| {
            node.get("childFrames")
                .is_none_or(|children| children.as_array().is_some_and(Vec::is_empty))
        };
        let valid_children = if loaded && self.artboard_palette.is_some() {
            root["childFrames"].as_array().is_some_and(|frames| {
                matches!(frames.as_slice(), [child]
                    if child["frame"]["url"] == ARTBOARD_URL && no_children(child))
            })
        } else {
            no_children(root)
        };
        if root["frame"]["id"].as_str() != Some(frame)
            || root["frame"]["url"] != CAPTURE_URL
            || !valid_children
        {
            return Err("Renderer left the isolated artboard page.".into());
        }
        Ok(())
    }
    /// Cuts the target off the network at the protocol level as well as through the launch
    /// flags: every request URL is blocked and the connection is emulated offline, so even a
    /// URL the sanitizer missed resolves to nothing.
    pub(super) fn block_network(&mut self, session: &str) -> Result<()> {
        self.command("Network.enable", json!({}), Some(session))?;
        self.command(
            "Network.setBlockedURLs",
            json!({"urls":["*"]}),
            Some(session),
        )?;
        self.command(
            "Network.emulateNetworkConditions",
            json!({"offline":true,"latency":0,"downloadThroughput":0,"uploadThroughput":0}),
            Some(session),
        )?;
        Ok(())
    }
    fn emulate_color_scheme(&mut self, session: &str) -> Result<()> {
        self.command(
            "Emulation.setEmulatedMedia",
            json!({"features": [{"name": "prefers-color-scheme", "value": self.color_scheme}]}),
            Some(session),
        )?;
        Ok(())
    }

    fn evaluate(&mut self, session: &str, expression: &str) -> Result<Value> {
        let reply = self.command(
            "Runtime.evaluate",
            json!({"expression": expression, "returnByValue": true, "allowUnsafeEvalBlockedByCSP": false}),
            Some(session),
        )?;
        if reply.get("exceptionDetails").is_some() {
            return Err("Chrome could not resolve the rendered artboard theme.".into());
        }
        Ok(reply["result"]["value"].clone())
    }

    fn resolve_rendered_theme(&mut self, session: &str, palette: ThemePalette) -> Result<()> {
        // Match Studio's bounded wrapper walk and combined vertical surface coverage.
        // Read document and element members through prototype getters/methods so DOM clobbering
        // inside untrusted artboard markup cannot spoof or crash evaluation.
        let background = self.evaluate(
            session,
            r#"(() => {
            const get = (proto, prop) => Object.getOwnPropertyDescriptor(proto, prop).get;
            const frame = Document.prototype.getElementById.call(document, 'artboard');
            const doc = get(HTMLIFrameElement.prototype, 'contentDocument').call(frame);
            const view = get(Document.prototype, 'defaultView').call(doc);
            const root = get(Document.prototype, 'documentElement').call(doc);
            const body = get(Document.prototype, 'body').call(doc);
            const getChildren = get(Element.prototype, 'children');
            const getClientWidth = get(Element.prototype, 'clientWidth');
            const getScrollHeight = get(Element.prototype, 'scrollHeight');
            const matches = Element.prototype.matches;
            const rectOf = Element.prototype.getBoundingClientRect;
            const ctx = new OffscreenCanvas(1, 1).getContext('2d');
            const paint = style => {
                ctx.fillStyle = 'transparent';
                ctx.fillStyle = style.backgroundColor;
                ctx.fillRect(0, 0, 1, 1);
                return ctx.getImageData(0, 0, 1, 1).data;
            };
            paint(view.getComputedStyle(root));
            const pageBackdrop = paint(view.getComputedStyle(body));
            const pagePainted = pageBackdrop[3] > 0;
            const asRgb = ([r, g, b, alpha]) => [r, g, b].map(c => 1 + (c / 255 - 1) * alpha / 255);
            const luminance = rgb => {
                const [r, g, b] = rgb.map(c => c <= .04045 ? c / 12.92 : ((c + .055) / 1.055) ** 2.4);
                return r * .2126 + g * .7152 + b * .0722;
            };
            const width = getClientWidth.call(root), height = view.innerHeight;
            const bodyRect = rectOf.call(body);
            const bodyTop = Math.max(0, bodyRect.top);
            const bodyBottom = Math.min(height, Math.max(bodyRect.bottom, bodyRect.top + getScrollHeight.call(body)));
            const dark = [], light = [];
            let remaining = 96;
            const visit = (parent, depth) => {
                const kids = getChildren.call(parent);
                for (let i = 0; i < Math.min(kids.length, 16) && remaining > 0; i++) {
                    const wrapper = kids[i];
                    if (!matches.call(wrapper, 'main, section, article, div, [role="main"], #app, #root')) continue;
                    remaining--;
                    const style = view.getComputedStyle(wrapper);
                    if (style.visibility !== 'visible' || Number(style.opacity) === 0) continue;
                    if (style.display === 'contents') {
                        if (depth < 6) visit(wrapper, depth + 1);
                        continue;
                    }
                    const rect = rectOf.call(wrapper);
                    const visibleWidth = Math.min(rect.right, width) - Math.max(0, rect.left);
                    const top = pagePainted ? Math.max(bodyTop, rect.top) : rect.top;
                    const bottom = pagePainted ? Math.min(bodyBottom, rect.bottom) : rect.bottom;
                    if (visibleWidth < width * .8 || bottom <= top) continue;
                    ctx.clearRect(0, 0, 1, 1);
                    if (!paint(style)[3]) {
                        if (depth < 6) visit(wrapper, depth + 1);
                        continue;
                    }
                    ctx.putImageData(new ImageData(pageBackdrop, 1, 1), 0, 0);
                    const rgb = asRgb(paint(style));
                    const surfaces = luminance(rgb) < .5 ? dark : light;
                    surfaces.push({ top, bottom, rgb, area: visibleWidth * (bottom - top) });
                }
            };
            const coverage = surfaces => {
                let end = -Infinity, total = 0, largest = null;
                for (const surface of surfaces.sort((a, b) => a.top - b.top)) {
                    const { top, bottom, area } = surface;
                    total += Math.max(0, bottom - Math.max(top, end));
                    end = Math.max(end, bottom);
                    if (!largest || area > largest.area) largest = surface;
                }
                return [total, largest];
            };
            visit(body, 0);
            const [darkSpan, darkSurface] = coverage(dark);
            const [lightSpan, lightSurface] = coverage(light);
            if (pagePainted) {
                const half = (bodyBottom - bodyTop) * .5;
                if (darkSpan > half && darkSpan >= lightSpan) return darkSurface.rgb;
                if (lightSpan > half) return lightSurface.rgb;
                return asRgb(pageBackdrop);
            }
            if (!darkSpan && !lightSpan) return null;
            if (darkSpan > lightSpan || (darkSpan === lightSpan && darkSurface.area >= lightSurface.area)) {
                return darkSurface.rgb;
            }
            return lightSurface.rgb;
        })()"#,
        )?;
        if background.is_null() {
            return Ok(());
        }
        let rgb: [f64; 3] = serde_json::from_value(background)
            .map_err(|_| "Chrome returned an invalid artboard background.")?;
        let scheme = palette.for_background(rgb);
        if scheme != self.color_scheme {
            self.color_scheme = scheme;
            self.emulate_color_scheme(session)?;
            let scheme_css = json!(color_scheme_css(scheme, false));
            self.evaluate(
                session,
                &format!(
                    r#"(() => {{
                const get = (proto, prop) => Object.getOwnPropertyDescriptor(proto, prop).get;
                const setText = Object.getOwnPropertyDescriptor(Node.prototype, 'textContent').set;
                const frame = Document.prototype.getElementById.call(document, 'artboard');
                const doc = get(HTMLIFrameElement.prototype, 'contentDocument').call(frame);
                const root = get(Document.prototype, 'documentElement').call(doc);
                const body = get(Document.prototype, 'body').call(doc);
                const head = get(Document.prototype, 'head').call(doc);
                get(HTMLElement.prototype, 'style').call(frame).colorScheme = '{scheme}';
                Element.prototype.setAttribute.call(root, 'data-theme', '{scheme}');
                if (body && Element.prototype.hasAttribute.call(body, 'data-theme')) {{
                    Element.prototype.setAttribute.call(body, 'data-theme', '{scheme}');
                }}
                const schemeStyle = head
                    ? Element.prototype.querySelector.call(head, 'style[data-pandacode-color-scheme]')
                    : Document.prototype.querySelector.call(doc, 'style[data-pandacode-color-scheme]');
                if (schemeStyle) setText.call(schemeStyle, {scheme_css});
                return Element.prototype.getBoundingClientRect.call(root).width;
            }})()"#
                ),
            )?;
        }
        Ok(())
    }

    /// The rendered artboard's hit map ([`super::hit_map`]) for an image `width` × `height`.
    /// A walk Chrome cannot run yields an empty map: the preview itself still succeeds.
    fn read_hit_map(
        &mut self,
        session: &str,
        width: u32,
        height: u32,
    ) -> Vec<super::hit_map::HitElement> {
        let reply = self.command(
            "Runtime.evaluate",
            json!({
                "expression": super::hit_map::hit_map_expression(),
                "returnByValue": true,
                "allowUnsafeEvalBlockedByCSP": false,
            }),
            Some(session),
        );
        match reply {
            Ok(reply) if reply.get("exceptionDetails").is_none() => {
                super::hit_map::parse_hit_map(&reply["result"]["value"], width, height)
            }
            _ => Vec::new(),
        }
    }

    fn artboard_height(&mut self, session: &str) -> Result<u32> {
        let height = self.evaluate(
            session,
            &format!(r#"(() => {{
            const get = (proto, prop) => Object.getOwnPropertyDescriptor(proto, prop).get;
            const frame = Document.prototype.getElementById.call(document, 'artboard');
            const doc = get(HTMLIFrameElement.prototype, 'contentDocument').call(frame);
            const root = get(Document.prototype, 'documentElement').call(doc);
            const body = get(Document.prototype, 'body').call(doc);
            const style = get(HTMLElement.prototype, 'style').call(frame);
            const scroll = get(Element.prototype, 'scrollHeight');
            const extent = viewport => Math.max(viewport, scroll.call(root), scroll.call(body));
            const refHeight = {};
            const declared = {};
            const tall = extent(refHeight);
            let height = tall;
            if (!declared) {{
                const bottomOf = node => Element.prototype.getBoundingClientRect.call(node).bottom;
                let bottom = Math.max(bottomOf(body), bottomOf(root));
                const children = get(Element.prototype, 'children').call(body);
                const item = HTMLCollection.prototype.item;
                const count = get(HTMLCollection.prototype, 'length').call(children);
                for (let i = 0; i < Math.min(count, 16) && bottom < refHeight * .85; i++) {{
                    bottom = Math.max(bottom, bottomOf(item.call(children, i)));
                }}
                style.height = '1px';
                const short = extent(1);
                const tallContent = tall > refHeight ? tall : bottom;
                const viewportSized = tallContent >= refHeight * .85 && short < Math.min(tallContent, refHeight) * .85;
                height = viewportSized ? tall : short === 1 ? 40 : short;
            }}
            height = Math.min({CAPTURE_HEIGHT}, height);
            style.height = height + 'px';
            return height;
        }})()"#, self.viewport.0, self.viewport.1),
        )?;
        height
            .as_u64()
            .and_then(|height| u32::try_from(height).ok())
            .filter(|height| (1..=CAPTURE_HEIGHT).contains(height))
            .ok_or_else(|| "Chrome returned an invalid artboard height.".into())
    }

    pub(super) fn capture(&mut self, html: &str, width: u32) -> Result<Vec<u8>> {
        let target = self.command("Target.createTarget", json!({"url":CAPTURE_URL}), None)?;
        let target = target["targetId"]
            .as_str()
            .ok_or("Renderer did not create a target.")?;
        let attached = self.command(
            "Target.attachToTarget",
            json!({"targetId":target,"flatten":true}),
            None,
        )?;
        let session = attached["sessionId"]
            .as_str()
            .ok_or("Renderer did not attach a target.")?
            .to_owned();
        let session = session.as_str();
        self.command(
            "Emulation.setScriptExecutionDisabled",
            json!({"value":true}),
            Some(session),
        )?;
        self.command(
            "Emulation.setDeviceMetricsOverride",
            json!({"width":width,"height":CAPTURE_HEIGHT,"deviceScaleFactor":1,"mobile":false}),
            Some(session),
        )?;
        self.emulate_color_scheme(session)?;
        self.block_network(session)?;
        self.command("Page.enable", json!({}), Some(session))?;
        self.command(
            "Page.setLifecycleEventsEnabled",
            json!({"enabled":true}),
            Some(session),
        )?;
        // Settle on a committed blank document first, so no pending initial navigation can
        // replace the content written below.
        let navigation =
            self.command("Page.navigate", json!({"url":CAPTURE_URL}), Some(session))?;
        if navigation.get("errorText").is_some() {
            return Err("Renderer could not open a blank page.".into());
        }
        let frame = navigation["frameId"]
            .as_str()
            .ok_or("Renderer did not report its frame.")?
            .to_owned();
        let loader = navigation["loaderId"]
            .as_str()
            .ok_or("Renderer did not navigate.")?
            .to_owned();
        while !self.loaded.contains(&loader) {
            self.receive()
                .map_err(|error| format!("Waiting for the blank page: {error}"))?;
        }
        self.require_capture_frames(&frame, session, false)?;
        // `setDocumentContent` reopens the same document (same loader), whose closing fires
        // a fresh `load` lifecycle event for the frame once inline images have decoded.
        self.watch_frame = Some(frame.clone());
        self.frame_loads = 0;
        let shell = self
            .artboard_palette
            .map(|_| capture_shell(html, self.color_scheme, self.viewport.0));
        self.command(
            "Page.setDocumentContent",
            json!({"frameId":frame,"html":shell.as_deref().unwrap_or(html)}),
            Some(session),
        )?;
        while self.frame_loads == 0 {
            self.receive()
                .map_err(|error| format!("Waiting for artboard load: {error}"))?;
        }
        self.require_capture_frames(&frame, session, true)?;
        let height = if let Some(palette) = self.artboard_palette {
            if self.automatic_theme {
                self.resolve_rendered_theme(session, palette)?;
            }
            self.artboard_height(session)?
        } else {
            CAPTURE_HEIGHT
        };
        if self.collect_hit_map && self.artboard_palette.is_some() {
            self.hit_map = Some(self.read_hit_map(session, width, height));
        }
        // Sample memory unthrottled right before the largest allocation of the capture.
        #[cfg(unix)]
        if let Some(pgid) = self.pgid {
            enforce_process_group_rss(pgid, MAX_CHROME_RSS_BYTES)?;
            self.last_rss_check = Some(std::time::Instant::now());
        }
        let reply = self.command("Page.captureScreenshot",json!({"format":"png","fromSurface":true,"captureBeyondViewport":false,"clip":{"x":0,"y":0,"width":width,"height":height,"scale":1}}),Some(session))?;
        self.require_capture_frames(&frame, session, true)?;
        let data = reply["data"]
            .as_str()
            .filter(|data| data.len() <= 8 * 1024 * 1024 * 4 / 3 + 4)
            .ok_or("Screenshot exceeds the 8 MiB image limit.")?;
        let bytes = STANDARD
            .decode(data)
            .map_err(|_| "Renderer returned invalid image data.")?;
        if bytes.len() > 8 * 1024 * 1024 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("Renderer did not produce a bounded PNG.".into());
        }
        Ok(bytes)
    }
}

/// What one Chrome capture produced: the PNG and, when asked for, the hit map.
pub(super) struct Captured {
    pub(super) png: Vec<u8>,
    pub(super) hit_map: Option<Vec<super::hit_map::HitElement>>,
}

pub(super) fn capture_chrome(
    command: Command,
    html: &str,
    width: u32,
    viewport: (u32, bool),
    theme: CaptureTheme,
    palette: ThemePalette,
    hit_map: bool,
) -> Result<Captured> {
    let deadline = std::time::Instant::now() + Duration::from_secs(18);
    #[cfg(unix)]
    let mut command = command;
    #[cfg(unix)]
    let mut channel = CaptureChannel::configure(&mut command)?;
    #[cfg(unix)]
    let process = ChromeProcess::spawn(command)?;
    #[cfg(unix)]
    {
        channel.pgid = Some(process.0.id() as i32);
    }
    #[cfg(windows)]
    let (channel, process) = CaptureChannel::spawn(command)?;
    #[cfg(not(any(unix, windows)))]
    return Err("Screenshot pipes are unsupported on this platform.".into());
    #[cfg(any(unix, windows))]
    let captured = (|| {
        let mut protocol = CaptureProtocol::new(channel, deadline);
        protocol.color_scheme = theme.scheme();
        protocol.automatic_theme = matches!(theme, CaptureTheme::Automatic(_));
        protocol.artboard_palette = Some(palette);
        protocol.viewport = viewport;
        protocol.collect_hit_map = hit_map;
        #[cfg(unix)]
        let pgid = process.0.id() as i32;
        #[cfg(unix)]
        {
            protocol.pgid = Some(pgid);
        }
        let png = protocol.capture(html, width)?;
        let captured = Captured {
            png,
            hit_map: protocol.hit_map.take(),
        };
        #[cfg(unix)]
        {
            enforce_process_group_rss(pgid, MAX_CHROME_RSS_BYTES)?;
            // Shutdown can retire the process group as soon as Chrome reads the command.
            protocol.channel.pgid = None;
        }
        protocol.id += 1;
        let _ = protocol.channel.send(
            &json!({"id":protocol.id,"method":"Browser.close"}),
            protocol.deadline,
        );
        Ok(captured)
    })();
    #[cfg(any(unix, windows))]
    {
        process.finish(captured)
    }
}

#[cfg(test)]
#[test]
fn cdp_emulates_both_color_schemes() {
    #[derive(Default)]
    struct MediaCommand(Option<Value>);

    impl CdpChannel for MediaCommand {
        fn send(&mut self, value: &Value, _: std::time::Instant) -> Result<()> {
            self.0 = Some(value.clone());
            Ok(())
        }

        fn receive(&mut self, _: std::time::Instant) -> Result<Value> {
            Ok(json!({"id": self.0.as_ref().unwrap()["id"], "result": {}}))
        }
    }

    for theme in ["light", "dark"] {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let mut protocol = CaptureProtocol::new(MediaCommand::default(), deadline);
        protocol.color_scheme = theme;
        protocol.emulate_color_scheme("S").unwrap();
        let sent = protocol.channel.0.unwrap();
        assert_eq!(sent["sessionId"], "S");
        assert_eq!(sent["method"], "Emulation.setEmulatedMedia");
        assert_eq!(
            sent["params"]["features"],
            json!([{"name": "prefers-color-scheme", "value": theme}])
        );
    }
}

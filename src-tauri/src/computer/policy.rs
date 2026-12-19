//! Which apps agents may drive. Pure: matched by bundle id, so a renamed app keeps its rule.
mod walk;
#[cfg_attr(not(target_os = "macos"), allow(unused_imports))]
pub use walk::{wall_walk, WallNode};

/// PandaCode's own bundle id (tauri.conf.json `identifier`).
pub const OWN_BUNDLE: &str = "ai.pandacode.desktop";

/// Never driven: password managers, the login and authorization UI, System Settings (where
/// permissions live; blocked by bundle, so every language and pane is covered), and the
/// system-wide assistive control apps, which press and type into any app (protected ones and
/// PandaCode's prompts included). Entries ending in '.' or '*' are prefixes; all matching
/// ignores case.
const PROTECTED: [&str; 39] = [
    "com.1password.",
    "com.agilebits.",
    // Bitwarden: the Mac App Store build, its Safari extension and the direct download.
    "com.bitwarden.",
    "com.8bit.bitwarden*",
    "com.keepassium.",
    "com.enpass.",
    "com.lastpass.",
    "com.dashlane.",
    "org.keepassxc.keepassxc",
    "me.proton.pass*",
    "in.sinew.",
    "com.nordsec.nordpass*",
    "com.keepersecurity.",
    "com.callpod.keeper*",
    "com.siber.roboform*",
    "com.markmcguill.strongbox*",
    "com.hicknhacksoftware.macpass",
    "com.apple.keychainaccess",
    "com.apple.Passwords*",
    "com.apple.SecurityAgent",
    "com.apple.loginwindow",
    "com.apple.LocalAuthentication.UIAgent",
    "com.apple.systempreferences",
    "com.apple.Settings",
    // Settings panes run as extensions (com.apple.settings.PrivacySecurity.extension…).
    "com.apple.settings.",
    "com.apple.systempreferences.",
    // The system's password autofill panel and the "allow Accessibility" prompt.
    "com.apple.AutoFillPanelService",
    "com.apple.accessibility.universalAccessAuthWarn",
    // Assistive control (bundle ids read from macOS 27 and Xcode): Accessibility Inspector,
    // the Accessibility Keyboard and Switch Control (Assistive Control and its Panel Editor),
    // Dwell Control, Voice Control (Speech Recognition Core), VoiceOver and its utility, the
    // Accessibility Shortcuts panel and server, and Universal Control.
    "com.apple.AccessibilityInspector",
    "com.apple.inputmethod.AssistiveControl",
    "com.apple.AssistiveControl.",
    "com.apple.DwellControl",
    "com.apple.SpeechRecognitionCore.",
    "com.apple.VoiceOver*",
    "com.apple.UniversalAccessControl",
    "com.apple.AccessibilityUIServer",
    "com.apple.universalcontrol",
    // BetterTouchTool sends clicks to any app and runs scripts.
    "com.hegenberg.BetterTouchTool",
    // Authenticator (one-time code) apps: Authy Desktop.
    "com.authy.",
];
/// Protected apps matched by name (exact, ignoring case) where the bundle id is not known for
/// sure: authenticator apps. Checked wherever the app's name is at hand (`protected_app`).
const PROTECTED_NAMES: [&str; 6] = ["Authy", "Authy Desktop", "2FAS", "2FAS Auth", "Step Two", "OTP Auth"];
/// Shells, script runners, and editors and launchers that run commands (a built-in terminal,
/// tasks, scripts or workflows): driving one is running arbitrary commands. The list cannot
/// be complete (many apps can run a command somewhere); the per-app approval covers the rest.
const TERMINALS: [&str; 47] = [
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "io.alacritty",
    "org.alacritty",
    "com.github.wez.wezterm",
    "com.apple.ScriptEditor2",
    "com.apple.Automator",
    "com.apple.shortcuts",
    "co.zeit.hyper",
    "com.raphaelamorim.rio",
    "org.tabby",
    // Code editors with an integrated terminal and task runner.
    "com.microsoft.VSCode*",
    "com.vscodium*",
    "com.todesktop.230313mzl4w4u92",
    "com.exafunction.windsurf*",
    "dev.zed.Zed*",
    "com.jetbrains.",
    "com.google.android.studio*",
    "com.sublimetext.",
    // Nova, TextMate, Kiro, Trae (and Trae CN), Positron.
    "com.panic.Nova",
    "com.macromates.TextMate*",
    "dev.kiro.",
    "com.trae.app*",
    "cn.trae.app*",
    "com.rstudio.positron",
    // Container and Linux VM managers with a shell into their machines: OrbStack, Docker Desktop.
    "dev.kdrag0n.MacVirt",
    "com.docker.docker",
    // Editors that run shell commands (:! in Vim, M-x shell, BBEdit's shell worksheets).
    "org.vim.MacVim",
    "org.gnu.Emacs",
    "com.barebones.bbedit",
    // XQuartz (its xterm), Wave and Termius (the direct and App Store builds).
    "org.xquartz.X11",
    "org.macosforge.xquartz.X11",
    "dev.commandline.waveterm",
    "com.termius-dmg.mac",
    "com.termius.mac",
    // Launchers and automation that run shell scripts and workflows.
    "com.raycast.macos",
    "com.runningwithcrayons.Alfred*",
    "com.stairways.keyboardmaestro.",
    "org.hammerspoon.Hammerspoon",
    "com.latenightsw.ScriptDebugger*",
    // Agent desktop apps that run shell commands: Claude, OpenAI's Codex and ChatGPT (whose
    // current build ships as com.openai.codex), Conductor.
    "com.anthropic.claudefordesktop*",
    "com.openai.codex*",
    "com.openai.chat*",
    "com.conductor.app",
];
/// Remote-desktop and VM clients: driving one reaches another machine's (or a guest's)
/// terminals and password managers, so they share the "Allow terminal apps" gate.
const REMOTES: [&str; 15] = [
    "com.apple.ScreenSharing",
    "com.p5sys.jump.mac.viewer*",
    "com.teamviewer.",
    "com.philandro.anydesk*",
    // Microsoft Remote Desktop, renamed Windows App with the same bundle id.
    "com.microsoft.rdc.macos*",
    "tv.parsec.www",
    "com.utmapp.UTM",
    // Parallels Desktop and its Coherence app shims (com.parallels.winapp.*).
    "com.parallels.",
    "com.vmware.fusion*",
    // VirtualBox's manager and its VM windows (org.virtualbox.app.VirtualBoxVM).
    "org.virtualbox.app.",
    "com.realvnc.vncviewer",
    "com.carriez.rustdesk",
    // Citrix Workspace (its session viewer and the app) and VMware Horizon.
    "com.citrix.receiver.icaviewer.mac",
    "com.citrix.receiver.nomas",
    "com.vmware.horizon",
];

fn listed(list: &[&str], bundle: &str) -> bool {
    let bundle = bundle.to_ascii_lowercase();
    list.iter().any(|entry| {
        let entry = entry.to_ascii_lowercase();
        match entry.strip_suffix('*') {
            Some(prefix) => bundle.starts_with(prefix),
            None if entry.ends_with('.') => bundle.starts_with(&entry),
            None => bundle == entry,
        }
    })
}

/// Password managers, security UI and System Settings: never driven, and an action stops
/// while one of them is in front.
pub fn protected(bundle: &str) -> bool {
    listed(&PROTECTED, bundle)
}

/// `protected`, also matching the app's name (empty: unknown) against `PROTECTED_NAMES`.
pub fn protected_app(name: &str, bundle: &str) -> bool {
    protected(bundle) || PROTECTED_NAMES.iter().any(|known| known.eq_ignore_ascii_case(name.trim()))
}

/// Why an app cannot be driven at all, or None. `own` is true for PandaCode's process. The
/// reason names the app by its bundle id; `denied_app` names it properly when the name is known.
pub fn denied(bundle: &str, own: bool, allow_terminals: bool) -> Option<String> {
    denied_app("", bundle, own, allow_terminals)
}

/// `denied` for the app called `name` (empty: unknown): reasons say "Name (bundle.id)".
pub fn denied_app(name: &str, bundle: &str, own: bool, allow_terminals: bool) -> Option<String> {
    let app = if name.trim().is_empty() { bundle.to_string() } else { format!("{} ({bundle})", name.trim()) };
    if own || bundle.eq_ignore_ascii_case(OWN_BUNDLE) || protected_app(name, bundle) {
        return Some(format!("{app} is protected (PandaCode, password managers, System Settings, system security UI and assistive control apps are never driven)."));
    }
    if bundle.is_empty() {
        return Some("Apps without a bundle id cannot be driven.".into());
    }
    if !allow_terminals && listed(&REMOTES, bundle) {
        return Some(format!("{app} controls another machine or a VM; turn on \"Allow terminal apps\" in Settings → Tools → Computer use to drive it."));
    }
    if !allow_terminals && listed(&TERMINALS, bundle) {
        return Some(format!("{app} runs commands; turn on \"Allow terminal apps\" in Settings → Tools → Computer use to drive it."));
    }
    None
}

/// URL schemes of browser extension pages: a password manager's popup or autofill panel is
/// one of these, inside the browser's own process, so the app checks never see it.
const EXTENSION_SCHEMES: [&str; 4] = ["chrome-extension:", "safari-web-extension:", "moz-extension:", "edge-extension:"];
/// Schemes of Chromium browsers' own pages (Arc's included), and DevTools and page source.
const BROWSER_SCHEMES: [&str; 9] = ["chrome://", "brave://", "edge://", "vivaldi://", "opera://", "arc://", "devtools://", "view-source:", "chrome-untrusted://"];
/// PandaCode's own webview (Tauri's origins): another copy of the app must not be driven
/// through a window that is not recognised as PandaCode by its bundle.
const OWN_ORIGINS: [&str; 3] = ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];

/// Whether a web area's AXURL is a page computer use never reads or drives: a browser
/// extension page; a browser's own page (settings, passwords, history, flags: `chrome://` and
/// the like, `about:` except about:blank, DevTools, page source); PandaCode's own webview; or
/// a page PandaCode serves itself (the bots' web chat, whose buttons approve tools for an
/// unattended bot: `own_served`; the web-access UI, which can pair Connect and answer
/// approvals: `web_access_served`). Ordinary http(s) and file pages are allowed.
pub fn extension_url(url: &str) -> bool {
    builtin_walled(url) || own_served(url, &crate::bots::channels::web::served_ports(), &public_hosts()) || {
        let (ports, exposed, names) = web_access();
        web_access_served(url, &ports, exposed, &names)
    }
}

/// The web-access server's walls, read live (`WebServer::walls`); before the app is set up
/// (tests) only the default port.
fn web_access() -> (Vec<u16>, bool, Vec<String>) {
    use tauri::Manager;
    let server = crate::cloud_agents::app().and_then(|app| app.try_state::<crate::web_server::WebServer>());
    walls_of(server.map(|server| server.walls()).as_ref())
}

/// The walls `web_access_served` takes: the default, configured and bound ports (0, a stopped
/// server's bound port, is skipped), whether either bind address is beyond loopback
/// (0.0.0.0 included; an IPv4-mapped loopback is not), and the trusted `Host` names. A server
/// turned off and stopped walls only the default port, as with no server, so a dev server
/// later run on its configured port (3000, 5173) stays allowed.
fn walls_of(server: Option<&crate::web_server::WebAccessWalls>) -> (Vec<u16>, bool, Vec<String>) {
    let default = crate::web_server::DEFAULT_PORT;
    let Some(server) = server.filter(|server| server.enabled || server.bound_port != 0) else {
        return (vec![default], false, Vec::new());
    };
    let ports = [default, server.configured_port, server.bound_port].into_iter().filter(|port| *port != 0).collect();
    let exposed = [server.configured_host, server.bound_host].iter().any(|ip| !ip.to_canonical().is_loopback());
    (ports, exposed, server.allowed_hosts.clone())
}

/// Whether `url` is a page of PandaCode's web-access server: loopback on one of `ports`; any host
/// on them while it binds a non-loopback address (`exposed`: this Mac's LAN or Tailscale address
/// reaches it); and a trusted `Host` name in `names` on any port (a proxy such as Tailscale Serve
/// fronts it on 443). A loopback name (`localhost`, `*.localhost`, 127.0.0.0/8, ::1) is walled
/// only on `ports`, so trusting `localhost` leaves other local dev servers (localhost:1420) allowed.
// ponytail: `exposed` walls every host on those ports, not only this Mac's addresses; listing
// the Mac's interfaces would narrow it.
pub fn web_access_served(url: &str, ports: &[u16], exposed: bool, names: &[String]) -> bool {
    let Some((host, port)) = host_port(url) else { return false };
    (ports.contains(&port) && (exposed || loopback(&host)))
        || names.iter().any(|name| name.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.') == host && !loopback(&host))
}

/// The hosts (lowercase, with their port) a tunnel serves PandaCode's bot server on: the
/// `publicUrl` of every web chat and WhatsApp channel. Refreshed at each computer call
/// (`set_public_hosts`), so a wall check never waits on the database.
static PUBLIC_HOSTS: std::sync::RwLock<Vec<(String, u16)>> = std::sync::RwLock::new(Vec::new());

fn public_hosts() -> Vec<(String, u16)> {
    PUBLIC_HOSTS.read().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Sets the tunnel hosts `extension_url` walls, from the channels' `publicUrl`s.
pub fn set_public_hosts(urls: &[String]) {
    let hosts = urls.iter().filter_map(|url| host_port(url)).filter(|(host, _)| !host.is_empty()).collect();
    *PUBLIC_HOSTS.write().unwrap_or_else(|p| p.into_inner()) = hosts;
}

/// The lowercase host (brackets kept off IPv6, a trailing dot dropped) and port of an http(s)
/// URL; None for any other scheme or a URL that does not parse.
fn host_port(url: &str) -> Option<(String, u16)> {
    let url = tauri::Url::parse(url.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
    Some((host, url.port_or_known_default()?))
}

/// Whether `host` reaches this Mac's loopback: localhost and its subdomains (browsers resolve
/// `*.localhost` to loopback), 127.0.0.0/8, ::1 (and its IPv4-mapped form) and 0.0.0.0.
fn loopback(host: &str) -> bool {
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Ok(std::net::IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unspecified() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback() || v4.is_unspecified()),
        Err(_) => false,
    }
}

/// Whether `url` is a page of PandaCode's own bot server: any loopback alias on one of
/// `ports` (the port it bound), or a tunnel host in `public` (host, port). Other loopback
/// servers (a dev server on localhost:1420) stay allowed.
pub fn own_served(url: &str, ports: &[u16], public: &[(String, u16)]) -> bool {
    let Some((host, port)) = host_port(url) else { return false };
    (loopback(&host) && ports.contains(&port)) || public.iter().any(|(h, p)| *h == host && *p == port)
}

/// `extension_url` without PandaCode's served pages: schemes and PandaCode's webview origins.
fn builtin_walled(url: &str) -> bool {
    let url = url.trim_start().to_ascii_lowercase();
    if EXTENSION_SCHEMES.iter().chain(&BROWSER_SCHEMES).any(|scheme| url.starts_with(scheme)) {
        return true;
    }
    if let Some(page) = url.strip_prefix("about:") {
        return page != "blank" && !page.starts_with("blank#") && !page.starts_with("blank?");
    }
    OWN_ORIGINS.iter().any(|origin| url.strip_prefix(origin).is_some_and(|rest| rest.is_empty() || rest.starts_with(['/', '?', '#', ':'])))
}

/// A browser's web engine: how its tree is woken and whether its web-area search is trusted.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Engine {
    /// Chromium: needs AXManualAccessibility, or AXEnhancedUserInterface as the fallback.
    Chromium,
    /// Safari's WebKit, whose search predicate matches every web area (`searched_areas`).
    Safari,
    /// Other WebKit browsers: their search is not checked, so they are walked.
    WebKit,
    Gecko,
}

/// Browsers by bundle (`listed` patterns) and engine: their windows can show walled pages.
// ponytail: a list cannot name every browser; one missing here that also refuses the wake
// (a WebKit or Gecko browser) is caught only once a read sees a web area. Upgrade path: look
// for WebKit/Gecko/Chromium frameworks in the app bundle.
const BROWSERS: [(&str, Engine); 17] = [
    ("com.google.Chrome*", Engine::Chromium),
    ("org.chromium.Chromium*", Engine::Chromium),
    ("com.microsoft.edgemac*", Engine::Chromium),
    ("com.brave.Browser*", Engine::Chromium),
    ("com.vivaldi.Vivaldi*", Engine::Chromium),
    ("com.operasoftware.Opera*", Engine::Chromium),
    // Arc (company.thebrowser.Browser) and Dia (company.thebrowser.dia).
    ("company.thebrowser.", Engine::Chromium),
    ("com.openai.atlas*", Engine::Chromium),
    ("ai.perplexity.comet*", Engine::Chromium),
    ("com.apple.Safari*", Engine::Safari),
    ("com.kagi.kagimacOS*", Engine::WebKit),
    ("com.duckduckgo.", Engine::WebKit),
    ("org.mozilla.", Engine::Gecko),
    ("app.zen-browser.", Engine::Gecko),
    ("net.waterfox.", Engine::Gecko),
    ("io.gitlab.librewolf-community*", Engine::Gecko),
    ("one.ablaze.floorp*", Engine::Gecko),
];

/// The engine of a known browser, by bundle.
pub fn browser_engine(bundle: &str) -> Option<Engine> {
    BROWSERS.iter().find(|(pattern, _)| listed(&[pattern], bundle)).map(|(_, engine)| *engine)
}

/// Whether an app may show a web page, for skipping a screenshot's wall walk. `took_wake`: the
/// app's answer to AXManualAccessibility (Some(true): Electron or Chromium took it; None: no
/// final answer yet). `seen_web`: a read of the app found a web area. Unsure is true: only an
/// app known not to be a browser, that refused the wake and showed no web area, skips.
pub fn may_show_web(bundle: &str, took_wake: Option<bool>, seen_web: bool) -> bool {
    seen_web || took_wake != Some(false) || browser_engine(bundle).is_some()
}

/// Whether a window may be captured: the walk of its web areas `complete`d and none of their
/// AXURLs is walled (`extension_url`), which the image would show in full. A walk cut short
/// fails closed.
pub fn screenshot_allowed<S: AsRef<str>>(urls: &[S], complete: bool) -> bool {
    complete && !urls.iter().any(|url| extension_url(url.as_ref()))
}

/// The most web areas one `AXUIElementsForSearchPredicate` answer may hold and still be
/// trusted: a full answer may be cut. Kept at `OFF_RUN` so the found areas, read as one run
/// of siblings, are never skipped by frame (`tree::read_siblings`).
pub const SEARCH_LIMIT: usize = super::tree::OFF_RUN;

/// The web areas below an element found by one search-predicate call (`AXFrameSearchKey`),
/// to read in place of walking its subtree, or None to walk it. Trusted only from an engine
/// whose search is known to match every web area, iframes included (`engine`: Safari's
/// WebKit, or Chromium/Electron, which took the AXManualAccessibility wake), when the call
/// answered (`answer`) with fewer than `SEARCH_LIMIT`. From a window (`from_web_area` false)
/// an empty answer is not trusted: a window of such an engine that can show a page found
/// none, so the key may not have been understood there.
// ponytail: engine support comes from WebKit's and Chromium's sources, not a live check (see
// the ignored `search_predicate_live` test); Gecko and other WebKit apps are walked.
pub fn searched_areas<E>(engine: bool, from_web_area: bool, answer: Result<Vec<E>, ()>) -> Option<Vec<E>> {
    let areas = answer.ok().filter(|_| engine)?;
    (areas.len() < SEARCH_LIMIT && (from_web_area || !areas.is_empty())).then_some(areas)
}

/// Whether `bundle` (with `chromium`: the app took the Chromium wake) is an engine whose web
/// areas `searched_areas` may trust.
pub fn search_engine(bundle: &str, chromium: bool) -> bool {
    chromium || browser_engine(bundle) == Some(Engine::Safari)
}

/// Levels walked up from an element before the walk gives up.
const MAX_ANCESTORS: usize = 64;

/// Whether `element` lies inside a browser extension or password page: its nearest AXWebArea
/// (the walk stops there) has such a URL. `read` gives an element's role, URL (None: the read
/// failed) and parent in one go, or None when the element did not answer. `known` answers for
/// an ancestor a snapshot already placed (`Seen::areas`: walled or not by its recorded web
/// area), so the walk stops at the first one it knows instead of reading up to the window.
/// Used for a point hit; a ref keeps its web area from the snapshot instead. Fails closed: a
/// level that does not answer, a web area whose URL is unknown, a missing parent below the
/// window and the depth cap all count as walled.
pub fn in_extension_page<E>(element: E, read: impl Fn(&E) -> Option<(String, Option<String>, Option<E>)>, known: impl Fn(&E) -> Option<bool>) -> bool {
    let mut current = element;
    for _ in 0..MAX_ANCESTORS {
        let Some((role, url, parent)) = read(&current) else { return true };
        if role == "AXWebArea" {
            return url_walled(url.as_deref());
        }
        if matches!(role.as_str(), "AXWindow" | "AXApplication") {
            return false;
        }
        let Some(parent) = parent else { return true };
        if let Some(walled) = known(&parent) {
            return walled;
        }
        current = parent;
    }
    true
}

/// Whether a web area with this URL read is walled: an unknown URL (None) is.
pub fn url_walled(url: Option<&str>) -> bool {
    url.is_none_or(extension_url)
}

/// The refusal for a point whose element could not be read in an app that may show a web page.
pub const UNKNOWN_POINT_REFUSAL: &str = "Could not tell what is at that point (the app did not answer), and it may be a browser extension's page; nothing was sent. Act by ref from a new snapshot.";

/// AppKit's out-of-process panels hosted in an app's own window (a sandboxed app's open and save
/// panel, document popover and Quick Look): their elements may be acted on as the app's. Never
/// the AutoFill or trusted-UI services.
const PANEL_SERVICES: [&str; 3] = ["com.apple.appkit.xpc.openAndSavePanelService", "com.apple.appkit.xpc.documentPopoverViewService", "com.apple.quicklook.QuickLookUIService"];

/// Whether a ref whose element belongs to process `owner` (bundle `owner_bundle`, None if it
/// is gone) may be acted on for the target app's process `target`: the target's own, or a known
/// AppKit panel service that is not protected. The ref came from the target window's snapshot,
/// so the panel is hosted there.
pub fn ref_pid_allowed(owner: i32, target: i32, owner_bundle: Option<&str>) -> bool {
    owner == target || owner_bundle.is_some_and(|bundle| !protected(bundle) && PANEL_SERVICES.iter().any(|service| service.eq_ignore_ascii_case(bundle)))
}

/// The refusal for an action inside a walled page (`extension_url`).
pub const EXTENSION_REFUSAL: &str = "That element is in a browser extension's page (a password manager's popup or autofill, say) or one of the browser's own pages (passwords, settings, about:, DevTools), which computer use never reads or drives.";

/// An app as the agent names it: a name or bundle id, never a path.
pub fn app_query(query: &str) -> Result<(), String> {
    if query.contains('/') || query.contains("..") || query.contains('\0') {
        return Err("app is an app name or bundle id, not a path.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::computer::tree::Side;

    #[test]
    fn screenshots_of_windows_with_walled_pages_are_refused() {
        assert!(screenshot_allowed::<&str>(&[], true), "no web area (a native app)");
        assert!(screenshot_allowed(&["https://bank.example/login", "about:blank", ""], true), "ordinary pages and pages without a URL");
        assert!(!screenshot_allowed::<&str>(&[], false), "a walk cut short fails closed");
        for walled in ["chrome-extension://vault/popup.html", "about:logins", "chrome://password-manager/passwords", "safari-web-extension://x/autofill.html"] {
            assert!(!screenshot_allowed(&["https://bank.example/", walled], true), "{walled} among ordinary pages");
        }
    }

    #[test]
    fn a_cut_short_wall_walk_refuses_the_screenshot() {
        // 0: window > 1..=5000 groups > 5001: an extension's web area under the last group.
        const GROUPS: usize = 5000;
        let read = |index: &usize| -> Option<WallNode<usize>> {
            match *index {
                0 => Some(("AXWindow".into(), (1..=GROUPS).collect(), None, Side::In)),
                GROUPS => Some(("AXGroup".into(), vec![GROUPS + 1], None, Side::In)),
                i if i <= GROUPS => Some(("AXGroup".into(), Vec::new(), None, Side::In)),
                _ => Some(("AXWebArea".into(), Vec::new(), Some("chrome-extension://vault/popup.html".into()), Side::In)),
            }
        };
        let never = || false;
        let (urls, complete) = wall_walk(0, Some(3000), &never, read);
        assert!(urls.is_empty() && !complete, "the budget ran out before the web area");
        assert!(!screenshot_allowed(&urls, complete), "refused: the walk did not complete");
        let (urls, complete) = wall_walk(0, None, &never, read);
        assert!(complete && urls.len() == 1);
        assert!(!screenshot_allowed(&urls, complete), "refused by its URL");
        let pages = |index: &usize| -> Option<WallNode<usize>> {
            match *index {
                0 => Some(("AXWindow".into(), vec![1, 2], None, Side::In)),
                1 => Some(("AXWebArea".into(), vec![3], Some("https://bank.example/".into()), Side::In)),
                2 => Some(("AXButton".into(), Vec::new(), None, Side::In)),
                _ => Some(("AXWebArea".into(), Vec::new(), Some(String::new()), Side::In)),
            }
        };
        let (urls, complete) = wall_walk(0, Some(3000), &never, pages);
        assert!(screenshot_allowed(&urls, complete), "a complete walk of ordinary pages: {urls:?}");
        let stopped = || true;
        assert!(!wall_walk(0, None, &stopped, pages).1, "a stopped walk is not complete");
        let unreadable = |index: &usize| if *index == 2 { None } else { pages(index) };
        assert!(!wall_walk(0, None, &never, unreadable).1, "an element that did not answer");
        let no_url = |index: &usize| if *index == 1 { Some(("AXWebArea".into(), vec![3], None, Side::In)) } else { pages(index) };
        assert!(!wall_walk(0, None, &never, no_url).1, "a web area whose URL could not be read");
    }

    #[test]
    fn remote_desktop_and_vm_clients_are_gated_like_terminals() {
        for bundle in ["com.apple.ScreenSharing", "com.p5sys.jump.mac.viewer", "com.p5sys.jump.mac.viewer.web", "com.teamviewer.TeamViewer", "com.teamviewer.TeamViewerQS", "com.philandro.anydesk", "com.microsoft.rdc.macos", "tv.parsec.www", "com.utmapp.UTM", "com.parallels.desktop.console", "com.parallels.winapp.notepad", "com.vmware.fusion", "org.virtualbox.app.VirtualBox", "org.virtualbox.app.VirtualBoxVM", "com.realvnc.vncviewer", "com.carriez.rustdesk", "com.citrix.receiver.icaviewer.mac", "com.citrix.receiver.nomas", "com.vmware.horizon"] {
            assert!(denied(bundle, false, false).unwrap().contains("Allow terminal apps"), "{bundle}");
            assert!(denied(bundle, false, true).is_none(), "{bundle} allowed with the switch");
        }
        for bundle in ["com.microsoft.Word", "com.utmapp.UTMish", "com.apple.ScreenSharingish"] {
            assert!(denied(bundle, false, false).is_none(), "{bundle}");
        }
    }

    #[test]
    fn new_terminal_class_and_authenticator_entries() {
        for bundle in ["com.panic.Nova", "com.macromates.TextMate", "dev.kiro.desktop", "com.trae.app", "com.rstudio.positron", "dev.kdrag0n.MacVirt", "com.docker.docker"] {
            assert!(denied(bundle, false, false).unwrap().contains("Allow terminal apps"), "{bundle}");
            assert!(denied(bundle, false, true).is_none(), "{bundle} allowed with the switch");
        }
        assert!(protected("com.authy.authy-mac"));
        for name in ["Authy Desktop", "2FAS", "step two", "OTP Auth"] {
            assert!(protected_app(name, "com.example.unknown"), "{name}");
            assert!(denied_app(name, "com.example.unknown", false, true).unwrap().contains("protected"), "{name}");
        }
        assert!(!protected_app("Steps", "com.example.unknown"));
    }

    #[test]
    fn agent_desktop_apps_are_gated_like_terminals() {
        for bundle in ["com.anthropic.claudefordesktop", "com.openai.codex", "com.openai.chat", "com.conductor.app"] {
            assert!(denied(bundle, false, false).unwrap().contains("Allow terminal apps"), "{bundle}");
            assert!(denied(bundle, false, true).is_none(), "{bundle} allowed with the switch");
        }
        assert!(denied("com.openai.atlas", false, false).is_none(), "OpenAI's browser stays with the per-app approval");
    }

    #[test]
    fn protects_secrets_and_gates_terminals() {
        for bundle in [OWN_BUNDLE, "com.1password.1password", "com.agilebits.onepassword7", "com.bitwarden.desktop", "com.lastpass.LastPass", "com.dashlane.dashlanephonefinal", "org.keepassxc.keepassxc", "com.apple.keychainaccess", "com.apple.Passwords", "com.apple.SecurityAgent", "com.apple.loginwindow"] {
            assert!(denied(bundle, false, true).is_some(), "{bundle}");
        }
        assert!(denied("com.apple.TextEdit", true, true).is_some(), "own process by pid");
        assert!(denied("", false, true).is_some());
        for bundle in ["com.apple.Terminal", "com.googlecode.iterm2", "dev.warp.Warp-Stable", "com.mitchellh.ghostty", "com.apple.ScriptEditor2", "com.apple.shortcuts"] {
            assert!(denied(bundle, false, false).unwrap().contains("Allow terminal apps"), "{bundle}");
            assert!(denied(bundle, false, true).is_none(), "{bundle} allowed with the switch");
        }
        for bundle in ["com.apple.TextEdit", "com.apple.Safari", "com.1passwordish.app"] {
            assert!(denied(bundle, false, false).is_none(), "{bundle}");
        }
    }

    #[test]
    fn editors_and_launchers_that_run_commands_are_gated_like_terminals() {
        for bundle in ["com.microsoft.VSCode", "com.microsoft.VSCodeInsiders", "com.todesktop.230313mzl4w4u92", "dev.zed.Zed", "dev.zed.Zed-Preview", "com.jetbrains.intellij", "com.jetbrains.pycharm.ce", "com.raycast.macos", "com.runningwithcrayons.Alfred", "com.stairways.keyboardmaestro.editor", "org.hammerspoon.Hammerspoon", "com.googlecode.iterm2", "dev.warp.Warp-Stable", "com.mitchellh.ghostty", "net.kovidgoyal.kitty", "com.github.wez.wezterm", "org.alacritty", "org.xquartz.X11", "org.macosforge.xquartz.X11", "dev.commandline.waveterm", "com.termius-dmg.mac", "org.vim.MacVim", "org.gnu.Emacs", "com.barebones.bbedit"] {
            assert!(denied(bundle, false, false).unwrap().contains("Allow terminal apps"), "{bundle}");
            assert!(denied(bundle, false, true).is_none(), "{bundle} allowed with the switch");
        }
        assert!(denied("com.apple.dt.Xcode", false, false).is_none(), "Xcode stays with the per-app approval");
    }

    #[test]
    fn system_settings_new_managers_and_case() {
        for bundle in ["com.apple.systempreferences", "com.apple.Settings", "COM.APPLE.SYSTEMPREFERENCES", "me.proton.pass.electron", "me.proton.pass", "in.sinew.Enpass-Desktop", "com.nordsec.nordpass", "com.keepersecurity.passwordmanager", "com.callpod.keepermac", "com.siber.RoboForm", "com.markmcguill.strongbox.mac", "com.hicknhacksoftware.MacPass", "com.8bit.bitwarden", "com.bitwarden.desktop.safari", "com.keepassium.mac", "com.apple.Passwords-Settings.extension", "COM.1PASSWORD.1password", "Com.LastPass.LastPass", "com.apple.keychainaccess"] {
            assert!(protected(bundle), "{bundle}");
            assert!(denied(bundle, false, true).is_some(), "{bundle}");
        }
        assert!(denied("ai.PandaCode.desktop", false, true).is_some());
        assert!(!protected(OWN_BUNDLE), "PandaCode in front does not stop actions");
        for bundle in ["com.apple.TextEdit", "me.protonmail.x", "com.apple.preference.securityish"] {
            assert!(!protected(bundle), "{bundle}");
        }
        assert!(denied("DEV.WARP.Warp-Stable", false, false).is_some(), "terminal prefixes ignore case too");
    }

    #[test]
    fn assistive_control_apps_are_protected() {
        for bundle in ["com.apple.AccessibilityInspector", "com.apple.inputmethod.AssistiveControl", "com.apple.AssistiveControl.editor", "com.apple.DwellControl", "com.apple.SpeechRecognitionCore.speechrecognitiond", "com.apple.VoiceOver", "com.apple.VoiceOverUtility", "com.apple.UniversalAccessControl", "com.apple.AccessibilityUIServer", "com.apple.universalcontrol", "com.apple.AutoFillPanelService", "com.apple.accessibility.universalAccessAuthWarn", "com.hegenberg.BetterTouchTool"] {
            assert!(protected(bundle), "{bundle}");
            assert!(denied(bundle, false, true).unwrap().contains("assistive control"), "{bundle}");
        }
        assert!(!protected("com.apple.VoiceMemos"), "not a prefix of VoiceOver");
    }

    #[test]
    fn browser_extension_pages_are_found_from_inside() {
        assert!(extension_url("chrome-extension://abc/popup.html") && extension_url("Safari-Web-Extension://x/") && extension_url("moz-extension://x") && extension_url("edge-extension://x"));
        assert!(!extension_url("https://chrome-extension.example/") && !extension_url("") && !extension_url("about:blank"));
        // (role, url, parent): window > page > iframe (autofill) > button; window > page > link.
        let nodes = [("AXWindow", "", None), ("AXWebArea", "https://bank.example/", Some(0)), ("AXWebArea", "chrome-extension://vault/inline.html", Some(1)), ("AXButton", "", Some(2)), ("AXLink", "", Some(1)), ("AXStaticText", "", None)];
        let read = |index: &usize| { let (role, url, parent) = nodes[*index]; Some((role.to_string(), Some(url.to_string()), parent)) };
        assert!(in_extension_page(3, read, |_: &usize| None), "a button in an extension iframe inside a page");
        assert!(in_extension_page(2, read, |_: &usize| None), "the extension's web area itself");
        assert!(!in_extension_page(4, read, |_: &usize| None), "a link in the page");
        assert!(in_extension_page(5, read, |_: &usize| None), "no parent below the window: walled");
        let looping = |_: &usize| Some(("AXGroup".to_string(), Some(String::new()), Some(0usize)));
        assert!(in_extension_page(0, looping, |_: &usize| None), "a cycle ends at the depth cap, walled");
        // The walk stops at the nearest web area: nothing above it is read.
        let reads = std::cell::Cell::new(0);
        let counted = |index: &usize| {
            reads.set(reads.get() + 1);
            read(index)
        };
        assert!(!in_extension_page(4, counted, |_: &usize| None));
        assert_eq!(reads.get(), 2, "the link, then its page");
    }

    #[test]
    fn the_ancestor_walk_stops_at_the_first_known_ancestor() {
        // 0: button > 1: group > 2: group (known from a snapshot) > 3.. never read.
        let reads = std::cell::Cell::new(0);
        let read = |index: &usize| {
            reads.set(reads.get() + 1);
            assert!(*index < 2, "nothing above the known ancestor is read ({index})");
            Some(("AXGroup".to_string(), Some(String::new()), Some(index + 1)))
        };
        let known = |walled: bool| move |index: &usize| (*index == 2).then_some(walled);
        assert!(in_extension_page(0, read, known(true)), "its recorded web area is walled");
        assert_eq!(reads.get(), 2, "the button and the group under the known one");
        assert!(!in_extension_page(0, read, known(false)), "its recorded web area is not walled (or none)");
        // A web area below the known ancestor still decides: the nearest one wins.
        let iframe = |index: &usize| Some(if *index == 0 { ("AXButton".to_string(), Some(String::new()), Some(1usize)) } else { ("AXWebArea".to_string(), Some("chrome-extension://x/".to_string()), Some(2)) });
        assert!(in_extension_page(0, iframe, known(false)), "an extension iframe under a known page");
    }

    #[test]
    fn unknown_urls_and_failed_reads_are_walled() {
        // window > web area whose URL read failed > button: walled.
        let unknown = |index: &usize| match index {
            0 => Some(("AXWindow".to_string(), Some(String::new()), None)),
            1 => Some(("AXWebArea".to_string(), None, Some(0))),
            _ => Some(("AXButton".to_string(), Some(String::new()), Some(1))),
        };
        assert!(in_extension_page(2, unknown, |_: &usize| None), "a button under a web area with an unknown URL");
        // button > group whose read failed: walled.
        let failed = |index: &usize| (*index == 0).then(|| ("AXButton".to_string(), Some(String::new()), Some(1usize)));
        assert!(in_extension_page(0, failed, |_: &usize| None), "a failed parent read");
        assert!(url_walled(None) && !url_walled(Some("")) && !url_walled(Some("https://example.com/")) && url_walled(Some("chrome-extension://x/")));
        // A native window: button > window, no URL anywhere.
        let native = |index: &usize| Some(if *index == 0 { ("AXButton".to_string(), Some(String::new()), Some(1usize)) } else { ("AXWindow".to_string(), Some(String::new()), None) });
        assert!(!in_extension_page(0, native, |_: &usize| None), "native elements are unaffected");
    }

    #[test]
    fn refs_of_other_processes_only_for_appkit_panels() {
        assert!(ref_pid_allowed(10, 10, None), "the target's own element");
        assert!(ref_pid_allowed(11, 10, Some("com.apple.appkit.xpc.openAndSavePanelService")), "a sandboxed app's save panel");
        assert!(ref_pid_allowed(11, 10, Some("com.apple.quicklook.QuickLookUIService")));
        for bundle in [Some("com.apple.AutoFillPanelService"), Some("com.apple.appkit.xpc.TrustedUIService"), Some("com.apple.Terminal"), Some("com.1password.1password"), None] {
            assert!(!ref_pid_allowed(11, 10, bundle), "{bundle:?}");
        }
    }

    #[test]
    fn browser_password_pages_are_treated_like_extension_pages() {
        for url in ["chrome://password-manager/passwords", "chrome://settings/passwords", "brave://password-manager", "edge://wallet/passwords", "edge://settings/passwords", "about:logins", "vivaldi://settings/passwords", "opera://settings/passwords", "arc://password-manager", "CHROME://Settings/Passwords", "chrome://settings/payments", "chrome://settings/autofill"] {
            assert!(extension_url(url), "{url}");
        }
        for url in ["https://example.com/settings/passwords", "about:blank"] {
            assert!(!extension_url(url), "{url}");
        }
    }

    #[test]
    fn browser_internal_pages_and_pandacode_itself_are_walled() {
        for url in ["chrome://settings/", "chrome://history", "edge://settings/appearance", "brave://rewards", "about:config", "about:preferences", "ABOUT:Settings", "devtools://devtools/bundled/inspector.html", "view-source:https://example.com/", "chrome-untrusted://print/", "tauri://localhost", "tauri://localhost/index.html", "http://tauri.localhost/", "https://tauri.localhost?x=1"] {
            assert!(extension_url(url), "{url}");
        }
        for url in ["about:blank", "about:blank#top", "https://example.com/", "http://localhost:1420/", "file:///Users/me/page.html", "https://tauri.localhost.example.com/", "tauri://localhostile", "https://example.com/?q=chrome://settings", ""] {
            assert!(!extension_url(url), "{url}");
        }
    }

    #[test]
    fn own_served_pages_are_walled() {
        let ports = [47321, 52001];
        let public = [("quiet-river.trycloudflare.com".to_string(), 443)];
        for url in ["http://127.0.0.1:47321/chat/abc#token", "http://localhost:47321/", "http://LOCALHOST.:47321/chat", "http://[::1]:47321/", "http://0.0.0.0:47321/", "http://127.0.0.2:47321/", "http://chat.localhost:47321/", "http://[::ffff:127.0.0.1]:47321/", "http://2130706433:47321/", "http://127.0.0.1:52001/api/chat/x/messages", "https://quiet-river.trycloudflare.com/chat/abc", "https://Quiet-River.trycloudflare.com./", "https://quiet-river.trycloudflare.com:443/x"] {
            assert!(own_served(url, &ports, &public), "{url}");
        }
        for url in ["http://localhost:1420/", "http://127.0.0.1:5173/", "http://localhost:3000/chat", "https://example.com:47321/", "http://quiet-river.trycloudflare.com:8080/", "https://other.trycloudflare.com/", "file:///Users/me/chat.html", "about:blank", "", "not a url"] {
            assert!(!own_served(url, &ports, &public), "{url}");
        }
        // The live check: the bot server's preferred port is walled even before it starts.
        assert!(extension_url("http://127.0.0.1:47321/chat/abc") && extension_url("http://localhost:47321/"));
        assert!(!extension_url("http://localhost:1420/"), "PandaCode's own dev server stays allowed");
        // A tunnel host set from the channels is walled too.
        set_public_hosts(&["https://wall-test.example.net".to_string()]);
        assert!(extension_url("https://wall-test.example.net/chat/x") && !extension_url("https://wall-test.example.org/"));
        set_public_hosts(&[]);
        assert!(!screenshot_allowed(&["https://bank.example/", "http://localhost:47321/chat/abc"], true), "a window showing the web chat is not captured");
        // PandaCode's web-access UI: loopback on its default port, live and without the app.
        for url in ["http://127.0.0.1:47322/#token=x", "http://localhost:47322/", "http://[::1]:47322/"] {
            assert!(extension_url(url), "{url}");
        }
        assert!(!screenshot_allowed(&["http://127.0.0.1:47322/#token=x"], true), "a window showing web access is not captured");
        let names = ["mac.tail1234.ts.net".to_string(), "[fd7a::1]".to_string()];
        for url in ["http://localhost:47322/", "http://127.0.0.1:50000/#token=x", "https://mac.tail1234.ts.net/", "https://MAC.tail1234.ts.net.:8443/x", "http://[fd7a::1]:47322/"] {
            assert!(web_access_served(url, &[47322, 50000], false, &names), "{url}");
        }
        for url in ["http://localhost:47323/", "http://127.0.0.1:3000/", "http://192.168.1.5:47322/", "https://other.tail1234.ts.net/", "https://ts.net/", "not a url"] {
            assert!(!web_access_served(url, &[47322, 50000], false, &names), "{url}");
        }
        assert!(web_access_served("http://192.168.1.5:47322/", &[47322], true, &[]), "a LAN bind walls its port on any host");
        assert!(!extension_url("http://localhost:47323/"), "an unrelated localhost port stays allowed");
    }

    #[test]
    fn web_access_walls_follow_the_live_server() {
        use crate::web_server::WebAccessWalls;
        let walls = |configured_host: &str, bound_host: &str, configured_port, bound_port, names: &[&str]| WebAccessWalls {
            enabled: true,
            configured_port,
            bound_port,
            configured_host: configured_host.parse().unwrap(),
            bound_host: bound_host.parse().unwrap(),
            allowed_hosts: names.iter().map(|name| name.to_string()).collect(),
        };
        let served = |url: &str, server: &WebAccessWalls| {
            let (ports, exposed, names) = walls_of(Some(server));
            web_access_served(url, &ports, exposed, &names)
        };
        let lan = walls("0.0.0.0", "0.0.0.0", 50000, 50000, &[]);
        assert!(served("http://192.168.1.5:50000/", &lan), "a 0.0.0.0 bind walls its port on any host");
        assert!(!served("http://192.168.1.5:3000/", &lan));
        let tailnet = walls("127.0.0.1", "127.0.0.1", 47322, 47322, &["mac.tail1234.ts.net"]);
        for url in ["https://mac.tail1234.ts.net/", "http://mac.tail1234.ts.net:9999/"] {
            assert!(served(url, &tailnet), "a trusted name is walled on any port: {url}");
        }
        let local = walls("127.0.0.1", "127.0.0.1", 47322, 47322, &["localhost", "127.0.0.1", "[::1]", "dev.localhost"]);
        for url in ["http://localhost:1420/", "http://127.0.0.1:1420/", "http://[::1]:1420/", "http://dev.localhost:1420/"] {
            assert!(!served(url, &local), "a trusted loopback name walls only web access's ports: {url}");
        }
        assert!(served("http://localhost:47322/", &local) && served("http://dev.localhost:47322/", &local));
        let mapped = walls("::ffff:127.0.0.1", "::ffff:127.0.0.1", 47322, 47322, &[]);
        assert!(!walls_of(Some(&mapped)).1, "an IPv4-mapped loopback bind is not beyond loopback");
        assert!(!served("http://192.168.1.5:47322/", &mapped));
        let stopped = walls("127.0.0.1", "127.0.0.1", 50001, 0, &[]);
        assert_eq!(walls_of(Some(&stopped)).0, vec![crate::web_server::DEFAULT_PORT, 50001], "port 0 while stopped is ignored");
        assert!(!served("http://localhost:0/", &stopped) && served("http://localhost:50001/", &stopped));
        assert_eq!(walls_of(None), (vec![crate::web_server::DEFAULT_PORT], false, Vec::new()));
    }

    #[test]
    fn a_disabled_stopped_server_walls_only_the_default_port() {
        let off = crate::web_server::WebAccessWalls {
            enabled: false,
            configured_port: 3000,
            bound_port: 0,
            configured_host: "0.0.0.0".parse().unwrap(),
            bound_host: "0.0.0.0".parse().unwrap(),
            allowed_hosts: vec!["mac.tail1234.ts.net".into()],
        };
        assert_eq!(walls_of(Some(&off)), walls_of(None), "off and stopped is the no-server fallback");
        let (ports, exposed, names) = walls_of(Some(&off));
        assert!(!web_access_served("http://localhost:3000/", &ports, exposed, &names), "a dev server on the old port is allowed");
        assert!(web_access_served("http://localhost:47322/", &ports, exposed, &names));
        // A session-only start (saved "off") is still walled while it runs.
        let cli = crate::web_server::WebAccessWalls { bound_port: 50002, ..off.clone() };
        assert!(walls_of(Some(&cli)).0.contains(&50002) && walls_of(Some(&cli)).1);
        // Saved "on" but stopped (a failed bind, starting): the configured port stays walled.
        let starting = crate::web_server::WebAccessWalls { enabled: true, ..off };
        assert!(walls_of(Some(&starting)).0.contains(&3000));
    }

    #[test]
    fn only_apps_known_to_show_no_web_page_skip_the_wall_walk() {
        assert!(!may_show_web("com.apple.TextEdit", Some(false), false), "a native app that refused the wake");
        assert!(may_show_web("com.apple.TextEdit", None, false), "no final answer to the wake: walked");
        assert!(may_show_web("com.tinyspeck.slackmacgap", Some(true), false), "Electron took the wake");
        assert!(may_show_web("com.apple.Mail", Some(false), true), "a read saw a web area");
        for browser in ["com.apple.Safari", "com.apple.SafariTechnologyPreview", "org.mozilla.firefox", "com.google.Chrome.canary", "company.thebrowser.Browser", "COM.BRAVE.BROWSER"] {
            assert!(may_show_web(browser, Some(false), false), "{browser}");
        }
    }

    #[test]
    fn the_wall_walk_skips_what_lies_outside_the_window() {
        // 0: window > 1: on-window page, 2: off-window group > 3: extension page; 4: unreadable child of 2.
        let read = |index: &usize| -> Option<WallNode<usize>> {
            match *index {
                0 => Some(("AXWindow".into(), vec![1, 2], None, Side::In)),
                1 => Some(("AXWebArea".into(), Vec::new(), Some("https://example.com/".into()), Side::In)),
                2 => Some(("AXGroup".into(), vec![3, 4], None, Side::After)),
                3 => Some(("AXWebArea".into(), Vec::new(), Some("chrome-extension://vault/popup.html".into()), Side::In)),
                _ => None,
            }
        };
        let reads = std::cell::Cell::new(0);
        let counted = |index: &usize| {
            reads.set(reads.get() + 1);
            read(index)
        };
        let (urls, complete) = wall_walk(0, Some(3), &|| false, counted);
        assert_eq!((urls.as_slice(), complete), (["https://example.com/".to_string()].as_slice(), true), "an off-window subtree is neither read nor makes the walk incomplete");
        assert_eq!(reads.get(), 3, "nothing under the off-window group is read");
        assert!(screenshot_allowed(&urls, complete));
    }

    #[test]
    fn wall_walk_skips_long_offscreen_sibling_runs() {
        // 0: window > 30 visible groups then 2970 below the window; 3000: a walled page under
        // the last off-screen group, which is not in the image.
        let read = |index: &usize| -> Option<WallNode<usize>> {
            match *index {
                0 => Some(("AXWindow".into(), (1..=3000).collect(), None, Side::In)),
                3000 => Some(("AXGroup".into(), vec![3001], None, Side::After)),
                i if i <= 30 => Some(("AXGroup".into(), Vec::new(), None, Side::In)),
                i if i < 3000 => Some(("AXGroup".into(), Vec::new(), None, Side::After)),
                _ => Some(("AXWebArea".into(), Vec::new(), Some("chrome-extension://vault/popup.html".into()), Side::In)),
            }
        };
        let reads = std::cell::Cell::new(0);
        let counted = |index: &usize| {
            reads.set(reads.get() + 1);
            read(index)
        };
        let (urls, complete) = wall_walk(0, Some(3000), &|| false, counted);
        assert!(complete && urls.is_empty(), "complete within the budget");
        assert!(reads.get() <= 1 + 30 + super::super::tree::OFF_RUN, "the window, 30 visible, one run of off-screen: {}", reads.get());
        // Scrolled: 2000 above the window, 30 in it, the rest below. The visible ones are
        // found by bisecting, and a walled page among them is still seen.
        let scrolled = |index: &usize| -> Option<WallNode<usize>> {
            match *index {
                0 => Some(("AXWindow".into(), (1..=3000).collect(), None, Side::In)),
                i if i <= 2000 => Some(("AXGroup".into(), Vec::new(), None, Side::Before)),
                2015 => Some(("AXWebArea".into(), Vec::new(), Some("chrome-extension://vault/popup.html".into()), Side::In)),
                i if i <= 2030 => Some(("AXGroup".into(), Vec::new(), None, Side::In)),
                i if i <= 3000 => Some(("AXGroup".into(), Vec::new(), None, Side::After)),
                _ => None,
            }
        };
        reads.set(0);
        let counted = |index: &usize| {
            reads.set(reads.get() + 1);
            scrolled(index)
        };
        let (urls, complete) = wall_walk(0, Some(3000), &|| false, counted);
        assert!(complete && !screenshot_allowed(&urls, complete), "the walled page in view is found: {urls:?}");
        assert!(reads.get() < 150, "{}", reads.get());
    }

    #[test]
    fn a_search_answer_replaces_the_walk_only_when_it_is_whole() {
        let some = || Ok(vec![1, 2]);
        assert_eq!(searched_areas(true, true, some()), Some(vec![1, 2]));
        assert_eq!(searched_areas(true, true, Ok(Vec::<i32>::new())), Some(vec![]), "a page without frames");
        assert_eq!(searched_areas(true, false, Ok(Vec::<i32>::new())), None, "a window with no web area found: walked");
        assert_eq!(searched_areas(true, false, some()), Some(vec![1, 2]));
        assert_eq!(searched_areas::<i32>(true, true, Err(())), None, "unsupported or no answer: walked");
        assert_eq!(searched_areas(false, true, some()), None, "an engine not known to match every web area: walked");
        assert_eq!(searched_areas(true, true, Ok((0..SEARCH_LIMIT).collect())), None, "a full answer may be cut: walked");
        assert!(searched_areas(true, true, Ok((1..SEARCH_LIMIT).collect())).is_some());
        const { assert!(SEARCH_LIMIT <= super::super::tree::OFF_RUN, "found areas are never skipped by frame") };
        assert!(search_engine("com.apple.Safari", false) && search_engine("com.apple.SafariTechnologyPreview", false));
        assert!(search_engine("com.tinyspeck.slackmacgap", true), "Electron took the wake");
        assert!(!search_engine("org.mozilla.firefox", false) && !search_engine("app.zen-browser.zen", false) && !search_engine("com.apple.mail", false));
    }

    #[test]
    fn every_chromium_browser_gets_the_enhanced_ui_fallback() {
        for bundle in ["com.google.Chrome", "com.google.Chrome.canary", "org.chromium.Chromium", "com.microsoft.edgemac", "com.microsoft.edgemac.Beta", "com.brave.Browser", "com.vivaldi.Vivaldi", "com.operasoftware.Opera", "company.thebrowser.Browser", "company.thebrowser.dia", "com.openai.atlas", "ai.perplexity.comet"] {
            assert_eq!(browser_engine(bundle), Some(Engine::Chromium), "{bundle}");
            assert!(may_show_web(bundle, Some(false), false), "{bundle}");
        }
        for (bundle, engine) in [("com.apple.Safari", Engine::Safari), ("com.kagi.kagimacOS", Engine::WebKit), ("com.duckduckgo.macos.browser", Engine::WebKit), ("org.mozilla.firefox", Engine::Gecko), ("app.zen-browser.zen", Engine::Gecko)] {
            assert_eq!(browser_engine(bundle), Some(engine), "{bundle}");
        }
        assert_eq!(browser_engine("com.apple.TextEdit"), None);
        assert!(!search_engine("com.kagi.kagimacOS", false), "WebKit other than Safari is walked");
    }

    #[test]
    fn refusals_name_the_app_with_its_bundle_id_in_parentheses() {
        let reason = denied_app("Visual Studio Code", "com.microsoft.VSCode", false, false).unwrap();
        assert!(reason.starts_with("Visual Studio Code (com.microsoft.VSCode) runs commands;"), "{reason}");
        assert!(denied_app("Screen Sharing", "com.apple.ScreenSharing", false, false).unwrap().starts_with("Screen Sharing (com.apple.ScreenSharing) controls"));
        assert!(denied_app("1Password", "com.1password.1password", false, true).unwrap().starts_with("1Password (com.1password.1password) is protected"));
        assert!(denied("com.apple.Terminal", false, false).unwrap().starts_with("com.apple.Terminal runs commands"), "no name known: the bundle id");
    }

    #[test]
    fn app_queries_are_not_paths() {
        assert!(app_query("TextEdit").is_ok());
        assert!(app_query("com.apple.TextEdit").is_ok());
        assert!(app_query("Visual Studio Code").is_ok());
        for bad in ["/Applications/Calculator.app", "../evil", "a/b", "x..y"] {
            assert!(app_query(bad).is_err(), "{bad}");
        }
    }
}

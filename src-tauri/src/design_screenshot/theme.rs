//! Capture theme inference: root CSS variables, colors, compositing and the authored-theme palette.
use super::*;

/// Split CSS outside of functions and strings, where delimiters are ordinary content.
pub(super) fn css_parts(css: &str, separator: impl Fn(char) -> bool) -> impl Iterator<Item = &str> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote, mut escaped) = (0, 0usize, None, false);
    for (offset, character) in css.char_indices() {
        if escaped {
            escaped = false;
        } else if character == '\\' {
            escaped = true;
        } else if let Some(delimiter) = quote {
            if character == delimiter {
                quote = None;
            }
        } else {
            match character {
                '\'' | '"' => quote = Some(character),
                '(' | '[' => depth += 1,
                ')' | ']' => depth = depth.saturating_sub(1),
                _ if depth == 0 && separator(character) => {
                    parts.push(&css[start..offset]);
                    start = offset + character.len_utf8();
                }
                _ => {}
            }
        }
    }
    parts.push(&css[start..]);
    parts.into_iter()
}

pub(super) type CssSpecificity = [u32; 3];
pub(super) type CssPriority = (bool, CssSpecificity);
pub(super) type Rgba = ([f64; 3], f64);

pub(super) const TRANSPARENT: Rgba = ([0.0; 3], 0.0);

#[derive(Default)]
pub(super) struct RootTheme {
    pub(super) background: Option<(CssPriority, String, bool)>,
    pub(super) background_hint: Option<(CssPriority, Rgba)>,
    pub(super) scheme: Option<(CssPriority, &'static str)>,
    pub(super) variables: HashMap<String, (CssPriority, String)>,
}

pub(super) fn color_scheme(value: &str) -> Option<&'static str> {
    ["normal", "light", "dark"].into_iter().find(|scheme| {
        value
            .split_ascii_whitespace()
            .any(|word| word.eq_ignore_ascii_case(scheme))
    })
}

pub(super) fn css_number(value: &str, percent_scale: f64) -> Option<f64> {
    let number = if let Some(percent) = value.strip_suffix('%') {
        percent.parse::<f64>().ok()? * percent_scale / 100.0
    } else {
        value.parse::<f64>().ok()?
    };
    number.is_finite().then_some(number)
}

pub(super) fn css_angle(value: &str) -> Option<f64> {
    let radians = [
        ("deg", std::f64::consts::PI / 180.0),
        ("grad", std::f64::consts::PI / 200.0),
        ("rad", 1.0),
        ("turn", std::f64::consts::TAU),
    ]
    .into_iter()
    .find_map(|(unit, scale)| {
        let value = value.strip_suffix(unit)?;
        Some(css_number(value, 1.0)? * scale)
    })
    .or_else(|| Some(css_number(value, 1.0)?.to_radians()))?;
    radians.is_finite().then_some(radians)
}

pub(super) fn oklab_rgb(lightness: f64, a: f64, b: f64) -> [f64; 3] {
    let l = (lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m = (lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s = (lightness - 0.0894841775 * a - 1.2914855480 * b).powi(3);
    [
        4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
        -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
        -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s,
    ]
    .map(|linear| {
        let linear = linear.clamp(0.0, 1.0);
        if linear <= 0.0031308 {
            12.92 * linear
        } else {
            1.055 * linear.powf(1.0 / 2.4) - 0.055
        }
    })
}

pub(super) fn parse_rgba(value: &str) -> Option<Rgba> {
    let value = value.trim();
    if value == "transparent" {
        return Some(TRANSPARENT);
    }
    if let Some(rgb) = audit::parse_color(value) {
        return Some((rgb, 1.0));
    }
    if let Some(hex) = value.strip_prefix('#') {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let (rgb, alpha) = match hex.len() {
            4 => (&value[..4], u8::from_str_radix(&hex[3..], 16).ok()? * 17),
            8 => (&value[..7], u8::from_str_radix(&hex[6..], 16).ok()?),
            _ => return None,
        };
        return Some((audit::parse_color(rgb)?, f64::from(alpha) / 255.0));
    }
    let (kind, args) = value.split_once('(')?;
    let args = args.strip_suffix(')')?.replace([',', '/'], " ");
    let mut parts = args.split_ascii_whitespace();
    let channels = [parts.next()?, parts.next()?, parts.next()?];
    let alpha = parts
        .next()
        .map_or(Some(1.0), |value| css_number(value, 1.0))?
        .clamp(0.0, 1.0);
    if parts.next().is_some() {
        return None;
    }
    let rgb = match kind {
        "rgb" | "rgba" | "hsl" | "hsla" => {
            audit::parse_color(&format!("{kind}({})", channels.join(" ")))?
        }
        "oklab" | "oklch" => {
            let lightness = css_number(channels[0], 1.0)?.clamp(0.0, 1.0);
            let second = css_number(channels[1], 0.4)?;
            let (a, b) = if kind == "oklch" {
                let (sin, cos) = css_angle(channels[2])?.sin_cos();
                (second.max(0.0) * cos, second.max(0.0) * sin)
            } else {
                (second, css_number(channels[2], 0.4)?)
            };
            oklab_rgb(lightness, a, b)
        }
        _ => return None,
    };
    rgb.iter()
        .all(|channel| channel.is_finite())
        .then_some((rgb, alpha))
}

pub(super) fn background_color(value: &str, shorthand: bool) -> Option<Rgba> {
    let value = value.to_ascii_lowercase();
    let mut parts = css_parts(&value, |character| {
        shorthand && (character.is_ascii_whitespace() || matches!(character, ',' | '/'))
    });
    let color = parts.find_map(parse_rgba);
    color.or_else(|| {
        let resets = matches!(value.as_str(), "initial" | "unset")
            || shorthand
                && value.split_ascii_whitespace().any(|part| {
                    part == "none" || part.starts_with("url(") || part.contains("-gradient(")
                });
        resets.then_some(TRANSPARENT)
    })
}

pub(super) static CSS_VAR: LazyLock<regex::Regex> =
    LazyLock::new(|| audit::re(r#"(?i)"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|var\("#));
pub(super) const MAX_THEME_VALUE: usize = 16 * 1024;
pub(super) const MAX_VAR_DEPTH: usize = 32;

pub(super) fn resolve_vars(
    value: &str,
    lookup: &mut dyn FnMut(&str) -> Option<String>,
    depth: usize,
) -> Option<String> {
    if depth >= MAX_VAR_DEPTH || value.len() > MAX_THEME_VALUE {
        return None;
    }
    let mut output = String::new();
    let mut end = 0;
    for token in CSS_VAR.find_iter(value) {
        let start = token.start();
        if start < end
            || token.as_str().starts_with(['"', '\''])
            || value[..start].chars().next_back().is_some_and(|before| {
                before.is_alphanumeric() || matches!(before, '_' | '-' | '\\')
            })
        {
            continue;
        }
        let from = token.end();
        let (mut nesting, mut quote, mut escaped) = (1, None, false);
        let close = value[from..]
            .char_indices()
            .find_map(|(offset, character)| {
                if escaped {
                    escaped = false;
                } else if character == '\\' {
                    escaped = true;
                } else if let Some(delimiter) = quote {
                    if character == delimiter {
                        quote = None;
                    }
                } else {
                    match character {
                        '\'' | '"' => quote = Some(character),
                        '(' => nesting += 1,
                        ')' => nesting -= 1,
                        _ => {}
                    }
                }
                (nesting == 0).then_some(from + offset)
            })?;
        let args = &value[from..close];
        let (name, fallback) = match args.split_once(',') {
            Some((name, fallback)) => (name.trim(), Some(fallback.trim())),
            None => (args.trim(), None),
        };
        if !name.starts_with("--") || name.len() <= 2 || name.contains(char::is_whitespace) {
            return None;
        }
        let primary = lookup(name);
        // A reference in a fallback still participates in custom-property cycles.
        let fallback = fallback.and_then(|value| resolve_vars(value, lookup, depth + 1));
        let replacement = primary.or(fallback)?;
        if output.len() + start - end + replacement.len() > MAX_THEME_VALUE {
            return None;
        }
        output.push_str(&value[end..start]);
        output.push_str(&replacement);
        end = close + 1;
    }
    if output.len() + value.len() - end > MAX_THEME_VALUE {
        return None;
    }
    output.push_str(&value[end..]);
    Some(output)
}

pub(super) struct RootVariables<'a> {
    pub(super) root: &'a RootTheme,
    pub(super) inherited: &'a mut dyn FnMut(&str) -> Option<String>,
    pub(super) active: Vec<String>,
    pub(super) cyclic: HashSet<String>,
    pub(super) cache: HashMap<String, Option<String>>,
    pub(super) remaining: usize,
}

impl<'a> RootVariables<'a> {
    pub(super) fn new(root: &'a RootTheme, inherited: &'a mut dyn FnMut(&str) -> Option<String>) -> Self {
        Self {
            root,
            inherited,
            active: Vec::new(),
            cyclic: HashSet::new(),
            cache: HashMap::new(),
            remaining: MAX_THEME_VALUE * 8,
        }
    }

    pub(super) fn get(&mut self, name: &str) -> Option<String> {
        let Some((_, value)) = self.root.variables.get(name) else {
            return (self.inherited)(name);
        };
        if let Some(cached) = self.cache.get(name) {
            return cached.clone();
        }
        if let Some(cycle) = self.active.iter().position(|active| active == name) {
            self.cyclic.extend(self.active[cycle..].iter().cloned());
            return None;
        }
        if self.active.len() >= MAX_VAR_DEPTH || self.remaining < value.len() {
            return None;
        }
        self.remaining -= value.len();
        self.active.push(name.into());
        let resolved = match value.as_str() {
            "inherit" | "unset" => (self.inherited)(name),
            "initial" | "revert" | "revert-layer" => None,
            _ => resolve_vars(value, &mut |name| self.get(name), 0),
        };
        self.active.pop();
        let resolved =
            resolved.filter(|value| self.remaining >= value.len() && !self.cyclic.contains(name));
        self.remaining -= resolved.as_ref().map_or(0, String::len);
        self.cache.insert(name.into(), resolved.clone());
        resolved
    }
}

impl RootTheme {
    pub(super) fn apply(&mut self, declarations: &str, specificity: CssSpecificity) {
        static IMPORTANT: LazyLock<regex::Regex> =
            LazyLock::new(|| audit::re(r"(?i)!\s*important\s*$"));
        for declaration in css_parts(declarations, |character| character == ';') {
            let Some((property, raw)) = declaration.split_once(':') else {
                continue;
            };
            let property = property.trim();
            let priority = (IMPORTANT.is_match(raw), specificity);
            let cleaned = IMPORTANT.replace(raw, "");
            let value = cleaned.trim();
            if property.starts_with("--") {
                if self
                    .variables
                    .get(property)
                    .is_none_or(|(old, _)| *old <= priority)
                {
                    self.variables
                        .insert(property.into(), (priority, value.into()));
                }
                continue;
            }
            match property.to_ascii_lowercase().as_str() {
                "background-color" | "background" => {
                    let shorthand = property.eq_ignore_ascii_case("background");
                    let color = background_color(value, shorthand);
                    if let Some(color) = color {
                        if self.background_hint.is_none_or(|(old, _)| old <= priority) {
                            self.background_hint = Some((priority, color));
                        }
                    }
                    if (color.is_some() || value.to_ascii_lowercase().contains("var("))
                        && self
                            .background
                            .as_ref()
                            .is_none_or(|(old, _, _)| *old <= priority)
                    {
                        self.background = Some((priority, value.into(), shorthand));
                    }
                }
                "color-scheme" if self.scheme.is_none_or(|(old, _)| old <= priority) => {
                    if let Some(scheme) = color_scheme(value) {
                        self.scheme = Some((priority, scheme));
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn background(&self, variables: &mut RootVariables<'_>) -> Option<Rgba> {
        let (_, value, shorthand) = self.background.as_ref()?;
        resolve_vars(value, &mut |name| variables.get(name), 0)
            .and_then(|value| background_color(&value, *shorthand))
            .or_else(|| self.background_hint.map(|(_, color)| color))
    }
}

pub(super) struct ThemeElement {
    pub(super) tag: &'static str,
    pub(super) id: String,
    pub(super) classes: HashSet<String>,
}

impl ThemeElement {
    pub(super) fn specificity(&self, selector: &str) -> Option<CssSpecificity> {
        let mut parts = selector.split_inclusive(['.', '#', ':']);
        let first = parts.next()?;
        let modifier = |part: &str| {
            part.chars()
                .next_back()
                .filter(|c| matches!(c, '.' | '#' | ':'))
        };
        let mut next = modifier(first);
        let tag = first.trim_end_matches(['.', '#', ':']);
        let tags = match tag {
            "" | "*" => 0,
            tag if tag.eq_ignore_ascii_case(self.tag) => 1,
            _ => return None,
        };
        let mut ids = 0;
        let mut classes = 0;
        for part in parts {
            let name = part.trim_end_matches(['.', '#', ':']);
            match next {
                Some('.') if self.classes.contains(name) => classes += 1,
                Some('#') if self.id == name => ids += 1,
                Some(':') if self.tag == "html" && name.eq_ignore_ascii_case("root") => {
                    classes += 1
                }
                _ => return None,
            }
            next = modifier(part);
        }
        next.is_none().then_some([ids, classes, tags])
    }
}

pub(super) fn apply_theme_rules(
    css: &str,
    html_el: &ThemeElement,
    body_el: &ThemeElement,
    root: &mut RootTheme,
    body: &mut RootTheme,
) {
    for rule in audit::source_blocks(css, false)
        .into_iter()
        .filter(|rule| rule.depth == 0)
    {
        let (mut root_specificity, mut body_specificity) = (None, None);
        for selector in css_parts(&rule.header, |character| character == ',') {
            let selector = selector.trim();
            if selector.is_empty() {
                continue;
            }
            let selector = selector.replace('>', " > ");
            let parts: Vec<_> = selector.split_ascii_whitespace().collect();
            match parts.as_slice() {
                [part] => {
                    root_specificity = root_specificity.max(html_el.specificity(part));
                    body_specificity = body_specificity.max(body_el.specificity(part));
                }
                [parent, child] | [parent, ">", child] => {
                    if let Some(specificity) = html_el
                        .specificity(parent)
                        .zip(body_el.specificity(child))
                        .map(|(parent, child)| std::array::from_fn(|i| parent[i] + child[i]))
                    {
                        body_specificity = body_specificity.max(Some(specificity));
                    }
                }
                _ => {}
            }
        }
        if let Some(specificity) = root_specificity {
            root.apply(&rule.body, specificity);
        }
        if let Some(specificity) = body_specificity {
            body.apply(&rule.body, specificity);
        }
    }
}

pub(super) fn composite((color, alpha): Rgba, backing: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|channel| color[channel] * alpha + backing[channel] * (1.0 - alpha))
}

#[derive(Clone, Copy)]
pub(super) enum CaptureTheme {
    Explicit(&'static str),
    Automatic(&'static str),
}

impl CaptureTheme {
    pub(super) fn scheme(self) -> &'static str {
        match self {
            Self::Explicit(scheme) | Self::Automatic(scheme) => scheme,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct ThemePalette {
    pub(super) light: [f64; 3],
    pub(super) dark: [f64; 3],
}

impl ThemePalette {
    pub(super) fn from_tokens(tokens: &str) -> Self {
        let mut shared = RootTheme::default();
        let mut light = RootTheme::default();
        let mut dark = RootTheme::default();
        for rule in audit::source_blocks(tokens, false)
            .into_iter()
            .filter(|rule| rule.depth == 0)
        {
            for selector in css_parts(&rule.header, |character| character == ',') {
                let selector = selector.trim();
                if matches!(selector, ":root" | "html" | "*") {
                    shared.apply(&rule.body, [0, 1, 0]);
                } else if let Some(theme) = selector
                    .strip_prefix("[data-theme=")
                    .and_then(|selector| selector.strip_suffix(']'))
                {
                    let scoped = match theme.trim_matches(['"', '\'']) {
                        "light" => &mut light,
                        "dark" => &mut dark,
                        _ => continue,
                    };
                    scoped.apply(&rule.body, [0, 1, 0]);
                }
            }
        }
        let color = |mut scoped: RootTheme, fallback| {
            if !scoped.variables.contains_key("--color-text") {
                return fallback;
            }
            for (name, declaration) in &shared.variables {
                scoped
                    .variables
                    .entry(name.clone())
                    .or_insert_with(|| declaration.clone());
            }
            let mut no_parent = |_: &str| None;
            RootVariables::new(&scoped, &mut no_parent)
                .get("--color-text")
                .and_then(|value| parse_rgba(&value.to_ascii_lowercase()))
                .map_or(fallback, |(rgb, _)| rgb)
        };
        Self {
            light: color(light, [17.0 / 255.0, 24.0 / 255.0, 39.0 / 255.0]),
            dark: color(dark, [249.0 / 255.0, 250.0 / 255.0, 251.0 / 255.0]),
        }
    }

    pub(super) fn for_background(self, rgb: [f64; 3]) -> &'static str {
        if audit::contrast(rgb, self.dark) > audit::contrast(rgb, self.light) {
            "dark"
        } else {
            "light"
        }
    }
}

pub(super) fn infer_authored_theme(
    html: &str,
    sanitized: &str,
    nodes: &[audit::Element],
    tokens: &str,
    palette: ThemePalette,
) -> CaptureTheme {
    let shell = |tag: &str, attribute| {
        nodes.iter().find(|node| node.tag == tag).and_then(|node| {
            tag_attr_values(sanitized, node.start, |name| name == attribute)
                .into_iter()
                .next()
                .map(|(_, value)| value)
        })
    };
    let declared = |value: &str| -> Option<&'static str> {
        ["light", "dark"]
            .into_iter()
            .find(|theme| value.trim().eq_ignore_ascii_case(theme))
    };
    for tag in ["html", "body"] {
        if let Some(theme) = shell(tag, "data-theme").as_deref().and_then(declared) {
            return CaptureTheme::Explicit(theme);
        }
    }
    let mut meta_scheme = None;
    for meta in audit::elements(html)
        .into_iter()
        .filter(|node| node.tag == "meta")
    {
        let name = audit::attr(&meta.attrs, "name").unwrap_or_default();
        let content = audit::attr(&meta.attrs, "content").unwrap_or_default();
        if name.eq_ignore_ascii_case("artboard-theme") {
            if let Some(theme) = declared(&content) {
                return CaptureTheme::Explicit(theme);
            }
        } else if name.eq_ignore_ascii_case("color-scheme") && meta_scheme.is_none() {
            meta_scheme = color_scheme(&content);
        }
    }
    let element = |tag| ThemeElement {
        tag,
        id: shell(tag, "id").unwrap_or_default(),
        classes: shell(tag, "class")
            .unwrap_or_default()
            .split_ascii_whitespace()
            .map(str::to_owned)
            .collect(),
    };
    let (html_el, body_el) = (element("html"), element("body"));
    let (mut root, mut body) = (RootTheme::default(), RootTheme::default());
    apply_theme_rules(tokens, &html_el, &body_el, &mut root, &mut body);
    for sheet in style_blocks(sanitized) {
        apply_theme_rules(
            &sanitized[sheet.css],
            &html_el,
            &body_el,
            &mut root,
            &mut body,
        );
    }
    let inline = [u32::MAX, 0, 0];
    root.apply(&shell("html", "style").unwrap_or_default(), inline);
    body.apply(&shell("body", "style").unwrap_or_default(), inline);

    let mut no_parent = |_: &str| None;
    let mut root_vars = RootVariables::new(&root, &mut no_parent);
    let root_color = root.background(&mut root_vars);
    let mut inherit = |name: &str| root_vars.get(name);
    let mut body_vars = RootVariables::new(&body, &mut inherit);
    let body_color = body.background(&mut body_vars);
    if root_color.is_some_and(|(_, alpha)| alpha > 0.0)
        || body_color.is_some_and(|(_, alpha)| alpha > 0.0)
    {
        let paper = composite(root_color.unwrap_or(TRANSPARENT), [1.0; 3]);
        let rgb = composite(body_color.unwrap_or(TRANSPARENT), paper);
        return CaptureTheme::Automatic(palette.for_background(rgb));
    }
    CaptureTheme::Automatic(
        body.scheme
            .or(root.scheme)
            .map(|(_, scheme)| scheme)
            .or(meta_scheme)
            .filter(|scheme| *scheme == "dark")
            .unwrap_or("light"),
    )
}

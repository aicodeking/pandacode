//! Compact Generative UI schema guide sent in lead task instructions.
//!
//! Kept single-line (after the leading paragraph break), ASCII-only and free of double quotes so
//! JSON request encoding adds no escape expansion while still naming every renderer view type,
//! field, non-obvious enum and declarative `custom` attribute from `src/generative-ui-components.ts`.

#[cfg(test)]
pub(crate) const MAX_BYTES: usize = 1312;

/// Replies may carry generative UI blocks that PandaCode draws in the thread.
pub(crate) const GENERATIVE_UI: &str = concat!(
    "\n\nGenerative UI: fences chart|svg|html(no JS)|ui {type};mermaid=labelled source;md text;clicks/forms->composer;no remote URLs;JS:pandacode_preview_file:",
    "markdown(text)",
    "callout(tone info|success|warning|danger|note,title,body)",
    "card(title,body,footer,actions,children)",
    "stats(items[{label,value,delta,trend,hint,spark}])",
    "table(title,columns[{label,key,align}],rows,sortable)",
    "chart(chart bar|line|pie|area|sparkline,title,labels,series[{name,values}])",
    "progress(label,value,max,note)",
    "plan|steps|timeline(title,summary,items[{title,detail,status done|active|pending|error|skipped,time}],actions)",
    "checklist(title,items[{text,done}])",
    "tabs|accordion(items[{label,body,children,open}])",
    "tree(title,paths|items[{name,note,status,children}])",
    "diff(file,diff)",
    "code(file,language,code)",
    "terminal(command,output,exitCode)",
    "compare(title,items[{title,pros,cons,verdict}])",
    "gallery(images[{path,caption}])",
    "actions(label,buttons[{label,prompt,tone}])",
    "chips(label,options[{label,prompt}])",
    "followups(label,items[{label,prompt}]) :codex-followup[Label]{prompt=...} (double-quote prompt)",
    "form(title,fields[{name,label,type text|textarea|number|select|checkbox,options,placeholder,value,required}],submit,prompt {name})",
    "stack|grid(columns,children)",
    "design-board(board,valid,error)",
    "custom(html,css,state,height;data-ui-prompt|toggle=#id|tab|panel|set=k=v|bind)",
);

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeSet, HashSet};

    const COMPONENTS_TS: &str = include_str!("../../src/generative-ui-components.ts");

    fn ident_tokens(text: &str) -> HashSet<&str> {
        text.split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .filter(|part| part.as_bytes().first().is_some_and(u8::is_ascii_alphabetic))
            .collect()
    }

    fn extract_view_types(ts: &str) -> BTreeSet<&str> {
        let marker = "export const VIEW_TYPES = [";
        let rest = &ts[ts.find(marker).expect("VIEW_TYPES export") + marker.len()..];
        let list = &rest[..rest.find("] as const;").expect("VIEW_TYPES end")];
        let mut out: BTreeSet<&str> = list
            .split('\'')
            .skip(1)
            .step_by(2)
            .collect();
        out.insert("followups");
        out
    }

    fn extract_canonical_fields(ts: &str) -> BTreeSet<&str> {
        let start = ts.find("type Tone =").expect("schema start");
        let end = ts[start..]
            .find("| { type: 'unknown'")
            .expect("unknown variant")
            + start;
        let section = &ts[start..end];
        let bytes = section.as_bytes();
        let mut fields: BTreeSet<&str> = BTreeSet::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i].is_ascii_alphabetic()
                && (i == 0 || matches!(bytes[i - 1], b' ' | b'{'))
            {
                let from = i;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                let rest = &section[i..];
                if rest.starts_with(':') || rest.starts_with("?:") {
                    fields.insert(&section[from..i]);
                }
            } else {
                i += 1;
            }
        }
        assert!(ts.contains("treeFromPaths(list(raw.paths"), "tree paths input");
        assert!(ts.contains("column.key"), "table column key input");
        fields.insert("paths");
        fields.insert("key");
        fields
    }

    fn extract_custom_data_attrs(ts: &str) -> BTreeSet<&str> {
        let custom = &ts[ts.find("async function custom(").expect("custom renderer")..];
        let prefix = "data-ui-";
        let mut attrs = BTreeSet::new();
        let mut rest = custom;
        while let Some(pos) = rest.find(prefix) {
            rest = &rest[pos + prefix.len()..];
            let len = rest
                .bytes()
                .take_while(u8::is_ascii_lowercase)
                .count();
            if len > 0 {
                attrs.insert(&rest[..len]);
            }
        }
        attrs
    }

    #[test]
    fn stays_within_byte_budget_and_json_clean() {
        assert!(
            GENERATIVE_UI.len() <= MAX_BYTES,
            "GENERATIVE_UI is {} B (cap {MAX_BYTES} B)",
            GENERATIVE_UI.len()
        );
        assert!(GENERATIVE_UI.starts_with("\n\nGenerative UI: "));
        assert!(GENERATIVE_UI.is_ascii(), "avoid multi-byte UTF-8 in system prompt");
        assert!(!GENERATIVE_UI.contains('"'), "avoid JSON quote-escaping inflation");
        assert!(
            !GENERATIVE_UI[2..].contains('\n'),
            "avoid internal newlines that double to \\n in JSON requests"
        );
    }

    #[test]
    fn covers_every_renderer_type_field_and_custom_attribute() {
        let present = ident_tokens(GENERATIVE_UI);
        let types = extract_view_types(COMPONENTS_TS);
        assert!(types.len() >= 26, "expected at least 26 view types, got {}", types.len());
        for view_type in &types {
            let covered = if view_type.contains('-') {
                GENERATIVE_UI.contains(view_type)
            } else {
                present.contains(view_type)
            };
            assert!(
                covered,
                "GENERATIVE_UI is missing renderer view type `{view_type}`"
            );
        }

        let fields = extract_canonical_fields(COMPONENTS_TS);
        assert!(fields.len() >= 58, "expected at least 58 canonical fields, got {}", fields.len());
        for field in &fields {
            assert!(
                present.contains(field),
                "GENERATIVE_UI is missing renderer field `{field}`"
            );
        }

        let custom_tail = &GENERATIVE_UI[GENERATIVE_UI.find("custom(").expect("custom clause")..];
        assert!(custom_tail.contains("data-ui-prompt"));
        let custom_tokens = ident_tokens(custom_tail);
        let attrs = extract_custom_data_attrs(COMPONENTS_TS);
        assert_eq!(
            attrs,
            BTreeSet::from(["bind", "panel", "prompt", "set", "tab", "toggle"])
        );
        for attr in attrs {
            assert!(
                custom_tokens.contains(attr),
                "GENERATIVE_UI custom() is missing data-ui-{attr}"
            );
        }

        for required in [
            "info|success|warning|danger|note",
            "bar|line|pie|area|sparkline",
            "done|active|pending|error|skipped",
            "text|textarea|number|select|checkbox",
            "pandacode_preview_file",
            "mermaid=labelled source",
            "chips(label,options[{label,prompt}])",
            "followups(label,items[{label,prompt}])",
            ":codex-followup[Label]{prompt=...} (double-quote prompt)",
            "toggle=#id",
        ] {
            assert!(GENERATIVE_UI.contains(required), "missing `{required}`");
        }
    }
}

//! Portable wire schemas; handlers retain the full catalog.
use serde_json::{json, Value};

const OMIT: &[&str] = &["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "minLength", "maxLength", "minItems", "maxItems", "pattern", "format", "default", "examples", "additionalProperties", "$schema", "$id", "title"];

fn append(map: &mut serde_json::Map<String, Value>, text: String) {
    let old = map.get("description").and_then(Value::as_str).unwrap_or_default();
    map.insert("description".into(), json!(if old.is_empty() { text } else { format!("{old} {text}") }));
}

fn project(value: &Value, depth: usize) -> Value {
    if depth > 24 { return value.clone(); }
    let Some(source) = value.as_object() else { return value.clone(); };
    let mut map = source.clone();
    for name in OMIT { map.remove(*name); }
    if let Some(choices) = source.get("enum").and_then(Value::as_array).filter(|v| v.len() > 4) {
        map.remove("enum");
        map.insert("type".into(), json!("string"));
        append(&mut map, format!("One of: {}.", choices.iter().map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string())).collect::<Vec<_>>().join(", ")));
    }
    if source.get("type") == Some(&json!("array")) {
        if let Some(props) = source.get("items").and_then(|v| v.get("properties")).and_then(Value::as_object) {
            let required = source["items"]["required"].as_array();
            let is_required = |name: &str| required.is_some_and(|r| r.iter().any(|v| v.as_str() == Some(name)));
            let names = props.keys().filter(|k| is_required(k)).map(|k| format!("{k} (required)")).chain(props.keys().filter(|k| !is_required(k)).cloned()).collect::<Vec<_>>();
            map.insert("items".into(), json!({"type":"string"}));
            append(&mut map, format!("Items: {}.", names.join(", ")));
        }
    }
    for (name, child) in &mut map {
        if name == "properties" {
            if let Some(props) = child.as_object_mut() {
                for schema in props.values_mut() { *schema = project(schema, depth + 1); }
            }
        } else if name != "enum" && name != "required" {
            *child = match child.as_array() {
                Some(values) => Value::Array(values.iter().map(|v| project(v, depth + 1)).collect()),
                None => project(child, depth + 1),
            };
        }
    }
    Value::Object(map)
}

pub(super) fn portable_tools(tools: &[Value]) -> (Vec<Value>, Vec<String>) {
    let mut changed = Vec::new();
    let tools = tools.iter().map(|tool| {
        let mut next = tool.clone();
        if let Some(schema) = tool.get("inputSchema") {
            let mut projected = project(schema, 0);
            if tool["name"] == "pandacode_dispatch_workers"
                && schema["properties"]["assignments"]["items"]["type"] == "object"
                && projected["properties"]["assignments"]["items"]["type"] == "string"
            {
                if let Some(assignments) = projected["properties"]["assignments"].as_object_mut() {
                    append(assignments, "Each item is a JSON-encoded object.".into());
                }
            }
            if projected != *schema { changed.push(tool["name"].as_str().unwrap_or_default().to_owned()); }
            next["inputSchema"] = projected;
        }
        next
    }).collect();
    (tools, changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dispatch_has_no_unsupported_constructs() {
        let s = json!({"type":"string","minLength":1});
        let input = json!({"type":"object","required":["assignments"],"properties":{"assignments":{"type":"array","items":{"type":"object","required":["key","name","prompt","files"],"properties":{"key":s,"name":s,"prompt":s,"files":{"type":"array","items":s,"maxItems":50},"provider":s,"model":s,"profileId":s,"reasoningEffort":s,"dependsOn":{"type":"array","items":s},"readOnly":{"type":"boolean"}}}}}});
        fn check(v: &Value) {
            if let Some(map) = v.as_object() {
                for name in OMIT { assert!(!map.contains_key(*name)); }
                assert!(v["enum"].as_array().is_none_or(|a| a.len() <= 4));
                assert!(!(v["type"] == "array" && v["items"].get("properties").is_some()));
                for child in map.values() { check(child); }
            }
        }
        let result = project(&input, 0);
        check(&result);
        assert_eq!(result["required"], input["required"]);
        assert_eq!(project(&input, 25), input);
    }
    #[test]
    fn dispatch_describes_how_to_encode_assignment_items() {
        let full = json!({"name":"pandacode_dispatch_workers","inputSchema":{"type":"object","properties":{
            "assignments":{"type":"array","items":{"type":"object","required":["key"],"properties":{"key":{"type":"string"}}}}
        }} });
        let (portable, _) = portable_tools(std::slice::from_ref(&full));
        let items = |tool: &Value| tool["inputSchema"]["properties"]["assignments"]["items"]["type"].clone();
        assert_eq!(items(&full), "object");
        assert_eq!(items(&portable[0]), "string");
        let description = portable[0]["inputSchema"]["properties"]["assignments"]["description"].as_str().unwrap();
        assert!(description.contains("JSON-encoded object") && description.contains("key (required)"));
    }

    /// The constructs `agy` cannot translate, on the shapes of the tools it dropped.
    #[test]
    fn every_dropped_shape_clears_the_unsupported_set() {
        let int = json!({"type":"integer"});
        let unit = json!({"type":"number","minimum":0,"maximum":1});
        let tool = |schema: Value| json!({"name":"t","inputSchema":schema});
        let shapes = vec![
            tool(json!({"type":"object","properties":{"annotations":{"type":"array","maxItems":24,"items":{"type":"object","required":["type","x","y"],"properties":{"type":unit,"x":unit,"y":unit}}}}})),
            tool(json!({"type":"object","properties":{"button":{"type":"string","enum":["home","lock","side-button","siri","apple-pay","back","recents"]}}})),
            tool(json!({"type":"object","properties":{"action":{"type":"string","enum":["create","start","stop","suspend","delete","show","install_desktop"]}}})),
            tool(json!({"type":"object","properties":{"paths":{"type":"array","items":{"type":"string","minLength":1,"maxLength":4096},"maxItems":200}}})),
            tool(json!({"type":"object","properties":{"assignments":{"type":"array","items":{"type":"object","required":["key"],"properties":{"key":{"type":"string"},"dependsOn":{"type":"array","items":{"type":"string"}}}}}}})),
            tool(json!({"type":"object","properties":{"days":{"type":"array","items":{"type":"integer","minimum":0,"maximum":6}}}})),
            tool(json!({"type":"object","properties":{"intervalMinutes":int,"at":{"type":"string","maxLength":40}}})),
        ];
        for shape in &shapes {
            let projected = project(&shape["inputSchema"], 0);
            fn check(v: &Value) {
                if let Some(map) = v.as_object() {
                    for name in OMIT { assert!(!map.contains_key(*name), "{name} survived: {v}"); }
                    assert!(v["enum"].as_array().is_none_or(|a| a.len() <= 4), "long enum survived: {v}");
                    assert!(!(v["type"] == "array" && v["items"].get("properties").is_some()), "array of objects survived: {v}");
                    for child in map.values() { check(child); }
                }
            }
            check(&projected);
        }
    }
    #[test]
    fn projection_preserves_contract_and_is_idempotent() {
        let mut schema = json!({"type":"object","required":["mode","jobs"],"properties":{"mode":{"enum":["a","b","c","d","e"]},"small":{"enum":["d","c","b","a"]},"jobs":{"type":"array","items":{"type":"object","required":["prompt"],"properties":{"prompt":{"type":"string"},"other":{"type":"number"}}}}}});
        for name in OMIT { schema[*name] = json!(1); }
        let original = schema.clone();
        let tools = vec![json!({"name":"pandacode_dispatch_workers","inputSchema":schema})];
        let (out, names) = portable_tools(&tools);
        assert_eq!(names, ["pandacode_dispatch_workers"]);
        let result = &out[0]["inputSchema"];
        for name in OMIT { assert!(result.get(*name).is_none()); }
        assert_eq!(result["required"], original["required"]);
        assert_eq!(result["properties"]["small"], original["properties"]["small"]);
        assert_eq!(result["properties"]["mode"], json!({"type":"string","description":"One of: a, b, c, d, e."}));
        assert_eq!(result["properties"]["jobs"]["items"], json!({"type":"string"}));
        assert_eq!(result["properties"]["jobs"]["description"], "Items: prompt (required), other.");
        assert_eq!(portable_tools(&out), (out.clone(), vec![]));
        assert_eq!(tools[0]["inputSchema"], original);
    }
}

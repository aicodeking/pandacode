use super::*;

pub(super) fn host_specs(host: &ToolHost) -> impl Iterator<Item = &Value> {
    host.tools
        .iter()
        .flat_map(|spec| match spec["tools"].as_array() {
            Some(children) if spec["type"] == "namespace" => children.as_slice(),
            _ => std::slice::from_ref(spec),
        })
}

pub(super) fn add_host_definitions(
    definitions: &mut Vec<Value>,
    host: Option<&ToolHost>,
    limits: TurnLimits,
    required_message_bytes: usize,
) -> Result<()> {
    const REQUIRED_TEAM_TOOLS: &[(&str, &str)] = &[
        (
            "pandacode_dispatch_workers",
            "Dispatch assignments. dependsOn takes worker IDs.",
        ),
        (
            "pandacode_finish_team",
            "Finish after checking settled workers.",
        ),
        ("pandacode_list_workers", "List worker statuses."),
        (
            "pandacode_followup_worker",
            "Ask a settled worker to continue.",
        ),
        ("pandacode_cancel_worker", "Stop an active worker."),
        (
            "pandacode_read_worker",
            "Read a worker result or checkpoint.",
        ),
        ("pandacode_send_team_message", "Message a teammate."),
        (
            "pandacode_read_team_mailbox",
            "Read messages. Continue with afterId=nextCursor, offset=nextOffset, and offsetId.",
        ),
        ("pandacode_team_notes", "Get, set or list shared notes."),
        ("pandacode_checkpoint_worker", "Save a progress checkpoint."),
        (
            "pandacode_sub_workers",
            "List, read, follow up with or cancel your sub-workers.",
        ),
        (
            "pandacode_team_directory",
            "List teammates and file scopes.",
        ),
    ];
    let Some(host) = host else { return Ok(()) };
    let small = limits.context <= 8192;
    if small && host_specs(host).any(|spec| spec["name"].as_str().is_some_and(team_tool)) {
        for definition in definitions.iter_mut() {
            let description = match definition["function"]["name"]
                .as_str()
                .and_then(Tool::parse)
            {
                Some(Tool::Read) => "Read numbered lines.",
                Some(Tool::Write) => "Write a file.",
                Some(Tool::Edit) => "Replace one match.",
                Some(Tool::List) => "List a directory. Use . for root.",
                Some(Tool::Grep) => "Search for case-sensitive literal text.",
                Some(Tool::Command) => "Run a sandboxed shell command.",
                None => continue,
            };
            definition["function"]["description"] = json!(description);
        }
    }
    let input = limits.input_bytes();
    let required_cap = input.saturating_sub(required_message_bytes + 256);
    let optional_cap = (input * 35 / 100).min(required_cap);
    let mut used = message_bytes(definitions);
    let mut specs = host_specs(host).collect::<Vec<_>>();
    specs.sort_by_key(|spec| {
        REQUIRED_TEAM_TOOLS
            .iter()
            .position(|(name, _)| spec["name"] == *name)
            .unwrap_or(REQUIRED_TEAM_TOOLS.len())
    });
    for spec in specs {
        let name = spec["name"].as_str().unwrap_or_default();
        if !host_tool_name(name) || Tool::parse(name).is_some() {
            return Err("A PandaCode host tool has an invalid or conflicting name.".into());
        }
        if definitions
            .iter()
            .any(|entry| entry["function"]["name"] == name)
        {
            continue;
        }
        let team = REQUIRED_TEAM_TOOLS.iter().find(|(tool, _)| *tool == name);
        let mut parameters = spec["inputSchema"].clone();
        let original = spec["description"].as_str().unwrap_or_default();
        let description = if small {
            compact_schema(&mut parameters);
            team.map_or_else(
                || &original[..original.floor_char_boundary(original.len().min(96))],
                |(_, short)| short,
            )
        } else {
            original
        };
        let definition = json!({"type":"function", "function": {
            "name":name, "description":description, "parameters":parameters
        }});
        let bytes = definition.to_string().len() + 1;
        let cap = if team.is_some() {
            required_cap
        } else {
            optional_cap
        };
        if used + bytes <= cap {
            definitions.push(definition);
            used += bytes;
        } else if team.is_some() {
            return Err(
                "The prompt and required team tool schemas exceed this model's input budget."
                    .into(),
            );
        }
    }
    Ok(())
}

// Only visit schema nodes; a property itself may be named "description".
pub(super) fn compact_schema(schema: &mut Value) {
    let Some(object) = schema.as_object_mut() else {
        return;
    };
    object.remove("description");
    if let Some(properties) = object.get_mut("properties").and_then(Value::as_object_mut) {
        properties.values_mut().for_each(compact_schema);
    }
    for key in ["items", "additionalProperties"] {
        if let Some(schema) = object.get_mut(key) {
            compact_schema(schema);
        }
    }
    for key in ["anyOf", "oneOf", "allOf"] {
        if let Some(alternatives) = object.get_mut(key).and_then(Value::as_array_mut) {
            alternatives.iter_mut().for_each(compact_schema);
        }
    }
}

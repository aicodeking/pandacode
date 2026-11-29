//! Claude Code's `AskUserQuestion` tool. It arrives as a `can_use_tool` control
//! request, which only takes allow or deny, so the questions are shown through the
//! shared structured-input form and the answers go back in `updatedInput`, keyed by
//! question text, exactly as the Claude Agent SDK documents.
use super::*;

pub(super) const DISMISSED: &str = "The user dismissed the question without answering.";

/// The refusal sent when the questions cannot be shown, so Claude asks in its reply.
pub(super) fn deny(request_id: &Value, message: &str) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":request_id,"response":{"behavior":"deny","message":message}}})
}

impl Protocol {
    /// Turns an `AskUserQuestion` request into an `input_request` event. When the form
    /// cannot carry it (for example more than three questions) the call is denied with a
    /// note to ask in the reply.
    pub(super) fn claude_question(&mut self, value: &Value, step: &mut Step) {
        let request_id = &value["request_id"];
        let input = &value["request"]["input"];
        let questions: Vec<_> = input["questions"].as_array().into_iter().flatten().enumerate().map(|(index, q)| json!({
            "id":format!("q{}", index + 1),
            "header":q["header"],
            "question":q["question"],
            "multiSelect":q["multiSelect"] == true,
            // Claude always offers an "Other" answer.
            "isOther":true,
            "isSecret":false,
            "options":q["options"].as_array().map(|options| options.iter().map(|o| json!({"label":o["label"],"description":o["description"].as_str().unwrap_or("")})).collect::<Vec<_>>()),
        })).collect();
        let request = json!({"id":request_id,"method":"item/tool/requestUserInput","params":{"questions":questions}});
        match self.try_input_request(request, step) {
            // The tool's own input goes back with the answers, question text first.
            Ok(id) => self.inputs.get_mut(&id).unwrap()["claudeInput"] = input.clone(),
            Err(_) => step.write.push(deny(request_id, "Ask the user in your response; this UI could not show those questions.")),
        }
    }

    /// Validates the answers with the shared form rules and answers the tool call. An
    /// empty response is a dismissal and denies the call.
    pub(super) fn claude_user_input(&mut self, id: &str, response: Value) -> Result<Step, String> {
        let request = self.inputs.get(id).ok_or("This input request is no longer active")?;
        let result = host_inputs::answer(request, response)?;
        let request = self.inputs.remove(id).unwrap();
        let mut output = serde_json::Map::new();
        for (question_id, entry) in result["answers"].as_object().into_iter().flatten() {
            let question = request["params"]["questions"].as_array().into_iter().flatten().find(|q| q["id"] == question_id.as_str());
            let answers: Vec<&str> = entry["answers"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            output.insert(field(question.unwrap_or(&Value::Null), "question").to_owned(), json!(answers.join(", ")));
        }
        let frame = if output.is_empty() {
            deny(&request["id"], DISMISSED)
        } else {
            let mut input = request["claudeInput"].clone();
            input["answers"] = Value::Object(output);
            json!({"type":"control_response","response":{"subtype":"success","request_id":request["id"],"response":{"behavior":"allow","updatedInput":input}}})
        };
        let mut event = self.event("input_cancelled", "", None);
        event.request_id = Some(id.into());
        Ok(Step { write: vec![frame], events: vec![event], ..Step::default() })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::config;
    use super::*;

    fn ask(p: &mut Protocol, questions: Value) -> Step {
        p.receive(json!({"type":"control_request","request_id":"req-1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":questions}}})).unwrap()
    }
    fn input_id(step: &Step) -> String {
        step.events.iter().find(|e| e.kind == "input_request").and_then(|e| e.request_id.clone()).expect("an input_request event")
    }
    fn lang() -> Value {
        json!([{"question":"Which language?","header":"Language","multiSelect":false,"options":[{"label":"Rust","description":"Fast"},{"label":"Go","description":"Simple"}]}])
    }

    #[test]
    fn a_question_reaches_the_user_instead_of_being_denied() {
        let mut p = Protocol::new(config("claude"));
        let step = ask(&mut p, lang());
        assert!(step.write.is_empty(), "waits for the user: {:?}", step.write);
        let data = step.events.iter().find(|e| e.kind == "input_request").unwrap().data.clone().unwrap();
        assert_eq!(data["questions"][0]["question"], "Which language?");
        assert_eq!(data["questions"][0]["options"][1]["label"], "Go");
    }

    #[test]
    fn answers_go_back_keyed_by_question_text() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        let step = p.user_input(&id, json!({"answers":{"q1":["Rust"]}})).unwrap();
        let response = &step.write[0]["response"];
        assert_eq!(step.write[0]["type"], "control_response");
        assert_eq!(response["request_id"], "req-1");
        assert_eq!(response["response"]["behavior"], "allow");
        assert_eq!(response["response"]["updatedInput"]["answers"]["Which language?"], "Rust");
        assert_eq!(response["response"]["updatedInput"]["questions"][0]["header"], "Language");
    }

    #[test]
    fn typed_answers_pass_through_and_multi_select_joins_labels() {
        let mut p = Protocol::new(config("claude"));
        let questions = json!([
            {"question":"Which language?","header":"Language","multiSelect":false,"options":[{"label":"Rust","description":""},{"label":"Go","description":""}]},
            {"question":"Which checks?","header":"Checks","multiSelect":true,"options":[{"label":"Lint","description":""},{"label":"Test","description":""}]}]);
        let asked = ask(&mut p, questions);
        let data = asked.events.iter().find(|e| e.kind == "input_request").unwrap().data.clone().unwrap();
        assert_eq!(data["questions"][1]["multiSelect"], true);
        let id = input_id(&asked);
        let step = p.user_input(&id, json!({"answers":{"q1":["Zig"],"q2":["Lint","Test"]}})).unwrap();
        let answers = &step.write[0]["response"]["response"]["updatedInput"]["answers"];
        assert_eq!(answers["Which language?"], "Zig");
        assert_eq!(answers["Which checks?"], "Lint, Test");
    }

    #[test]
    fn partial_unknown_or_overfull_answers_are_refused_and_keep_the_question_open() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        assert!(p.user_input(&id, json!({"answers":{"q1":["Rust","Go"]}})).is_err());
        assert!(p.user_input(&id, json!({"answers":{"q9":["Rust"]}})).is_err());
        assert!(p.user_input(&id, json!({"answers":{"q1":[""]}})).is_err());
        assert!(p.user_input(&id, json!({"answers":{"q1":["Rust"]}})).is_ok(), "still open");
    }

    #[test]
    fn an_empty_answer_denies_the_call() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        let step = p.user_input(&id, json!({"answers":{}})).unwrap();
        assert_eq!(step.write[0]["response"]["response"]["behavior"], "deny");
    }

    #[test]
    fn more_than_three_questions_fall_back_to_asking_in_the_reply() {
        let mut p = Protocol::new(config("claude"));
        let q = |n: u8| json!({"question":format!("Q{n}?"),"header":"H","multiSelect":false,"options":[{"label":"A","description":""}]});
        let step = ask(&mut p, json!([q(1), q(2), q(3), q(4)]));
        assert_eq!(step.write[0]["response"]["response"]["behavior"], "deny");
        assert!(step.events.iter().all(|e| e.kind != "input_request"));
    }

    #[test]
    fn stop_denies_an_open_question() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        let step = p.cancel_requests();
        assert_eq!(step.write[0]["response"]["request_id"], "req-1");
        assert_eq!(step.write[0]["response"]["response"]["behavior"], "deny");
        assert!(step.events.iter().any(|e| e.kind == "input_cancelled" && e.request_id.as_deref() == Some(&id)));
    }

    #[test]
    fn claude_withdrawing_the_request_closes_the_question() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        let step = p.receive(json!({"type":"control_cancel_request","request_id":"req-1"})).unwrap();
        assert!(step.events.iter().any(|e| e.kind == "input_cancelled" && e.request_id.as_deref() == Some(&id)));
        assert!(p.user_input(&id, json!({"answers":{"q1":["Rust"]}})).is_err());
    }
}

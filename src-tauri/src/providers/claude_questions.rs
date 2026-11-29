//! Claude Code's `AskUserQuestion` tool. It arrives as a `can_use_tool` control
//! request, which only takes allow or deny, so the questions are shown through the
//! shared structured-input form and the answers go back in `updatedInput`, keyed by
//! question text, exactly as the Claude Agent SDK documents.
use super::*;

const MAX_QUESTIONS: usize = 3;

/// The refusal sent when the questions cannot be shown, so Claude asks in its reply.
fn deny(request_id: &Value, message: &str) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":request_id,"response":{"behavior":"deny","message":message}}})
}

impl Protocol {
    /// Turns an `AskUserQuestion` request into an `input_request` event. A request the
    /// form cannot carry (more than three questions, an option-less question) is denied
    /// with a note to ask in the reply, which is what every request did before.
    pub(super) fn claude_question(&mut self, value: &Value, step: &mut Step) {
        let request_id = &value["request_id"];
        let input = &value["request"]["input"];
        let asked = input["questions"].as_array().filter(|q| !q.is_empty() && q.len() <= MAX_QUESTIONS);
        let Some(asked) = asked else {
            step.write.push(deny(request_id, "Ask the user in your response; this UI shows at most three questions at a time."));
            return;
        };
        let questions: Vec<_> = asked.iter().enumerate().map(|(index, q)| json!({
            "id":format!("q{}", index + 1),
            "header":q["header"],
            "question":q["question"],
            // Claude always offers an "Other" answer.
            "isOther":true,
            "isSecret":false,
            "options":q["options"].as_array().map(|options| options.iter().map(|o| json!({"label":o["label"],"description":o["description"].as_str().unwrap_or("")})).collect::<Vec<_>>()),
        })).collect();
        let request = json!({"id":request_id,"method":"item/tool/requestUserInput","params":{"questions":questions}});
        self.input_request(request, step);
        if step.write.last().is_some_and(|frame| frame["error"].is_object()) {
            step.write.pop();
            step.write.push(deny(request_id, "Ask the user in your response; this UI could not show those questions."));
            return;
        }
        let multiple: Vec<bool> = asked.iter().map(|q| q["multiSelect"] == true).collect();
        let mark = |questions: &mut Value| {
            for (index, question) in questions.as_array_mut().into_iter().flatten().enumerate() {
                if multiple.get(index) == Some(&true) {
                    question["multiSelect"] = json!(true);
                    question["minSelections"] = json!(1);
                }
            }
        };
        if let Some(event) = step.events.last_mut().filter(|e| e.kind == "input_request") {
            let id = event.request_id.clone().unwrap_or_default();
            if let Some(data) = event.data.as_mut() {
                mark(&mut data["questions"]);
            }
            if let Some(stored) = self.inputs.get_mut(&id) {
                mark(&mut stored["params"]["questions"]);
                // The tool's own input goes back with the answers, question text first.
                stored["claudeInput"] = input.clone();
            }
        }
    }

    /// Validates `{answers:{id:[text, …]}}` against the stored questions and answers the
    /// tool call. An empty response is a dismissal and denies the call.
    pub(super) fn claude_user_input(&mut self, id: &str, response: Value) -> Result<Step, String> {
        let request = self.inputs.get(id).ok_or("This input request is no longer active")?;
        let answers = response.as_object()
            .filter(|object| object.len() == 1)
            .and_then(|object| object.get("answers")?.as_object())
            .ok_or("Invalid answer format")?;
        let questions = request["params"]["questions"].as_array().cloned().unwrap_or_default();
        if !answers.is_empty() && answers.len() != questions.len() {
            return Err("Answer every question before continuing".into());
        }
        let mut output = serde_json::Map::new();
        for (question_id, values) in answers {
            let question = questions.iter().find(|q| q["id"] == question_id.as_str()).ok_or("Response contains an unknown question")?;
            let values: Vec<&str> = values.as_array().ok_or("Invalid answer format")?.iter()
                .map(|value| value.as_str().filter(|text| !text.trim().is_empty() && text.len() <= 8192).ok_or("Invalid answer"))
                .collect::<Result<_, _>>()?;
            let multiple = question["multiSelect"] == true;
            if values.is_empty() || (!multiple && values.len() != 1) {
                return Err(format!("Choose one answer for “{}”", field(question, "header")));
            }
            output.insert(field(question, "question").to_owned(), json!(values.join(", ")));
        }
        let request = self.inputs.remove(id).unwrap();
        let frame = if output.is_empty() {
            deny(&request["id"], "The user dismissed the question without answering.")
        } else {
            let mut input = request["claudeInput"].clone();
            input["answers"] = Value::Object(output);
            json!({"type":"control_response","response":{"subtype":"success","request_id":request["id"],"response":{"behavior":"allow","updatedInput":input}}})
        };
        let mut event = self.event("input_cancelled", "", None);
        event.request_id = Some(id.into());
        Ok(Step { write: vec![frame], events: vec![event], ..Step::default() })
    }

    /// Stop or an abandoned run: the tool call is denied so Claude is not left waiting.
    pub(super) fn claude_dismiss(&self, request: &Value) -> Value {
        deny(&request["id"], "The user dismissed the question without answering.")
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
        let step = p.claude_user_input(&id, json!({"answers":{"q1":["Rust"]}})).unwrap();
        let response = &step.write[0]["response"];
        assert_eq!(step.write[0]["type"], "control_response");
        assert_eq!(response["request_id"], "req-1");
        assert_eq!(response["response"]["behavior"], "allow");
        assert_eq!(response["response"]["updatedInput"]["answers"]["Which language?"], "Rust");
        assert_eq!(response["response"]["updatedInput"]["questions"][0]["header"], "Language");
        assert!(p.inputs.is_empty());
    }

    #[test]
    fn typed_answers_pass_through_and_multi_select_joins_labels() {
        let mut p = Protocol::new(config("claude"));
        let questions = json!([
            {"question":"Which language?","header":"Language","multiSelect":false,"options":[{"label":"Rust","description":""},{"label":"Go","description":""}]},
            {"question":"Which checks?","header":"Checks","multiSelect":true,"options":[{"label":"Lint","description":""},{"label":"Test","description":""}]}]);
        let id = input_id(&ask(&mut p, questions));
        let step = p.claude_user_input(&id, json!({"answers":{"q1":["Zig"],"q2":["Lint","Test"]}})).unwrap();
        let answers = &step.write[0]["response"]["response"]["updatedInput"]["answers"];
        assert_eq!(answers["Which language?"], "Zig");
        assert_eq!(answers["Which checks?"], "Lint, Test");
    }

    #[test]
    fn partial_unknown_or_overfull_answers_are_refused_and_keep_the_question_open() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        assert!(p.claude_user_input(&id, json!({"answers":{"q1":["Rust","Go"]}})).is_err());
        assert!(p.claude_user_input(&id, json!({"answers":{"q9":["Rust"]}})).is_err());
        assert!(p.claude_user_input(&id, json!({"answers":{"q1":[""]}})).is_err());
        assert!(p.inputs.contains_key(&id));
    }

    #[test]
    fn an_empty_answer_denies_the_call() {
        let mut p = Protocol::new(config("claude"));
        let id = input_id(&ask(&mut p, lang()));
        let step = p.claude_user_input(&id, json!({"answers":{}})).unwrap();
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
}

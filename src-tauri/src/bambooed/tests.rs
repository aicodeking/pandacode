use super::api::{self, ensure_width_meta, error_message, strip_fences, strip_think, DEFAULT_WIDTH, THINKING_NOTE};
use super::*;
use serde_json::{json, Value};
use std::sync::Arc;

type Responder = Arc<dyn Fn(&str, &Value) -> (u16, Value) + Send + Sync>;

/// A local stand-in for the gateway: answers each request with what `respond` returns for its
/// head and JSON body (or always `status` and `reply`), and keeps each request's head and body.
/// No real network is involved.
pub(crate) struct Mock {
    pub(crate) base: String,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Mock {
    pub(crate) async fn start(status: u16, reply: Value) -> Self {
        Self::respond(Arc::new(move |_, _| (status, reply.clone()))).await
    }

    async fn respond(respond: Responder) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
        let log = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut bytes = Vec::new();
                let mut buffer = [0u8; 4096];
                let head_end = loop {
                    if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") { break at + 4; }
                    let read = stream.read(&mut buffer).await.unwrap();
                    if read == 0 { return; }
                    bytes.extend_from_slice(&buffer[..read]);
                };
                let head = String::from_utf8_lossy(&bytes[..head_end]).to_string();
                let length = head.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap())).unwrap_or(0);
                while bytes.len() < head_end + length {
                    let read = stream.read(&mut buffer).await.unwrap();
                    bytes.extend_from_slice(&buffer[..read]);
                }
                let body = serde_json::from_slice(&bytes[head_end..]).unwrap_or(Value::Null);
                let (status, reply) = respond(&head, &body);
                log.lock().unwrap().push((head, body));
                let text = reply.to_string();
                let response = format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}", text.len());
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        Self { base, requests }
    }

    pub(crate) fn requests(&self) -> Vec<(String, Value)> {
        self.requests.lock().unwrap().clone()
    }
}

#[test]
fn states_are_long_random_and_url_safe() {
    let (a, b) = (new_state(), new_state());
    assert_eq!(a.len(), 64);
    assert_ne!(a, b);
    assert!(valid_state(&a) && valid_state("abcdefghijklmnopqrstuvwxyz_-0123456789"));
    for bad in ["", "short", &"a".repeat(31), &"a".repeat(129), &format!("{}!", "a".repeat(40)), &format!("{} ", "a".repeat(40))] {
        assert!(!valid_state(bad), "{bad}");
    }
    assert!(same(&a, &a.clone()) && !same(&a, &b) && !same(&a, &a[1..]));
}

#[test]
fn only_the_callback_path_with_our_state_and_a_valid_key_is_accepted() {
    let state = new_state();
    let get = |target: &str| format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
    assert_eq!(parse_callback(&get(&format!("/bambooed/callback?state={state}&key=bk_live-123")), &state), Ok("bk_live-123".into()));
    // Percent-encoded keys are decoded; extra parameters are ignored.
    assert_eq!(parse_callback(&get(&format!("/bambooed/callback?x=1&key=a%2Bb%3D&state={state}")), &state), Ok("a+b=".into()));
    let other = new_state();
    assert_eq!(parse_callback(&get(&format!("/bambooed/callback?state={other}&key=k")), &state), Err(403));
    assert_eq!(parse_callback(&get("/bambooed/callback?key=k"), &state), Err(403));
    assert_eq!(parse_callback(&get(&format!("/bambooed/callback?state={}&key=k", &state[..40])), &state), Err(403));
    assert_eq!(parse_callback(&get(&format!("/callback?state={state}&key=k")), &state), Err(404));
    assert_eq!(parse_callback(&get(&format!("/bambooed/callback/x?state={state}&key=k")), &state), Err(404));
    assert_eq!(parse_callback(&get("/favicon.ico"), &state), Err(404));
    assert_eq!(parse_callback(&format!("POST /bambooed/callback?state={state}&key=k HTTP/1.1\r\n\r\n"), &state), Err(405));
    assert_eq!(parse_callback(&format!("GET http://evil/bambooed/callback?state={state}&key=k HTTP/1.1\r\n\r\n"), &state), Err(400));
    for key in ["", "a%20b", "a%0Ab", &"k".repeat(512)] {
        assert_eq!(parse_callback(&get(&format!("/bambooed/callback?state={state}&key={key}")), &state), Err(400), "{key}");
    }
    assert!(valid_key(&"k".repeat(511)) && !valid_key("ключ"));
}

#[test]
fn the_base_url_is_https_or_local_http() {
    assert_eq!(base_from(None).unwrap(), "https://bambooed.ai");
    assert_eq!(base_from(Some("  ".into())).unwrap(), "https://bambooed.ai");
    assert_eq!(base_from(Some("https://gw.example.com/".into())).unwrap(), "https://gw.example.com");
    assert_eq!(base_from(Some("http://127.0.0.1:8080".into())).unwrap(), "http://127.0.0.1:8080");
    assert_eq!(base_from(Some("http://localhost:9".into())).unwrap(), "http://localhost:9");
    for bad in ["http://bambooed.ai", "https://user:pw@bambooed.ai", "ftp://bambooed.ai", "https://bambooed.ai/?x=1", "not a url"] {
        assert!(base_from(Some(bad.into())).is_err(), "{bad}");
    }
    assert_eq!(connect_url("https://bambooed.ai", 4321, "st"), "https://bambooed.ai/connect?client=pandacode&port=4321&state=st");
}

#[test]
fn fences_are_stripped_but_markup_is_never_cut() {
    let page = "<!doctype html><html><body>Hi</body></html>";
    assert_eq!(strip_fences(&format!("```html\n{page}\n```")), page);
    assert_eq!(strip_fences(&format!("Here you go:\n\n```html\n{page}\n```\nEnjoy.")), page);
    assert_eq!(strip_fences(&format!("```\n{page}\n```")), page);
    assert_eq!(strip_fences(&format!("```html\n{page}")), page);
    let with_code = "<html><pre>```js\nx\n```</pre></html>";
    assert_eq!(strip_fences(&format!("  {with_code}\n")), with_code);
    assert_eq!(strip_fences("plain"), "plain");
}

#[test]
fn the_artboard_width_meta_is_always_present() {
    let tag = |w: u64| format!("<meta name=\"artboard-width\" content=\"{w}\">");
    let page = "<!doctype html><html lang=en><head><title>x</title></head><body></body></html>";
    assert_eq!(ensure_width_meta(page, None), page.replace("<head>", &format!("<head>{}", tag(DEFAULT_WIDTH))));
    assert!(ensure_width_meta(page, Some(390)).contains(&format!("<head>{}<title>", tag(390))));
    let own = "<html><HEAD><meta content='800' name='artboard-width'></HEAD></html>";
    assert_eq!(ensure_width_meta(own, None), own);
    assert_eq!(ensure_width_meta(own, Some(1440)), format!("<html><HEAD>{}</HEAD></html>", tag(1440)));
    assert_eq!(ensure_width_meta("<html lang=en><body>x</body></html>", None), format!("<html lang=en>{}<body>x</body></html>", tag(1280)));
    assert_eq!(ensure_width_meta("<div>x</div>", Some(600)), format!("{}\n<div>x</div>", tag(600)));
}

#[test]
fn tools_and_instructions_are_absent_without_a_key() {
    assert!(api::write_catalog(false).is_empty() && api::design_catalog(false).is_empty());
    assert_eq!(api::write_catalog(true)[0]["name"], api::WRITE_TOOL);
    assert_eq!(api::design_catalog(true)[0]["name"], DESIGN_TOOL);
    // No test saves a key, so the live gate is closed and the host is passed through untouched.
    assert!(!connected());
    assert!(with_write(None, Default::default()).is_none());
    assert_eq!(instruction(false, true), "");
    assert!(instruction(true, true).contains("pandacode_design_generate") && instruction(true, true).contains("pandacode_bambooed_write"));
    assert!(!instruction(true, false).contains("pandacode_design_generate"));
    assert!(instruction(true, true).len() < 220);
    assert!(host_timeout(DESIGN_TOOL).unwrap() < Duration::from_secs(360));
    assert!(host_timeout("pandacode_list_tasks").is_none());
}

#[test]
fn errors_map_to_short_actionable_messages() {
    let body = json!({"error":{"message":"Monthly flagship words are used up.\n"}});
    assert_eq!(error_message(401, Some(&body)), "Bambooed sign-in expired, reconnect in Settings.");
    assert_eq!(error_message(402, Some(&body)), "Monthly flagship words are used up.");
    assert_eq!(error_message(429, Some(&json!({"error":"Slow down"}))), "Slow down");
    assert!(error_message(429, None).contains("rate limiting"));
    assert!(error_message(402, Some(&json!({"error":{"message":""}}))).contains("credit"));
    assert_eq!(error_message(500, Some(&body)), "Bambooed request failed (HTTP 500).");
    assert!(error_message(402, Some(&json!({"error":{"message":"x".repeat(1000)}}))).chars().count() <= 301);
}

#[tokio::test]
async fn sign_in_saves_only_a_valid_callback_and_answers_the_browser() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let state = new_state();
    let (_cancel, receiver) = oneshot::channel();
    let saved: Arc<Mutex<Option<String>>> = Arc::default();
    let sink = saved.clone();
    let run = tokio::spawn(finish(listener, state.clone(), receiver, Duration::from_secs(10), move |key| { *sink.lock().unwrap() = Some(key.into()); Ok(()) }));
    async fn get(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes()).await.unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).await.unwrap();
        reply
    }
    assert!(get(port, &format!("/bambooed/callback?state={}&key=evil", new_state())).await.starts_with("HTTP/1.1 403"));
    assert!(get(port, "/other").await.starts_with("HTTP/1.1 404"));
    let done = get(port, &format!("/bambooed/callback?state={state}&key=bk_good")).await;
    assert!(done.starts_with("HTTP/1.1 200") && done.contains("PandaCode is connected. You can close this tab."));
    assert!(!done.contains("bk_good"));
    assert_eq!(run.await.unwrap(), Update { state: "done", message: None });
    assert_eq!(saved.lock().unwrap().as_deref(), Some("bk_good"));
}

#[tokio::test]
async fn sign_in_cancels_and_times_out() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (cancel, receiver) = oneshot::channel();
    let run = tokio::spawn(finish(listener, new_state(), receiver, Duration::from_secs(10), |_| panic!("nothing to save")));
    cancel.send(()).unwrap();
    assert_eq!(run.await.unwrap(), Update { state: "cancelled", message: None });
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let (_cancel, receiver) = oneshot::channel();
    let update = finish(listener, new_state(), receiver, Duration::from_millis(50), |_| panic!("nothing to save")).await;
    assert_eq!(update.state, "failed");
    assert!(update.message.unwrap().contains("timed out"));
}

#[tokio::test]
async fn write_round_trip_calls_panda_1_with_the_key() {
    let mock = Mock::start(200, json!({"choices":[{"message":{"role":"assistant","content":"  Dear team,\nthank you.  "},"finish_reason":"stop"}]})).await;
    let base = base_from(Some(mock.base.clone())).unwrap();
    let (text, note) = api::write(&base, "bk_test", "Thank the team", Some("Warm, brief."), Some(100_000), false).await.unwrap();
    assert_eq!(text, "Dear team,\nthank you.");
    assert!(note.is_none());
    let requests = mock.requests();
    let (head, body) = &requests[0];
    assert!(head.starts_with("POST /v1/chat/completions "));
    assert!(head.to_ascii_lowercase().contains("authorization: bearer bk_test"));
    assert_eq!(body["model"], "panda-1");
    assert_eq!(body["max_tokens"], 8192);
    assert!(body.get("reasoning_effort").is_none());
    assert_eq!(requests.len(), 1, "no models read without think");
    assert_eq!(body["messages"], json!([{"role":"system","content":"Warm, brief."},{"role":"user","content":"Thank the team"}]));
}

#[tokio::test]
async fn design_round_trip_calls_pandesign_without_a_system_message() {
    let reply = json!({"choices":[{"message":{"content":"```html\n<html><head></head><body>Hi</body></html>\n```","reasoning_content":"Plan: a hero."},"finish_reason":"stop"}]});
    let mock = Mock::start(200, reply).await;
    let request = DesignRequest::parse(&json!({"name":"landing","brief":"A landing page","width":null})).unwrap();
    let html = request.generate_at(&mock.base, "bk_test").await.unwrap();
    assert_eq!(html, "<html><head><meta name=\"artboard-width\" content=\"1280\"></head><body>Hi</body></html>");
    assert!(!html.contains("Plan: a hero."));
    let body = &mock.requests()[0].1;
    assert_eq!(body["model"], "pandesign-1");
    // No max_tokens: the gateway's uncapped pandesign-1 budget applies.
    assert!(body.get("max_tokens").is_none());
    assert_eq!(body["reasoning_effort"], "high");
    assert_eq!(body["messages"], json!([{"role":"user","content":"A landing page"}]));
    assert_eq!(request.write_args(&html), json!({"name":"landing","html":html}));
    assert!(DesignRequest::parse(&json!({"name":"x"})).is_err());
    assert!(DesignRequest::parse(&json!({"name":"x","brief":"  "})).is_err());
    assert!(DesignRequest::parse(&json!({"name":"x","brief":"b","html":"<p>"})).is_err());
}

#[tokio::test]
async fn gateway_errors_and_usage_come_back_mapped() {
    let expired = Mock::start(401, json!({"error":{"message":"bad key"}})).await;
    assert_eq!(api::write(&expired.base, "k", "x", None, None, false).await.unwrap_err(), "Bambooed sign-in expired, reconnect in Settings.");
    let broke = Mock::start(402, json!({"error":{"message":"Add credit to continue."}})).await;
    assert_eq!(api::write(&broke.base, "k", "x", None, None, false).await.unwrap_err(), "Add credit to continue.");
    let cut = Mock::start(200, json!({"choices":[{"message":{"content":""},"finish_reason":"length"}]})).await;
    assert!(api::write(&cut.base, "k", "x", None, None, false).await.unwrap_err().contains("ran out of output tokens"));
    let usage = Mock::start(200, json!({"plan":"plus","month":"2026-12","requests":3,"flagship_words_used":1200,"flagship_words_monthly":150000,"flagship_words_remaining":148800,"credits_usd":2.5,"account_id":"acct"})).await;
    let read = serde_json::to_value(api::usage(&usage.base, "k").await.unwrap()).unwrap();
    assert_eq!(read, json!({"plan":"plus","month":"2026-12","requests":3,"flagshipWordsUsed":1200,"flagshipWordsMonthly":150000,"flagshipWordsRemaining":148800,"creditsUsd":2.5}));
    assert!(usage.requests()[0].0.starts_with("GET /v1/billing/usage "));
}

/// A gateway whose `/v1/models` lists panda-1 thinking as `supported` and whose chat answers
/// `chat_status` while the request asks for an effort (200 otherwise).
async fn thinking_gateway(supported: bool, chat_status: u16) -> Mock {
    Mock::respond(Arc::new(move |head, body| {
        if head.starts_with("GET /v1/models ") {
            return (200, json!({"object":"list","data":[{"id":"panda-1","thinking":if supported { json!({"supported":true,"default":"off","efforts":["low","medium","high","xhigh"]}) } else { json!({"supported":false}) }},{"id":"pandesign-1","thinking":{"supported":true}}]}));
        }
        if body.get("reasoning_effort").is_some() && chat_status != 200 {
            return (chat_status, json!({"error":{"message":"reasoning_effort high is not supported for panda-1"}}));
        }
        (200, json!({"choices":[{"message":{"content":"<think>outline first</think>\n\nThe essay.","reasoning_content":"Secret plan."},"finish_reason":"stop"}]}))
    })).await
}

fn chats(mock: &Mock) -> Vec<Value> {
    mock.requests().into_iter().filter(|(head, _)| head.starts_with("POST /v1/chat/completions ")).map(|(_, body)| body).collect()
}

#[tokio::test]
async fn think_asks_for_high_effort_when_supported_and_never_returns_reasoning() {
    let mock = thinking_gateway(true, 200).await;
    let (text, note) = api::write(&mock.base, "k", "An essay", None, None, true).await.unwrap();
    assert_eq!((text.as_str(), note), ("The essay.", None));
    let sent = chats(&mock);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["reasoning_effort"], "high");
    assert!(sent[0].get("max_tokens").is_none(), "the gateway's thinking budget applies");
    // The support read is cached: a second call does not fetch /v1/models again.
    api::write(&mock.base, "k", "Again", None, None, true).await.unwrap();
    assert_eq!(mock.requests().iter().filter(|(head, _)| head.starts_with("GET /v1/models ")).count(), 1);
}

#[tokio::test]
async fn think_without_support_writes_plainly_with_a_note() {
    let mock = thinking_gateway(false, 200).await;
    let (text, note) = api::write(&mock.base, "k", "An essay", None, None, true).await.unwrap();
    assert_eq!((text.as_str(), note), ("The essay.", Some(THINKING_NOTE)));
    let sent = chats(&mock);
    assert_eq!(sent.len(), 1);
    assert!(sent[0].get("reasoning_effort").is_none());
}

#[tokio::test]
async fn a_400_for_thinking_retries_once_without_it() {
    let mock = thinking_gateway(true, 400).await;
    let (text, note) = api::write(&mock.base, "k", "An essay", None, Some(500), true).await.unwrap();
    assert_eq!((text.as_str(), note), ("The essay.", Some(THINKING_NOTE)));
    let sent = chats(&mock);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0]["reasoning_effort"], "high");
    assert!(sent[1].get("reasoning_effort").is_none());
    assert_eq!(sent[1]["max_tokens"], 500);
    // A 400 without thinking is an ordinary error, not retried.
    let bad = Mock::start(400, json!({"error":{"message":"bad"}})).await;
    assert_eq!(api::write(&bad.base, "k", "x", None, None, false).await.unwrap_err(), "Bambooed request failed (HTTP 400).");
    assert_eq!(bad.requests().len(), 1);
}

#[test]
fn leaked_think_tags_are_stripped() {
    assert_eq!(strip_think("<think>plan</think>\nAnswer."), "Answer.");
    assert_eq!(strip_think("A <THINK>x\ny</think>B <think>z</think>C"), "A B C");
    assert_eq!(strip_think("  <think>never closed\nstill thinking"), "");
    assert_eq!(strip_think("template opened\n</think>\n\nAnswer."), "Answer.");
    assert_eq!(strip_think("<html><body>Hi</body></html>"), "<html><body>Hi</body></html>");
}

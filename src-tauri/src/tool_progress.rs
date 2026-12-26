//! Latest-wins pacing for running tool snapshots.
//!
//! A harness can resend a running tool's whole snapshot for every output chunk, and each
//! snapshot is a full row rewrite and a page event. Between the first snapshot of a tool
//! (sent at once) and its end, only the newest snapshot is held, and it goes out at most
//! once per [`INTERVAL`] per tool. Any other event of the run, including the tool's own
//! completion, an approval, text or a stop, first sends every held snapshot in order, so
//! nothing is reordered against it. The run's end sends what is left (`Drop`).
//!
//! A snapshot that changes the tool's write paths is never held: the change tracker copies
//! those files when it sees them, which must happen before the harness writes them.

use crate::providers::{AgentEvent, Sink, HEARTBEAT};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::time::{Duration, Instant};

pub(crate) const INTERVAL: Duration = Duration::from_millis(250);

type Key = (String, String);

/// A running tool's last sent snapshot.
struct Sent {
    at: Instant,
    write_paths: Option<Vec<String>>,
}

#[derive(Default)]
struct State {
    /// The newest held snapshot of each tool, in the order they arrived. Each has a `sent`.
    pending: Vec<(Key, AgentEvent)>,
    sent: HashMap<Key, Sent>,
    timer: bool,
    closed: bool,
}

struct Inner {
    sink: Sink,
    state: Mutex<State>,
    runtime: Option<tokio::runtime::Handle>,
}

/// Owns the pacing for one run; dropping it sends every held snapshot.
pub(crate) struct ToolProgress(Arc<Inner>);

fn running(event: &AgentEvent) -> Option<(Key, Option<Vec<String>>)> {
    let tool = event.tool.as_ref().filter(|tool| event.kind == "tool" && tool.status == "running")?;
    Some(((event.session_id.clone(), tool.id.clone()), tool.write_paths.clone()))
}

impl ToolProgress {
    pub(crate) fn new(sink: Sink) -> Self {
        let runtime = tokio::runtime::Handle::try_current().ok();
        Self(Arc::new(Inner { sink, state: Mutex::default(), runtime }))
    }

    pub(crate) fn sink(&self) -> Sink {
        let inner = self.0.clone();
        Arc::new(move |event| inner.push(event))
    }
}

impl Drop for ToolProgress {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        self.0.flush(&mut state);
        state.closed = true;
    }
}

impl Inner {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    // Held snapshots go out with the state locked, so a newer event waits until they are
    // saved. The event itself goes out unlocked: threads sharing the sink wait for each other
    // no more than they do without pacing. So the sink must never push into this run, and
    // nobody may push while holding a lock the sink takes.
    fn push(self: &Arc<Self>, event: AgentEvent) {
        if event.kind == HEARTBEAT {
            return (self.sink)(event);
        }
        let mut state = self.lock();
        let paced = running(&event).filter(|_| !state.closed);
        if let (Some((key, write_paths)), Some(runtime)) = (paced, &self.runtime) {
            state.pending.retain(|(held, _)| *held != key);
            let now = Instant::now();
            let last = state.sent.get(&key).filter(|sent| sent.write_paths == write_paths);
            if let Some(due) = last.map(|sent| sent.at + INTERVAL).filter(|due| now < *due) {
                state.pending.push((key, event));
                if !state.timer {
                    state.timer = true;
                    runtime.spawn(Self::send_when_due(Arc::downgrade(self), due));
                }
                return;
            }
            state.sent.insert(key, Sent { at: now, write_paths });
        } else {
            self.flush(&mut state);
            if event.kind == "turn_start" {
                // Tool IDs belong to their turn.
                state.sent.clear();
            } else if let Some(tool) = event.tool.as_ref() {
                state.sent.remove(&(event.session_id.clone(), tool.id.clone()));
            }
        }
        drop(state);
        (self.sink)(event);
    }

    /// The run's one timer: it ends when nothing is held, or with the run.
    async fn send_when_due(inner: std::sync::Weak<Self>, mut due: Instant) {
        loop {
            tokio::time::sleep_until(due).await;
            let Some(inner) = inner.upgrade() else { return };
            let mut state = inner.lock();
            inner.send(&mut state, false);
            let next = state.pending.iter().map(|(key, _)| state.sent[key].at + INTERVAL).min();
            state.timer = next.is_some();
            let Some(next) = next else { return };
            due = next;
        }
    }

    fn flush(&self, state: &mut State) {
        self.send(state, true);
    }

    /// Sends the held snapshots, in order: `all` of them, or those whose interval is over.
    fn send(&self, state: &mut State, all: bool) {
        let now = Instant::now();
        for (key, event) in std::mem::take(&mut state.pending) {
            match state.sent.get_mut(&key) {
                Some(sent) if !all && now < sent.at + INTERVAL => state.pending.push((key, event)),
                sent => {
                    if let Some(sent) = sent { sent.at = now; }
                    (self.sink)(event);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ToolActivity;

    fn tool(id: &str, status: &str, output: &str) -> AgentEvent {
        AgentEvent {
            session_id: "s".into(),
            kind: "tool".into(),
            text: String::new(),
            request_id: None,
            data: None,
            tool: Some(ToolActivity {
                id: id.into(),
                name: "Command".into(),
                status: status.into(),
                input: "make".into(),
                output: output.into(),
                write_paths: None,
            }),
        }
    }

    fn event(kind: &str, text: &str) -> AgentEvent {
        AgentEvent { session_id: "s".into(), kind: kind.into(), text: text.into(), request_id: None, data: None, tool: None }
    }

    fn label(event: &AgentEvent) -> String {
        match &event.tool {
            Some(tool) => format!("{}:{}:{}", tool.id, tool.status, tool.output.len()),
            None => format!("{}:{}", event.kind, event.text),
        }
    }

    fn recorder() -> (Sink, Arc<Mutex<Vec<AgentEvent>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink_seen = seen.clone();
        (Arc::new(move |event| sink_seen.lock().unwrap().push(event)), seen)
    }

    fn labels(seen: &Mutex<Vec<AgentEvent>>) -> Vec<String> {
        seen.lock().unwrap().iter().map(label).collect()
    }

    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn eight_kilobytes_in_small_pieces_send_a_few_paced_snapshots_and_the_identical_end() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        let mut output = String::new();
        sink(tool("t", "running", ""));
        assert_eq!(labels(&seen), ["t:running:0"], "the first snapshot shows at once");
        for _ in 0..128 {
            tokio::time::advance(Duration::from_millis(10)).await;
            settle().await;
            output.push_str(&"x".repeat(64));
            sink(tool("t", "running", &output));
        }
        // 1.28 s of output: the first snapshot, then the newest one every 250 ms.
        assert_eq!(labels(&seen), ["t:running:0", "t:running:1536", "t:running:3136", "t:running:4736", "t:running:6336", "t:running:7936"]);
        let done = tool("t", "completed", &output);
        sink(done.clone());
        assert_eq!(labels(&seen)[6..], ["t:running:8192", "t:completed:8192"]);
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert_eq!(serde_json::to_string(&last).unwrap(), serde_json::to_string(&done).unwrap());
        drop(progress);
        assert_eq!(seen.lock().unwrap().len(), 8);
    }

    #[tokio::test(start_paused = true)]
    async fn held_snapshots_go_out_before_text_approval_stop_and_completion_in_order() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        sink(tool("a", "running", ""));
        sink(tool("a", "running", "1"));
        sink(tool("b", "running", ""));
        sink(tool("b", "running", "22"));
        sink(tool("a", "running", "333"));
        sink(event(HEARTBEAT, ""));
        assert_eq!(labels(&seen), ["a:running:0", "b:running:0", "heartbeat:"], "a heartbeat is not ordered against tools");
        sink(event("text", "Reading"));
        assert_eq!(labels(&seen)[3..], ["b:running:2", "a:running:3", "text:Reading"]);
        sink(tool("a", "running", "4444"));
        sink(event("approval", "Allow?"));
        sink(tool("a", "running", "55555"));
        sink(event("status", "Stopping"));
        sink(tool("a", "running", "666666"));
        sink(tool("a", "failed", "666666"));
        assert_eq!(
            labels(&seen)[6..],
            ["a:running:4", "approval:Allow?", "a:running:5", "status:Stopping", "a:running:6", "a:failed:6"]
        );
        tokio::time::advance(INTERVAL * 4).await;
        settle().await;
        assert_eq!(seen.lock().unwrap().len(), 12, "a flushed snapshot is not sent twice");
        drop(progress);
    }

    #[tokio::test(start_paused = true)]
    async fn the_run_end_sends_what_is_held_and_later_snapshots_pass_straight_through() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        sink(tool("t", "running", ""));
        sink(tool("t", "running", "1"));
        sink(tool("t", "running", "12"));
        sink(event("done", "Finished"));
        assert_eq!(labels(&seen), ["t:running:0", "t:running:2", "done:Finished"]);
        sink(tool("u", "running", ""));
        sink(tool("u", "running", "1"));
        drop(progress);
        assert_eq!(labels(&seen)[3..], ["u:running:0", "u:running:1"], "dropping the pacing sends the held snapshot");
        sink(tool("u", "running", "12"));
        assert_eq!(labels(&seen)[5..], ["u:running:2"]);
        tokio::time::advance(INTERVAL * 2).await;
        settle().await;
        assert_eq!(seen.lock().unwrap().len(), 6);
    }

    #[tokio::test(start_paused = true)]
    async fn each_tool_keeps_its_own_pace() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        sink(tool("a", "running", ""));
        tokio::time::advance(Duration::from_millis(100)).await;
        sink(tool("b", "running", ""));
        sink(tool("a", "running", "1"));
        sink(tool("b", "running", "1"));
        tokio::time::advance(Duration::from_millis(150)).await;
        settle().await;
        assert_eq!(labels(&seen), ["a:running:0", "b:running:0", "a:running:1"]);
        tokio::time::advance(Duration::from_millis(100)).await;
        settle().await;
        assert_eq!(labels(&seen)[3..], ["b:running:1"]);
        drop(progress);
    }

    // The change tracker copies a file the first time a running snapshot names it, before the
    // harness writes it. Holding that snapshot would copy the file after the write.
    #[tokio::test(start_paused = true)]
    async fn a_snapshot_that_names_new_write_paths_is_never_held() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        let edit = |output: &str, paths: Option<&[&str]>| {
            let mut event = tool("e", "running", output);
            event.tool.as_mut().unwrap().write_paths = paths.map(|paths| paths.iter().map(|path| path.to_string()).collect());
            event
        };
        sink(edit("", None));
        sink(edit("1", None));
        sink(edit("22", Some(&["a.rs"])));
        assert_eq!(labels(&seen), ["e:running:0", "e:running:2"], "the newest snapshot goes out with its paths");
        sink(edit("333", Some(&["a.rs"])));
        assert_eq!(seen.lock().unwrap().len(), 2, "known paths are paced");
        sink(edit("4444", Some(&["a.rs", "b.rs"])));
        assert_eq!(labels(&seen)[2..], ["e:running:4"]);
        drop(progress);
        assert_eq!(seen.lock().unwrap().len(), 3);
    }

    // A row's place in the thread is set by its first snapshot, so that one is never held.
    #[tokio::test(start_paused = true)]
    async fn a_tool_id_used_again_in_the_next_turn_shows_at_once() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        sink(tool("1", "running", ""));
        sink(event("turn_start", ""));
        sink(tool("1", "running", "x"));
        assert_eq!(labels(&seen), ["1:running:0", "turn_start:", "1:running:1"]);
        drop(progress);
    }

    // The tool host and the run's own loop share one sink from different threads.
    #[tokio::test]
    async fn a_slow_event_does_not_block_the_events_of_another_thread() {
        let (arrived, arrival) = std::sync::mpsc::channel();
        let (started, start) = std::sync::mpsc::channel();
        let (arrived, arrival, started) = (Mutex::new(arrived), Mutex::new(arrival), Mutex::new(started));
        let passed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let passed_sink = passed.clone();
        let progress = ToolProgress::new(Arc::new(move |event: AgentEvent| {
            if event.kind == "turn_start" {
                started.lock().unwrap().send(()).unwrap();
                let other = arrival.lock().unwrap().recv_timeout(std::time::Duration::from_secs(5)).is_ok();
                passed_sink.store(other, std::sync::atomic::Ordering::SeqCst);
            } else {
                arrived.lock().unwrap().send(()).unwrap();
            }
        }));
        let (slow, other) = (progress.sink(), progress.sink());
        let slow = std::thread::spawn(move || slow(event("turn_start", "")));
        start.recv().unwrap();
        other(event("status", "Working"));
        slow.join().unwrap();
        assert!(passed.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn a_waiting_timer_does_not_keep_the_run_alive_after_its_end() {
        let held = Arc::new(());
        let kept = held.clone();
        let progress = ToolProgress::new(Arc::new(move |_| { let _ = &kept; }));
        let sink = progress.sink();
        sink(tool("t", "running", ""));
        sink(tool("t", "running", "1"));
        settle().await;
        drop(sink);
        drop(progress);
        assert_eq!(Arc::strong_count(&held), 1);
    }

    // A completion on another thread must wait for the older snapshot the timer is saving.
    #[tokio::test(start_paused = true)]
    async fn the_timer_sends_a_held_snapshot_before_any_newer_event_can_pass() {
        let slot = Arc::new(std::sync::OnceLock::<std::sync::Weak<Inner>>::new());
        let locked = Arc::new(Mutex::new(Vec::new()));
        let (slot_sink, locked_sink) = (slot.clone(), locked.clone());
        let progress = ToolProgress::new(Arc::new(move |_| {
            let inner = slot_sink.get().unwrap().upgrade().unwrap();
            let is_locked = inner.state.try_lock().is_err();
            locked_sink.lock().unwrap().push(is_locked);
        }));
        slot.set(Arc::downgrade(&progress.0)).unwrap();
        let sink = progress.sink();
        sink(tool("t", "running", ""));
        sink(tool("t", "running", "1"));
        settle().await;
        tokio::time::advance(INTERVAL).await;
        settle().await;
        assert_eq!(*locked.lock().unwrap(), [false, true], "sent directly, then by the timer");
        drop(progress);
    }

    #[test]
    fn without_a_runtime_nothing_is_held() {
        let (inner, seen) = recorder();
        let progress = ToolProgress::new(inner);
        let sink = progress.sink();
        sink(tool("t", "running", ""));
        sink(tool("t", "running", "1"));
        assert_eq!(labels(&seen), ["t:running:0", "t:running:1"]);
    }

    /// Codex's app-server: one command that prints 160 chunks as fast as it can.
    #[cfg(unix)]
    const NOISY_CODEX: &str = r#"#!/bin/sh
line64=yyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyyy
while IFS= read -r line; do
  case "$line" in
    *'"method":"initialize"'*) printf '%s\n' '{"id":1,"result":{}}' ;;
    *'"method":"thread/start"'*) printf '%s\n' '{"id":2,"result":{"thread":{"id":"root"}}}' ;;
    *'"method":"turn/start"'*)
      id=$(printf '%s' "$line" | sed -E 's/^\{"id":([0-9]+).*/\1/')
      printf '{"id":%s,"result":{"turn":{"id":"t1"}}}\n' "$id"
      printf '%s\n' '{"method":"item/started","params":{"threadId":"root","turnId":"t1","item":{"type":"commandExecution","id":"cmd","command":"make","cwd":"/tmp","status":"inProgress"}}}'
      n=0
      while [ $n -lt 160 ]; do
        printf '{"method":"item/commandExecution/outputDelta","params":{"threadId":"root","turnId":"t1","itemId":"cmd","delta":"%s"}}\n' "$line64"
        n=$((n+1))
      done
      printf '%s\n' '{"method":"item/completed","params":{"threadId":"root","turnId":"t1","item":{"type":"commandExecution","id":"cmd","command":"make","cwd":"/tmp","status":"completed","exitCode":0,"aggregatedOutput":"built"}}}'
      printf '%s\n' '{"method":"turn/completed","params":{"threadId":"root","turn":{"id":"t1","status":"completed"}}}'
      ;;
  esac
done
"#;
    #[cfg(unix)]
    const REAL_RUN: &str = "PANDACODE_TOOL_PROGRESS_RUN";

    /// The CLI path is a process-wide setting, so the run happens in a test process of its own.
    #[cfg(unix)]
    #[test]
    fn a_real_run_is_paced() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tool_progress::tests::real_run_child", "--exact", "--ignored", "--nocapture", "--test-threads=1"])
            .env(REAL_RUN, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && stdout.contains("1 passed"), "{stdout}\n{}", String::from_utf8_lossy(&output.stderr));
    }

    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "started by a_real_run_is_paced in its own process"]
    async fn real_run_child() {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os(REAL_RUN).is_none() { return; }
        let root = std::env::temp_dir().join(format!("pandacode-tool-progress-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("codex");
        std::fs::write(&exe, NOISY_CODEX).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(root.join("provider-settings.json"), serde_json::json!({"executablePaths": {"codex": exe}}).to_string()).unwrap();
        crate::provider_settings::setup(&root).unwrap();
        let config = crate::providers::RunConfig {
            session_id: "s".into(), provider: "codex".into(), model: "default".into(),
            reasoning_effort: None, mode: "ask".into(), cwd: root.clone(), resume_id: None,
            prompt: "Build".into(), instructions: String::new(), skill: None, goal: None,
            codex_settings: None, images: Vec::new(), no_fresh_resume_fallback: false,
            install_lock: None, auto_retry: false,
        };
        let (inner, seen) = recorder();
        // A closed input channel means Stop, so the sender lives for the run.
        let (_input, receiver) = tokio::sync::mpsc::unbounded_channel();
        let started = std::time::Instant::now();
        let run = crate::providers::run_with_tools(config, inner, receiver, None, Default::default());
        let result = tokio::time::timeout(Duration::from_secs(30), run).await.expect("the run hung");
        let elapsed = started.elapsed();
        std::fs::remove_dir_all(&root).unwrap();
        let labels = labels(&seen);
        assert!(result.is_ok(), "{result:?}\n{labels:?}");
        let snapshots = labels.iter().filter(|label| label.starts_with("cmd:running:")).count() as u128;
        // The first one, the one held when the command ended, and one per interval: under 130
        // (one per chunk up to the output limit) even for a run that takes the whole timeout.
        assert!((2..=2 + elapsed.as_millis() / INTERVAL.as_millis()).contains(&snapshots), "{snapshots} in {elapsed:?}\n{labels:?}");
        let end = labels.iter().position(|label| label == "cmd:completed:18").expect("the final row");
        assert_eq!(labels[end - 1], "cmd:running:8192", "the newest snapshot goes out before the end\n{labels:?}");
        assert_eq!(labels.last().unwrap(), "done:Finished");
    }
}

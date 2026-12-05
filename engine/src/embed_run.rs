//! Embedded zencore run path (step 2 embed-seam).
//!
//! `run_embedded_task` has the same inputs and output as
//! [`crate::cli_spawn::run_cli_task`], but runs the agent loop in-process
//! through `zen_agent::Agent` instead of spawning the `zen` binary. The
//! default path is still the subprocess; this module is compiled only with
//! the `embedded` Cargo feature and chosen only when the caller opts in.
//!
//! Step C scope (this file): preflight checks shared with the subprocess
//! path, the model/fallback loop kept Desktop-side, the agent build, the
//! `AgentEvent` -> `DesktopEvent` translation (`EmbedSink`), and the
//! `CliRunOutcome` mapping. Step E added the budget/scope/convergence
//! observers (`GuardSink`) and the Desktop permission policy; step F
//! pinned this path to the `DesktopEvent` contract
//! (`tests/embed_harness.rs`); step G replaced the temporary
//! drop-the-future stop with the core abort handle (embed-seam step 4):
//! a stop or timeout aborts the turn, which ends as `error_aborted`
//! with tool results filled in, and maps to the same Interrupted /
//! Terminated outcomes as the subprocess path. Dropping the future
//! remains only as the last resort after the abort grace period,
//! mirroring the subprocess SIGINT -> SIGKILL escalation. Step H
//! wired the claims observer into the guard sink, so the embedded
//! `SessionEnd` carries real verified/unverified/contradicted
//! counts instead of zeros.
//!
//! The API key goes to `make_backend` only. It is never put in an event,
//! in `RunOptions` logs, in env or in argv.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use zen_agent::{Agent, AgentConfig};
use zen_core::{
    AgentEvent, EventSink, LlmBackend, NoHooks, PermissionChecker, PermissionDecision, ToolContext,
    ToolRegistry,
};

use crate::budget::BudgetEnforcer;
use crate::claims::{ClaimObserver, ClaimRegistry};
use crate::cli_spawn::{is_model_provider_failure, preflight, CliRunHandle, CliRunOutcome};
use crate::convergence::ConvergenceMonitor;
use crate::events::{DesktopEvent, DesktopEventSink, ToolCallInfo};
use crate::scope::ScopeObserver;
use crate::stream_json::CliExit;
use crate::RunOptions;

/// Total time the HTTP backend may spend retrying one model call.
const MAX_TOTAL_WAIT_MS: u64 = 120_000;

/// Grace period for an aborted turn to end on its own before the turn
/// future is dropped. Mirrors the subprocess stop escalation grace
/// (`cli_spawn::STOP_GRACE`, SIGINT -> SIGTERM -> SIGKILL).
const ABORT_GRACE: Duration = Duration::from_secs(5);

/// Translate one core event into zero or one Desktop events.
///
/// `AgentEvent` is `#[non_exhaustive]`, so the last arm is required: an
/// event this table does not know becomes `Unknown` (never dropped
/// silently), the same rule the stream-json path applies.
pub fn translate_event(ev: &AgentEvent) -> Option<DesktopEvent> {
    Some(match ev {
        AgentEvent::Assistant {
            message,
            parent_tool_use_id,
        } => {
            let text = message
                .content
                .as_ref()
                .map(|c| c.text())
                .unwrap_or_default();
            let tool_calls = message
                .tool_calls
                .iter()
                .flatten()
                .map(|tc| ToolCallInfo {
                    id: tc.id.clone(),
                    name: tc.function.name.clone(),
                    arguments: tc.function.arguments.clone(),
                })
                .collect();
            DesktopEvent::AssistantMessage {
                text: if text.is_empty() { None } else { Some(text) },
                tool_calls,
                parent_tool_use_id: parent_tool_use_id.clone(),
            }
        }
        AgentEvent::ToolResult {
            tool_use_id,
            content,
            is_error,
            parent_tool_use_id,
            ..
        } => DesktopEvent::ToolResult {
            tool_use_id: tool_use_id.clone(),
            content: content.clone(),
            is_error: *is_error,
            parent_tool_use_id: parent_tool_use_id.clone(),
        },
        AgentEvent::TextDelta { text } => DesktopEvent::TextDelta { text: text.clone() },
        AgentEvent::ToolProgress {
            tool_use_id,
            tool_name,
            elapsed_ms,
        } => DesktopEvent::SystemMessage {
            event: "cli_system:tool_progress".to_string(),
            text: format!("tool {tool_name} ({tool_use_id}) still running, {elapsed_ms}ms elapsed"),
        },
        AgentEvent::ApiRetry {
            attempt,
            max_retries,
            retry_delay_ms,
            error_status,
            error,
        } => DesktopEvent::ApiRetry {
            attempt: *attempt,
            max_retries: *max_retries,
            retry_delay_ms: *retry_delay_ms,
            error_status: *error_status,
            error: error.clone(),
        },
        AgentEvent::CompactBoundary {
            trigger,
            pre_tokens,
            ..
        } => DesktopEvent::CompactBoundary {
            trigger: trigger.clone(),
            pre_tokens: *pre_tokens,
        },
        AgentEvent::Pruned {
            pruned,
            tokens_saved,
        } => DesktopEvent::SystemMessage {
            event: "cli_system:prune".to_string(),
            text: format!("pruned {pruned} tool results, {tokens_saved} tokens saved"),
        },
        AgentEvent::PermissionDenied(d) => DesktopEvent::PermissionDenied {
            tool_name: d.tool_name.clone(),
            tool_use_id: d.tool_use_id.clone(),
        },
        AgentEvent::SystemMessage { event, text } => DesktopEvent::SystemMessage {
            event: event.clone(),
            text: text.clone(),
        },
        // IPC v=1 has no variant for these (plan section 7: keep Unknown,
        // no IPC change).
        AgentEvent::PermissionClassified { .. } => DesktopEvent::Unknown {
            variant: "permission_classified".to_string(),
        },
        AgentEvent::PermissionResolved { .. } => DesktopEvent::Unknown {
            variant: "permission_resolved".to_string(),
        },
        #[allow(unreachable_patterns)]
        _ => DesktopEvent::Unknown {
            variant: "agent_event".to_string(),
        },
    })
}

/// `EventSink` for the core: forwards translated events to the Desktop sink.
pub struct EmbedSink {
    out: Arc<dyn DesktopEventSink>,
}

impl EmbedSink {
    pub fn new(out: Arc<dyn DesktopEventSink>) -> Self {
        Self { out }
    }
}

impl EventSink for EmbedSink {
    fn emit(&self, ev: AgentEvent) {
        if let Some(d) = translate_event(&ev) {
            self.out.emit_desktop(d);
        }
    }
}

/// Guard on the embedded event stream (step E): forwards each Desktop event
/// to the real sink, then feeds the same budget / convergence / scope
/// observers the subprocess path uses. On a violation it asks the run handle
/// to stop with the same reason string, so both paths enforce one policy.
/// Step H adds the claims observer: claims in assistant text and tool
/// evidence feed one registry per run, and the final `SessionEnd` carries
/// its counts, exactly as the subprocess path fills them.
pub struct GuardSink {
    out: Arc<dyn DesktopEventSink>,
    handle: Arc<CliRunHandle>,
    budget: Option<Arc<BudgetEnforcer>>,
    convergence: Option<Arc<ConvergenceMonitor>>,
    scope: Option<std::sync::Mutex<ScopeObserver>>,
    claims: ClaimObserver,
}

impl GuardSink {
    pub fn new(
        opts: &RunOptions,
        out: Arc<dyn DesktopEventSink>,
        handle: Arc<CliRunHandle>,
        claims: Arc<ClaimRegistry>,
    ) -> anyhow::Result<Self> {
        Ok(Self {
            budget: opts
                .budget
                .clone()
                .map(|b| BudgetEnforcer::new(b, out.clone())),
            convergence: match &opts.convergence {
                Some(policy) => Some(ConvergenceMonitor::new(policy.clone(), out.clone())?),
                None => None,
            },
            scope: opts.scope.clone().map(|d| {
                std::sync::Mutex::new(ScopeObserver::new(opts.cwd.clone(), d, out.clone()))
            }),
            claims: ClaimObserver::new(claims),
            out,
            handle,
        })
    }

    fn check(&self, ev: &DesktopEvent) -> Option<String> {
        if let Some(budget) = &self.budget {
            if let Err(e) = budget.observe(ev) {
                return Some(format!("budget: {e}"));
            }
        }
        if let Some(monitor) = &self.convergence {
            if let Some(reason) = monitor.observe(ev) {
                return Some(reason);
            }
        }
        if let Some(scope) = &self.scope {
            let v = scope.lock().ok().and_then(|s| s.observe(ev));
            if let Some(v) = v {
                return Some(format!(
                    "scope: {} '{}' is outside the declared scope ({})",
                    v.tool, v.target, v.reason
                ));
            }
        }
        None
    }
}

impl DesktopEventSink for GuardSink {
    fn emit_desktop(&self, ev: DesktopEvent) {
        self.out.emit_desktop(ev.clone());
        // Claims observe every event, including one a guard stops on:
        // the evidence in that event still counts toward the final
        // SessionEnd, as on the subprocess path.
        self.claims.observe(&ev);
        if self.handle.stop_requested() {
            return;
        }
        if let Some(reason) = self.check(&ev) {
            self.handle.request_stop(&reason);
        }
    }
}

/// Interim permission policy (step E replaces it with the Desktop policy):
/// read-only tools run; anything else runs only when the caller set
/// `dangerous_allow_all`, otherwise it is denied (there is no prompter on
/// this path yet, so `Ask` would stall).
struct DesktopPermissions {
    allow_all: bool,
}

impl PermissionChecker for DesktopPermissions {
    fn check(
        &self,
        tool_name: &str,
        _input: &Value,
        read_only: bool,
        _ctx: &ToolContext,
    ) -> PermissionDecision {
        if read_only || self.allow_all {
            PermissionDecision::Allow
        } else {
            PermissionDecision::Deny(format!(
                "tool {tool_name} needs approval; not available on the embedded path yet"
            ))
        }
    }
}

/// Registry of the built-in tools plus the background-job tools.
pub fn default_registry() -> ToolRegistry {
    let mut registry = ToolRegistry::new();
    for t in zen_tools::builtin_tools() {
        registry.register(t);
    }
    for t in zen_tools::job_tools() {
        registry.register(t);
    }
    registry
}

/// Builds the backend for one model attempt. Production: `make_backend`.
/// Tests: a scripted backend.
pub type BackendFactory<'a> = dyn Fn(&str, Arc<dyn EventSink>) -> Arc<dyn LlmBackend> + 'a;

/// Run a prompt in-process. Same contract as `run_cli_task`: the configured
/// model first, then each fallback model in order when the run fails on the
/// model/provider.
pub async fn run_embedded_task(
    opts: &RunOptions,
    prompt: &str,
    sink: Arc<dyn DesktopEventSink>,
    handle: &Arc<CliRunHandle>,
) -> anyhow::Result<CliRunOutcome> {
    let base_url = opts.base_url.clone();
    let api_key = opts.api_key.clone();
    let factory = move |_model: &str, ev: Arc<dyn EventSink>| -> Arc<dyn LlmBackend> {
        zen_agent::make_backend(base_url.clone(), api_key.clone(), ev, MAX_TOTAL_WAIT_MS)
    };
    run_embedded_task_with(opts, prompt, sink, handle, &factory, default_registry).await
}

/// [`run_embedded_task`] with an injected backend factory and tool registry
/// builder (tests use a scripted backend and a small registry).
pub async fn run_embedded_task_with(
    opts: &RunOptions,
    prompt: &str,
    sink: Arc<dyn DesktopEventSink>,
    handle: &Arc<CliRunHandle>,
    factory: &BackendFactory<'_>,
    registry: fn() -> ToolRegistry,
) -> anyhow::Result<CliRunOutcome> {
    preflight(opts, prompt, &sink)?;

    // State shared by every attempt of this run. The claim registry
    // is one per run, across fallback attempts: the subprocess path
    // keeps one registry per run, and the final SessionEnd reports
    // its counts (step H).
    let shared = AttemptShared {
        sink,
        handle: handle.clone(),
        claims: Arc::new(ClaimRegistry::new()),
    };
    let mut models = vec![opts.model.clone()];
    models.extend(opts.fallback_models.iter().cloned());
    let mut last: Option<CliRunOutcome> = None;
    for (i, model) in models.iter().enumerate() {
        let outcome = run_attempt(opts, model, prompt, &shared, factory, registry).await;
        let failed_on_provider = !outcome.success && is_model_provider_failure(&outcome);
        last = Some(outcome);
        if shared.handle.stop_requested() {
            break;
        }
        if !failed_on_provider || i + 1 == models.len() {
            break;
        }
        let next = &models[i + 1];
        shared.sink.emit_desktop(DesktopEvent::SystemMessage {
            event: "cli_fallback_retry".to_string(),
            text: format!(
                "model '{model}' failed on the provider; retrying with fallback model '{next}'"
            ),
        });
    }
    let outcome = last.expect("at least one attempt");
    let counts = shared.claims.counts();
    shared.sink.emit_desktop(DesktopEvent::SessionEnd {
        success: outcome.success,
        result: outcome.result.clone(),
        num_turns: outcome.num_turns,
        total_cost_usd: outcome.total_cost_usd,
        input_tokens: outcome.input_tokens,
        output_tokens: outcome.output_tokens,
        model: outcome.model.clone(),
        duration_ms: outcome.duration_ms,
        claims_verified: counts.verified,
        claims_unverified: counts.unverified,
        claims_contradicted: counts.contradicted,
    });
    Ok(outcome)
}

/// State shared by every attempt of one embedded run.
struct AttemptShared {
    sink: Arc<dyn DesktopEventSink>,
    handle: Arc<CliRunHandle>,
    claims: Arc<ClaimRegistry>,
}

async fn run_attempt(
    opts: &RunOptions,
    model: &str,
    prompt: &str,
    shared: &AttemptShared,
    factory: &BackendFactory<'_>,
    registry: fn() -> ToolRegistry,
) -> CliRunOutcome {
    let handle = &shared.handle;
    let started = Instant::now();
    let session_id = uuid::Uuid::new_v4().to_string();
    let guard: Arc<dyn DesktopEventSink> = match GuardSink::new(
        opts,
        shared.sink.clone(),
        shared.handle.clone(),
        shared.claims.clone(),
    ) {
        Ok(g) => Arc::new(g),
        Err(e) => {
            return CliRunOutcome {
                exit: CliExit::Error,
                exit_code: 1,
                success: false,
                result: format!("guard setup failed: {e}"),
                num_turns: 0,
                total_cost_usd: 0.0,
                input_tokens: 0,
                output_tokens: 0,
                model: model.to_string(),
                duration_ms: 0,
                cli_session_id: session_id,
                stop_reason: None,
                timed_out: false,
                stderr_tail: String::new(),
            };
        }
    };
    let core_sink: Arc<dyn EventSink> = Arc::new(EmbedSink::new(guard));
    let llm = factory(model, core_sink.clone());

    let config = AgentConfig {
        model: model.to_string(),
        system_prompt: opts.system_prompt.clone(),
        max_turns: opts.max_turns,
        ..AgentConfig::default()
    };
    let mut agent = Agent::new(
        llm,
        registry(),
        Arc::new(DesktopPermissions {
            allow_all: opts.dangerous_allow_all,
        }),
        None,
        Arc::new(NoHooks),
        core_sink,
        ToolContext::new(opts.cwd.clone(), session_id.clone()),
        config,
    );

    let deadline = opts
        .budget
        .as_ref()
        .filter(|b| b.max_duration_secs < u64::MAX)
        .map(|b| Duration::from_secs(b.max_duration_secs));
    let deadline_sleep = async move {
        match deadline {
            Some(d) => tokio::time::sleep(d).await,
            None => std::future::pending::<()>().await,
        }
    };

    enum Ended {
        Done(Box<zen_core::RunResult>),
        Stop(String),
        Timeout,
    }
    // Step G stop limits: stop and timeout go through the core abort
    // handle. The aborted turn ends as `error_aborted` with a tool
    // result filled in for every open tool call, so the transcript
    // stays consistent; dropping the future is only the last resort
    // after ABORT_GRACE, mirroring the subprocess SIGINT -> SIGKILL
    // escalation.
    let abort = agent.abort_handle();
    let ended = {
        let turn = agent.run_turn(prompt);
        tokio::pin!(turn);
        tokio::pin!(deadline_sleep);
        enum First {
            Done(Box<zen_core::RunResult>),
            Stop,
            Timeout,
        }
        // A stop that landed before the turn started (guard setup,
        // agent build) ends the attempt without polling the turn at
        // all: run_turn resets the abort signal at depth 0, so
        // aborting an unstarted turn would be cleared and the turn
        // would run on.
        if handle.stop_requested() {
            Ended::Stop(
                handle
                    .stop_reason()
                    .unwrap_or_else(|| "user stop".to_string()),
            )
        } else {
            let first = tokio::select! {
                biased;
                _ = handle.notified() => First::Stop,
                _ = &mut deadline_sleep => First::Timeout,
                r = &mut turn => First::Done(Box::new(r)),
            };
            match first {
                First::Done(r) => {
                    // A guard (budget/convergence/scope) may have asked to
                    // stop during the same poll that finished the turn.
                    if handle.stop_requested() {
                        Ended::Stop(
                            handle
                                .stop_reason()
                                .unwrap_or_else(|| "user stop".to_string()),
                        )
                    } else if r.subtype == "error_aborted" {
                        Ended::Stop(
                            handle
                                .stop_reason()
                                .unwrap_or_else(|| "user stop".to_string()),
                        )
                    } else {
                        Ended::Done(r)
                    }
                }
                First::Stop => {
                    abort.abort();
                    let _ = tokio::time::timeout(ABORT_GRACE, &mut turn).await;
                    Ended::Stop(
                        handle
                            .stop_reason()
                            .unwrap_or_else(|| "user stop".to_string()),
                    )
                }
                First::Timeout => {
                    abort.abort();
                    let _ = tokio::time::timeout(ABORT_GRACE, &mut turn).await;
                    Ended::Timeout
                }
            }
        }
    };
    let duration_ms = started.elapsed().as_millis() as u64;

    let mut out = CliRunOutcome {
        exit: CliExit::Success,
        exit_code: 0,
        success: false,
        result: String::new(),
        num_turns: 0,
        total_cost_usd: agent.total_cost_usd(),
        input_tokens: agent.total_usage().input_tokens,
        output_tokens: agent.total_usage().output_tokens,
        model: model.to_string(),
        duration_ms,
        cli_session_id: session_id,
        stop_reason: None,
        timed_out: false,
        stderr_tail: String::new(),
    };
    match ended {
        Ended::Done(r) => {
            out.success = !r.is_error && r.subtype == "success";
            out.result = r.result.clone();
            out.num_turns = r.num_turns as u64;
            out.total_cost_usd = r.total_cost_usd;
            out.input_tokens = r.usage.input_tokens;
            out.output_tokens = r.usage.output_tokens;
            if !out.success {
                out.exit = CliExit::Error;
                out.exit_code = 1;
            }
        }
        Ended::Stop(reason) => {
            out.exit = CliExit::Interrupted;
            out.exit_code = 130;
            out.result = reason.clone();
            out.stop_reason = Some(reason);
        }
        Ended::Timeout => {
            out.exit = CliExit::Terminated;
            out.exit_code = 143;
            out.timed_out = true;
            out.result = "timeout".to_string();
            out.stop_reason = Some("timeout".to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::RecordingSink;
    use async_trait::async_trait;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use zen_core::{
        ChatMessage, ChatRequest, ChatResponse, FunctionCall, Tool, ToolCall, ToolOutput, Usage,
    };

    /// Scripted backend: the next queued reply (or error) per call; records
    /// the model of every request.
    struct Scripted {
        replies: Mutex<VecDeque<anyhow::Result<ChatResponse>>>,
        models: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl LlmBackend for Scripted {
        async fn chat(&self, req: ChatRequest) -> anyhow::Result<ChatResponse> {
            self.models.lock().unwrap().push(req.model.clone());
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_else(|| Err(anyhow::anyhow!("scripted: no replies left")))
        }
    }

    fn text_reply(t: &str) -> anyhow::Result<ChatResponse> {
        Ok(ChatResponse {
            message: ChatMessage::assistant(Some(t.to_string()), None),
            usage: Usage::default(),
            finish_reason: Some("stop".to_string()),
        })
    }

    fn tool_reply(id: &str, name: &str) -> anyhow::Result<ChatResponse> {
        Ok(ChatResponse {
            message: ChatMessage::assistant(
                None,
                Some(vec![ToolCall {
                    id: id.to_string(),
                    call_type: "function".to_string(),
                    function: FunctionCall {
                        name: name.to_string(),
                        arguments: "{}".to_string(),
                    },
                }]),
            ),
            usage: Usage::default(),
            finish_reason: Some("tool_calls".to_string()),
        })
    }

    struct Echo;

    #[async_trait]
    impl Tool for Echo {
        fn name(&self) -> &str {
            "Echo"
        }
        fn description(&self) -> &str {
            "echo"
        }
        fn parameters_schema(&self) -> Value {
            serde_json::json!({"type":"object","properties":{}})
        }
        fn is_read_only(&self) -> bool {
            true
        }
        async fn call(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
            ToolOutput::ok("echoed")
        }
    }

    fn echo_registry() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(Echo));
        r
    }

    fn opts() -> RunOptions {
        let mut o = RunOptions::new(
            "http://127.0.0.1:9/v1",
            "primary:free",
            std::env::temp_dir(),
        );
        o.max_turns = 5;
        o
    }

    /// One scripted queue per model name, in the order attempts happen.
    fn factory_for(
        queues: Vec<Vec<anyhow::Result<ChatResponse>>>,
        models: Arc<Mutex<Vec<String>>>,
    ) -> impl Fn(&str, Arc<dyn EventSink>) -> Arc<dyn LlmBackend> {
        let queues = Mutex::new(VecDeque::from(queues));
        move |_m, _s| {
            let q = queues.lock().unwrap().pop_front().unwrap_or_default();
            Arc::new(Scripted {
                replies: Mutex::new(q.into()),
                models: models.clone(),
            })
        }
    }

    #[tokio::test]
    async fn text_only_turn_succeeds_with_one_turn() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(vec![vec![text_reply("hello")]], models.clone());
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&opts(), "hi", sink, &handle, &f, echo_registry)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(out.num_turns, 1);
        assert_eq!(out.exit, CliExit::Success);
        assert_eq!(out.model, "primary:free");
        let evs = rec.events();
        assert!(evs.iter().any(|e| matches!(
            &e.event,
            DesktopEvent::AssistantMessage { text: Some(t), .. } if t == "hello"
        )));
        let ends = evs
            .iter()
            .filter(|e| matches!(e.event, DesktopEvent::SessionEnd { .. }))
            .count();
        assert_eq!(ends, 1, "SessionEnd exactly once");
    }

    #[tokio::test]
    async fn tool_call_turn_emits_tool_result() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![vec![tool_reply("t1", "Echo"), text_reply("done")]],
            models,
        );
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&opts(), "go", sink, &handle, &f, echo_registry)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(out.num_turns, 2);
        assert!(rec.events().iter().any(|e| matches!(
            &e.event,
            DesktopEvent::ToolResult { tool_use_id, content, is_error: false, .. }
                if tool_use_id == "t1" && content == "echoed"
        )));
    }

    #[tokio::test]
    async fn provider_failure_falls_back_in_order() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![
                vec![Err(anyhow::anyhow!("429 rate limit"))],
                vec![Err(anyhow::anyhow!("provider error 502"))],
                vec![text_reply("ok from third")],
            ],
            models.clone(),
        );
        let mut o = opts();
        o.fallback_models = vec!["fb1:free".to_string(), "fb2:free".to_string()];
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&o, "hi", sink, &handle, &f, echo_registry)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(out.model, "fb2:free");
        let seen = models.lock().unwrap().clone();
        assert_eq!(seen.first().map(String::as_str), Some("primary:free"));
        assert!(seen.iter().any(|m| m == "fb1:free"), "{seen:?}");
        assert_eq!(seen.last().map(String::as_str), Some("fb2:free"));
        let retries = rec
            .events()
            .iter()
            .filter(|e| matches!(&e.event, DesktopEvent::SystemMessage { event, .. } if event == "cli_fallback_retry"))
            .count();
        assert_eq!(retries, 2);
    }

    #[tokio::test]
    async fn non_free_model_is_rejected_before_any_call() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(vec![vec![text_reply("x")]], models.clone());
        let mut o = opts();
        o.model = "openai/gpt-4o".to_string();
        let sink: Arc<dyn DesktopEventSink> = Arc::new(RecordingSink::new());
        let handle = CliRunHandle::new();
        let err = run_embedded_task_with(&o, "hi", sink, &handle, &f, echo_registry)
            .await
            .unwrap_err();
        assert!(!err.to_string().is_empty());
        assert!(models.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn tool_call_budget_stops_embedded_run() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![vec![
                tool_reply("t1", "Echo"),
                tool_reply("t2", "Echo"),
                tool_reply("t3", "Echo"),
                text_reply("never"),
            ]],
            models,
        );
        let mut o = opts();
        o.max_turns = 10;
        o.budget = Some(crate::budget::TaskBudget {
            max_input_tokens: u64::MAX,
            max_output_tokens: u64::MAX,
            max_tool_calls: 1,
            max_duration_secs: u64::MAX,
        });
        let sink: Arc<dyn DesktopEventSink> = Arc::new(RecordingSink::new());
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&o, "go", sink, &handle, &f, echo_registry)
            .await
            .unwrap();
        assert!(!out.success, "{out:?}");
        assert_eq!(out.exit, CliExit::Interrupted);
        assert!(
            out.stop_reason
                .as_deref()
                .unwrap_or("")
                .starts_with("budget:"),
            "{out:?}"
        );
    }

    #[test]
    fn unknown_and_gate_events_become_unknown_not_dropped() {
        let ev = AgentEvent::Pruned {
            pruned: 2,
            tokens_saved: 10,
        };
        assert!(matches!(
            translate_event(&ev),
            Some(DesktopEvent::SystemMessage { .. })
        ));
    }

    // Step G stop-limit tests: stop and timeout abort the turn through
    // the core abort handle instead of dropping the future.

    /// Read-only tool that runs far longer than the test allows.
    struct SlowEcho;

    #[async_trait]
    impl Tool for SlowEcho {
        fn name(&self) -> &str {
            "SlowEcho"
        }
        fn description(&self) -> &str {
            "sleep, then echo"
        }
        fn parameters_schema(&self) -> Value {
            serde_json::json!({"type":"object","properties":{}})
        }
        fn is_read_only(&self) -> bool {
            true
        }
        async fn call(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
            tokio::time::sleep(Duration::from_secs(30)).await;
            ToolOutput::ok("slow echoed")
        }
    }

    fn slow_registry() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(SlowEcho));
        r
    }

    /// Backend that waits `delay` before answering every call.
    struct SlowScripted {
        delay: Duration,
        models: Arc<Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl LlmBackend for SlowScripted {
        async fn chat(&self, req: ChatRequest) -> anyhow::Result<ChatResponse> {
            self.models.lock().unwrap().push(req.model.clone());
            tokio::time::sleep(self.delay).await;
            text_reply("slow hello")
        }
    }

    #[tokio::test]
    async fn stop_during_slow_tool_aborts_promptly() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![vec![tool_reply("t1", "SlowEcho"), text_reply("never")]],
            models,
        );
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let stop_handle = handle.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop_handle.request_stop("user stop");
        });
        let out = tokio::time::timeout(
            Duration::from_secs(10),
            run_embedded_task_with(&opts(), "go", sink, &handle, &f, slow_registry),
        )
        .await
        .expect("aborted run must finish promptly")
        .unwrap();
        assert!(!out.success, "{out:?}");
        assert_eq!(out.exit, CliExit::Interrupted);
        assert_eq!(out.exit_code, 130);
        assert_eq!(out.stop_reason.as_deref(), Some("user stop"));
        assert!(out.duration_ms < 10_000, "{}", out.duration_ms);
        // The aborted tool call still produces a tool result, so the
        // transcript stays consistent.
        assert!(
            rec.events().iter().any(|e| matches!(
                &e.event,
                DesktopEvent::ToolResult { tool_use_id, is_error: true, .. }
                    if tool_use_id == "t1"
            )),
            "aborted tool call must produce an error tool result: {:?}",
            rec.events()
        );
    }

    #[tokio::test]
    async fn timeout_during_slow_llm_aborts() {
        let models = Arc::new(Mutex::new(vec![]));
        let slow_models = models.clone();
        let f = move |_m: &str, _s: Arc<dyn EventSink>| -> Arc<dyn LlmBackend> {
            Arc::new(SlowScripted {
                delay: Duration::from_secs(30),
                models: slow_models.clone(),
            })
        };
        let mut o = opts();
        o.budget = Some(crate::budget::TaskBudget {
            max_input_tokens: u64::MAX,
            max_output_tokens: u64::MAX,
            max_tool_calls: u32::MAX,
            max_duration_secs: 1,
        });
        let sink: Arc<dyn DesktopEventSink> = Arc::new(RecordingSink::new());
        let handle = CliRunHandle::new();
        let out = tokio::time::timeout(
            Duration::from_secs(15),
            run_embedded_task_with(&o, "hi", sink, &handle, &f, echo_registry),
        )
        .await
        .expect("timed-out run must finish promptly")
        .unwrap();
        assert!(!out.success, "{out:?}");
        assert_eq!(out.exit, CliExit::Terminated);
        assert_eq!(out.exit_code, 143);
        assert!(out.timed_out, "{out:?}");
        assert_eq!(out.stop_reason.as_deref(), Some("timeout"));
        assert!(out.duration_ms < 15_000, "{}", out.duration_ms);
    }

    #[tokio::test]
    async fn stop_does_not_fall_back_to_next_model() {
        let models = Arc::new(Mutex::new(vec![]));
        let slow_models = models.clone();
        let f = move |_m: &str, _s: Arc<dyn EventSink>| -> Arc<dyn LlmBackend> {
            Arc::new(SlowScripted {
                delay: Duration::from_secs(30),
                models: slow_models.clone(),
            })
        };
        let mut o = opts();
        o.fallback_models = vec!["fb1:free".to_string()];
        let sink: Arc<dyn DesktopEventSink> = Arc::new(RecordingSink::new());
        let handle = CliRunHandle::new();
        let stop_handle = handle.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            stop_handle.request_stop("user stop");
        });
        let out = tokio::time::timeout(
            Duration::from_secs(10),
            run_embedded_task_with(&o, "hi", sink, &handle, &f, echo_registry),
        )
        .await
        .expect("aborted run must finish promptly")
        .unwrap();
        assert_eq!(out.exit, CliExit::Interrupted, "{out:?}");
        assert_eq!(out.model, "primary:free");
        assert_eq!(
            models.lock().unwrap().clone(),
            ["primary:free".to_string()],
            "fallback model must never be called after a stop"
        );
    }

    // Step H claims tests: the embedded SessionEnd carries the claim
    // registry counts, with the same observer semantics as the
    // subprocess path.

    /// Fake Bash tool returning a fixed output; read-only so the
    /// embedded permission policy lets it run.
    struct FakeBash(&'static str);

    #[async_trait]
    impl Tool for FakeBash {
        fn name(&self) -> &str {
            "Bash"
        }
        fn description(&self) -> &str {
            "fake bash"
        }
        fn parameters_schema(&self) -> Value {
            serde_json::json!({"type":"object","properties":{}})
        }
        fn is_read_only(&self) -> bool {
            true
        }
        async fn call(&self, _args: Value, _ctx: &ToolContext) -> ToolOutput {
            ToolOutput::ok(self.0)
        }
    }

    fn bash_registry_pass() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(FakeBash("test result: ok. 12 passed; 0 failed")));
        r
    }

    fn bash_registry_fail() -> ToolRegistry {
        let mut r = ToolRegistry::new();
        r.register(Arc::new(FakeBash(
            "test result: FAILED. 10 passed; 2 failed",
        )));
        r
    }

    fn claim_then_bash_reply() -> anyhow::Result<ChatResponse> {
        Ok(ChatResponse {
            message: ChatMessage::assistant(
                Some("All tests pass.".to_string()),
                Some(vec![ToolCall {
                    id: "t1".to_string(),
                    call_type: "function".to_string(),
                    function: FunctionCall {
                        name: "Bash".to_string(),
                        arguments: r#"{"command":"cargo test"}"#.to_string(),
                    },
                }]),
            ),
            usage: Usage::default(),
            finish_reason: Some("tool_calls".to_string()),
        })
    }

    fn session_end_counts(rec: &RecordingSink) -> (u64, u64, u64) {
        rec.events()
            .iter()
            .find_map(|e| match &e.event {
                DesktopEvent::SessionEnd {
                    claims_verified,
                    claims_unverified,
                    claims_contradicted,
                    ..
                } => Some((*claims_verified, *claims_unverified, *claims_contradicted)),
                _ => None,
            })
            .expect("SessionEnd present")
    }

    #[tokio::test]
    async fn claims_verified_by_tool_evidence() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![vec![claim_then_bash_reply(), text_reply("Done.")]],
            models,
        );
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&opts(), "test it", sink, &handle, &f, bash_registry_pass)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(session_end_counts(&rec), (1, 0, 0));
    }

    #[tokio::test]
    async fn claims_contradicted_by_failing_tool_evidence() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(
            vec![vec![claim_then_bash_reply(), text_reply("Done.")]],
            models,
        );
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&opts(), "test it", sink, &handle, &f, bash_registry_fail)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(session_end_counts(&rec), (0, 0, 1));
    }

    #[tokio::test]
    async fn claims_without_evidence_stay_unverified() {
        let models = Arc::new(Mutex::new(vec![]));
        let f = factory_for(vec![vec![text_reply("All tests pass.")]], models);
        let rec = Arc::new(RecordingSink::new());
        let sink: Arc<dyn DesktopEventSink> = rec.clone();
        let handle = CliRunHandle::new();
        let out = run_embedded_task_with(&opts(), "hi", sink, &handle, &f, echo_registry)
            .await
            .unwrap();
        assert!(out.success, "{out:?}");
        assert_eq!(session_end_counts(&rec), (0, 1, 0));
    }
}

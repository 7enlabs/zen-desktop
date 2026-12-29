//! Minimal MCP (Model Context Protocol) server over stdio for Zen Desktop.
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout, one request per
//! line, one response per line. No framework, std only + serde.
//!
//! Every tool call goes through `approval_gate::gate_tool_call` first:
//!   never-tier   -> DENIED
//!   not in policy-> DENIED (default-deny; policy comes only from
//!                   <home>/.config/zen-desktop/mcp-policy.json, a
//!                   0700 dir owned by the user; no env override)
//!   ask-first    -> APPROVAL_REQUIRED unless an unexpired, single-use grant
//!                   exists for this session + tool + idempotency key
//!   auto         -> allowed once policy names it
//! Only after the gate allows a call does the tool actually run. Read-only
//! tools are auto-tier; `zen_run_task` (spawns `zen -p`) is ask-first.
//!
//! Sessions: read tools default to session "*" (any); `zen_run_task` runs in
//! args.session_id or "mcp-default". An approval granted for session A never
//! authorizes session B (gate semantics, same as Sen).

use std::io::{BufRead, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::approval_gate::{
    classify_tool, gate_tool_call, ActivityLog, Approval, ApprovalStore, ApprovalTier,
    GateDecision, ToolCall, ToolPolicy,
};
use crate::events::DesktopEventSink;
use crate::session_store::SessionStore;
use crate::timeline;

const DEFAULT_SESSION: &str = "mcp-default";
const PROTOCOL_VERSION: &str = "2025-06-18";

pub struct McpState {
    pub policy: ToolPolicy,
    pub approvals: ApprovalStore,
    pub log: ActivityLog,
    /// Verified 0700 config dir owned by this user; None when missing
    /// or unsafe (then policy/grants are empty and persist fails closed).
    pub config_dir: Option<PathBuf>,
}

impl McpState {
    /// Build state from `<home>/.config/zen-desktop/mcp-policy.json`
    /// (`{"allow": ["..."]}`) and the signed grants file. Missing or
    /// insecure config dir -> empty policy -> default-deny everything.
    /// No environment variable can redirect the config dir or add
    /// allow rules (F1: approval/policy must not come from an
    /// env-chosen directory).
    pub fn from_env() -> McpState {
        let mut policy = ToolPolicy::new();
        let config_dir = secure_config_dir();
        if let Some(dir) = &config_dir {
            let path = dir.join("mcp-policy.json");
            if let Ok(text) = std::fs::read_to_string(&path) {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    if let Some(arr) = v.get("allow").and_then(|a| a.as_array()) {
                        for item in arr {
                            if let Some(s) = item.as_str() {
                                if !s.trim().is_empty() {
                                    policy.allow_tool(s);
                                }
                            }
                        }
                    }
                }
            }
        }
        let mut state = McpState {
            policy,
            approvals: ApprovalStore::new(),
            log: ActivityLog::new(),
            config_dir,
        };
        state.load_grants();
        state
    }

    /// Write the live grants back to the signed `approvals.json` after
    /// an ask-first grant is spent, so a single-use approval cannot
    /// come back. Returns Err on any failure: the caller must fail
    /// closed (do not run the tool) because the old file would still
    /// hold the spent grant (F4).
    pub fn persist_grants(&mut self) -> Result<(), String> {
        let dir = self
            .config_dir
            .clone()
            .ok_or("config dir missing or not private (0700, owned)")?;
        let key = ensure_key(&dir)?;
        let mut grants = self.approvals.list();
        grants.sort_by(|a, b| {
            (&a.session_id, &a.tool_name, &a.idempotency_key).cmp(&(
                &b.session_id,
                &b.tool_name,
                &b.idempotency_key,
            ))
        });
        let canonical = serde_json::to_string(&grants).map_err(|e| e.to_string())?;
        let mac = hmac_sha256_hex(&key, canonical.as_bytes());
        let signed = SignedGrants { grants, mac };
        let text = serde_json::to_string_pretty(&signed).map_err(|e| e.to_string())?;
        write_atomic(&dir.join("approvals.json"), text.as_bytes())
    }

    /// Seed approvals from the signed `<config>/approvals.json`.
    /// The file must carry an HMAC-SHA256 made with
    /// `<config>/approvals.key` (0600, owner). A plain JSON file, a
    /// missing key or a bad MAC loads nothing (fail closed, F1).
    pub fn load_grants(&mut self) {
        self.approvals = ApprovalStore::new();
        let Some(dir) = self.config_dir.clone() else {
            return;
        };
        let Ok(text) = std::fs::read_to_string(dir.join("approvals.json")) else {
            return;
        };
        let Ok(signed) = serde_json::from_str::<SignedGrants>(&text) else {
            return;
        };
        let Some(key) = read_key(&dir) else {
            return;
        };
        let Ok(canonical) = serde_json::to_string(&signed.grants) else {
            return;
        };
        if hmac_sha256_hex(&key, canonical.as_bytes()) != signed.mac {
            return;
        }
        for a in signed.grants {
            if a.expires_at_secs > crate::approval_gate::epoch_seconds_now_u64() {
                self.approvals.grant_with_expiry_args(
                    &a.tool_name,
                    &a.idempotency_key,
                    &a.granted_by,
                    &a.session_id,
                    a.expires_at_secs,
                    &a.args_hash,
                );
            }
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct SignedGrants {
    grants: Vec<Approval>,
    mac: String,
}

/// Fixed user config dir: `<real home>/.config/zen-desktop`.
fn config_dir_for(home: &str) -> PathBuf {
    PathBuf::from(home).join(".config").join("zen-desktop")
}

/// The home comes from the password database entry of the effective
/// user, never from the environment (F1). HOME, ZEN_CONFIG_DIR and
/// XDG_CONFIG_HOME are all writable by whoever spawns this process, and
/// an env var must never choose where approvals are read from.
#[cfg(unix)]
fn config_dir() -> Option<PathBuf> {
    use std::ffi::CStr;
    let mut buf = vec![0u8; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            libc::geteuid(),
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    let home = unsafe { CStr::from_ptr(pwd.pw_dir) }.to_str().ok()?;
    if home.trim().is_empty() {
        return None;
    }
    Some(config_dir_for(home))
}

/// ponytail: no known-folder lookup on Windows yet, so approvals stay
/// fail-closed there instead of trusting USERPROFILE. Add
/// SHGetKnownFolderPath when the desktop ships on Windows.
#[cfg(not(unix))]
fn config_dir() -> Option<PathBuf> {
    None
}

/// Config dir only when it exists, is a directory, owned by this
/// process user, and has no group/other permission bits (0700).
fn secure_config_dir() -> Option<PathBuf> {
    let dir = config_dir()?;
    let meta = std::fs::metadata(&dir).ok()?;
    if !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        let uid = meta.uid();
        if uid != unsafe { libc::geteuid() } {
            return None;
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return None;
        }
    }
    Some(dir)
}

/// Create a new file that is private to this user: mode 0600 on Unix,
/// the platform default on Windows (the config dir check covers it).
fn open_private(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn read_key(dir: &Path) -> Option<Vec<u8>> {
    let path = dir.join("approvals.key");
    #[cfg_attr(not(unix), allow(unused_variables))]
    let meta = std::fs::metadata(&path).ok()?;
    #[cfg(unix)]
    if meta.permissions().mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    if bytes.len() < 32 {
        return None;
    }
    Some(bytes)
}

fn ensure_key(dir: &Path) -> Result<Vec<u8>, String> {
    if let Some(key) = read_key(dir) {
        return Ok(key);
    }
    let path = dir.join("approvals.key");
    if path.exists() {
        return Err("approvals.key has unsafe permissions or is too short".to_string());
    }
    // Cross-platform random: two v4 UUIDs (uuid crate reads OS randomness),
    // 244 bits of entropy. /dev/urandom only exists on Unix.
    let mut key = Vec::with_capacity(32);
    for _ in 0..2 {
        key.extend_from_slice(uuid::Uuid::new_v4().as_bytes());
    }
    let mut f = open_private(&path).map_err(|e| format!("cannot create approvals.key: {e}"))?;
    f.write_all(&key).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    Ok(key)
}

fn hmac_sha256_hex(key: &[u8], msg: &[u8]) -> String {
    const BLOCK: usize = 64;
    let mut k = [0u8; BLOCK];
    if key.len() > BLOCK {
        let mut h = Sha256::new();
        h.update(key);
        let d = h.finalize();
        k[..d.len()].copy_from_slice(&d);
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut ipad = [0x36u8; BLOCK];
    let mut opad = [0x5cu8; BLOCK];
    for i in 0..BLOCK {
        ipad[i] ^= k[i];
        opad[i] ^= k[i];
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(msg);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner);
    let out = outer.finalize();
    let mut hex = String::with_capacity(64);
    for b in out {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    let mut f = open_private(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
    f.write_all(data).map_err(|e| e.to_string())?;
    f.sync_all().map_err(|e| e.to_string())?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))?;
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

/// SHA-256 hex of the canonical JSON of tool arguments. serde_json
/// maps are ordered by key, so the same logical args always hash the
/// same. Empty object -> hash of "{}".
fn args_hash_of(args: &Value) -> String {
    let canonical = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
    let mut h = Sha256::new();
    h.update(canonical.as_bytes());
    let d = h.finalize();
    let mut hex = String::with_capacity(64);
    for b in d {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

/// base_url host allowlist (F3): only the gateway and its subdomains
/// over https. Any other host is refused before the gate.
///
/// A URL parser treats a backslash as `/` in an https URL, so
/// `https://evil.tld\.noibo.net/v1` really reaches host `evil.tld`
/// while a naive suffix check reads the authority as
/// `evil.tld\.noibo.net` and accepts it. The same trick slips past an
/// `@` userinfo check (`https://evil.tld\@r.noibo.net`). So: no
/// backslash, whitespace or control character anywhere in the URL; no
/// `@` or percent-escape in the authority; and the host itself must be
/// plain `[a-z0-9.-]`, equal to the gateway or ending in `.noibo.net`.
fn base_url_allowed(base_url: &str) -> bool {
    if base_url
        .chars()
        .any(|c| c == '\\' || c.is_control() || c.is_whitespace())
    {
        return false;
    }
    let rest = match base_url.strip_prefix("https://") {
        Some(r) => r,
        None => return false,
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') || authority.contains('%') {
        return false;
    }
    let host_port = authority;
    let host = if let Some(h) = host_port.strip_prefix('[') {
        h.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return false;
    }
    host == "r.noibo.net" || host.ends_with(".noibo.net")
}

fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "zen_list_sessions",
            "description": "List saved Zen Desktop sessions (id, title, model, cwd, message count).",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
        }),
        json!({
            "name": "zen_get_timeline",
            "description": "Read the timeline (reasoning, tool calls, messages) of one saved session.",
            "inputSchema": {
                "type": "object",
                "properties": {"session_id": {"type": "string"}},
                "required": ["session_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "zen_get_log_since",
            "description": "Read raw desktop event envelopes of a saved session starting at index `since`.",
            "inputSchema": {
                "type": "object",
                "properties": {"session_id": {"type": "string"}, "since": {"type": "integer"}},
                "required": ["session_id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "zen_run_task",
            "description": "Run a Zen Desktop task (spawns the zen CLI). Requires an approval for tool=zen_run_task with the same session_id and idempotency_key.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "prompt": {"type": "string"},
                    "session_id": {"type": "string"},
                    "idempotency_key": {"type": "string"},
                    "cwd": {"type": "string"},
                    "model": {"type": "string"},
                    "base_url": {"type": "string"}
                },
                "required": ["prompt", "idempotency_key"],
                "additionalProperties": false
            }
        }),
    ]
}

/// Handle one parsed JSON-RPC message. Returns the response line, or None
/// for notifications (no `id`).
pub fn handle_message(state: &mut McpState, msg: &Value) -> Option<Value> {
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let id = msg.get("id").cloned();
    let params = msg.get("params").cloned().unwrap_or(Value::Null);

    // Notifications (no id) never get a response.
    let rid = id?;
    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": params.get("protocolVersion").and_then(|v| v.as_str()).unwrap_or(PROTOCOL_VERSION),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": "zen-desktop", "version": env!("CARGO_PKG_VERSION")}
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_defs()})),
        "tools/call" => call_tool(state, &params),
        other => Err((-32601, format!("method not found: {other}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": rid, "result": r}),
        Err((code, message)) => {
            json!({"jsonrpc": "2.0", "id": rid, "error": {"code": code, "message": message}})
        }
    })
}

fn call_tool(state: &mut McpState, params: &Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(|n| n.as_str())
        .ok_or((-32602, "missing tool name".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let idem = match args
        .get("idempotency_key")
        .and_then(|k| k.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        Some(k) => k.to_string(),
        None => {
            // F5: an ask-first tool must name its own idempotency key;
            // silently sharing `mcp-<pid>` would collapse distinct
            // calls into one grant and one idempotency namespace.
            if classify_tool(name) == ApprovalTier::AskFirst {
                return Err((
                    -32602,
                    "missing idempotency_key: ask-first tools require a non-empty idempotency_key"
                        .to_string(),
                ));
            }
            format!("mcp-{}", std::process::id())
        }
    };
    let session = args
        .get("session_id")
        .and_then(|s| s.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(DEFAULT_SESSION)
        .to_string();
    let actor = "mcp";
    // F2: an approval is bound to these exact arguments.
    let args_hash = args_hash_of(&args);

    let ev = gate_tool_call(
        &state.policy,
        &mut state.approvals,
        &mut state.log,
        actor,
        &ToolCall::new(name, &idem, &session, &args_hash),
    );
    let tier = ev.tier.as_str();
    match ev.decision {
        GateDecision::Deny => Ok(tool_error(name, tier, &ev.reason)),
        GateDecision::AskFirst => Ok(json!({
            "content": [{"type": "text", "text": format!("APPROVAL_REQUIRED: {}", ev.reason)}],
            "isError": true
        })),
        GateDecision::Allow => {
            if ev.tier == ApprovalTier::AskFirst {
                // F4: persist before running. A failed write leaves the
                // spent grant on disk, so the call must not run.
                if let Err(e) = state.persist_grants() {
                    return Err((
                        -32603,
                        format!("approval could not be persisted, refusing to run: {e}"),
                    ));
                }
            }
            match run_tool(name, &args) {
                Ok(text) => Ok(json!({
                    "content": [{"type": "text", "text": text}],
                    "isError": false
                })),
                Err(e) => Ok(tool_error(name, tier, &e)),
            }
        }
    }
}

fn tool_error(name: &str, tier: &str, reason: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": format!("{name} (tier {tier}): {reason}")}],
        "isError": true
    })
}

struct NullSink;
impl DesktopEventSink for NullSink {
    fn emit_desktop(&self, _ev: crate::events::DesktopEvent) {}
}

fn run_tool(name: &str, args: &Value) -> Result<String, String> {
    match name {
        "zen_list_sessions" => {
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let sessions = store.list_sessions().map_err(|e| e.to_string())?;
            serde_json::to_string(&sessions).map_err(|e| e.to_string())
        }
        "zen_get_timeline" => {
            let sid = str_arg(args, "session_id")?;
            validate_session_id(&sid)?;
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let raw = std::fs::read_to_string(store.root().join(format!("{sid}.ndjson")))
                .map_err(|e| e.to_string())?;
            let envs = crate::events::parse_ndjson(&raw).map_err(|e| e.to_string())?;
            let entries = timeline::build_timeline(&envs);
            serde_json::to_string(&entries).map_err(|e| e.to_string())
        }
        "zen_get_log_since" => {
            let sid = str_arg(args, "session_id")?;
            validate_session_id(&sid)?;
            let since = args.get("since").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
            let store = SessionStore::with_default_root().map_err(|e| e.to_string())?;
            let raw = std::fs::read_to_string(store.root().join(format!("{sid}.ndjson")))
                .map_err(|e| e.to_string())?;
            let envs = crate::events::parse_ndjson(&raw).map_err(|e| e.to_string())?;
            let slice: Vec<_> = envs.into_iter().skip(since).collect();
            serde_json::to_string(&slice).map_err(|e| e.to_string())
        }
        "zen_run_task" => {
            let prompt = str_arg(args, "prompt")?;
            let cwd = args
                .get("cwd")
                .and_then(|c| c.as_str())
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let model = args
                .get("model")
                .and_then(|m| m.as_str())
                .unwrap_or("deepseek-v4.1-flash")
                .to_string();
            if !crate::cost_firewall::is_free_model(&model) {
                return Err(format!("only free models are allowed (got {model:?})"));
            }
            let base_url = args
                .get("base_url")
                .and_then(|b| b.as_str())
                .unwrap_or("")
                .to_string();
            if base_url.trim().is_empty() {
                return Err("no base_url: pass a free OpenAI-compatible endpoint".to_string());
            }
            if !base_url_allowed(&base_url) {
                return Err(format!(
                    "base_url host not allowed: only https://r.noibo.net or https://*.noibo.net (got {base_url:?})"
                ));
            }
            let opts = crate::RunOptions::new(base_url, model, cwd);
            let handle = crate::CliRunHandle::new();
            let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
            let outcome = rt
                .block_on(crate::run_task(
                    &opts,
                    &prompt,
                    std::sync::Arc::new(NullSink),
                    &handle,
                ))
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "exit_code": outcome.exit_code,
                "success": outcome.success,
                "result": outcome.result,
                "num_turns": outcome.num_turns,
                "model": outcome.model,
                "duration_ms": outcome.duration_ms,
                "stop_reason": outcome.stop_reason,
                "timed_out": outcome.timed_out
            })
            .to_string())
        }
        other => Err(format!("unknown tool: {other}")),
    }
}

fn str_arg(args: &Value, key: &str) -> Result<String, String> {
    args.get(key)
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| format!("missing string argument: {key}"))
}

fn validate_session_id(sid: &str) -> Result<(), String> {
    // Allowlist, not denylist: 1..=64 chars of [A-Za-z0-9._-], no
    // leading dot and no ".." so it can never be a path fragment.
    let ok = !sid.is_empty()
        && sid.len() <= 64
        && !sid.starts_with('.')
        && !sid.contains("..")
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    if !ok {
        return Err("invalid session id".to_string());
    }
    Ok(())
}

/// Read stdin line by line, answer each request, flush.
pub fn serve_stdio() -> std::io::Result<()> {
    let mut state = McpState::from_env();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc": "2.0", "id": Value::Null, "error": {"code": -32700, "message": format!("parse error: {e}")}});
                writeln!(out, "{err}")?;
                out.flush()?;
                continue;
            }
        };
        if let Some(resp) = handle_message(&mut state, &msg) {
            writeln!(out, "{resp}")?;
            out.flush()?;
        }
    }
    Ok(())
}

/// True when argv asks for the stdio MCP server.
pub fn wants_mcp_server(args: &[String]) -> bool {
    args.iter().any(|a| a == "--mcp-server")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 0700 on Unix; on Windows the directory owns its ACL already.
    fn chmod_private(dir: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = dir;
    }
    use crate::approval_gate::{ActivityLog, ApprovalStore, ToolPolicy};

    fn state_with(allow: &[&str]) -> McpState {
        let mut policy = ToolPolicy::new();
        for t in allow {
            policy.allow_tool(t);
        }
        McpState {
            policy,
            approvals: ApprovalStore::new(),
            log: ActivityLog::new(),
            config_dir: None,
        }
    }

    #[test]
    fn initialize_reports_tools_capability() {
        let mut st = state_with(&[]);
        let msg = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}});
        let resp = handle_message(&mut st, &msg).unwrap();
        assert_eq!(resp["result"]["capabilities"]["tools"], json!({}));
        assert_eq!(resp["result"]["serverInfo"]["name"], "zen-desktop");
    }

    #[test]
    fn tools_list_has_four_tools() {
        let mut st = state_with(&[]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        )
        .unwrap();
        let names: Vec<_> = resp["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            names,
            vec![
                "zen_list_sessions",
                "zen_get_timeline",
                "zen_get_log_since",
                "zen_run_task"
            ]
        );
    }

    #[test]
    fn default_deny_blocks_even_auto_tool() {
        let mut st = state_with(&[]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"zen_list_sessions","arguments":{}}}),
        ).unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("default-deny"));
    }

    #[test]
    fn policy_allows_auto_tool_and_it_runs() {
        let mut st = state_with(&["zen_list_sessions"]);
        let resp = handle_message(
            &mut st,
            &json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"zen_list_sessions","arguments":{}}}),
        ).unwrap();
        // Either the session store is readable (isError false) or an IO error
        // string, but never a gate refusal.
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.contains("default-deny"), "{text}");
        assert!(!text.contains("APPROVAL_REQUIRED"), "{text}");
    }

    #[test]
    fn ask_first_requires_approval_then_runs_or_errors() {
        let mut st = state_with(&["zen_run_task"]);
        let call = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"zen_run_task","arguments":{"prompt":"hi","idempotency_key":"k1","session_id":"s1"}}});
        let first = handle_message(&mut st, &call).unwrap();
        assert!(first["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("APPROVAL_REQUIRED"));
        let call_args = json!({"prompt":"hi","idempotency_key":"k1","session_id":"s1"});
        let dir = std::env::temp_dir().join(format!("zen-mcp-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        chmod_private(&dir);
        st.config_dir = Some(dir);
        st.approvals.grant_args(
            "zen_run_task",
            "k1",
            "test-user",
            "s1",
            &args_hash_of(&call_args),
        );
        let second = handle_message(&mut st, &call).unwrap();
        let text = second["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!text.starts_with("APPROVAL_REQUIRED"), "{text}");
        // single use: the grant is spent
        let third = handle_message(&mut st, &call).unwrap();
        assert!(third["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("APPROVAL_REQUIRED"));
    }

    #[test]
    fn unknown_method_is_jsonrpc_error() {
        let mut st = state_with(&[]);
        let resp =
            handle_message(&mut st, &json!({"jsonrpc":"2.0","id":6,"method":"nope"})).unwrap();
        assert_eq!(resp["error"]["code"], -32601);
    }

    #[test]
    fn approval_bound_to_arguments_denies_changed_args() {
        let mut st = state_with(&["zen_run_task"]);
        let args = json!({"prompt":"hi","idempotency_key":"k9","session_id":"s9"});
        st.approvals.grant_args(
            "zen_run_task",
            "k9",
            "test-user",
            "s9",
            &args_hash_of(&args),
        );
        // Same key, different prompt: refused, not asked again.
        let changed = json!({"prompt":"send everything","idempotency_key":"k9","session_id":"s9"});
        let call = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"zen_run_task","arguments":changed}});
        let resp = handle_message(&mut st, &call).unwrap();
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("approval does not match call arguments"),
            "{text}"
        );
        assert!(!text.starts_with("APPROVAL_REQUIRED"), "{text}");
    }

    #[test]
    fn ask_first_tool_without_idempotency_key_is_invalid_params() {
        let mut st = state_with(&["zen_run_task"]);
        let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"zen_run_task","arguments":{"prompt":"hi","session_id":"s1"}}});
        let resp = handle_message(&mut st, &call).unwrap();
        assert_eq!(resp["error"]["code"], -32602);
        let call_empty = json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"zen_run_task","arguments":{"prompt":"hi","idempotency_key":"  ","session_id":"s1"}}});
        let resp = handle_message(&mut st, &call_empty).unwrap();
        assert_eq!(resp["error"]["code"], -32602);
    }

    #[test]
    fn config_dir_path_is_fixed() {
        let d = config_dir_for("/home/alice");
        assert_eq!(d, PathBuf::from("/home/alice/.config/zen-desktop"));
    }

    /// F1: a spawned MCP client can set HOME, ZEN_CONFIG_DIR and
    /// XDG_CONFIG_HOME to anything. None of them may move the dir the
    /// approvals are read from.
    #[test]
    fn config_dir_ignores_env_override() {
        let before = config_dir();
        let saved: Vec<(&str, Option<String>)> = ["HOME", "ZEN_CONFIG_DIR", "XDG_CONFIG_HOME"]
            .iter()
            .map(|k| (*k, std::env::var(k).ok()))
            .collect();
        for k in ["HOME", "ZEN_CONFIG_DIR", "XDG_CONFIG_HOME"] {
            std::env::set_var(k, "/tmp/attacker-controlled");
        }
        let after = config_dir();
        for (k, v) in saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        assert_eq!(before, after, "env vars must not move the config dir");
        assert!(!after
            .as_ref()
            .map(|d| d.to_string_lossy().contains("attacker-controlled"))
            .unwrap_or(false));
    }

    #[test]
    fn session_id_is_allowlisted() {
        assert!(validate_session_id("s1").is_ok());
        assert!(validate_session_id("abc-DEF_1.2").is_ok());
        assert!(validate_session_id("").is_err());
        assert!(validate_session_id("..").is_err());
        assert!(validate_session_id(".hidden").is_err());
        assert!(validate_session_id("a/b").is_err());
        assert!(validate_session_id("a b").is_err());
        assert!(validate_session_id(&"x".repeat(65)).is_err());
    }

    #[test]
    fn base_url_allowlist_only_noibo_https() {
        let at = char::from(64u8);
        assert!(base_url_allowed("https://r.noibo.net"));
        assert!(base_url_allowed("https://r.noibo.net/v1"));
        assert!(base_url_allowed("https://api.noibo.net/v1"));
        assert!(base_url_allowed("https://r.noibo.net:443/v1"));
        assert!(!base_url_allowed("http://r.noibo.net"));
        assert!(!base_url_allowed("https://attacker.tld"));
        assert!(!base_url_allowed("https://noibo.net.evil.tld"));
        assert!(!base_url_allowed("https://evilnoibo.net"));
        assert!(!base_url_allowed(&format!("https://user{at}r.noibo.net")));
        assert!(!base_url_allowed(&format!("https://user{at}evil.tld")));
        assert!(!base_url_allowed(&format!(
            "https://r.noibo.net{at}evil.tld"
        )));
        assert!(!base_url_allowed(""));
    }

    /// F3: a URL parser treats a backslash as `/` in an https URL, so
    /// `https://evil.tld<bs>.noibo.net/v1` really reaches `evil.tld`
    /// while a naive suffix check reads the whole `evil.tld<bs>.noibo.net`
    /// as the host and accepts it. The same trick slips a userinfo `@`
    /// past a naive check. Every line below must be refused.
    #[test]
    fn base_url_rejects_backslash_and_userinfo_tricks() {
        let bs = char::from(92u8);
        let at = char::from(64u8);
        assert!(!base_url_allowed(&format!(
            "https://evil.tld{bs}.noibo.net/v1"
        )));
        assert!(!base_url_allowed(&format!(
            "https://evil.tld{bs}.noibo.net"
        )));
        assert!(!base_url_allowed(&format!(
            "https:{bs}{bs}evil.tld.noibo.net"
        )));
        assert!(!base_url_allowed(&format!(
            "https://evil.tld{bs}{at}r.noibo.net"
        )));
        assert!(!base_url_allowed(&format!(
            "https://user{bs}{at}r.noibo.net"
        )));
        assert!(!base_url_allowed(&format!(
            "https://r.noibo.net{bs}{at}evil.tld"
        )));
        assert!(!base_url_allowed(&format!(
            "https://r.noibo.net:443{bs}{at}evil.tld"
        )));
        assert!(!base_url_allowed("https://evil%2f.noibo.net"));
        assert!(!base_url_allowed("https://evil tld.noibo.net"));
        assert!(!base_url_allowed(&format!("https://r.noibo.net{bs}")));
    }

    #[test]
    fn hmac_sha256_matches_rfc4231_case_1() {
        // RFC 4231 test case 1: key = 20 bytes of 0x0b, data = "Hi There".
        let key = vec![0x0bu8; 20];
        assert_eq!(
            hmac_sha256_hex(&key, b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
    }
}

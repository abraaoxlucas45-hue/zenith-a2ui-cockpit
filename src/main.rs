use std::env;
use std::fs;
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::StatusCode;
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio::net::TcpListener;

const INDEX_HTML: &str = include_str!("../static/index.html");
const A2UI_VERSION: &str = "1.0";
const A2UI_CATALOG: &str = "zenith.a2ui.core.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CallerPolicy {
    RendererOrAgent,
    RendererOnly,
    AgentOnly,
}

impl CallerPolicy {
    fn as_str(self) -> &'static str {
        match self {
            CallerPolicy::RendererOrAgent => "rendererOrAgent",
            CallerPolicy::RendererOnly => "rendererOnly",
            CallerPolicy::AgentOnly => "agentOnly",
        }
    }

    fn allows(self, caller: &str) -> bool {
        match (self, caller) {
            (CallerPolicy::RendererOrAgent, "renderer" | "agent") => true,
            (CallerPolicy::RendererOnly, "renderer") => true,
            (CallerPolicy::AgentOnly, "agent") => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct FunctionSpec {
    name: &'static str,
    caller_policy: CallerPolicy,
    requires_user_activation: bool,
    description: &'static str,
}

const FUNCTION_CATALOG: &[FunctionSpec] = &[
    FunctionSpec {
        name: "host.refresh_metrics",
        caller_policy: CallerPolicy::RendererOrAgent,
        requires_user_activation: false,
        description: "Re-reads Linux /proc telemetry and returns a fresh A2UI 1.0 surface.",
    },
    FunctionSpec {
        name: "host.demo_action",
        caller_policy: CallerPolicy::RendererOnly,
        requires_user_activation: true,
        description: "Executes a user-initiated cockpit action guarded by requiresUserActivation.",
    },
    FunctionSpec {
        name: "internal.audit_only",
        caller_policy: CallerPolicy::AgentOnly,
        requires_user_activation: false,
        description: "Agent-only internal audit check; renderer invocations are strictly rejected.",
    },
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CallAgentFunctionRequest {
    function: String,
    caller: String,
    #[serde(default)]
    user_activated: bool,
    #[serde(default)]
    args: Value,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiErrorBody {
    ok: bool,
    error: ApiErrorDetail,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiErrorDetail {
    code: &'static str,
    message: String,
    function: String,
    caller: String,
}

#[derive(Debug, Clone)]
struct HostMetrics {
    load_1m: f64,
    load_5m: f64,
    load_15m: f64,
    mem_used_mib: u64,
    mem_total_mib: u64,
    mem_used_pct: f64,
    uptime_secs: u64,
}

fn now_epoch_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn read_loadavg() -> (f64, f64, f64) {
    let Ok(content) = fs::read_to_string("/proc/loadavg") else {
        return (0.0, 0.0, 0.0);
    };
    let mut parts = content.split_whitespace();
    let l1 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l5 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let l15 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    (l1, l5, l15)
}

fn read_meminfo() -> (u64, u64, f64) {
    let Ok(content) = fs::read_to_string("/proc/meminfo") else {
        return (0, 0, 0.0);
    };
    let mut mem_total_kb: u64 = 0;
    let mut mem_available_kb: Option<u64> = None;
    let mut mem_free_kb: u64 = 0;

    for line in content.lines() {
        let mut parts = line.split_whitespace();
        let Some(key) = parts.next() else { continue };
        let Some(val) = parts.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        match key {
            "MemTotal:" => mem_total_kb = val,
            "MemAvailable:" => mem_available_kb = Some(val),
            "MemFree:" => mem_free_kb = val,
            _ => {}
        }
    }

    let avail_kb = mem_available_kb.unwrap_or(mem_free_kb);
    let used_kb = mem_total_kb.saturating_sub(avail_kb);
    let total_mib = mem_total_kb / 1024;
    let used_mib = used_kb / 1024;
    let used_pct = if mem_total_kb > 0 {
        (used_kb as f64 / mem_total_kb as f64) * 100.0
    } else {
        0.0
    };

    (used_mib, total_mib, used_pct)
}

fn read_uptime_secs() -> u64 {
    let Ok(content) = fs::read_to_string("/proc/uptime") else {
        return 0;
    };
    content
        .split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .map(|s| s.max(0.0) as u64)
        .unwrap_or(0)
}

fn format_uptime(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if days > 0 {
        format!("{days}d {hours:02}h {mins:02}m {secs:02}s")
    } else {
        format!("{hours:02}h {mins:02}m {secs:02}s")
    }
}

fn collect_host_metrics() -> HostMetrics {
    let (load_1m, load_5m, load_15m) = read_loadavg();
    let (mem_used_mib, mem_total_mib, mem_used_pct) = read_meminfo();
    let uptime_secs = read_uptime_secs();

    HostMetrics {
        load_1m,
        load_5m,
        load_15m,
        mem_used_mib,
        mem_total_mib,
        mem_used_pct,
        uptime_secs,
    }
}

fn build_a2ui_surface() -> Value {
    let m = collect_host_metrics();
    let status = if m.mem_used_pct >= 90.0 || m.load_1m >= 4.0 {
        "elevated"
    } else {
        "nominal"
    };
    let uptime_str = format_uptime(m.uptime_secs);

    let catalog_functions: Vec<Value> = FUNCTION_CATALOG
        .iter()
        .map(|f| {
            json!({
                "name": f.name,
                "callerPolicy": f.caller_policy.as_str(),
                "requiresUserActivation": f.requires_user_activation,
                "description": f.description
            })
        })
        .collect();

    json!({
        "@a2ui": A2UI_VERSION,
        "@catalog": A2UI_CATALOG,
        "surfaceId": "host-telemetry-cockpit",
        "generatedAtEpochMs": now_epoch_ms(),
        "components": [
            {
                "id": "host-status",
                "component": "StatusBadge",
                "props": {
                    "label": "LINUX HOST TELEMETRY",
                    "status": status,
                    "detail": format!("1m Load {:.2} • Memory {:.1}% • Uptime {}", m.load_1m, m.mem_used_pct, uptime_str)
                }
            },
            {
                "id": "host-metrics",
                "component": "MetricGrid",
                "props": {
                    "title": "Live /proc Telemetry",
                    "items": [
                        {
                            "id": "loadavg",
                            "label": "Load Average (1m / 5m / 15m)",
                            "value": format!("{:.2} / {:.2} / {:.2}", m.load_1m, m.load_5m, m.load_15m),
                            "unit": "proc/loadavg",
                            "detail": "Kernel scheduler run-queue average"
                        },
                        {
                            "id": "memory",
                            "label": "Memory Footprint",
                            "value": format!("{} / {} MiB", m.mem_used_mib, m.mem_total_mib),
                            "unit": format!("{:.1}% used", m.mem_used_pct),
                            "detail": "Derived from /proc/meminfo (MemTotal - MemAvailable)"
                        },
                        {
                            "id": "uptime",
                            "label": "System Uptime",
                            "value": uptime_str,
                            "unit": format!("{} s", m.uptime_secs),
                            "detail": "Continuous elapsed time from /proc/uptime"
                        }
                    ]
                }
            },
            {
                "id": "cockpit-actions",
                "component": "ActionBar",
                "props": {
                    "title": "Bidirectional callAgentFunction Controls",
                    "actions": [
                        {
                            "id": "btn-refresh",
                            "label": "Refresh Metrics",
                            "function": "host.refresh_metrics",
                            "callerPolicy": "rendererOrAgent",
                            "requiresUserActivation": false,
                            "variant": "primary",
                            "simulateMissingActivation": false
                        },
                        {
                            "id": "btn-demo-action",
                            "label": "Run Demo Action",
                            "function": "host.demo_action",
                            "callerPolicy": "rendererOnly",
                            "requiresUserActivation": true,
                            "variant": "accent",
                            "simulateMissingActivation": false
                        },
                        {
                            "id": "btn-test-no-activation",
                            "label": "Test Activation Guard",
                            "function": "host.demo_action",
                            "callerPolicy": "rendererOnly",
                            "requiresUserActivation": true,
                            "variant": "warning",
                            "simulateMissingActivation": true
                        },
                        {
                            "id": "btn-test-agent-only",
                            "label": "Test Agent-Only Guard",
                            "function": "internal.audit_only",
                            "callerPolicy": "agentOnly",
                            "requiresUserActivation": false,
                            "variant": "danger",
                            "simulateMissingActivation": false
                        }
                    ]
                }
            }
        ],
        "functions": catalog_functions
    })
}

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn get_surface() -> Json<Value> {
    Json(build_a2ui_surface())
}

fn error_response(
    status: StatusCode,
    code: &'static str,
    message: impl Into<String>,
    function: &str,
    caller: &str,
) -> axum::response::Response {
    (
        status,
        Json(ApiErrorBody {
            ok: false,
            error: ApiErrorDetail {
                code,
                message: message.into(),
                function: function.to_string(),
                caller: caller.to_string(),
            },
        }),
    )
        .into_response()
}

async fn call_agent_function(
    Json(req): Json<CallAgentFunctionRequest>,
) -> axum::response::Response {
    if req.caller != "renderer" && req.caller != "agent" {
        return error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_FUNCTION_CALL",
            format!(
                "Unsupported caller '{}'. Allowed callers are 'renderer' or 'agent'.",
                req.caller
            ),
            &req.function,
            &req.caller,
        );
    }

    let Some(spec) = FUNCTION_CATALOG.iter().find(|f| f.name == req.function) else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_FUNCTION_CALL",
            format!(
                "Function '{}' is not registered in closed catalog '{}'.",
                req.function, A2UI_CATALOG
            ),
            &req.function,
            &req.caller,
        );
    };

    if !spec.caller_policy.allows(&req.caller) {
        return error_response(
            StatusCode::FORBIDDEN,
            "INVALID_FUNCTION_CALL",
            format!(
                "Function '{}' enforces policy '{}' and rejects caller '{}'.",
                spec.name,
                spec.caller_policy.as_str(),
                req.caller
            ),
            spec.name,
            &req.caller,
        );
    }

    if spec.requires_user_activation && !req.user_activated {
        return error_response(
            StatusCode::FORBIDDEN,
            "USER_ACTIVATION_REQUIRED",
            format!(
                "Function '{}' requires explicit user activation (userActivated: true).",
                spec.name
            ),
            spec.name,
            &req.caller,
        );
    }

    match spec.name {
        "host.refresh_metrics" => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "function": spec.name,
                "caller": req.caller,
                "message": "Host telemetry refreshed from /proc.",
                "surface": build_a2ui_surface()
            })),
        )
            .into_response(),
        "host.demo_action" => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "function": spec.name,
                "caller": req.caller,
                "message": "User-activated demo action executed successfully.",
                "result": {
                    "status": "executed",
                    "verifiedUserActivation": true,
                    "echoArgs": req.args,
                    "executedAtEpochMs": now_epoch_ms()
                },
                "surface": build_a2ui_surface()
            })),
        )
            .into_response(),
        "internal.audit_only" => (
            StatusCode::OK,
            Json(json!({
                "ok": true,
                "function": spec.name,
                "caller": req.caller,
                "message": "Internal agent-only audit check passed.",
                "result": {
                    "catalog": A2UI_CATALOG,
                    "a2uiVersion": A2UI_VERSION,
                    "checkedAtEpochMs": now_epoch_ms()
                }
            })),
        )
            .into_response(),
        _ => error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_FUNCTION_CALL",
            "Unrecognized function.",
            &req.function,
            &req.caller,
        ),
    }
}

#[tokio::main]
async fn main() {
    let bind_addr = env::var("BIND_ADDR").unwrap_or_else(|_| "127.0.0.1:3030".to_string());
    let addr: SocketAddr = bind_addr
        .parse()
        .expect("BIND_ADDR must be a valid socket address, e.g. 127.0.0.1:3030");

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/api/a2ui/surface", get(get_surface))
        .route("/api/a2ui/call", post(call_agent_function));

    let listener = TcpListener::bind(addr)
        .await
        .expect("failed to bind TCP listener");

    println!("zenith-a2ui-cockpit listening on http://{addr}");
    axum::serve(listener, app)
        .await
        .expect("HTTP server exited unexpectedly");
}

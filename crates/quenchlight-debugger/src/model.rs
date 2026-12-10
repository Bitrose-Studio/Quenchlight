//! The parts of the DAP data model the session reads. Fields the IDE does not
//! use yet are left out; serde ignores them.

use serde::{Deserialize, Serialize};

/// What the adapter said it supports, from the `initialize` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    pub supports_configuration_done_request: bool,
    pub supports_function_breakpoints: bool,
    pub supports_conditional_breakpoints: bool,
    pub supports_hit_conditional_breakpoints: bool,
    pub supports_log_points: bool,
    pub supports_evaluate_for_hovers: bool,
    pub supports_set_variable: bool,
    pub supports_terminate_request: bool,
    pub support_terminate_debuggee: bool,
    pub supports_cancel_request: bool,
    pub supports_exception_info_request: bool,
    pub supports_step_back: bool,
}

/// One line breakpoint to set in a source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceBreakpoint {
    pub line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_message: Option<String>,
}

impl SourceBreakpoint {
    pub fn at(line: u32) -> Self {
        Self {
            line,
            condition: None,
            log_message: None,
        }
    }
}

/// A file reference as DAP sends it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Source {
    pub name: Option<String>,
    pub path: Option<String>,
}

/// The adapter's view of a breakpoint: whether it resolved, and where.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Breakpoint {
    pub id: Option<i64>,
    pub verified: bool,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Thread {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct StackFrame {
    pub id: i64,
    pub name: String,
    #[serde(default)]
    pub source: Option<Source>,
    pub line: u32,
    #[serde(default)]
    pub column: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    pub name: String,
    pub variables_reference: i64,
    #[serde(default)]
    pub expensive: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Variable {
    pub name: String,
    pub value: String,
    #[serde(default, rename = "type")]
    pub type_name: Option<String>,
    /// Non-zero when the variable has children to expand.
    #[serde(default)]
    pub variables_reference: i64,
}

/// The body of a `stopped` event.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stopped {
    pub reason: String,
    #[serde(default)]
    pub thread_id: Option<i64>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub hit_breakpoint_ids: Vec<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_lldb_dap_shapes() {
        let capabilities: Capabilities = serde_json::from_value(json!({
            "supportsConfigurationDoneRequest": true,
            "supportTerminateDebuggee": true,
            "supportsLogPoints": true,
            "exceptionBreakpointFilters": [],
        }))
        .expect("capabilities");
        assert!(capabilities.supports_configuration_done_request);
        assert!(capabilities.support_terminate_debuggee);
        assert!(!capabilities.supports_cancel_request);

        let breakpoint: Breakpoint = serde_json::from_value(json!({
            "id": 1, "verified": true, "line": 2, "instructionReference": "0x7FF6",
            "source": { "name": "lib.rs", "path": "E:\\fixture\\lib.rs" },
        }))
        .expect("breakpoint");
        assert!(breakpoint.verified);
        assert_eq!(
            breakpoint.source.and_then(|s| s.path).as_deref(),
            Some("E:\\fixture\\lib.rs")
        );

        let stopped: Stopped = serde_json::from_value(json!({
            "reason": "breakpoint", "threadId": 35916, "hitBreakpointIds": [1],
            "allThreadsStopped": true,
        }))
        .expect("stopped");
        assert_eq!(stopped.thread_id, Some(35916));
        assert_eq!(stopped.hit_breakpoint_ids, vec![1]);
    }

    #[test]
    fn breakpoint_arguments_leave_out_empty_options() {
        let value = serde_json::to_value(SourceBreakpoint::at(12)).expect("encode");
        assert_eq!(value, json!({ "line": 12 }));
    }
}

//! The stateless JSON subset of MCP Streamable HTTP.
use serde_json::{Value, json};

pub(crate) const PROTOCOLS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];

#[derive(Clone)]
pub(crate) struct Request {
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

impl Request {
    pub(crate) fn parse(value: Value) -> Result<Self, Value> {
        let invalid = || error(Value::Null, -32600, "Invalid Request");
        if value["jsonrpc"] != "2.0" {
            return Err(invalid());
        }
        let id = value.get("id").cloned();
        if id
            .as_ref()
            .is_some_and(|id| !id.is_string() && !id.is_i64() && !id.is_u64())
        {
            return Err(invalid());
        }
        let Some(method) = value["method"].as_str() else {
            return Err(invalid());
        };
        let params = value.get("params").cloned().unwrap_or_else(|| json!({}));
        if !params.is_object() {
            return Err(error(id.unwrap_or(Value::Null), -32602, "Invalid params"));
        }
        Ok(Self {
            id,
            method: method.into(),
            params,
        })
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Tool {
    GetCapabilities,
    GetArtifactSchema,
    GetChangeSetSchema,
    ListArtifacts,
    ValidateChangeSet,
    ProposeChangeSet,
    GetProposalStatus,
}

impl Tool {
    const ALL: [Self; 7] = [
        Self::GetCapabilities,
        Self::GetArtifactSchema,
        Self::GetChangeSetSchema,
        Self::ListArtifacts,
        Self::ValidateChangeSet,
        Self::ProposeChangeSet,
        Self::GetProposalStatus,
    ];

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|tool| tool.name() == name)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::GetCapabilities => "get_capabilities",
            Self::GetArtifactSchema => "get_artifact_schema",
            Self::GetChangeSetSchema => "get_change_set_schema",
            Self::ListArtifacts => "list_artifacts",
            Self::ValidateChangeSet => "validate_change_set",
            Self::ProposeChangeSet => "propose_change_set",
            Self::GetProposalStatus => "get_proposal_status",
        }
    }

    pub(crate) fn scope(self) -> &'static str {
        match self {
            Self::ValidateChangeSet => "validate",
            Self::ProposeChangeSet | Self::GetProposalStatus => "propose",
            _ => "inspect",
        }
    }

    pub(crate) fn costly(self) -> bool {
        matches!(self, Self::ValidateChangeSet | Self::ProposeChangeSet)
    }

    fn definition(self) -> Value {
        let (description, properties, required) = match self {
            Self::GetCapabilities => (
                "Read the live apps and scopes for this token",
                json!({}),
                vec![],
            ),
            Self::GetArtifactSchema => (
                "Without kind, list the artifact kinds. With kind, read its schema and an example",
                json!({"kind":{"type":"string","enum":super::schemas::kinds().collect::<Vec<_>>()}}),
                vec![],
            ),
            Self::GetChangeSetSchema => (
                "Read the shape of a change set, its rules and a complete example",
                json!({}),
                vec![],
            ),
            Self::ListArtifacts => (
                "List scoped metadata and obtain the base revision for a change set",
                json!({
                    "app":{"type":"string"}, "model":{"type":"string"}, "kind":{"type":"string"},
                    "cursor":{"type":"string"}, "limit":{"type":"integer","minimum":1,"maximum":500},
                }),
                vec![],
            ),
            Self::ValidateChangeSet => (
                "Preview a change set against DEV metadata",
                json!({"changeSet":{"type":"object"}}),
                vec!["changeSet"],
            ),
            Self::ProposeChangeSet => (
                "Submit a DEV change set for human review",
                json!({"changeSet":{"type":"object"}}),
                vec!["changeSet"],
            ),
            Self::GetProposalStatus => (
                "Read the status of a proposal submitted by this token",
                json!({"id":{"type":"integer","minimum":1}}),
                vec!["id"],
            ),
        };
        json!({
            "name":self.name(), "description":description,
            "inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false},
            "annotations":{"readOnlyHint":!matches!(self, Self::ProposeChangeSet), "openWorldHint":false},
        })
    }
}

pub(crate) fn tools() -> Value {
    json!({"tools":Tool::ALL.into_iter().map(Tool::definition).collect::<Vec<_>>()})
}

pub(crate) fn result(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "result":result})
}

pub(crate) fn tool_result(id: Value, payload: Value, is_error: bool) -> Value {
    result(
        id,
        json!({
            "content":[{"type":"text","text":payload.to_string()}],
            "structuredContent":payload,
            "isError":is_error,
        }),
    )
}

pub(crate) fn error(id: Value, code: i64, message: &'static str) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "error":{"code":code, "message":message}})
}

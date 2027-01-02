//! Typed metadata shapes matching EmuFramework 1.4.8 artifact JSON.
//! Other packages read effective (merged) artifacts through these structs.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Layer priority. Higher layers override lower layers.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
pub enum Layer {
    #[default]
    SYS,
    ISV,
    LOC,
    DEV,
    CUS,
}

impl Layer {
    pub const ORDER: [Layer; 5] = [Self::SYS, Self::ISV, Self::LOC, Self::DEV, Self::CUS];

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "SYS" => Some(Self::SYS),
            "ISV" => Some(Self::ISV),
            "LOC" => Some(Self::LOC),
            "DEV" => Some(Self::DEV),
            "CUS" => Some(Self::CUS),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::SYS => "SYS",
            Self::ISV => "ISV",
            Self::LOC => "LOC",
            Self::DEV => "DEV",
            Self::CUS => "CUS",
        }
    }

    pub fn index(self) -> usize {
        Self::ORDER
            .iter()
            .position(|layer| *layer == self)
            .unwrap_or(0)
    }

    /// An extension may only target a strictly lower layer.
    pub fn can_extend(self, target: Self) -> bool {
        self.index() > target.index()
    }
}

pub const DEFAULT_LOCALE: &str = "en";
pub const SYSTEM_FIELDS: &[&str] = &[
    "id",
    "createdAt",
    "createdBy",
    "modifiedAt",
    "modifiedBy",
    "sys_createdBy",
    "sys_createdAt",
    "sys_modifiedBy",
    "sys_modifiedAt",
];
pub const ICON_NAMES: &[&str] = &[
    "app", "grid", "users", "settings", "database", "table", "chart", "shield", "wrench", "file",
];
pub const ARTIFACT_KINDS: &[&str] = &[
    "app",
    "table",
    "enum",
    "form",
    "menu",
    "privilege",
    "duty",
    "role",
    "translation",
    "dataEntity",
    "script",
    "function",
    "view",
    "chart",
    "report",
    "tableExtension",
    "enumExtension",
    "formExtension",
    "menuExtension",
    "privilegeExtension",
    "dutyExtension",
    "roleExtension",
    "dataEntityExtension",
    "scriptExtension",
    "functionExtension",
    "viewExtension",
    "chartExtension",
];
pub const EXTENSION_KINDS: &[&str] = &[
    "tableExtension",
    "formExtension",
    "menuExtension",
    "enumExtension",
    "privilegeExtension",
    "dutyExtension",
    "roleExtension",
    "scriptExtension",
    "viewExtension",
    "chartExtension",
    "functionExtension",
    "dataEntityExtension",
];
pub const EXECUTABLE_KINDS: &[&str] =
    &["script", "scriptExtension", "function", "functionExtension"];
pub const SECURITY_KINDS: &[&str] = &[
    "privilege",
    "privilegeExtension",
    "duty",
    "dutyExtension",
    "role",
    "roleExtension",
];

pub fn is_extension_kind(kind: &str) -> bool {
    EXTENSION_KINDS.contains(&kind)
}
pub fn is_executable_kind(kind: &str) -> bool {
    EXECUTABLE_KINDS.contains(&kind)
}
pub fn is_security_kind(kind: &str) -> bool {
    SECURITY_KINDS.contains(&kind)
}
pub fn is_icon_name(value: &str) -> bool {
    ICON_NAMES.contains(&value)
}
pub fn is_system_field(name: &str) -> bool {
    SYSTEM_FIELDS
        .iter()
        .any(|field| field.eq_ignore_ascii_case(name))
}

pub fn metadata_name_part(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

pub fn app_name_prefix(app: &str) -> String {
    if app == "system" {
        "FW".into()
    } else {
        metadata_name_part(app.split('.').next().unwrap_or(app)).to_ascii_uppercase()
    }
}

pub fn name_prefix(app: &str) -> String {
    format!("{}_", app_name_prefix(app))
}

/// Canonical extension name: `{APP}_{model}_{target}_Extension`.
pub fn canonical_extension_name(app: &str, model: &str, target: &str) -> String {
    format!(
        "{}_{}_{}_Extension",
        app_name_prefix(app),
        metadata_name_part(model),
        target
    )
}

pub fn extension_target_field(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "tableExtension" => "table",
        "formExtension" => "form",
        "menuExtension" => "menu",
        "enumExtension" => "enum",
        "privilegeExtension" => "privilege",
        "dutyExtension" => "duty",
        "roleExtension" => "role",
        "scriptExtension" => "script",
        "viewExtension" => "view",
        "chartExtension" => "chart",
        "functionExtension" => "function",
        "dataEntityExtension" => "dataEntity",
        _ => return None,
    })
}

pub fn base_kind_for_extension(kind: &str) -> Option<&'static str> {
    Some(match kind {
        "tableExtension" => "table",
        "formExtension" => "form",
        "menuExtension" => "menu",
        "enumExtension" => "enum",
        "privilegeExtension" => "privilege",
        "dutyExtension" => "duty",
        "roleExtension" => "role",
        "scriptExtension" => "script",
        "viewExtension" => "view",
        "chartExtension" => "chart",
        "functionExtension" => "function",
        "dataEntityExtension" => "dataEntity",
        _ => return None,
    })
}

/// Identity of a stored artifact. A higher layer may replace a base of the same name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtifactId {
    pub kind: String,
    pub name: String,
    pub app: String,
    pub model: String,
}

impl ArtifactId {
    pub fn of(artifact: &Value) -> Option<Self> {
        let kind = artifact.get("kind")?.as_str()?.to_string();
        let name = artifact.get("name")?.as_str()?.to_string();
        if kind == "app" {
            return Some(Self {
                kind,
                app: name.clone(),
                name,
                model: String::new(),
            });
        }
        Some(Self {
            kind,
            name,
            app: artifact
                .get("app")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            model: artifact
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        })
    }

    pub fn key(&self) -> String {
        format!("{}:{}:{}:{}", self.kind, self.name, self.app, self.model)
    }

    pub fn matches_filter(
        &self,
        kind: &str,
        name: &str,
        app: Option<&str>,
        model: Option<&str>,
    ) -> bool {
        self.kind == kind
            && self.name == name
            && app.is_none_or(|wanted| self.app == wanted)
            && model.is_none_or(|wanted| self.kind == "app" || self.model == wanted)
    }
}

/// True when two stored artifacts share kind + name + app + model.
pub fn same_identity(left: &Value, right: &Value) -> bool {
    ArtifactId::of(left) == ArtifactId::of(right) && ArtifactId::of(left).is_some()
}

pub fn artifact_app_name(artifact: &Value) -> &str {
    if artifact.get("kind").and_then(Value::as_str) == Some("app") {
        artifact.get("name").and_then(Value::as_str).unwrap_or("")
    } else {
        artifact.get("app").and_then(Value::as_str).unwrap_or("")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldReference {
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_delete: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_fields: Option<Vec<CopyField>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CopyField {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldMeta {
    pub name: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mandatory: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_only: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_edit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_edit_on_create: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_length: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub multiline: Option<bool>,
    /// How many decimals a `real` value is shown with. Stored values keep all of theirs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encrypted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enum_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference: Option<FieldReference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
}

impl FieldMeta {
    pub fn is_encrypted(&self) -> bool {
        self.encrypted == Some(true)
    }
    pub fn is_read_only(&self) -> bool {
        self.read_only == Some(true)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IndexMeta {
    pub name: String,
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unique: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_field: Option<String>,
    pub fields: Vec<FieldMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indexes: Option<Vec<IndexMeta>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EnumValueMeta {
    pub name: String,
    pub value: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnumMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub values: Vec<EnumValueMeta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FormMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub list_fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_fields: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charts: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MenuMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub items: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePermission {
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub create: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delete: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrivilegeMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table_permissions: Option<Vec<TablePermission>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forms: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub functions: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reports: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub views: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DutyMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub privileges: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duties: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privileges: Option<Vec<String>>,
}

/// Effective security artifacts after extension merge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityMeta {
    pub privileges: Vec<PrivilegeMeta>,
    pub duties: Vec<DutyMeta>,
    pub roles: Vec<RoleMeta>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub source: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joins: Option<Vec<Value>>,
    pub columns: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_by: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order_by: Option<Vec<Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChartMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(rename = "type")]
    pub chart_type: String,
    pub view: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dimension: Option<String>,
    pub measures: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legend: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stacked: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub data_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privileges: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_font: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout_version: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<Value>,
    pub bands: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_sources: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DataEntityMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub root_table: String,
    pub business_key: Vec<String>,
    pub fields: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archive_eligible: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub business_date_field: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub privileges: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<Vec<FunctionParameter>>,
    /// The function works on one record of this table.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record_table: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<FunctionQuery>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunctionParameter {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enum_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub table: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionQuery {
    pub table: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filters: Option<Vec<FunctionFilter>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FunctionFilter {
    pub field: String,
    pub op: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranslationMeta {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layer: Option<Layer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub locale: String,
    pub resources: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppModel {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub layer: Layer,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<Value>,
    /// The release of this model, as its maker writes it. A stored value that
    /// is not a version reads as none.
    #[serde(
        default,
        deserialize_with = "stored_version",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
}

fn stored_version<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    let value = Value::deserialize(input)?;
    Ok(value
        .as_str()
        .filter(|text| super::validate::is_version(text))
        .map(str::to_string))
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppManifest {
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_locale: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<Vec<AppModel>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaDiagnostic {
    pub path: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryError {
    pub kind: String,
    pub name: String,
    pub error: String,
}

/// Non-fatal registry finding, owned by the app that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryWarning {
    pub app: String,
    pub message: String,
}

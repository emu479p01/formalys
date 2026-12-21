//! Access class for every HTTP route. Unbuilt routes stay pending.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessClass {
    Public,
    SignedIn,
    AppData,
    AppDesign,
    Owner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteStatus {
    Built,
    Pending,
}

#[derive(Debug, Clone, Copy)]
pub struct RouteDecl {
    pub method: &'static str,
    pub path: &'static str,
    pub class: AccessClass,
    pub status: RouteStatus,
}

const fn built(method: &'static str, path: &'static str, class: AccessClass) -> RouteDecl {
    RouteDecl {
        method,
        path,
        class,
        status: RouteStatus::Built,
    }
}

const fn pending(method: &'static str, path: &'static str, class: AccessClass) -> RouteDecl {
    RouteDecl {
        method,
        path,
        class,
        status: RouteStatus::Pending,
    }
}

/// Every route the real router currently serves, plus pending API.csv rows.
pub fn declared_routes() -> &'static [RouteDecl] {
    ROUTES
}

const ROUTES: &[RouteDecl] = &[
    built("GET", "/api/health", AccessClass::Public),
    built("GET", "/api/context", AccessClass::Public),
    built("GET", "/api/setup/status", AccessClass::Public),
    built("POST", "/api/setup/complete", AccessClass::Public),
    built("POST", "/api/login", AccessClass::Public),
    built("POST", "/api/logout", AccessClass::SignedIn),
    built("GET", "/api/me", AccessClass::SignedIn),
    built("PATCH", "/api/me/locale", AccessClass::SignedIn),
    built("POST", "/api/auth/access/session", AccessClass::Public),
    built("GET", "/api/auth/oidc/start", AccessClass::Public),
    built("GET", "/api/auth/oidc/callback", AccessClass::Public),
    built("GET", "/api/invites", AccessClass::Owner),
    built("POST", "/api/invites", AccessClass::Owner),
    built("POST", "/api/invites/accept", AccessClass::Public),
    built("GET", "/api/metadata", AccessClass::SignedIn),
    built(
        "POST",
        "/api/account/change-password",
        AccessClass::SignedIn,
    ),
    built("POST", "/api/owner/transfer", AccessClass::Owner),
    built("GET", "/api/data/{table}", AccessClass::AppData),
    built("POST", "/api/data/{table}", AccessClass::AppData),
    built("GET", "/api/data/{table}/{id}", AccessClass::AppData),
    built("PATCH", "/api/data/{table}/{id}", AccessClass::AppData),
    built("DELETE", "/api/data/{table}/{id}", AccessClass::AppData),
    built("POST", "/api/data/{table}/drafts", AccessClass::AppData),
    built(
        "POST",
        "/api/data/{table}/drafts/{token}/save",
        AccessClass::AppData,
    ),
    built("GET", "/api/data/{table}/filters", AccessClass::AppData),
    built("POST", "/api/data/{table}/filters", AccessClass::AppData),
    built("GET", "/api/designer/artifacts", AccessClass::AppDesign),
    built("POST", "/api/designer/artifacts", AccessClass::AppDesign),
    built("GET", "/api/designer/catalog", AccessClass::AppDesign),
    built(
        "GET",
        "/api/designer/customization/{kind}/{name}",
        AccessClass::AppDesign,
    ),
    built("GET", "/api/designer/capabilities", AccessClass::AppDesign),
    built(
        "GET",
        "/api/designer/translations/diagnostics",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/reports/validate",
        AccessClass::AppDesign,
    ),
    built("GET", "/api/designer/snapshot", AccessClass::AppDesign),
    built(
        "POST",
        "/api/designer/change-sets/validate",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/change-sets/apply",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/orphans/{table}/purge",
        AccessClass::Owner,
    ),
    built(
        "PUT",
        "/api/designer/artifacts/{kind}/{name}",
        AccessClass::AppDesign,
    ),
    built(
        "DELETE",
        "/api/designer/artifacts/{kind}/{name}",
        AccessClass::AppDesign,
    ),
    built(
        "PUT",
        "/api/designer/artifacts/model/{app}/{model}",
        AccessClass::AppDesign,
    ),
    built(
        "DELETE",
        "/api/designer/artifacts/model/{app}/{model}",
        AccessClass::AppDesign,
    ),
    built("POST", "/api/designer/reload", AccessClass::Owner),
    built("GET", "/api/system/security/catalog", AccessClass::Owner),
    built("GET", "/api/system/security/users", AccessClass::Owner),
    built("POST", "/api/system/security/users", AccessClass::Owner),
    built(
        "GET",
        "/api/system/security/access-revocations",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/system/security/customize-review",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/security/users/{id}/unlock",
        AccessClass::Owner,
    ),
    built(
        "PATCH",
        "/api/system/security/users/{id}",
        AccessClass::Owner,
    ),
    built(
        "DELETE",
        "/api/system/security/users/{id}",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/security/users/{id}/reset-password",
        AccessClass::Owner,
    ),
    pending("POST", "/api/action/{name}", AccessClass::AppData),
    pending("GET", "/api/data/{table}/export", AccessClass::AppData),
    pending(
        "POST",
        "/api/data/{table}/import/preview",
        AccessClass::AppData,
    ),
    pending(
        "POST",
        "/api/data/{table}/import/commit",
        AccessClass::AppData,
    ),
    pending("GET", "/api/views/{name}/schema", AccessClass::AppData),
    pending("GET", "/api/views/{name}/data", AccessClass::AppData),
    pending("GET", "/api/views/{name}/export", AccessClass::AppData),
    pending("GET", "/api/report/{name}/pdf", AccessClass::AppData),
    pending("GET", "/api/charts/{name}", AccessClass::AppData),
    pending("GET", "/api/system/view-tokens", AccessClass::Owner),
    pending("POST", "/api/system/view-tokens", AccessClass::Owner),
    pending(
        "POST",
        "/api/system/view-tokens/{id}/revoke",
        AccessClass::Owner,
    ),
    pending("GET", "/api/system/ai-tokens", AccessClass::Owner),
    pending("POST", "/api/system/ai-tokens", AccessClass::Owner),
    pending(
        "POST",
        "/api/system/ai-tokens/{id}/revoke",
        AccessClass::Owner,
    ),
    pending("GET", "/api/v1/ai/capabilities", AccessClass::SignedIn),
    pending(
        "GET",
        "/api/designer/packages/app/{app}/export",
        AccessClass::AppDesign,
    ),
    pending(
        "POST",
        "/api/designer/packages/import/preview",
        AccessClass::AppDesign,
    ),
    pending("GET", "/api/attachments/{table}/{id}", AccessClass::AppData),
    pending(
        "GET",
        "/api/data-entities/{name}/export",
        AccessClass::AppData,
    ),
    pending(
        "GET",
        "/api/system/database/diagnostics",
        AccessClass::Owner,
    ),
    pending("GET", "/api/system/info", AccessClass::Owner),
    pending("GET", "/api/system/backup/export", AccessClass::Owner),
    pending("POST", "/api/system/backup/restore", AccessClass::Owner),
];

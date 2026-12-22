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
    // The page shell and its static assets hold no instance data; every page
    // loads its content through the API routes below.
    built("GET", "/", AccessClass::Public),
    built("GET", "/favicon.ico", AccessClass::Public),
    built("GET", "/setup", AccessClass::Public),
    built("GET", "/login", AccessClass::Public),
    built("GET", "/invite", AccessClass::Public),
    built("GET", "/signed-out", AccessClass::Public),
    built("GET", "/expired", AccessClass::Public),
    built("GET", "/app/{app}", AccessClass::Public),
    built("GET", "/app/{app}/{*rest}", AccessClass::Public),
    built("GET", "/designer", AccessClass::Public),
    built("GET", "/designer/{*rest}", AccessClass::Public),
    built("GET", "/settings", AccessClass::Public),
    built("GET", "/settings/{*rest}", AccessClass::Public),
    built("GET", "/system/{*rest}", AccessClass::Public),
    built("GET", "/account", AccessClass::Public),
    built("GET", "/account/{*rest}", AccessClass::Public),
    built("GET", "/action/{name}", AccessClass::Public),
    built("GET", "/report/{name}", AccessClass::Public),
    built("GET", "/ui/{*path}", AccessClass::Public),
    built("GET", "/api/health", AccessClass::Public),
    built("GET", "/api/context", AccessClass::Public),
    built("GET", "/api/setup/status", AccessClass::Public),
    built("POST", "/api/setup/complete", AccessClass::Public),
    built("POST", "/api/login", AccessClass::Public),
    built("POST", "/api/logout", AccessClass::Public),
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
    built("GET", "/api/system/sign-in-policy", AccessClass::Owner),
    built("PUT", "/api/system/sign-in-policy", AccessClass::Owner),
    built(
        "POST",
        "/api/system/sign-in-policy/test",
        AccessClass::Owner,
    ),
    built("GET", "/api/account/identities", AccessClass::SignedIn),
    built(
        "POST",
        "/api/account/identities/link",
        AccessClass::SignedIn,
    ),
    built(
        "DELETE",
        "/api/account/identities/{id}",
        AccessClass::SignedIn,
    ),
    built(
        "POST",
        "/api/system/security/users/{id}/allow-sso-link",
        AccessClass::Owner,
    ),
    built(
        "DELETE",
        "/api/system/security/users/{id}/identities/{identityId}",
        AccessClass::Owner,
    ),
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
    built("GET", "/api/designer/orphans", AccessClass::Owner),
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
    built("GET", "/api/system/security/explain", AccessClass::Owner),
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
    pending("GET", "/api/v1/ai/schemas/artifact", AccessClass::SignedIn),
    pending(
        "GET",
        "/api/v1/ai/schemas/change-set",
        AccessClass::SignedIn,
    ),
    pending("GET", "/api/v1/ai/workspace", AccessClass::SignedIn),
    pending(
        "POST",
        "/api/v1/ai/change-sets/validate",
        AccessClass::SignedIn,
    ),
    pending("POST", "/api/v1/ai/proposals", AccessClass::SignedIn),
    pending("GET", "/api/designer/ai-proposals", AccessClass::AppDesign),
    pending(
        "POST",
        "/api/designer/ai-proposals/{id}/approve",
        AccessClass::AppDesign,
    ),
    pending(
        "POST",
        "/api/designer/ai-proposals/{id}/reject",
        AccessClass::AppDesign,
    ),
    pending(
        "DELETE",
        "/api/designer/ai-proposals/{id}",
        AccessClass::AppDesign,
    ),
    pending("GET", "/api/system/app-data", AccessClass::Owner),
    pending(
        "GET",
        "/api/system/app-data/{app}/export",
        AccessClass::Owner,
    ),
    pending(
        "POST",
        "/api/system/app-data/{app}/import/preview",
        AccessClass::Owner,
    ),
    pending(
        "POST",
        "/api/system/app-data/{app}/import/replace",
        AccessClass::Owner,
    ),
    pending("DELETE", "/api/system/app-data/{app}", AccessClass::Owner),
    pending("GET", "/api/system/apps-models", AccessClass::Owner),
    pending("PUT", "/api/system/licenses/customer", AccessClass::Owner),
    pending("POST", "/api/system/licenses/vendors", AccessClass::Owner),
    pending("POST", "/api/system/licenses/import", AccessClass::Owner),
    pending("GET", "/api/system/archive/policies", AccessClass::Owner),
    pending("GET", "/api/system/data-jobs", AccessClass::Owner),
    pending(
        "PUT",
        "/api/system/archive/policies/{entity}",
        AccessClass::Owner,
    ),
    pending(
        "DELETE",
        "/api/system/archive/policies/{entity}",
        AccessClass::Owner,
    ),
    pending(
        "GET",
        "/api/system/archive/{entity}/preview",
        AccessClass::Owner,
    ),
    pending(
        "POST",
        "/api/system/archive/{entity}/run",
        AccessClass::Owner,
    ),
    pending("GET", "/api/system/archive/documents", AccessClass::Owner),
    pending(
        "GET",
        "/api/system/archive/documents/{archiveId}",
        AccessClass::Owner,
    ),
    pending(
        "GET",
        "/api/system/archive/documents/{archiveId}/files/{attachmentId}",
        AccessClass::Owner,
    ),
    pending(
        "POST",
        "/api/system/archive/documents/{archiveId}/restore",
        AccessClass::Owner,
    ),
    pending("GET", "/api/system/storage", AccessClass::Owner),
    pending(
        "POST",
        "/api/attachments/{table}/{id}/file",
        AccessClass::AppData,
    ),
    pending(
        "POST",
        "/api/attachments/{table}/{id}/note",
        AccessClass::AppData,
    ),
    pending(
        "POST",
        "/api/attachments/{table}/{id}/url",
        AccessClass::AppData,
    ),
    pending(
        "GET",
        "/api/attachments/{attachmentId}/download",
        AccessClass::AppData,
    ),
    pending(
        "GET",
        "/api/attachments/{attachmentId}/preview",
        AccessClass::AppData,
    ),
    pending(
        "DELETE",
        "/api/attachments/{attachmentId}",
        AccessClass::AppData,
    ),
    pending(
        "POST",
        "/api/data-entities/{name}/import/preview",
        AccessClass::AppData,
    ),
    pending(
        "POST",
        "/api/data-entities/{name}/import/commit",
        AccessClass::AppData,
    ),
    pending(
        "GET",
        "/api/data-entities/jobs/{jobId}/errors",
        AccessClass::AppData,
    ),
    pending(
        "GET",
        "/api/designer/packages/model/{app}/{model}/export",
        AccessClass::AppDesign,
    ),
    pending(
        "POST",
        "/api/designer/packages/models/{app}/export",
        AccessClass::AppDesign,
    ),
    pending("GET", "/api/fonts", AccessClass::SignedIn),
    pending("GET", "/api/system/fonts/settings", AccessClass::Owner),
    pending("PUT", "/api/system/fonts/settings", AccessClass::Owner),
    pending("GET", "/api/system/fonts/catalog", AccessClass::Owner),
    pending(
        "POST",
        "/api/system/fonts/{family}/install",
        AccessClass::Owner,
    ),
    pending("DELETE", "/api/system/fonts/{family}", AccessClass::Owner),
    pending(
        "GET",
        "/api/fonts/{family}/{variant}",
        AccessClass::SignedIn,
    ),
    pending("GET", "/api/system/integrations/smtp", AccessClass::Owner),
    pending("PUT", "/api/system/integrations/smtp", AccessClass::Owner),
    pending(
        "POST",
        "/api/system/integrations/smtp/verify",
        AccessClass::Owner,
    ),
    pending(
        "POST",
        "/api/system/integrations/smtp/test",
        AccessClass::Owner,
    ),
    pending("GET", "/api/navigation/preferences", AccessClass::SignedIn),
    pending("POST", "/api/navigation/recent", AccessClass::SignedIn),
    pending(
        "PUT",
        "/api/navigation/favorites/{menuName}/{itemId}",
        AccessClass::SignedIn,
    ),
    pending("GET", "/api/system/update/latest", AccessClass::Owner),
    pending("GET", "/api/system/update/status", AccessClass::Owner),
    pending("POST", "/api/system/update", AccessClass::Owner),
    pending("POST", "/api/system/backup/validate", AccessClass::Owner),
    pending(
        "POST",
        "/api/system/backup/restore/preview",
        AccessClass::Owner,
    ),
    pending(
        "GET",
        "/api/system/backup/restore/status",
        AccessClass::Owner,
    ),
    pending(
        "GET",
        "/api/system/data-validation-report",
        AccessClass::Owner,
    ),
];

/// Pending routes are mounted as 404 so an owner cannot reach an unbuilt handler.
pub fn pending_routes() -> impl Iterator<Item = &'static RouteDecl> {
    ROUTES
        .iter()
        .filter(|route| route.status == RouteStatus::Pending)
}

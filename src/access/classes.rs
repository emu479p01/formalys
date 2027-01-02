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
    built("GET", "/api/system/ai-tokens", AccessClass::AppDesign),
    built("POST", "/api/system/ai-tokens", AccessClass::AppDesign),
    built(
        "POST",
        "/api/system/ai-tokens/{id}/revoke",
        AccessClass::AppDesign,
    ),
    // AI bearer routes enforce their own credentials in the metadata transaction.
    built("GET", "/api/v1/ai/capabilities", AccessClass::Public),
    built("GET", "/api/v1/ai/schemas/artifact", AccessClass::Public),
    built("GET", "/api/v1/ai/schemas/change-set", AccessClass::Public),
    built("GET", "/api/v1/ai/workspace", AccessClass::Public),
    built(
        "POST",
        "/api/v1/ai/change-sets/validate",
        AccessClass::Public,
    ),
    built("POST", "/api/v1/ai/proposals", AccessClass::Public),
    built("GET", "/api/designer/ai-proposals", AccessClass::AppDesign),
    built(
        "POST",
        "/api/designer/ai-proposals/{id}/approve",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/ai-proposals/{id}/reject",
        AccessClass::AppDesign,
    ),
    built(
        "DELETE",
        "/api/designer/ai-proposals/{id}",
        AccessClass::AppDesign,
    ),
    // Chat in Designer and the AI assistant: the handlers check the environment, the owner,
    // the author and the app themselves.
    built("GET", "/api/ai/connections", AccessClass::AppDesign),
    built("POST", "/api/ai/connections", AccessClass::AppDesign),
    built("PATCH", "/api/ai/connections/{id}", AccessClass::AppDesign),
    built("DELETE", "/api/ai/connections/{id}", AccessClass::AppDesign),
    built(
        "POST",
        "/api/ai/connections/{id}/test",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/ai/connections/{id}/consent",
        AccessClass::AppData,
    ),
    built("GET", "/api/ai/settings", AccessClass::AppDesign),
    built("PUT", "/api/ai/settings", AccessClass::AppDesign),
    built("GET", "/api/ai/cli-status", AccessClass::Owner),
    built("GET", "/api/ai/assistant", AccessClass::SignedIn),
    built("GET", "/api/ai/conversations", AccessClass::AppData),
    built("POST", "/api/ai/conversations", AccessClass::AppData),
    built("GET", "/api/ai/conversations/{id}", AccessClass::AppData),
    built("DELETE", "/api/ai/conversations/{id}", AccessClass::AppData),
    built(
        "POST",
        "/api/ai/conversations/{id}/messages",
        AccessClass::AppData,
    ),
    built("GET", "/api/ai/runs/{id}", AccessClass::AppData),
    built("POST", "/api/ai/runs/{id}/stop", AccessClass::AppData),
    // What is open to the AI assistant.
    built("GET", "/api/ai/data-access", AccessClass::Owner),
    built("GET", "/api/ai/data-access/{app}", AccessClass::Owner),
    built("PUT", "/api/ai/data-access/{app}", AccessClass::Owner),
    // Record changes the assistant proposed: the author only, under their data rights.
    built("GET", "/api/ai/record-proposals/{id}", AccessClass::AppData),
    built(
        "POST",
        "/api/ai/record-proposals/{id}/confirm",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/ai/record-proposals/{id}/discard",
        AccessClass::AppData,
    ),
    built("GET", "/mcp", AccessClass::Public),
    built("POST", "/mcp", AccessClass::Public),
    // Signed updates through the host runner.
    built("GET", "/api/updates", AccessClass::Owner),
    built("POST", "/api/updates/check", AccessClass::Owner),
    built("POST", "/api/updates/fetch", AccessClass::Owner),
    built("POST", "/api/updates/upload", AccessClass::Owner),
    built("POST", "/api/updates/apply", AccessClass::Owner),
    built("POST", "/api/updates/rollback", AccessClass::Owner),
    built("POST", "/api/updates/delete", AccessClass::Owner),
    // Restoring a backup goes through the same runner.
    built(
        "POST",
        "/api/system/backups/{name}/restore",
        AccessClass::Owner,
    ),
    // Named encrypted fields a function may use; owner only, audited.
    built(
        "GET",
        "/api/system/functions/{name}/secret-fields",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/functions/{name}/secret-fields",
        AccessClass::Owner,
    ),
    built(
        "DELETE",
        "/api/system/functions/{name}/secret-fields/{table}/{field}",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/designer/packages/app/{app}/export",
        AccessClass::AppDesign,
    ),
    built(
        "GET",
        "/api/designer/packages/model/{app}/{model}/export",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/packages/models/{app}/export",
        AccessClass::AppDesign,
    ),
    built(
        "POST",
        "/api/designer/packages/import/preview",
        AccessClass::AppDesign,
    ),
    built("GET", "/api/system/apps-models", AccessClass::Owner),
    built("DELETE", "/api/system/apps/{app}", AccessClass::Owner),
    built("GET", "/api/system/apps/{app}/removal", AccessClass::Owner),
    built("PUT", "/api/system/licenses/customer", AccessClass::Owner),
    built("POST", "/api/system/licenses/vendors", AccessClass::Owner),
    built("POST", "/api/system/licenses/import", AccessClass::Owner),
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
    built("DELETE", "/api/invites/{id}", AccessClass::Owner),
    built(
        "PUT",
        "/api/system/master-admins/{accountId}",
        AccessClass::Owner,
    ),
    built(
        "DELETE",
        "/api/system/master-admins/{accountId}",
        AccessClass::Owner,
    ),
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
    built("GET", "/api/navigation/preferences", AccessClass::SignedIn),
    built("POST", "/api/navigation/recent", AccessClass::SignedIn),
    built(
        "PUT",
        "/api/navigation/favorites/{menuName}/{itemId}",
        AccessClass::SignedIn,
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
    built("GET", "/api/action/{name}", AccessClass::AppData),
    built("POST", "/api/action/{name}", AccessClass::AppData),
    built("GET", "/api/data/{table}/export", AccessClass::AppData),
    built(
        "POST",
        "/api/data/{table}/import/preview",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/data/{table}/import/commit",
        AccessClass::AppData,
    ),
    built("GET", "/api/views/{name}/schema", AccessClass::AppData),
    built("GET", "/api/views/{name}/data", AccessClass::AppData),
    built("GET", "/api/views/{name}/export", AccessClass::AppData),
    built("GET", "/api/report/{name}/pdf", AccessClass::AppData),
    built("GET", "/api/charts/{name}", AccessClass::AppData),
    built("GET", "/api/system/view-tokens", AccessClass::Owner),
    built("POST", "/api/system/view-tokens", AccessClass::Owner),
    built(
        "POST",
        "/api/system/view-tokens/{id}/revoke",
        AccessClass::Owner,
    ),
    // Function token routes check their own credential.
    built("GET", "/api/v1/functions", AccessClass::Public),
    built("GET", "/api/v1/functions/{name}", AccessClass::Public),
    built("POST", "/api/v1/functions/{name}", AccessClass::Public),
    built("GET", "/api/system/function-tokens", AccessClass::Owner),
    built("POST", "/api/system/function-tokens", AccessClass::Owner),
    built(
        "POST",
        "/api/system/function-tokens/{id}/revoke",
        AccessClass::Owner,
    ),
    built("GET", "/api/attachments/{table}/{id}", AccessClass::AppData),
    built(
        "GET",
        "/api/data-entities/{name}/export",
        AccessClass::AppData,
    ),
    built(
        "GET",
        "/api/system/database/diagnostics",
        AccessClass::Owner,
    ),
    built("GET", "/api/system/info", AccessClass::Owner),
    built("GET", "/api/system/backups", AccessClass::Owner),
    built("POST", "/api/system/backups", AccessClass::Owner),
    built(
        "POST",
        "/api/system/backups/{name}/verify",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/system/backups/{name}/preview",
        AccessClass::Owner,
    ),
    built("DELETE", "/api/system/backups/{name}", AccessClass::Owner),
    built(
        "POST",
        "/api/system/backups/{name}/download-ticket",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/system/backups/{name}/download",
        AccessClass::Owner,
    ),
    built("GET", "/api/system/app-data", AccessClass::Owner),
    built(
        "GET",
        "/api/system/app-data/{app}/export",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/app-data/{app}/import/preview",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/app-data/{app}/import/replace",
        AccessClass::Owner,
    ),
    built("DELETE", "/api/system/app-data/{app}", AccessClass::Owner),
    built("GET", "/api/system/archive/policies", AccessClass::Owner),
    built("GET", "/api/system/data-jobs", AccessClass::Owner),
    built(
        "PUT",
        "/api/system/archive/policies/{entity}",
        AccessClass::Owner,
    ),
    built(
        "DELETE",
        "/api/system/archive/policies/{entity}",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/system/archive/{entity}/preview",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/archive/{entity}/run",
        AccessClass::Owner,
    ),
    built("GET", "/api/system/archive/documents", AccessClass::Owner),
    built(
        "GET",
        "/api/system/archive/documents/{archiveId}",
        AccessClass::Owner,
    ),
    built(
        "GET",
        "/api/system/archive/documents/{archiveId}/files/{attachmentId}",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/archive/documents/{archiveId}/restore",
        AccessClass::Owner,
    ),
    built("GET", "/api/system/storage", AccessClass::Owner),
    built(
        "POST",
        "/api/attachments/{table}/{id}/file",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/attachments/{table}/{id}/note",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/attachments/{table}/{id}/url",
        AccessClass::AppData,
    ),
    built(
        "GET",
        "/api/attachments/{attachmentId}/download",
        AccessClass::AppData,
    ),
    built(
        "GET",
        "/api/attachments/{attachmentId}/preview",
        AccessClass::AppData,
    ),
    built(
        "DELETE",
        "/api/attachments/{attachmentId}",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/data-entities/{name}/import/preview",
        AccessClass::AppData,
    ),
    built(
        "POST",
        "/api/data-entities/{name}/import/commit",
        AccessClass::AppData,
    ),
    built(
        "GET",
        "/api/data-entities/jobs/{jobId}/errors",
        AccessClass::AppData,
    ),
    built("GET", "/api/fonts", AccessClass::SignedIn),
    built("GET", "/api/system/fonts/settings", AccessClass::Owner),
    built("PUT", "/api/system/fonts/settings", AccessClass::Owner),
    built("GET", "/api/system/fonts/catalog", AccessClass::Owner),
    built(
        "POST",
        "/api/system/fonts/{family}/install",
        AccessClass::Owner,
    ),
    built("DELETE", "/api/system/fonts/{family}", AccessClass::Owner),
    built(
        "GET",
        "/api/fonts/{family}/{variant}",
        AccessClass::SignedIn,
    ),
    built("GET", "/api/system/integrations/smtp", AccessClass::Owner),
    built("PUT", "/api/system/integrations/smtp", AccessClass::Owner),
    built(
        "POST",
        "/api/system/integrations/smtp/verify",
        AccessClass::Owner,
    ),
    built(
        "POST",
        "/api/system/integrations/smtp/test",
        AccessClass::Owner,
    ),
    pending("GET", "/api/system/update/latest", AccessClass::Owner),
    pending("GET", "/api/system/update/status", AccessClass::Owner),
    pending("POST", "/api/system/update", AccessClass::Owner),
    built(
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

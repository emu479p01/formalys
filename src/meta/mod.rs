//! Metadata engine for all 27 artifact kinds.
//!
//! Public surface for other packages:
//! - [`Registry`] — immutable snapshot with lookup by kind/name/app/model and
//!   effective merged artifacts as typed structs (`table`, `enum_def`, `form`,
//!   `menu`, `security`, `view`, `chart`, `report`, `data_entity`, `script`,
//!   `function`).
//! - [`ApplyHook`] — called inside the apply transaction so P4 can sync
//!   physical tables with the same commit that writes metadata.
//!
//! Identity of an artifact is kind + name + app + model. A higher layer may
//! replace a base of the same name. Snapshots swap only after commit.

pub mod license;
pub mod package;

mod changeset;
mod executable;
mod locale;
mod merge;
mod registry;
mod report_layout;
mod schema;
mod store;
mod types;
mod validate;

pub use changeset::{
    ArtifactDiff, ChangeSet, ChangeSetPreview, SchemaEffect, metadata_revision, placed,
    preview_change_set, preview_change_set_scoped, scoped_revision,
};
pub(crate) use changeset::{explain_change_set_operations, validate_change_set_operations};
pub(crate) use executable::executable_changes;
pub use executable::{executable_diff, owner_only_diff, security_diff};
pub use license::{assert_app_writable, blocked_apps};
pub use locale::{LocaleResolver, locale_chain, normalize_locale, translation_diagnostics};
pub use registry::{ApplyHook, HookRefusal, Registry};
pub use report_layout::{ReportLayoutDiagnostic, validate_report_layout};
pub(crate) use schema::document as schema_document;
pub use schema::{validate_artifact, validate_change_set};
pub(crate) use store::{Applied, Prepared, Workspace, read_workspace, workspace_stamp};
pub use store::{ApplyError, History, MetaStore, PackageOrigin, PreviewError, history, store_for};
pub use types::*;
pub(crate) use validate::version_diagnostics;
pub use validate::{build_registry, forgive_stored_versions, preview_registry};

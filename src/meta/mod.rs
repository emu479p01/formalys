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

pub mod package;

mod registry;
mod types;

pub use registry::{ApplyHook, Registry};
pub use types::*;

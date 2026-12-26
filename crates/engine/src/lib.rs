//! UI-free rename engine.
//!
//! The flow is: [`scan`] inputs into [`Item`]s, [`evaluate`] a recipe's steps into
//! target paths, [`plan::build`] a conflict-checked, ordered list of [`Op`]s, and run
//! them with the journaled [`exec::Executor`]. Every run can be undone from its journal.

pub mod branding;
pub mod companions;
pub mod counter;
pub mod docs;
pub mod exec;
pub mod fault;
pub mod files;
pub mod filetypes;
pub mod fs;
pub mod journal;
pub mod library;
pub mod links;
pub mod lookup;
pub mod metadata;
pub mod model;
pub mod names;
pub mod natural;
pub mod pathenc;
pub mod pipeline;
pub mod plan;
pub mod problem;
pub mod recipe;
pub mod recover;
pub mod resolve;
pub mod scan;
pub mod steps;
pub mod store;
pub mod template;
pub mod text;
pub mod tokens;
mod tracks;
pub mod value;

pub use model::{Item, ItemKind, NameParts};
pub use pipeline::evaluate;
pub use plan::{Candidate, Op, Plan, Row, RowStatus};
pub use problem::Problem;

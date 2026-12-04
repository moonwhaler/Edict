//! The only place in the engine that names the product.
//!
//! Recipe files and journals never contain the product name, so renaming the
//! product only touches this module and the package/binary names.

/// Directory name used for per-user application data.
pub const APP_NAME: &str = "edict";

/// Environment variable that overrides the data directory (journals, lock).
pub const DATA_DIR_ENV: &str = "EDICT_DATA_DIR";

/// Prefix of temporary names used to break rename cycles and case-only renames.
pub const TEMP_PREFIX: &str = ".~rn-";

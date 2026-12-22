//! Body limits apply after routing. Uploads must also bound decompressed data.
pub const SMALL_JSON: usize = 32 * 1024;
pub const METADATA_PACKAGE: usize = 20 * 1024 * 1024;
pub const DEFAULT_FILE: usize = 25 * 1024 * 1024;

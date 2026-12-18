//! Paper-specific wrappers kept for the existing API/tests; the multi-type logic lives in `servertypes`.

use std::path::Path;

use crate::core::Core;
use crate::error::ApiResult;
use crate::servertypes;

/// Fetches the Paper versions (fill.papermc.io v3 with the old v2 API as fallback).
pub fn paper_versions(core: &Core, force: bool) -> ApiResult<Vec<String>> {
    servertypes::versions(core, "paper", force)
}

/// Downloads the latest Paper build for `mc` and replaces server.jar on success.
pub fn install_paper(core: &Core, sdir: &Path, mc: &str) -> ApiResult<String> {
    servertypes::install(core, sdir, "paper", mc)
}

/*
 * MIT License
 *
 * Copyright (c) 2026 Roberto Leinardi
 *
 * Permission is hereby granted, free of charge, to any person obtaining a copy
 * of this software and associated documentation files (the "Software"), to deal
 * in the Software without restriction, including without limitation the rights
 * to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
 * copies of the Software, and to permit persons to whom the Software is
 * furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in all
 * copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
 * AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
 * LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
 * OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
 * SOFTWARE.
 */
//! The crates whose types cross rust-common's public API are one package each in this workspace's
//! graph, and the ones rust-common re-exports are taken through the re-export, not declared here:
//! prometheus-client and tokio-util as `service_kit::prometheus_client` and
//! `service_kit::tokio_util`, bollard as `testenv_core::bollard`. Two copies compile apart and fail
//! at the boundary with E0277 or E0308. One exception: the harness declares tokio-util for its `io`
//! feature, which service-kit's re-export does not enable; the check still holds it to
//! rust-common's one package. The check is `repo_meta::boundary`'s, which holds its negative
//! controls, on `cargo metadata --locked --all-features` (CI runs `cargo fetch --locked` first).

use repo_meta::boundary::{Exception, TABLE, check, check_metadata, metadata};
use repo_meta::git_pins::RUST_COMMON_URL;
use repo_meta::{report, strings};

/// The harness's tokio-util, for `io` (the workload image archive's byte stream).
const EXCEPTIONS: &[Exception] = &[Exception {
    member: "testenv",
    package: "tokio-util",
    reason: "the harness needs tokio-util's io feature, which service-kit's re-export lacks",
}];

#[test]
fn every_boundary_crate_is_one_package_and_none_is_declared_beside_its_reexport() {
    let problems = check(meta::repo().root(), RUST_COMMON_URL, EXCEPTIONS);
    assert!(problems.is_empty(), "{}", report(&problems));
}

/// The harness's tokio-util passes only as the exception: without it, the declaration is refused.
#[test]
fn the_harness_tokio_util_needs_its_exception() {
    let metadata = metadata(meta::repo().root()).unwrap_or_else(|problem| panic!("{problem}"));
    assert_eq!(
        strings(&check_metadata(&metadata, TABLE, RUST_COMMON_URL, &[])),
        [
            "testenv declares tokio-util directly (normal dependency); take it through \
          service_kit::tokio_util, or pass an Exception with the reason"
        ]
    );
}

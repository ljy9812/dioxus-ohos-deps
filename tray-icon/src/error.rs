// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

use thiserror::Error;

/// Errors returned by tray-icon.
#[non_exhaustive]
#[derive(Error, Debug)]
pub enum Error {
    #[error(transparent)]
    OsError(#[from] std::io::Error),
    #[cfg(all(
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "macos"
        ),
        not(target_env = "ohos")
    ))]
    #[error(transparent)]
    PngEncodingError(#[from] png::EncodingError),
    #[error("not on the main thread")]
    NotMainThread,
    /// OpenHarmony status-bar backend error.
    ///
    /// Classifies failures into [`crate::TrayOhosError`]: unsupported
    /// capability, invalid icon, invalid argument, bridge unavailable, bridge
    /// call failed and channel closed.
    #[cfg(target_env = "ohos")]
    #[error(transparent)]
    Ohos(#[from] crate::ohos_pure::TrayOhosError),
}

/// Convenient type alias of Result type for tray-icon.
pub type Result<T> = std::result::Result<T, Error>;

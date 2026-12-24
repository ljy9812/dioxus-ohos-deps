// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! OHOS tray icon adapter: raw RGBA storage plus conversion into the plugin's
//! `StatusBarIcon`. All validation, scaling and white/black template mapping
//! live in the host-testable pure layer ([`crate::ohos_pure`]).

/// Raw RGBA8 icon data as stored by `tray-icon`.
#[derive(Debug, Clone)]
pub struct PlatformIcon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl PlatformIcon {
    pub fn from_rgba(rgba: Vec<u8>, width: u32, height: u32) -> Result<Self, crate::icon::BadIcon> {
        // `width * height * 4` must be computed with checked arithmetic: a
        // huge dimension pair must fail validation instead of overflowing.
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        if expected != Some(rgba.len()) {
            let pixel_count = rgba.len() / 4;
            return Err(crate::icon::BadIcon::DimensionsVsPixelCount {
                width,
                height,
                width_x_height: (width as usize).saturating_mul(height as usize),
                pixel_count,
            });
        }
        Ok(Self {
            rgba,
            width,
            height,
        })
    }
}

/// Converts a raw RGBA tray icon into a `StatusBarIcon`.
///
/// The pure layer caps the icon edge at `MAX_STATUS_BAR_ICON_EDGE` (256) for
/// memory safety and uses nearest-neighbor scaling for non-square / oversized
/// inputs; ArkTS queries the display density and scales the PixelMap to the
/// density-corrected status-bar slot (24vp), so Rust does not impose a fixed
/// pixel size. `is_template` produces white (255) and black (0) monochrome
/// variants from the alpha mask (alpha >= 128 opaque); otherwise both variants
/// carry the same RGBA bytes.
pub fn icon_to_status_bar_icon(
    icon: &PlatformIcon,
    is_template: bool,
) -> crate::Result<openharmony_ability_plugin_statusbar::StatusBarIcon> {
    let pure = crate::ohos_pure::status_bar_icon_from_rgba(
        &icon.rgba,
        icon.width,
        icon.height,
        is_template,
    )?;
    let pure = crate::ohos_pure::build_icon_update(&pure)?;
    Ok(openharmony_ability_plugin_statusbar::StatusBarIcon {
        white: pure.white,
        black: pure.black,
        size: pure.size,
    })
}

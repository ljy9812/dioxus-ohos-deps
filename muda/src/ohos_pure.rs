// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Host-testable pure conversion layer for the OpenHarmony menu backend.
//!
//! This module contains no platform calls: it only maps `muda` data into the
//! structured `MenuItemData`-shaped values consumed by the OHOS
//! `platform_impl::ohos` layer, validates arguments against the ArkTS-side
//! contract, and encodes RGBA icons as PNG bytes. Keeping the mapping pure lets
//! host unit tests cover field mapping, validation boundaries and error
//! classification without an OHOS device or bridge session.

use crate::items::PredefinedMenuItemType;
use crate::AboutMetadata;

/// Errors produced by the OpenHarmony menu backend.
///
/// The six variants classify every failure mode the backend can report:
/// unsupported capability, invalid icon payload, invalid argument, bridge not
/// ready, bridge call failure and closed worker/event channel.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OhosError {
    /// The requested operation has no OpenHarmony equivalent.
    #[error("operation not supported on OpenHarmony: {0}")]
    NotSupported(String),
    /// An icon payload (dimensions, RGBA length or PNG encoding) is invalid.
    #[error("invalid icon: {0}")]
    InvalidIcon(String),
    /// A caller-supplied argument failed validation.
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// The menu bridge plugin is not registered or its session is closed.
    #[error("menu bridge unavailable: {0}")]
    BridgeUnavailable(String),
    /// A bridge call (sender injection or menu operation) failed.
    #[error("menu bridge call failed: {0}")]
    BridgeCallFailed(String),
    /// A worker/event thread or channel is closed.
    #[error("menu bridge channel closed: {0}")]
    ChannelClosed(String),
}

/// Kind of a menu entry, mapped to `MenuItemData::item_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OhosItemKind {
    /// Regular text menu item.
    Item,
    /// Submenu containing child items.
    Submenu,
    /// Predefined system item (copy, quit, separator, ...).
    Predefined,
    /// Checkable menu item.
    Check,
    /// Menu item with an icon.
    Icon,
}

impl OhosItemKind {
    /// Returns the string written to `MenuItemData::item_type`.
    pub fn as_str(self) -> &'static str {
        match self {
            OhosItemKind::Item => "item",
            OhosItemKind::Submenu => "submenu",
            OhosItemKind::Predefined => "predefined",
            OhosItemKind::Check => "check",
            OhosItemKind::Icon => "icon",
        }
    }
}

/// Predefined menu item type, mapped to `MenuItemData::predefined_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OhosPredefinedType {
    /// Separator line.
    Separator,
    /// Copy action.
    Copy,
    /// Cut action.
    Cut,
    /// Paste action.
    Paste,
    /// Select-all action.
    SelectAll,
    /// Undo action.
    Undo,
    /// Redo action.
    Redo,
    /// Minimize window.
    Minimize,
    /// Maximize window.
    Maximize,
    /// Toggle fullscreen.
    Fullscreen,
    /// Hide application.
    Hide,
    /// Hide other applications.
    HideOthers,
    /// Show all applications.
    ShowAll,
    /// Close window.
    CloseWindow,
    /// Quit application.
    Quit,
    /// About dialog.
    About,
    /// Services submenu.
    Services,
    /// Bring all windows to front.
    BringAllToFront,
    /// No predefined action.
    None,
}

impl OhosPredefinedType {
    /// Returns the string written to `MenuItemData::predefined_type`.
    pub fn as_str(self) -> &'static str {
        match self {
            OhosPredefinedType::Separator => "separator",
            OhosPredefinedType::Copy => "copy",
            OhosPredefinedType::Cut => "cut",
            OhosPredefinedType::Paste => "paste",
            OhosPredefinedType::SelectAll => "selectAll",
            OhosPredefinedType::Undo => "undo",
            OhosPredefinedType::Redo => "redo",
            OhosPredefinedType::Minimize => "minimize",
            OhosPredefinedType::Maximize => "maximize",
            OhosPredefinedType::Fullscreen => "fullscreen",
            OhosPredefinedType::Hide => "hide",
            OhosPredefinedType::HideOthers => "hideOthers",
            OhosPredefinedType::ShowAll => "showAll",
            OhosPredefinedType::CloseWindow => "close",
            OhosPredefinedType::Quit => "quit",
            OhosPredefinedType::About => "about",
            OhosPredefinedType::Services => "services",
            OhosPredefinedType::BringAllToFront => "bringAllToFront",
            OhosPredefinedType::None => "none",
        }
    }
}

/// Structured about metadata matching the plugin `AboutMetadataData` fields.
///
/// `website_label`, `credits` and `icon` from [`AboutMetadata`] have no
/// plugin-side counterpart and are intentionally dropped.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OhosAboutMetadata {
    /// Application name.
    pub name: Option<String>,
    /// Application version.
    pub version: Option<String>,
    /// Short application version.
    pub short_version: Option<String>,
    /// Application authors.
    pub authors: Option<Vec<String>>,
    /// Application comments.
    pub comments: Option<String>,
    /// Copyright notice.
    pub copyright: Option<String>,
    /// License text.
    pub license: Option<String>,
    /// Application website.
    pub website: Option<String>,
}

/// Structured menu item matching the plugin `MenuItemData` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OhosMenuItem {
    /// Stable item id.
    pub id: String,
    /// Item kind string (see [`OhosItemKind::as_str`]).
    pub item_type: String,
    /// Display text.
    pub text: Option<String>,
    /// Whether the item is enabled.
    pub enabled: Option<bool>,
    /// Accelerator string (e.g. `Ctrl+O`).
    pub accelerator: Option<String>,
    /// Whether the accelerator is display-only; always `None` (plugin-side match).
    pub accelerator_display_only: Option<bool>,
    /// Predefined type string (see [`OhosPredefinedType::as_str`]).
    pub predefined_type: Option<String>,
    /// Check state for check items.
    pub checked: Option<bool>,
    /// PNG-encoded icon bytes (RGBA8 source).
    pub icon: Option<Vec<u8>>,
    /// OHOS system symbol resource name.
    pub native_icon: Option<String>,
    /// Child items for submenus.
    pub submenu_items: Option<Vec<OhosMenuItem>>,
    /// About metadata, only attached to `about` predefined items.
    pub about_metadata: Option<OhosAboutMetadata>,
}

/// Borrowed description of a single menu entry used to build [`OhosMenuItem`].
pub struct OhosItemSpec<'a> {
    /// Stable item id.
    pub id: &'a str,
    /// Item kind.
    pub kind: OhosItemKind,
    /// Display text (mnemonics are preserved; stripping happens in tray-icon).
    pub text: &'a str,
    /// Whether the item is enabled.
    pub enabled: bool,
    /// Accelerator string, if any.
    pub accelerator: Option<&'a str>,
    /// Predefined type, if any.
    pub predefined: Option<OhosPredefinedType>,
    /// Check state for check items.
    pub checked: Option<bool>,
    /// RGBA pixels with width and height.
    pub icon: Option<(&'a [u8], u32, u32)>,
    /// OHOS system symbol resource name.
    pub native_icon: Option<&'a str>,
    /// Child items for submenus.
    pub submenu_items: Option<Vec<OhosMenuItem>>,
    /// About metadata, attached only when `predefined == Some(About)`.
    pub about: Option<&'a AboutMetadata>,
}

/// Event emitted when the OHOS menubar is opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuOpenEvent {
    /// Window whose menubar was opened.
    pub window_id: String,
}

/// Builds an [`OhosMenuItem`] from a borrowed spec.
///
/// The only failure mode is icon PNG encoding (`OhosError::InvalidIcon`).
pub(crate) fn build_menu_item(spec: OhosItemSpec<'_>) -> Result<OhosMenuItem, OhosError> {
    let icon = match spec.icon {
        Some((rgba, width, height)) => Some(encode_icon_png(rgba, width, height)?),
        None => None,
    };
    let checked = if spec.kind == OhosItemKind::Check {
        spec.checked.or(Some(false))
    } else {
        None
    };
    let about_metadata = if spec.predefined == Some(OhosPredefinedType::About) {
        spec.about.map(about_metadata_to_ohos)
    } else {
        None
    };
    Ok(OhosMenuItem {
        id: spec.id.to_string(),
        item_type: spec.kind.as_str().to_string(),
        text: Some(spec.text.to_string()),
        enabled: Some(spec.enabled),
        accelerator: spec.accelerator.map(str::to_string),
        accelerator_display_only: accelerator_display_only(spec.accelerator),
        predefined_type: spec.predefined.map(|p| p.as_str().to_string()),
        checked,
        icon,
        native_icon: spec.native_icon.map(str::to_string),
        submenu_items: spec.submenu_items,
        about_metadata,
    })
}

/// Maps [`AboutMetadata`] to [`OhosAboutMetadata`], dropping unsupported fields.
pub(crate) fn about_metadata_to_ohos(meta: &AboutMetadata) -> OhosAboutMetadata {
    // `website_label`, `credits` and `icon` have no counterpart in the plugin
    // `AboutMetadataData` and are intentionally dropped.
    OhosAboutMetadata {
        name: meta.name.clone(),
        version: meta.version.clone(),
        short_version: meta.short_version.clone(),
        authors: meta.authors.clone(),
        comments: meta.comments.clone(),
        copyright: meta.copyright.clone(),
        license: meta.license.clone(),
        website: meta.website.clone(),
    }
}

/// Maps a `muda` predefined item type to [`OhosPredefinedType`].
pub(crate) fn predefined_type_from_muda(kind: &PredefinedMenuItemType) -> OhosPredefinedType {
    match kind {
        PredefinedMenuItemType::Separator => OhosPredefinedType::Separator,
        PredefinedMenuItemType::Copy => OhosPredefinedType::Copy,
        PredefinedMenuItemType::Cut => OhosPredefinedType::Cut,
        PredefinedMenuItemType::Paste => OhosPredefinedType::Paste,
        PredefinedMenuItemType::SelectAll => OhosPredefinedType::SelectAll,
        PredefinedMenuItemType::Undo => OhosPredefinedType::Undo,
        PredefinedMenuItemType::Redo => OhosPredefinedType::Redo,
        PredefinedMenuItemType::Minimize => OhosPredefinedType::Minimize,
        PredefinedMenuItemType::Maximize => OhosPredefinedType::Maximize,
        PredefinedMenuItemType::Fullscreen => OhosPredefinedType::Fullscreen,
        PredefinedMenuItemType::Hide => OhosPredefinedType::Hide,
        PredefinedMenuItemType::HideOthers => OhosPredefinedType::HideOthers,
        PredefinedMenuItemType::ShowAll => OhosPredefinedType::ShowAll,
        PredefinedMenuItemType::CloseWindow => OhosPredefinedType::CloseWindow,
        PredefinedMenuItemType::Quit => OhosPredefinedType::Quit,
        PredefinedMenuItemType::About(_) => OhosPredefinedType::About,
        PredefinedMenuItemType::Services => OhosPredefinedType::Services,
        PredefinedMenuItemType::BringAllToFront => OhosPredefinedType::BringAllToFront,
        PredefinedMenuItemType::None => OhosPredefinedType::None,
    }
}

/// Returns the `accelerator_display_only` flag for a menu item accelerator.
///
/// Always `None`: the ArkTS accelerator matcher registers a shortcut only when
/// `accelerator && acceleratorDisplayOnly !== true`; omitting the field
/// (`None`) keeps plugin-side accelerator matching enabled.
pub(crate) fn accelerator_display_only(_accelerator: Option<&str>) -> Option<bool> {
    None
}

/// Validates a window id against the ArkTS `resolveWindow` semantics:
/// `"main"` or a non-empty ASCII digit string is accepted.
pub(crate) fn validate_window_id(window_id: &str) -> Result<(), OhosError> {
    if window_id.is_empty() {
        return Err(OhosError::InvalidArgument(
            "window_id must not be empty".to_string(),
        ));
    }
    if window_id == "main" || window_id.chars().all(|c| c.is_ascii_digit()) {
        return Ok(());
    }
    Err(OhosError::InvalidArgument(format!(
        "invalid window_id '{window_id}': expected \"main\" or a numeric id"
    )))
}

/// Validates popup coordinates: `Some(v)` must be finite.
pub(crate) fn validate_popup_position(x: Option<f64>, y: Option<f64>) -> Result<(), OhosError> {
    let x_finite = x.map_or(true, f64::is_finite);
    let y_finite = y.map_or(true, f64::is_finite);
    if x_finite && y_finite {
        Ok(())
    } else {
        Err(OhosError::InvalidArgument(
            "popup position must be finite".to_string(),
        ))
    }
}

/// Validates RGBA icon dimensions and byte length using checked arithmetic.
pub(crate) fn validate_icon_rgba(rgba: &[u8], width: u32, height: u32) -> Result<(), OhosError> {
    if width == 0 || height == 0 {
        return Err(OhosError::InvalidIcon(
            "icon dimensions must be non-zero".to_string(),
        ));
    }
    let expected = width.checked_mul(height).and_then(|p| p.checked_mul(4));
    match expected {
        Some(expected) if usize::try_from(expected).ok() == Some(rgba.len()) => Ok(()),
        Some(expected) => Err(OhosError::InvalidIcon(format!(
            "rgba length {} does not match {}x{} (expected {} bytes)",
            rgba.len(),
            width,
            height,
            expected
        ))),
        None => Err(OhosError::InvalidIcon(format!(
            "rgba length {} does not match {}x{} (dimension overflow)",
            rgba.len(),
            width,
            height
        ))),
    }
}

/// Encodes RGBA8 pixels as PNG bytes.
pub(crate) fn encode_icon_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, OhosError> {
    validate_icon_rgba(rgba, width, height)?;
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| OhosError::InvalidIcon(format!("PNG encode failed: {e}")))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| OhosError::InvalidIcon(format!("PNG encode failed: {e}")))?;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AboutMetadata;

    fn rgba_2x2() -> Vec<u8> {
        vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ]
    }

    #[test]
    fn ohos_error_variants_display_prefixes() {
        let cases: [(OhosError, &str); 6] = [
            (
                OhosError::NotSupported("x".into()),
                "operation not supported on OpenHarmony: x",
            ),
            (OhosError::InvalidIcon("x".into()), "invalid icon: x"),
            (
                OhosError::InvalidArgument("x".into()),
                "invalid argument: x",
            ),
            (
                OhosError::BridgeUnavailable("x".into()),
                "menu bridge unavailable: x",
            ),
            (
                OhosError::BridgeCallFailed("x".into()),
                "menu bridge call failed: x",
            ),
            (
                OhosError::ChannelClosed("x".into()),
                "menu bridge channel closed: x",
            ),
        ];
        for (err, expected) in cases {
            assert_eq!(err.to_string(), expected);
        }
    }

    #[test]
    fn predefined_type_as_str_covers_all_19() {
        let cases = [
            (OhosPredefinedType::Separator, "separator"),
            (OhosPredefinedType::Copy, "copy"),
            (OhosPredefinedType::Cut, "cut"),
            (OhosPredefinedType::Paste, "paste"),
            (OhosPredefinedType::SelectAll, "selectAll"),
            (OhosPredefinedType::Undo, "undo"),
            (OhosPredefinedType::Redo, "redo"),
            (OhosPredefinedType::Minimize, "minimize"),
            (OhosPredefinedType::Maximize, "maximize"),
            (OhosPredefinedType::Fullscreen, "fullscreen"),
            (OhosPredefinedType::Hide, "hide"),
            (OhosPredefinedType::HideOthers, "hideOthers"),
            (OhosPredefinedType::ShowAll, "showAll"),
            (OhosPredefinedType::CloseWindow, "close"),
            (OhosPredefinedType::Quit, "quit"),
            (OhosPredefinedType::About, "about"),
            (OhosPredefinedType::Services, "services"),
            (OhosPredefinedType::BringAllToFront, "bringAllToFront"),
            (OhosPredefinedType::None, "none"),
        ];
        assert_eq!(cases.len(), 19);
        for (ty, expected) in cases {
            assert_eq!(ty.as_str(), expected);
        }
    }

    #[test]
    fn item_kind_as_str_covers_all_5() {
        let cases = [
            (OhosItemKind::Item, "item"),
            (OhosItemKind::Submenu, "submenu"),
            (OhosItemKind::Predefined, "predefined"),
            (OhosItemKind::Check, "check"),
            (OhosItemKind::Icon, "icon"),
        ];
        assert_eq!(cases.len(), 5);
        for (kind, expected) in cases {
            assert_eq!(kind.as_str(), expected);
        }
    }

    #[test]
    fn regular_item_maps_all_base_fields() {
        let item = build_menu_item(OhosItemSpec {
            id: "open",
            kind: OhosItemKind::Item,
            text: "Open",
            enabled: true,
            accelerator: Some("Ctrl+O"),
            predefined: None,
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap();
        assert_eq!(item.id, "open");
        assert_eq!(item.item_type, "item");
        assert_eq!(item.text, Some("Open".to_string()));
        assert_eq!(item.enabled, Some(true));
        assert_eq!(item.accelerator, Some("Ctrl+O".to_string()));
        assert_eq!(item.accelerator_display_only, None);
        assert_eq!(item.predefined_type, None);
        assert_eq!(item.checked, None);
        assert_eq!(item.icon, None);
        assert_eq!(item.native_icon, None);
        assert_eq!(item.submenu_items, None);
        assert_eq!(item.about_metadata, None);
    }

    #[test]
    fn check_item_maps_checked_state() {
        let checked = build_menu_item(OhosItemSpec {
            id: "c1",
            kind: OhosItemKind::Check,
            text: "Checked",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: Some(true),
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap();
        assert_eq!(checked.item_type, "check");
        assert_eq!(checked.checked, Some(true));

        let defaulted = build_menu_item(OhosItemSpec {
            id: "c2",
            kind: OhosItemKind::Check,
            text: "Unchecked",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap();
        assert_eq!(defaulted.checked, Some(false));

        let ignored = build_menu_item(OhosItemSpec {
            id: "i1",
            kind: OhosItemKind::Item,
            text: "Item",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: Some(true),
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap();
        assert_eq!(ignored.checked, None);
    }

    #[test]
    fn submenu_maps_children_recursively() {
        let child = build_menu_item(OhosItemSpec {
            id: "child",
            kind: OhosItemKind::Item,
            text: "Child",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap();
        let submenu = build_menu_item(OhosItemSpec {
            id: "parent",
            kind: OhosItemKind::Submenu,
            text: "Parent",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: Some(vec![child]),
            about: None,
        })
        .unwrap();
        assert_eq!(submenu.item_type, "submenu");
        let children = submenu.submenu_items.expect("submenu children");
        assert_eq!(children.len(), 1);
        assert_eq!(children[0].id, "child");
        assert_eq!(children[0].item_type, "item");
    }

    #[test]
    fn about_metadata_maps_fields_and_is_about_only() {
        let meta = AboutMetadata {
            name: Some("App".into()),
            version: Some("1.2".into()),
            short_version: Some("1.2".into()),
            authors: Some(vec!["A".into()]),
            comments: Some("c".into()),
            copyright: Some("(c)".into()),
            license: Some("MIT".into()),
            website: Some("https://x".into()),
            website_label: Some("L".into()),
            credits: Some("cr".into()),
            icon: None,
        };
        let expected = OhosAboutMetadata {
            name: Some("App".into()),
            version: Some("1.2".into()),
            short_version: Some("1.2".into()),
            authors: Some(vec!["A".into()]),
            comments: Some("c".into()),
            copyright: Some("(c)".into()),
            license: Some("MIT".into()),
            website: Some("https://x".into()),
        };
        assert_eq!(about_metadata_to_ohos(&meta), expected);

        let about_item = build_menu_item(OhosItemSpec {
            id: "a",
            kind: OhosItemKind::Predefined,
            text: "About",
            enabled: true,
            accelerator: None,
            predefined: Some(OhosPredefinedType::About),
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: Some(&meta),
        })
        .unwrap();
        assert_eq!(about_item.predefined_type, Some("about".to_string()));
        assert_eq!(about_item.about_metadata, Some(expected));

        let copy_item = build_menu_item(OhosItemSpec {
            id: "c",
            kind: OhosItemKind::Predefined,
            text: "Copy",
            enabled: true,
            accelerator: None,
            predefined: Some(OhosPredefinedType::Copy),
            checked: None,
            icon: None,
            native_icon: None,
            submenu_items: None,
            about: Some(&meta),
        })
        .unwrap();
        assert_eq!(copy_item.predefined_type, Some("copy".to_string()));
        assert_eq!(copy_item.about_metadata, None);
    }

    #[test]
    fn predefined_type_from_muda_maps_all_variants() {
        let cases = [
            (
                PredefinedMenuItemType::Separator,
                OhosPredefinedType::Separator,
            ),
            (PredefinedMenuItemType::Copy, OhosPredefinedType::Copy),
            (PredefinedMenuItemType::Cut, OhosPredefinedType::Cut),
            (PredefinedMenuItemType::Paste, OhosPredefinedType::Paste),
            (
                PredefinedMenuItemType::SelectAll,
                OhosPredefinedType::SelectAll,
            ),
            (PredefinedMenuItemType::Undo, OhosPredefinedType::Undo),
            (PredefinedMenuItemType::Redo, OhosPredefinedType::Redo),
            (
                PredefinedMenuItemType::Minimize,
                OhosPredefinedType::Minimize,
            ),
            (
                PredefinedMenuItemType::Maximize,
                OhosPredefinedType::Maximize,
            ),
            (
                PredefinedMenuItemType::Fullscreen,
                OhosPredefinedType::Fullscreen,
            ),
            (PredefinedMenuItemType::Hide, OhosPredefinedType::Hide),
            (
                PredefinedMenuItemType::HideOthers,
                OhosPredefinedType::HideOthers,
            ),
            (PredefinedMenuItemType::ShowAll, OhosPredefinedType::ShowAll),
            (
                PredefinedMenuItemType::CloseWindow,
                OhosPredefinedType::CloseWindow,
            ),
            (PredefinedMenuItemType::Quit, OhosPredefinedType::Quit),
            (
                PredefinedMenuItemType::About(None),
                OhosPredefinedType::About,
            ),
            (
                PredefinedMenuItemType::Services,
                OhosPredefinedType::Services,
            ),
            (
                PredefinedMenuItemType::BringAllToFront,
                OhosPredefinedType::BringAllToFront,
            ),
            (PredefinedMenuItemType::None, OhosPredefinedType::None),
        ];
        assert_eq!(cases.len(), 19);
        for (kind, expected) in cases {
            assert_eq!(predefined_type_from_muda(&kind), expected);
        }
    }

    #[test]
    fn icon_item_encodes_rgba_to_png_bytes() {
        let rgba = rgba_2x2();
        let item = build_menu_item(OhosItemSpec {
            id: "icon",
            kind: OhosItemKind::Icon,
            text: "Icon",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: None,
            icon: Some((&rgba, 2, 2)),
            native_icon: Some("sys.symbol.plus"),
            submenu_items: None,
            about: None,
        })
        .unwrap();
        assert_eq!(item.item_type, "icon");
        assert_eq!(item.native_icon, Some("sys.symbol.plus".to_string()));
        let bytes = item.icon.expect("encoded png");
        assert_eq!(
            &bytes[..8],
            &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        );
        assert!(bytes.len() > 8);
    }

    #[test]
    fn build_menu_item_rejects_invalid_icon() {
        let rgba = vec![0u8; 15];
        let err = build_menu_item(OhosItemSpec {
            id: "icon",
            kind: OhosItemKind::Icon,
            text: "Icon",
            enabled: true,
            accelerator: None,
            predefined: None,
            checked: None,
            icon: Some((&rgba, 2, 2)),
            native_icon: None,
            submenu_items: None,
            about: None,
        })
        .unwrap_err();
        assert!(matches!(err, OhosError::InvalidIcon(_)));
    }

    #[test]
    fn accelerator_display_only_is_always_none() {
        assert_eq!(accelerator_display_only(Some("Ctrl+O")), None);
        assert_eq!(accelerator_display_only(Some("F5")), None);
        assert_eq!(accelerator_display_only(None), None);
    }

    #[test]
    fn validate_window_id_accepts_main_and_numeric_rejects_others() {
        for ok in ["main", "0", "42"] {
            assert!(validate_window_id(ok).is_ok(), "expected ok for {ok:?}");
        }
        for bad in ["", "abc", "-1", "1.5", "main2", " "] {
            let err = validate_window_id(bad).unwrap_err();
            assert!(
                matches!(err, OhosError::InvalidArgument(_)),
                "expected InvalidArgument for {bad:?}, got {err:?}"
            );
        }
        assert!(validate_window_id("")
            .unwrap_err()
            .to_string()
            .contains("must not be empty"));
        assert!(validate_window_id("abc")
            .unwrap_err()
            .to_string()
            .contains("invalid window_id 'abc'"));
    }

    #[test]
    fn validate_popup_position_rejects_non_finite() {
        assert!(validate_popup_position(Some(0.0), Some(0.0)).is_ok());
        assert!(validate_popup_position(None, None).is_ok());
        assert!(validate_popup_position(Some(1.5), None).is_ok());
        assert!(validate_popup_position(None, Some(-2.5)).is_ok());
        for (x, y) in [
            (Some(f64::NAN), None),
            (None, Some(f64::INFINITY)),
            (Some(f64::NEG_INFINITY), Some(0.0)),
            (Some(0.0), Some(f64::NAN)),
        ] {
            let err = validate_popup_position(x, y).unwrap_err();
            assert!(matches!(err, OhosError::InvalidArgument(_)));
            assert!(err.to_string().contains("must be finite"));
        }
    }

    #[test]
    fn validate_icon_rgba_rejects_mismatch_and_zero_dims() {
        assert!(validate_icon_rgba(&[0u8; 16], 2, 2).is_ok());
        assert!(matches!(
            validate_icon_rgba(&[0u8; 15], 2, 2),
            Err(OhosError::InvalidIcon(_))
        ));
        assert!(matches!(
            validate_icon_rgba(&[0u8; 16], 0, 2),
            Err(OhosError::InvalidIcon(_))
        ));
        assert!(matches!(
            validate_icon_rgba(&[0u8; 16], 2, 0),
            Err(OhosError::InvalidIcon(_))
        ));
        assert!(matches!(
            validate_icon_rgba(&[0u8; 4], u32::MAX, u32::MAX),
            Err(OhosError::InvalidIcon(_))
        ));
    }

    #[test]
    fn encode_icon_png_roundtrips_rgba() {
        let rgba: Vec<u8> = (0..3 * 2 * 4).map(|i| (i * 7 % 256) as u8).collect();
        let bytes = encode_icon_png(&rgba, 3, 2).unwrap();
        assert_eq!(
            &bytes[..8],
            &[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        );

        let decoder = png::Decoder::new(std::io::Cursor::new(&bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0u8; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        assert_eq!(info.width, 3);
        assert_eq!(info.height, 2);
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(&buf[..info.buffer_size()], rgba.as_slice());
    }

    #[test]
    fn encode_icon_png_rejects_invalid_rgba() {
        assert!(matches!(
            encode_icon_png(&[0u8; 15], 2, 2),
            Err(OhosError::InvalidIcon(_))
        ));
        assert!(matches!(
            encode_icon_png(&[0u8; 4], 0, 1),
            Err(OhosError::InvalidIcon(_))
        ));
    }

    #[test]
    fn menu_open_event_constructs() {
        let event = MenuOpenEvent {
            window_id: "main".to_string(),
        };
        assert_eq!(event.window_id, "main");
        assert_eq!(event.clone(), event);
    }
}

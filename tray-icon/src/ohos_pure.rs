// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! Pure conversion and validation layer for the OHOS status-bar backend.
//!
//! Compiled unconditionally (host and OHOS) so menu/icon/event/request
//! conversions are host-testable. Must not depend on `platform_impl`, plugin
//! types, or global state: the platform layer owns client/worker/thread state
//! and maps [`TrayOhosError`] into [`crate::Error::Ohos`].
//!
//! - Icon inputs are raw RGBA8 pixels (tray icon) or PNG bytes (menu item
//!   icons produced by `muda::encode_icon_png`).
//! - Menu items come from muda's structured [`OhosMenuItem`] tree; the
//!   status-bar API supports one submenu level, so nested submenus degrade
//!   to clickable leaves.

use std::collections::HashMap;

use crate::dpi::PhysicalPosition;
use crate::{MouseButton, MouseButtonState, QuickOperationConfig, Rect, TrayIconEvent, TrayIconId};
use muda::{OhosAboutMetadata, OhosMenuItem};
use thiserror::Error;

/// Errors produced by the OHOS status-bar conversion layer and backend.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TrayOhosError {
    #[error("operation not supported on OpenHarmony: {0}")]
    NotSupported(String),
    #[error("invalid icon: {0}")]
    InvalidIcon(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("status bar bridge unavailable: {0}")]
    BridgeUnavailable(String),
    #[error("status bar bridge call failed: {0}")]
    BridgeCallFailed(String),
    #[error("status bar bridge channel closed: {0}")]
    ChannelClosed(String),
}

/// Icon payload matching the plugin `StatusBarIcon` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarIcon {
    pub white: Option<Vec<u8>>,
    pub black: Option<Vec<u8>>,
    pub size: u32,
}

/// Quick-operation payload matching the plugin `QuickOperation` fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PureQuickOperation {
    pub ability_name: String,
    pub title: String,
    pub height: u32,
    pub module_name: Option<String>,
    pub loading_status: Option<bool>,
}

/// Menu action matching the plugin `StatusBarMenuAction` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarMenuAction {
    pub ability_name: String,
    pub module_name: Option<String>,
    pub menu_code: Option<String>,
    pub notify_only: Option<bool>,
}

/// Per-item options matching the plugin `StatusBarMenuItemOptions` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarMenuItemOptions {
    pub selected: Option<bool>,
    pub icon_rgba: Option<Vec<u8>>,
    pub icon_width: Option<u32>,
    pub icon_height: Option<u32>,
}

/// Submenu entry matching the plugin `StatusBarSubMenuItem` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarSubMenuItem {
    pub sub_title: String,
    pub menu_code: Option<String>,
    pub menu_action: PureStatusBarMenuAction,
    pub options: Option<PureStatusBarMenuItemOptions>,
}

/// Top-level status-bar menu entry matching `StatusBarMenuItem` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarMenuItem {
    pub title: String,
    pub menu_code: Option<String>,
    pub sub_menu: Option<Vec<PureStatusBarSubMenuItem>>,
    pub menu_action: Option<PureStatusBarMenuAction>,
    pub options: Option<PureStatusBarMenuItemOptions>,
}

/// Full add request payload matching `StatusBarAddRequest` fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct PureStatusBarAddRequest {
    pub white_icon: Option<Vec<u8>>,
    pub black_icon: Option<Vec<u8>>,
    pub icon_size: u32,
    pub ability_name: String,
    pub title: String,
    pub height: u32,
    pub module_name: Option<String>,
    pub loading_status: Option<bool>,
    pub menu_groups: Option<Vec<Vec<PureStatusBarMenuItem>>>,
    pub hover_tips: Option<String>,
}

/// How the platform layer should dispatch a predefined menu action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PredefinedActionKind {
    Execute,
    WarnNoOp,
    Ignore,
}

/// Maximum edge length sent to the status-bar plugin. ArkTS scales the
/// PixelMap by screen density; this caps the payload (256x256x4 = 256 KiB)
/// without imposing a fixed 24vp size.
const MAX_STATUS_BAR_ICON_EDGE: u32 = 256;
/// Template icon alpha threshold: below it transparent, at/above it opaque.
const ALPHA_THRESHOLD: u8 = 128;
/// ArkTS `hoverTips.length > 128` silently ignores tips; JS `.length`
/// counts UTF-16 code units.
const MAX_HOVER_TIPS_UTF16_UNITS: usize = 128;

fn invalid_icon(message: impl Into<String>) -> TrayOhosError {
    TrayOhosError::InvalidIcon(message.into())
}

fn invalid_argument(message: impl Into<String>) -> TrayOhosError {
    TrayOhosError::InvalidArgument(message.into())
}

pub(crate) fn status_bar_icon_from_rgba(
    rgba: &[u8],
    width: u32,
    height: u32,
    is_template: bool,
) -> Result<PureStatusBarIcon, TrayOhosError> {
    if width == 0 || height == 0 {
        return Err(invalid_icon("icon dimensions must be non-zero"));
    }
    let expected = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok());
    if expected != Some(rgba.len()) {
        return Err(invalid_icon(format!(
            "rgba length {} does not match {width}x{height}x4",
            rgba.len()
        )));
    }
    let size = width.min(height).min(MAX_STATUS_BAR_ICON_EDGE);
    let scaled = if width != size || height != size {
        scale_rgba(rgba, width, height, size, size)
    } else {
        rgba.to_vec()
    };
    let (white, black) = if is_template {
        (
            Some(to_monochrome(&scaled, 255)),
            Some(to_monochrome(&scaled, 0)),
        )
    } else {
        (Some(scaled.clone()), Some(scaled))
    };
    Ok(PureStatusBarIcon { white, black, size })
}

/// Nearest-neighbor RGBA resize; callers validate source length and cap the
/// destination at [`MAX_STATUS_BAR_ICON_EDGE`].
fn scale_rgba(rgba: &[u8], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    for dst_y in 0..dst_h {
        let src_y = (dst_y as f32 * src_h as f32 / dst_h as f32) as u32;
        for dst_x in 0..dst_w {
            let src_x = (dst_x as f32 * src_w as f32 / dst_w as f32) as u32;
            let src_idx = ((src_y as usize) * (src_w as usize) + (src_x as usize)) * 4;
            let dst_idx = ((dst_y as usize) * (dst_w as usize) + (dst_x as usize)) * 4;
            if let (Some(src), Some(dst)) = (
                rgba.get(src_idx..src_idx + 4),
                out.get_mut(dst_idx..dst_idx + 4),
            ) {
                dst.copy_from_slice(src);
            }
        }
    }
    out
}

fn to_monochrome(rgba: &[u8], color: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {
        let alpha = match pixel {
            [_, _, _, alpha] => *alpha,
            _ => continue,
        };
        if alpha < ALPHA_THRESHOLD {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            out.extend_from_slice(&[color, color, color, 255]);
        }
    }
    out
}

pub(crate) fn validate_hover_tips(tips: &str) -> Result<(), TrayOhosError> {
    if tips.encode_utf16().count() > MAX_HOVER_TIPS_UTF16_UNITS {
        return Err(invalid_argument("hover tips exceed 128 UTF-16 code units"));
    }
    Ok(())
}

/// Strips Windows-style mnemonics: single `&` is dropped, `&&` becomes `&`.
pub(crate) fn strip_mnemonics(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                chars.next();
                out.push('&');
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub(crate) fn is_separator(item: &OhosMenuItem) -> bool {
    item.item_type == "separator"
        || (item.item_type == "predefined" && item.predefined_type.as_deref() == Some("separator"))
}

pub(crate) fn split_menu_groups(items: Vec<OhosMenuItem>) -> Vec<Vec<PureStatusBarMenuItem>> {
    let mut groups: Vec<Vec<PureStatusBarMenuItem>> = Vec::new();
    let mut current: Vec<PureStatusBarMenuItem> = Vec::new();
    for item in items {
        if is_separator(&item) {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
        } else {
            current.push(menu_item_to_status_bar_item(item));
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

pub(crate) fn menu_item_to_status_bar_item(item: OhosMenuItem) -> PureStatusBarMenuItem {
    if item.item_type == "submenu" {
        let sub_items: Vec<PureStatusBarSubMenuItem> = item
            .submenu_items
            .unwrap_or_default()
            .into_iter()
            .filter(|child| !is_separator(child))
            .map(|child| {
                // `StatusBarSubMenuItem` has no nested-submenu field: a nested
                // submenu degrades to a clickable leaf (its children are
                // dropped); the platform layer warns once via
                // `menu_has_nested_submenu`.
                let options =
                    build_item_options(&child.item_type, child.checked, child.icon.as_deref());
                let menu_code = Some(child.id);
                PureStatusBarSubMenuItem {
                    sub_title: strip_mnemonics(child.text.as_deref().unwrap_or_default()),
                    menu_code: menu_code.clone(),
                    menu_action: PureStatusBarMenuAction {
                        ability_name: String::new(),
                        module_name: None,
                        menu_code,
                        notify_only: Some(true),
                    },
                    options,
                }
            })
            .collect();
        PureStatusBarMenuItem {
            title: strip_mnemonics(item.text.as_deref().unwrap_or_default()),
            menu_code: None,
            sub_menu: Some(sub_items),
            menu_action: None,
            options: None,
        }
    } else {
        let options = build_item_options(&item.item_type, item.checked, item.icon.as_deref());
        let title = strip_mnemonics(item.text.as_deref().unwrap_or_default());
        let menu_code = Some(item.id);
        PureStatusBarMenuItem {
            title,
            menu_code: menu_code.clone(),
            sub_menu: None,
            menu_action: Some(PureStatusBarMenuAction {
                ability_name: String::new(),
                module_name: None,
                menu_code,
                notify_only: Some(true),
            }),
            options,
        }
    }
}

pub(crate) fn build_item_options(
    item_type: &str,
    checked: Option<bool>,
    icon_png: Option<&[u8]>,
) -> Option<PureStatusBarMenuItemOptions> {
    let selected = if item_type == "check" { checked } else { None };
    let (icon_rgba, icon_width, icon_height) = if item_type == "icon" {
        match icon_png {
            Some(bytes) => match decode_png_to_rgba(bytes) {
                Ok((rgba, width, height)) => (Some(rgba), Some(width), Some(height)),
                Err(e) => {
                    log::warn!("[TrayIcon] menu item icon PNG decode failed: {e}");
                    (None, None, None)
                }
            },
            None => (None, None, None),
        }
    } else {
        (None, None, None)
    };
    if selected.is_some() || icon_rgba.is_some() {
        Some(PureStatusBarMenuItemOptions {
            selected,
            icon_rgba,
            icon_width,
            icon_height,
        })
    } else {
        None
    }
}

pub(crate) fn decode_png_to_rgba(png_bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), TrayOhosError> {
    let decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
    let mut reader = decoder
        .read_info()
        .map_err(|e| invalid_icon(format!("PNG read_info failed: {e}")))?;
    let buf_size = reader
        .output_buffer_size()
        .ok_or_else(|| invalid_icon("PNG output_buffer_size failed"))?;
    let mut buf = vec![0u8; buf_size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| invalid_icon(format!("PNG next_frame failed: {e}")))?;
    let width = info.width;
    let height = info.height;
    let data = buf
        .get(..info.buffer_size())
        .ok_or_else(|| invalid_icon("PNG frame buffer shorter than reported"))?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut rgba = Vec::with_capacity(data.len() / 3 * 4);
            for chunk in data.chunks_exact(3) {
                rgba.extend_from_slice(chunk);
                rgba.push(255);
            }
            rgba
        }
        other => {
            return Err(invalid_icon(format!(
                "unsupported PNG color type: {other:?}"
            )));
        }
    };
    Ok((rgba, width, height))
}

/// Replaces menu codes with sequential indices (`"0"`, `"1"`, ...) in visit
/// order (groups -> items -> sub-items) and returns the original ids in that
/// order. Duplicate original ids each get their own index.
pub(crate) fn remap_menu_codes_to_indices(
    groups: &mut [Vec<PureStatusBarMenuItem>],
) -> Vec<String> {
    let mut flat_ids = Vec::new();
    let mut next_index: usize = 0;
    for group in groups.iter_mut() {
        for item in group.iter_mut() {
            if let Some(original) = item.menu_code.take() {
                flat_ids.push(original);
                let code = next_index.to_string();
                item.menu_code = Some(code.clone());
                if let Some(action) = item.menu_action.as_mut() {
                    action.menu_code = Some(code);
                }
                next_index += 1;
            }
            if let Some(sub_items) = item.sub_menu.as_mut() {
                for sub in sub_items.iter_mut() {
                    if let Some(original) = sub.menu_code.take() {
                        flat_ids.push(original);
                        let code = next_index.to_string();
                        sub.menu_code = Some(code.clone());
                        sub.menu_action.menu_code = Some(code);
                        next_index += 1;
                    }
                }
            }
        }
    }
    flat_ids
}

pub(crate) fn collect_menu_metadata(
    items: &[OhosMenuItem],
) -> (HashMap<String, String>, HashMap<String, OhosAboutMetadata>) {
    let mut predefined_map = HashMap::new();
    let mut about_metadata = HashMap::new();
    collect_metadata_into(items, &mut predefined_map, &mut about_metadata);
    (predefined_map, about_metadata)
}

fn collect_metadata_into(
    items: &[OhosMenuItem],
    predefined_map: &mut HashMap<String, String>,
    about_metadata: &mut HashMap<String, OhosAboutMetadata>,
) {
    for item in items {
        if item.item_type == "predefined" {
            if let Some(predefined_type) = item.predefined_type.as_deref() {
                if predefined_type != "separator" {
                    predefined_map.insert(item.id.clone(), predefined_type.to_string());
                }
                if predefined_type == "about" {
                    if let Some(meta) = item.about_metadata.as_ref() {
                        about_metadata.insert(item.id.clone(), meta.clone());
                    }
                }
            }
        }
        if let Some(children) = item.submenu_items.as_deref() {
            collect_metadata_into(children, predefined_map, about_metadata);
        }
    }
}

pub(crate) fn menu_has_disabled_items(items: &[OhosMenuItem]) -> bool {
    items.iter().any(|item| {
        (item.enabled == Some(false) && !is_separator(item))
            || item
                .submenu_items
                .as_deref()
                .is_some_and(menu_has_disabled_items)
    })
}

pub(crate) fn menu_has_nested_submenu(items: &[OhosMenuItem]) -> bool {
    items.iter().any(|item| {
        let Some(children) = item.submenu_items.as_deref() else {
            return false;
        };
        let nested_here = item.item_type == "submenu"
            && children.iter().any(|child| child.item_type == "submenu");
        nested_here || menu_has_nested_submenu(children)
    })
}

pub(crate) fn translate_menu_code(raw_code: &str, flat_ids: &[String]) -> String {
    if flat_ids.is_empty() {
        return raw_code.to_string();
    }
    raw_code
        .parse::<usize>()
        .ok()
        .and_then(|index| flat_ids.get(index))
        .cloned()
        .unwrap_or_else(|| raw_code.to_string())
}

pub(crate) fn predefined_action_kind(predefined_type: &str) -> PredefinedActionKind {
    match predefined_type {
        "minimize" | "hide" | "maximize" | "close" | "fullscreen" | "about" | "quit" | "copy"
        | "cut" | "paste" | "selectAll" | "undo" | "redo" | "showAll" | "bringAllToFront" => {
            PredefinedActionKind::Execute
        }
        // macOS-only semantics with no OHOS counterpart; warn so dead clicks
        // leave a trace.
        "hideOthers" | "services" => PredefinedActionKind::WarnNoOp,
        _ => PredefinedActionKind::Ignore,
    }
}

pub(crate) fn quick_operation_from_attrs(
    config: Option<&QuickOperationConfig>,
    title: Option<&str>,
) -> PureQuickOperation {
    match config {
        Some(cfg) => PureQuickOperation {
            ability_name: cfg.ability_name.clone(),
            // Empty title -> the ArkTS side falls back to the app name.
            title: if cfg.title.is_empty() {
                title.unwrap_or_default().to_string()
            } else {
                cfg.title.clone()
            },
            height: cfg.height,
            module_name: cfg.module_name.clone(),
            loading_status: cfg.loading_status,
        },
        None => PureQuickOperation {
            ability_name: String::new(),
            title: title.unwrap_or_default().to_string(),
            height: 200,
            module_name: None,
            loading_status: None,
        },
    }
}

fn validate_icon_for_request(
    icon: &PureStatusBarIcon,
    operation: &str,
) -> Result<(), TrayOhosError> {
    if icon.size == 0 {
        return Err(invalid_icon("icon size must be non-zero"));
    }
    if icon.white.as_ref().is_some_and(Vec::is_empty)
        || icon.black.as_ref().is_some_and(Vec::is_empty)
    {
        return Err(invalid_icon("icon data must not be empty"));
    }
    if icon.white.is_none() && icon.black.is_none() {
        return Err(invalid_icon(format!(
            "{operation}: no valid icon data provided"
        )));
    }
    Ok(())
}

pub(crate) fn build_add_request(
    icon: &PureStatusBarIcon,
    quick_operation: PureQuickOperation,
    menu_groups: Option<Vec<Vec<PureStatusBarMenuItem>>>,
    hover_tips: Option<String>,
) -> Result<PureStatusBarAddRequest, TrayOhosError> {
    validate_icon_for_request(icon, "add")?;
    let hover_tips = match hover_tips {
        Some(tips) if tips.is_empty() => None,
        Some(tips) => {
            validate_hover_tips(&tips)?;
            Some(tips)
        }
        None => None,
    };
    Ok(PureStatusBarAddRequest {
        white_icon: icon.white.clone(),
        black_icon: icon.black.clone(),
        icon_size: icon.size,
        ability_name: quick_operation.ability_name,
        title: quick_operation.title,
        height: quick_operation.height,
        module_name: quick_operation.module_name,
        loading_status: quick_operation.loading_status,
        menu_groups,
        hover_tips,
    })
}

pub(crate) fn build_icon_update(
    icon: &PureStatusBarIcon,
) -> Result<PureStatusBarIcon, TrayOhosError> {
    validate_icon_for_request(icon, "update-icon")?;
    Ok(icon.clone())
}

pub(crate) fn icon_click_button(click_type: &str) -> MouseButton {
    match click_type {
        "rightClick" => MouseButton::Right,
        "leftClick" => MouseButton::Left,
        unknown => {
            log::debug!("[TrayIcon] unknown click_type '{unknown}', defaulting to Left");
            MouseButton::Left
        }
    }
}

pub(crate) fn tray_click_event(tray_id: TrayIconId, button: MouseButton) -> TrayIconEvent {
    // Status-bar callbacks provide no coordinates or press state.
    TrayIconEvent::Click {
        id: tray_id,
        position: PhysicalPosition::new(0.0, 0.0),
        rect: Rect::default(),
        button,
        button_state: MouseButtonState::Up,
    }
}

pub(crate) fn set_checked_in_groups(
    groups: &mut [Vec<PureStatusBarMenuItem>],
    id: &str,
    checked: bool,
) -> bool {
    for group in groups.iter_mut() {
        for item in group.iter_mut() {
            if item.menu_code.as_deref() == Some(id) {
                item.options
                    .get_or_insert_with(PureStatusBarMenuItemOptions::default)
                    .selected = Some(checked);
                return true;
            }
            if let Some(sub_items) = item.sub_menu.as_mut() {
                for sub in sub_items.iter_mut() {
                    if sub.menu_code.as_deref() == Some(id) {
                        sub.options
                            .get_or_insert_with(PureStatusBarMenuItemOptions::default)
                            .selected = Some(checked);
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(test)]
#[path = "ohos_pure_tests.rs"]
mod tests;

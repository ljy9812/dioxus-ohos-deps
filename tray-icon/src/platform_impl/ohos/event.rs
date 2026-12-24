// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! OHOS status-bar event forwarding (single channel, structured rebuilds).
//!
//! OHOS StatusBar API limitations (cannot be fixed at application level):
//! - No double-click detection (StatusBar callback has no "doubleClick" type)
//! - No hover/enter/leave tracking (only "leftClick"/"rightClick" click_type)
//! - No click position coordinates (callback provides only click_type + menuCode)
//! - No middle button support (StatusBar has no "middleClick" type)
//! - No button press state (callback fires on completed click only)
//!
//! tray-icon owns one unbounded [`EVENT_CHANNEL`]; `set_ohos_app` injects its
//! sender into plugin-statusbar via `StatusBarClient::set_event_sender`, and
//! the `tray-ohos-events` thread consumes it. Icon clicks are emitted as
//! [`crate::TrayIconEvent`]; menu clicks are translated from remapped indices
//! back to original ids, then dispatched as predefined actions, check-item
//! flips (rebuilding the structured menu groups), or muda menu events.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

use crossbeam_channel::{Receiver, Sender};
use muda::OhosAboutMetadata;
use once_cell::sync::Lazy;
use openharmony_ability_plugin_statusbar::{
    StatusBarClickEvent, StatusBarPredefinedRequest, StatusBarUpdateMenuRequest,
};

use crate::ohos_pure::{
    icon_click_button, predefined_action_kind, remap_menu_codes_to_indices, set_checked_in_groups,
    translate_menu_code, tray_click_event, PredefinedActionKind,
};
use crate::{TrayIconEvent, TrayIconId};

use super::MENU_METADATA;

static EVENT_THREAD_STARTED: AtomicBool = AtomicBool::new(false);
// RwLock instead of OnceCell: OHOS allows only one tray at a time (singleton),
// but multiple trays may be created/destroyed over the app lifetime.
static TRAY_ID: RwLock<Option<TrayIconId>> = RwLock::new(None);

/// Single click-event channel owned by tray-icon.
pub(crate) static EVENT_CHANNEL: Lazy<(
    Sender<StatusBarClickEvent>,
    Receiver<StatusBarClickEvent>,
)> = Lazy::new(crossbeam_channel::unbounded);

/// Sends an icon click event into tray-icon's internal channel (used by test
/// simulation commands to inject tray click events).
pub fn send_icon_click(click_type: String) {
    let _ = EVENT_CHANNEL
        .0
        .send(StatusBarClickEvent::IconClick { click_type });
}

pub fn register_tray_id(id: TrayIconId) {
    *TRAY_ID.write().unwrap_or_else(|p| p.into_inner()) = Some(id);
}

pub fn get_current_tray_id() -> TrayIconId {
    TRAY_ID
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .unwrap_or_else(|| TrayIconId::new("main"))
}

/// Starts the single `tray-ohos-events` thread consuming [`EVENT_CHANNEL`].
///
/// Called by `set_ohos_app` (not by `TrayIcon::new`); idempotent once started.
/// A spawn failure rolls back the started flag and returns `ChannelClosed`.
pub fn start_event_forward_thread() -> crate::Result<()> {
    if EVENT_THREAD_STARTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    let spawn = std::thread::Builder::new()
        .name("tray-ohos-events".to_string())
        .spawn(|| {
            for event in &EVENT_CHANNEL.1 {
                handle_event(event);
            }
        });
    if let Err(e) = spawn {
        EVENT_THREAD_STARTED.store(false, Ordering::Release);
        return Err(crate::Error::Ohos(
            crate::ohos_pure::TrayOhosError::ChannelClosed(format!(
                "failed to spawn tray-ohos-events thread: {e}"
            )),
        ));
    }
    Ok(())
}

fn handle_event(event: StatusBarClickEvent) {
    match event {
        StatusBarClickEvent::IconClick { click_type } => {
            let tray_event =
                tray_click_event(get_current_tray_id(), icon_click_button(&click_type));
            TrayIconEvent::send(tray_event);
        }
        StatusBarClickEvent::MenuClick { menu_code } => {
            // Snapshot under the lock, then release before any call that may
            // re-lock MENU_METADATA (e.g. rebuild_menu_with_checked).
            let (code, predefined_type, about_metadata) = {
                let metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
                let code = translate_menu_code(&menu_code, &metadata.flat_ids);
                let predefined_type = metadata.predefined_map.get(&code).cloned();
                let about_metadata = metadata.about_metadata.get(&code).cloned();
                (code, predefined_type, about_metadata)
            };
            if let Some(predefined_type) = predefined_type {
                execute_predefined_action(&predefined_type, about_metadata);
            } else if let Some(checked) = muda::toggle_check_item(&code) {
                rebuild_menu_with_checked(&code, checked);
            } else {
                muda::send_menu_event(code);
            }
        }
    }
}

fn execute_predefined_action(predefined_type: &str, about_metadata: Option<OhosAboutMetadata>) {
    match predefined_action_kind(predefined_type) {
        PredefinedActionKind::Execute => {
            // Serialized through the bridge worker like every other status-bar
            // call, keeping one FIFO order. `quit` resolves on the ArkTS side
            // (PredefinedActionExecutor case 'quit' → context.terminateSelf()).
            let request = StatusBarPredefinedRequest {
                action: predefined_type.to_string(),
                about_metadata: about_metadata.map(Into::into),
            };
            let client = match super::require_client("execute_predefined") {
                Ok(client) => client,
                Err(_) => return,
            };
            if let Err(e) = super::dispatch_bridge_call(move || {
                if let Err(e) = futures_executor::block_on(client.execute_predefined(request)) {
                    super::record_bridge_error("execute_predefined", &e);
                }
            }) {
                super::record_bridge_error("execute_predefined", &e);
            }
        }
        PredefinedActionKind::WarnNoOp => {
            // macOS-only semantics with no OHOS counterpart; warn so the dead
            // click leaves a trace.
            log::warn!(
                "[TrayIcon] predefined action '{}' is macOS-only with no OHOS counterpart; click ignored",
                predefined_type
            );
        }
        PredefinedActionKind::Ignore => {
            log::debug!(
                "[TrayIcon] unsupported predefined action: {}",
                predefined_type
            );
        }
    }
}

/// Re-pushes the structured tray menu with `id`'s checked state patched to
/// `checked`, so the status bar reflects the flip muda's single check-state
/// source just performed. `MENU_METADATA.menu_groups` always keeps the raw
/// (un-remapped) id version; a clone is patched, remapped and sent.
fn rebuild_menu_with_checked(id: &str, checked: bool) {
    let raw_groups = {
        let metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
        metadata.menu_groups.clone()
    };
    let Some(mut groups) = raw_groups else {
        return;
    };
    if !set_checked_in_groups(&mut groups, id, checked) {
        log::debug!(
            "[TrayIcon] rebuild_menu_with_checked: item '{}' not found in menu groups",
            id
        );
        return;
    }
    let mut send_groups = groups.clone();
    let flat_ids = remap_menu_codes_to_indices(&mut send_groups);
    {
        let mut metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
        metadata.flat_ids = flat_ids;
    }
    let request = StatusBarUpdateMenuRequest {
        menu_groups: send_groups
            .into_iter()
            .map(|group| group.into_iter().map(Into::into).collect())
            .collect(),
    };
    let client = match super::require_client("update_menu") {
        Ok(client) => client,
        Err(_) => return,
    };
    if let Err(e) = super::dispatch_bridge_call(move || {
        if let Err(e) = futures_executor::block_on(client.update_menu(request)) {
            super::record_bridge_error("update_menu", &e);
        }
    }) {
        super::record_bridge_error("update_menu", &e);
    }
}

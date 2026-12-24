// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! OpenHarmony status-bar tray backend.
//!
//! This layer owns the single [`StatusBarClient`] (`set_ohos_app` creates it),
//! the `tray-bridge` worker thread and the `TrayIcon` state. It never
//! registers bridge plugins and never creates a `MenuClient` or calls
//! `muda::set_ohos_app`: embedders register `MenuBridgePlugin` /
//! `StatusBarBridgePlugin` (e.g. `launch_ohos.rs`'s `ensure_bridge_plugin!`)
//! and call `muda::set_ohos_app` / `tray_icon::set_ohos_app` independently
//! after registration and before creating trays.
//!
//! All bridge calls run on the worker thread through
//! `futures_executor::block_on`; blocking the ArkTS/NAPI main thread would
//! prevent the TSFN callbacks that deliver bridge responses from running
//! (THREAD_BLOCK_6S watchdog). There is no tokio runtime on OpenHarmony.
//!
//! `set_ohos_app` is idempotent while the bound client is active (warn +
//! `Ok(())`); after the session closed (`is_active() == false`) it rebuilds
//! the client and re-injects the event sender. When the plugin is not
//! registered or no session is active it returns
//! `Error::Ohos(TrayOhosError::BridgeUnavailable(_))` without storing state,
//! so the call can be retried.
//!
//! Menu snapshots: `TrayIcon::new` and `set_menu` convert the muda menu tree
//! once into structured status-bar groups. `MENU_METADATA.menu_groups` keeps
//! the raw (un-remapped) ids so check-item clicks can patch `selected` and
//! re-remap before `update_menu`. Pure conversions and validation live in the
//! host-testable [`crate::ohos_pure`] layer.

mod event;
mod icon;

pub use event::send_icon_click;
pub(crate) use icon::PlatformIcon;

use crate::ohos_pure::{
    build_add_request, collect_menu_metadata, menu_has_disabled_items, menu_has_nested_submenu,
    quick_operation_from_attrs, remap_menu_codes_to_indices, split_menu_groups,
    status_bar_icon_from_rgba, validate_hover_tips, PureStatusBarAddRequest,
    PureStatusBarMenuAction, PureStatusBarMenuItem, PureStatusBarMenuItemOptions,
    PureStatusBarSubMenuItem, TrayOhosError,
};
use crate::{TrayIconAttributes, TrayIconId};
use muda::OhosAboutMetadata;
use once_cell::sync::Lazy;
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use openharmony_ability_plugin_statusbar::{
    StatusBarAddRequest, StatusBarClient, StatusBarMenuAction, StatusBarMenuItem,
    StatusBarMenuItemOptions, StatusBarRemoveRequest, StatusBarSubMenuItem,
    StatusBarUpdateIconRequest, StatusBarUpdateMenuRequest, StatusBarUpdateTipsRequest,
};

static STATUSBAR_CLIENT: Mutex<Option<StatusBarClient>> = Mutex::new(None);

/// Process-level "a tray is currently registered with the status bar" mirror.
/// OHOS allows only one status-bar tray per ability (a second addToStatusBar
/// is rejected with 16000078 "Multi-instance is not supported"), and this
/// backend keeps process-global state (MENU_METADATA, event::TRAY_ID) — a
/// second visible tray would silently shadow the first. `TrayIcon::new`
/// therefore refuses to create one instead.
static TRAY_VISIBLE: AtomicBool = AtomicBool::new(false);

pub(crate) static MENU_METADATA: Lazy<Mutex<MenuMetadata>> =
    Lazy::new(|| Mutex::new(MenuMetadata::default()));

#[derive(Default)]
pub(crate) struct MenuMetadata {
    pub predefined_map: HashMap<String, String>,
    /// About metadata by original item id — carried on the execute-predefined
    /// request so the ArkTS About panel shows the muda `AboutMetadata`. No
    /// check-state mirror is kept: muda's CHECK_ITEMS is the single source.
    pub about_metadata: HashMap<String, OhosAboutMetadata>,
    /// Original item ids in remapped visit order (indices → original ids).
    pub flat_ids: Vec<String>,
    /// Structured menu groups with original (un-remapped) ids. Cloned,
    /// patched and remapped before every send.
    pub menu_groups: Option<Vec<Vec<PureStatusBarMenuItem>>>,
}

fn lock_statusbar_client() -> std::sync::MutexGuard<'static, Option<StatusBarClient>> {
    STATUSBAR_CLIENT.lock().unwrap_or_else(|p| p.into_inner())
}

/// Binds tray-icon to the active OpenHarmony bridge session.
///
/// Call after the embedder registered `StatusBarBridgePlugin` and before
/// creating any tray. Never registers plugins, never creates a `MenuClient`
/// and never calls `muda::set_ohos_app`. An active bound client logs a
/// warning and returns `Ok(())`; a closed client (`is_active() == false`) is
/// replaced, the event sender re-injected and the existing event thread
/// reused; a missing plugin/session returns `BridgeUnavailable` without
/// storing state.
pub fn set_ohos_app(app: openharmony_ability::OpenHarmonyApp) -> crate::Result<()> {
    let mut guard = lock_statusbar_client();
    if let Some(existing) = guard.as_ref() {
        if existing.is_active() {
            log::warn!(
                "[TrayIcon] set_ohos_app called while an active status bar client is bound; keeping the existing client"
            );
            return Ok(());
        }
    }
    let client = StatusBarClient::new(&app)
        .map_err(|e| crate::Error::Ohos(TrayOhosError::BridgeUnavailable(e.to_string())))?;
    event::start_event_forward_thread()?;
    client
        .set_event_sender(event::EVENT_CHANNEL.0.clone())
        .map_err(|e| crate::Error::Ohos(TrayOhosError::BridgeCallFailed(e.to_string())))?;
    *guard = Some(client);
    Ok(())
}

/// Returns a clone of the active status-bar client for embedders sharing it.
/// Fails with `BridgeUnavailable` when uninitialized or the session closed.
pub fn statusbar_client() -> crate::Result<StatusBarClient> {
    let guard = lock_statusbar_client();
    match guard.as_ref() {
        Some(client) if client.is_active() => Ok(client.clone()),
        _ => Err(crate::Error::Ohos(TrayOhosError::BridgeUnavailable(
            "tray-icon OHOS status bar client is not initialized".to_string(),
        ))),
    }
}

/// Requires an active client, recording failure into `LAST_BRIDGE_ERROR`.
fn require_client(op: &str) -> crate::Result<StatusBarClient> {
    match statusbar_client() {
        Ok(client) => Ok(client),
        Err(e) => {
            record_bridge_error(op, &e);
            Err(e)
        }
    }
}

/// Runs `f` with the active client on the calling (worker) thread. A missing
/// client is recorded, not panicked: a panicking worker dies permanently.
fn with_statusbar_client(op: &str, f: impl FnOnce(&StatusBarClient)) {
    match statusbar_client() {
        Ok(client) => f(&client),
        Err(e) => {
            log::error!("[TrayIcon] {} skipped: {}", op, e);
            record_bridge_error(op, &e);
        }
    }
}

// Last bridge error for fire-and-forget worker calls (diagnostics-only,
// last-wins, never cleared by reads): exposed via `tray_icon::last_bridge_error()`.
static LAST_BRIDGE_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Returns the last status-bar bridge error (if any), without clearing it.
pub fn last_bridge_error() -> Option<String> {
    LAST_BRIDGE_ERROR
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Records a bridge failure from the worker thread.
fn record_bridge_error(op: &str, err: &impl std::fmt::Display) {
    log::warn!("[TrayIcon] {} error: {}", op, err);
    *LAST_BRIDGE_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!("{}: {}", op, err));
}

// Bridge worker: all StatusBarClient calls run here, never on the ArkTS/N-API
// main thread (block_on there stalls the TSFN callbacks that deliver
// responses → deadlock). One FIFO queue serialises tray operations.
type BridgeCommand = Box<dyn FnOnce() + Send + 'static>;

fn bridge_worker_tx() -> Result<&'static std::sync::mpsc::Sender<BridgeCommand>, TrayOhosError> {
    static WORKER: once_cell::sync::OnceCell<std::sync::mpsc::Sender<BridgeCommand>> =
        once_cell::sync::OnceCell::new();
    WORKER.get_or_try_init(|| -> Result<_, TrayOhosError> {
        let (tx, rx) = std::sync::mpsc::channel::<BridgeCommand>();
        std::thread::Builder::new()
            .name("tray-bridge".to_string())
            .spawn(move || {
                log::debug!("[TrayIcon] bridge worker started");
                while let Ok(cmd) = rx.recv() {
                    cmd();
                }
                log::debug!("[TrayIcon] bridge worker exiting");
            })
            .map_err(|e| {
                TrayOhosError::ChannelClosed(format!(
                    "failed to spawn tray-bridge worker thread: {e}"
                ))
            })?;
        Ok(tx)
    })
}

/// Dispatches a bridge call to the worker thread (fire-and-forget).
/// Returns `Err(ChannelClosed)` if the worker cannot spawn or is closed.
fn dispatch_bridge_call(f: impl FnOnce() + Send + 'static) -> crate::Result<()> {
    let tx = bridge_worker_tx()?;
    tx.send(Box::new(f)).map_err(|_| {
        crate::Error::Ohos(TrayOhosError::ChannelClosed(
            "tray bridge worker channel closed".to_string(),
        ))
    })
}

fn dispatch_update_menu(request: StatusBarUpdateMenuRequest) -> crate::Result<()> {
    require_client("update_menu")?;
    if let Err(e) = dispatch_bridge_call(move || {
        with_statusbar_client("update_menu", |client| {
            if let Err(e) = futures_executor::block_on(client.update_menu(request)) {
                record_bridge_error("update_menu", &e);
            }
        });
    }) {
        record_bridge_error("update_menu", &e);
        return Err(e);
    }
    Ok(())
}

impl From<PureStatusBarMenuAction> for StatusBarMenuAction {
    fn from(action: PureStatusBarMenuAction) -> Self {
        Self {
            ability_name: action.ability_name,
            module_name: action.module_name,
            menu_code: action.menu_code,
            notify_only: action.notify_only,
        }
    }
}

impl From<PureStatusBarMenuItemOptions> for StatusBarMenuItemOptions {
    fn from(options: PureStatusBarMenuItemOptions) -> Self {
        Self {
            selected: options.selected,
            icon_rgba: options.icon_rgba,
            icon_width: options.icon_width,
            icon_height: options.icon_height,
        }
    }
}

impl From<PureStatusBarSubMenuItem> for StatusBarSubMenuItem {
    fn from(item: PureStatusBarSubMenuItem) -> Self {
        Self {
            sub_title: item.sub_title,
            menu_code: item.menu_code,
            menu_action: item.menu_action.into(),
            options: item.options.map(Into::into),
        }
    }
}

impl From<PureStatusBarMenuItem> for StatusBarMenuItem {
    fn from(item: PureStatusBarMenuItem) -> Self {
        Self {
            title: item.title,
            menu_code: item.menu_code,
            sub_menu: item
                .sub_menu
                .map(|sub| sub.into_iter().map(Into::into).collect()),
            menu_action: item.menu_action.map(Into::into),
            options: item.options.map(Into::into),
        }
    }
}

impl From<PureStatusBarAddRequest> for StatusBarAddRequest {
    fn from(request: PureStatusBarAddRequest) -> Self {
        Self {
            white_icon: request.white_icon,
            black_icon: request.black_icon,
            icon_size: request.icon_size,
            ability_name: request.ability_name,
            title: request.title,
            height: request.height,
            module_name: request.module_name,
            loading_status: request.loading_status,
            menu_groups: request.menu_groups.map(|groups| {
                groups
                    .into_iter()
                    .map(|group| group.into_iter().map(Into::into).collect())
                    .collect()
            }),
            hover_tips: request.hover_tips,
        }
    }
}

fn convert_menu_groups(groups: Vec<Vec<PureStatusBarMenuItem>>) -> Vec<Vec<StatusBarMenuItem>> {
    groups
        .into_iter()
        .map(|group| group.into_iter().map(Into::into).collect())
        .collect()
}

// OHOS status-bar menu items cannot be disabled (StatusBarMenuItem has no
// enabled flag), so muda's disabled items stay clickable. Warn once per
// process so developers know that state is not honored.
static WARNED_DISABLED_ITEMS: AtomicBool = AtomicBool::new(false);

fn warn_disabled_item_once() {
    if !WARNED_DISABLED_ITEMS.swap(true, Ordering::Relaxed) {
        log::warn!(
            "[TrayIcon] menu contains disabled items, but OHOS status-bar items cannot be disabled — they will remain clickable"
        );
    }
}

// OHOS status-bar submenus are limited to one level: the SDK's
// `StatusBarSubMenuItem` has no nested-submenu field
// (@hms.pcService.statusBarManager.d.ts), so a submenu nested inside another
// submenu degrades to a clickable leaf and its children are dropped. Warn
// once per process so developers know the depth is not honored; the muda
// menubar path (MenuBarComponent renders any depth) is unaffected.
static WARNED_NESTED_SUBMENU: AtomicBool = AtomicBool::new(false);

fn warn_nested_submenu_once() {
    if !WARNED_NESTED_SUBMENU.swap(true, Ordering::Relaxed) {
        log::warn!(
            "[TrayIcon] menu contains nested submenus, but the OHOS status-bar API supports only one submenu level — deeper items are dropped and nested titles become clickable leaves (the menubar path is not affected)"
        );
    }
}

fn build_item_from_attrs(attrs: &TrayIconAttributes) -> crate::Result<PureStatusBarAddRequest> {
    let icon = attrs.icon.as_ref().ok_or_else(|| {
        crate::Error::OsError(io::Error::new(
            io::ErrorKind::InvalidData,
            "No icon provided",
        ))
    })?;
    let status_bar_icon = status_bar_icon_from_rgba(
        &icon.inner.rgba,
        icon.inner.width,
        icon.inner.height,
        attrs.icon_is_template,
    )?;
    let quick_operation =
        quick_operation_from_attrs(attrs.quick_operation.as_ref(), attrs.title.as_deref());
    let menu_groups = {
        let metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
        metadata.menu_groups.clone()
    };
    let menu_groups = menu_groups.and_then(|mut groups| {
        remap_menu_codes_to_indices(&mut groups);
        if groups.is_empty() {
            None
        } else {
            Some(groups)
        }
    });
    let hover_tips = attrs.tooltip.clone().filter(|s| !s.is_empty());
    Ok(build_add_request(
        &status_bar_icon,
        quick_operation,
        menu_groups,
        hover_tips,
    )?)
}

pub struct TrayIcon {
    attrs: RefCell<TrayIconAttributes>,
    /// Best-effort mirror of the tray icon's visibility state. Updated locally
    /// on `set_visible`/`new`/`drop`, but may go stale after external state
    /// changes (e.g. system-driven removals) until the next status callback
    /// refreshes it.
    is_visible: RefCell<bool>,
}

impl TrayIcon {
    pub fn new(id: TrayIconId, attrs: TrayIconAttributes) -> crate::Result<Self> {
        // OHOS allows a single status-bar tray per ability; this backend also
        // keeps process-global state (MENU_METADATA, event::TRAY_ID). Fail
        // loudly instead of silently shadowing the first tray.
        if TRAY_VISIBLE.load(Ordering::Acquire) {
            return Err(crate::Error::Ohos(TrayOhosError::NotSupported(
                "only one statusbar tray per ability".to_string(),
            )));
        }
        if attrs.temp_dir_path.is_some() {
            log::warn!(
                "[TrayIcon] with_temp_dir_path has no effect on OpenHarmony (icons are not written to disk)"
            );
        }
        if attrs.menu_on_left_click.is_some() {
            log::warn!(
                "[TrayIcon] with_menu_on_left_click has no effect on OpenHarmony; use set_quick_operation to configure the left-click popup"
            );
        }
        if attrs.menu_on_right_click.is_some() {
            log::warn!(
                "[TrayIcon] with_menu_on_right_click has no effect on OpenHarmony (menu presentation for status bar icons is system-controlled)"
            );
        }

        // Make muda's CHECK_ITEMS the single check-state source for this menu:
        // status-bar check clicks flip the user's CheckMenuItem flags through
        // it (muda::toggle_check_item); no local mirror is kept.
        if let Some(menu) = attrs.menu.as_ref().and_then(|m| m.as_menu()) {
            muda::register_check_items(menu);
        }
        let items = match attrs.menu.as_ref() {
            Some(menu) => menu
                .ohos_menu_items()
                .map_err(|e| crate::Error::Ohos(TrayOhosError::InvalidIcon(e.to_string())))?,
            None => Vec::new(),
        };
        if menu_has_disabled_items(&items) {
            warn_disabled_item_once();
        }
        if menu_has_nested_submenu(&items) {
            warn_nested_submenu_once();
        }
        let (predefined_map, about_metadata) = collect_menu_metadata(&items);
        let raw_groups = split_menu_groups(items);
        let mut send_groups = raw_groups.clone();
        let flat_ids = remap_menu_codes_to_indices(&mut send_groups);
        {
            let mut metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
            metadata.predefined_map = predefined_map;
            metadata.about_metadata = about_metadata;
            metadata.flat_ids = flat_ids;
            metadata.menu_groups = Some(raw_groups);
        }

        let item = build_item_from_attrs(&attrs)?;
        let request = StatusBarAddRequest::from(item);
        require_client("add")?;
        dispatch_bridge_call(move || {
            with_statusbar_client("add", |client| {
                // Best-effort removal of any stale status-bar registration left
                // by a prior/killed instance (statusBarManager rejects a second
                // addToStatusBar with 16000078); removeFromStatusBar is a no-op
                // when nothing is registered.
                if let Err(e) = futures_executor::block_on(client.remove(StatusBarRemoveRequest {}))
                {
                    log::warn!("[TrayIcon] pre-add remove (best-effort) error: {}", e);
                }
                if let Err(e) = futures_executor::block_on(client.add(request)) {
                    record_bridge_error("add", &e);
                }
            });
        })?;

        event::register_tray_id(id);
        TRAY_VISIBLE.store(true, Ordering::Release);
        Ok(Self {
            attrs: RefCell::new(attrs),
            is_visible: RefCell::new(true),
        })
    }

    /// Sets the tray icon pixels.
    ///
    /// OHOS: `None` returns `Error::Ohos(TrayOhosError::NotSupported(_))`
    /// without dispatching or changing `attrs.icon` / `attrs.icon_is_template`
    /// (ArkTS `update-icon` rejects requests without valid icon data). Use
    /// `set_visible(false)` to hide the tray instead.
    pub fn set_icon(&mut self, icon: Option<crate::Icon>) -> crate::Result<()> {
        let Some(i) = icon else {
            return Err(crate::Error::Ohos(TrayOhosError::NotSupported(
                "set_icon(None) cannot clear statusbar icon pixels; use set_visible(false) to hide the tray"
                    .to_string(),
            )));
        };
        let is_template = self.attrs.borrow().icon_is_template;
        let status_bar_icon = icon::icon_to_status_bar_icon(&i.inner, is_template)?;
        let request = StatusBarUpdateIconRequest::from(status_bar_icon);
        require_client("update_icon")?;
        dispatch_bridge_call(move || {
            with_statusbar_client("update_icon", |client| {
                if let Err(e) = futures_executor::block_on(client.update_icon(request)) {
                    record_bridge_error("update_icon", &e);
                }
            });
        })?;
        self.attrs.borrow_mut().icon = Some(i);
        Ok(())
    }

    pub fn set_menu(&mut self, menu: Option<Box<dyn crate::menu::ContextMenu>>) {
        let Some(m) = menu else {
            {
                let mut metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
                metadata.predefined_map.clear();
                metadata.about_metadata.clear();
                metadata.flat_ids.clear();
                metadata.menu_groups = None;
            }
            let request = StatusBarUpdateMenuRequest {
                menu_groups: Vec::new(),
            };
            if let Err(e) = dispatch_update_menu(request) {
                log::warn!("[TrayIcon] set_menu clear update_menu failed: {}", e);
            }
            self.attrs.borrow_mut().menu = None;
            return;
        };
        // See TrayIcon::new: muda owns the single check-state source.
        if let Some(menu_ref) = m.as_menu() {
            muda::register_check_items(menu_ref);
        }
        let items = match m.ohos_menu_items() {
            Ok(items) => items,
            Err(e) => {
                log::warn!("set_menu: failed to convert OHOS menu: {e}");
                return;
            }
        };
        if menu_has_disabled_items(&items) {
            warn_disabled_item_once();
        }
        if menu_has_nested_submenu(&items) {
            warn_nested_submenu_once();
        }
        let (predefined_map, about_metadata) = collect_menu_metadata(&items);
        let raw_groups = split_menu_groups(items);
        let mut send_groups = raw_groups.clone();
        let flat_ids = remap_menu_codes_to_indices(&mut send_groups);
        {
            let mut metadata = MENU_METADATA.lock().unwrap_or_else(|p| p.into_inner());
            metadata.predefined_map = predefined_map;
            metadata.about_metadata = about_metadata;
            metadata.flat_ids = flat_ids;
            metadata.menu_groups = Some(raw_groups);
        }
        let request = StatusBarUpdateMenuRequest {
            menu_groups: convert_menu_groups(send_groups),
        };
        if let Err(e) = dispatch_update_menu(request) {
            log::warn!("[TrayIcon] set_menu update_menu failed: {}", e);
        } else {
            self.attrs.borrow_mut().menu = Some(m);
        }
    }

    pub fn set_tooltip<S: AsRef<str>>(&mut self, tooltip: Option<S>) -> crate::Result<()> {
        let tips = tooltip
            .map(|s| s.as_ref().to_string())
            .filter(|s| !s.is_empty());
        if let Some(t) = tips.clone() {
            validate_hover_tips(&t)?;
            require_client("update_tips")?;
            let request = StatusBarUpdateTipsRequest { tips: t };
            dispatch_bridge_call(move || {
                with_statusbar_client("update_tips", |client| {
                    if let Err(e) = futures_executor::block_on(client.update_tips(request)) {
                        record_bridge_error("update_tips", &e);
                    }
                });
            })?;
        }
        self.attrs.borrow_mut().tooltip = tips;
        Ok(())
    }

    pub fn set_title<S: AsRef<str>>(&mut self, title: Option<S>) {
        self.attrs.borrow_mut().title = title.map(|t| t.as_ref().to_string());
        if *self.is_visible.borrow() {
            self.rebuild_visible_item("set_title");
        }
    }

    pub fn set_visible(&mut self, visible: bool) -> crate::Result<()> {
        let currently_visible = *self.is_visible.borrow();
        if visible && !currently_visible {
            require_client("set_visible add")?;
            let item = build_item_from_attrs(&self.attrs.borrow())?;
            let request = StatusBarAddRequest::from(item);
            dispatch_bridge_call(move || {
                with_statusbar_client("set_visible add", |client| {
                    if let Err(e) = futures_executor::block_on(client.add(request)) {
                        record_bridge_error("set_visible add", &e);
                    }
                });
            })?;
            *self.is_visible.borrow_mut() = true;
            TRAY_VISIBLE.store(true, Ordering::Release);
        } else if !visible && currently_visible {
            require_client("set_visible remove")?;
            dispatch_bridge_call(|| {
                with_statusbar_client("set_visible remove", |client| {
                    if let Err(e) =
                        futures_executor::block_on(client.remove(StatusBarRemoveRequest {}))
                    {
                        record_bridge_error("set_visible remove", &e);
                    }
                });
            })?;
            *self.is_visible.borrow_mut() = false;
            TRAY_VISIBLE.store(false, Ordering::Release);
        }
        Ok(())
    }

    pub fn set_quick_operation(&mut self, config: Option<crate::QuickOperationConfig>) {
        self.attrs.borrow_mut().quick_operation = config;
        if *self.is_visible.borrow() {
            self.rebuild_visible_item("set_quick_operation");
        }
    }

    pub fn set_temp_dir_path<P: AsRef<std::path::Path>>(&mut self, _path: Option<P>) {
        log::warn!(
            "[TrayIcon] set_temp_dir_path has no effect on OpenHarmony (icons are transferred through the bridge, not written to disk)"
        );
    }

    pub fn set_icon_as_template(&mut self, is_template: bool) -> crate::Result<()> {
        // No-op if value unchanged — avoids unnecessary remove+re-add.
        if self.attrs.borrow().icon_is_template == is_template {
            return Ok(());
        }
        self.attrs.borrow_mut().icon_is_template = is_template;
        if *self.is_visible.borrow() {
            // A rebuild failure (no icon) warns and keeps the existing entry;
            // the attrs update above survives for the next successful rebuild.
            self.rebuild_visible_item("set_icon_as_template");
        }
        Ok(())
    }

    pub fn set_icon_with_as_template(
        &mut self,
        icon: Option<crate::Icon>,
        is_template: bool,
    ) -> crate::Result<()> {
        if icon.is_none() {
            return Err(crate::Error::Ohos(TrayOhosError::NotSupported(
                "set_icon(None) cannot clear statusbar icon pixels; use set_visible(false) to hide the tray"
                    .to_string(),
            )));
        }
        self.attrs.borrow_mut().icon_is_template = is_template;
        self.set_icon(icon)
    }

    /// Rebuilds the visible tray item via remove+add using current attrs.
    /// A build failure (typically: no icon) warns and keeps the existing entry
    /// instead of removing without a re-add.
    fn rebuild_visible_item(&self, op: &'static str) {
        let request = match build_item_from_attrs(&self.attrs.borrow()) {
            Ok(item) => StatusBarAddRequest::from(item),
            Err(_) => {
                log::warn!(
                    "[TrayIcon] {op} skipped: tray item cannot be rebuilt from current attrs (no icon?); leaving the existing entry in place"
                );
                return;
            }
        };
        if let Err(e) = require_client(op) {
            log::warn!("[TrayIcon] {op} failed: {e}");
            return;
        }
        if let Err(e) = dispatch_bridge_call(move || {
            with_statusbar_client(op, |client| {
                if let Err(e) = futures_executor::block_on(client.remove(StatusBarRemoveRequest {}))
                {
                    record_bridge_error(op, &e);
                }
                if let Err(e) = futures_executor::block_on(client.add(request)) {
                    record_bridge_error(op, &e);
                }
            });
        }) {
            record_bridge_error(op, &e);
            log::warn!("[TrayIcon] {op} failed: {e}");
        }
    }

    // OHOS: rect() always returns None.
    // StatusBar API does not provide tray icon position or dimensions.
    // AvoidArea.topRect returns the entire status bar area (e.g. {0,0,1440,48}),
    // not the tray icon itself — using it as an approximation would mislead callers
    // who rely on rect for popup positioning or size calculations.
    // This is consistent with Linux, which also returns None.
    pub fn rect(&self) -> Option<crate::Rect> {
        None
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        if *self.is_visible.borrow() {
            if let Err(e) = require_client("remove") {
                log::warn!("[TrayIcon] remove on drop skipped: {e}");
            } else if let Err(e) = dispatch_bridge_call(|| {
                with_statusbar_client("remove", |client| {
                    if let Err(e) =
                        futures_executor::block_on(client.remove(StatusBarRemoveRequest {}))
                    {
                        record_bridge_error("remove on drop", &e);
                    }
                    // No unregister_*_handler calls — plugin lifecycle manages event registration.
                });
            }) {
                record_bridge_error("remove on drop", &e);
                log::warn!("[TrayIcon] remove on drop failed: {e}");
            }
            TRAY_VISIBLE.store(false, Ordering::Release);
        }
    }
}

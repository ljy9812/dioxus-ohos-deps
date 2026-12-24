// Copyright 2022-2022 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0
// SPDX-License-Identifier: MIT

//! OpenHarmony menu backend.
//!
//! Holds the `MenuClient` state and maps `muda` trees into structured
//! `openharmony_ability_plugin_menu::MenuItemData` values via [`crate::ohos_pure`].
//! All bridge calls run on a dedicated worker thread through
//! `futures_executor::block_on`: blocking the ArkTS/NAPI main thread would
//! prevent the TSFN callbacks that deliver bridge responses from running
//! (THREAD_BLOCK_6S watchdog). There is no tokio runtime on OpenHarmony.
//!
//! Snapshot semantics: [`Menu::popup`] and [`Menu::refresh_menubar`] send a
//! snapshot of `MenuItemData` values to ArkTS; mutating items afterwards
//! requires calling them again. `notify_menu_change` only informs the embedder
//! that a refresh may be needed; it does not re-push the tree.
//!
//! Events: [`set_ohos_app`] injects the click/open senders and starts one
//! event thread (`muda-ohos-events`) selecting over both channels. Clicks are
//! emitted as [`crate::MenuEvent`] (flipping registered check items); opens
//! go to the handler installed by [`set_menu_open_handler`].

pub(crate) mod icon;

pub(crate) use icon::PlatformIcon;

use crate::{
    accelerator::KeyAccelerator,
    icon::{Icon, NativeIcon},
    items::PredefinedMenuItemType,
    ohos_pure::{
        build_menu_item, predefined_type_from_muda, validate_popup_position, validate_window_id,
        OhosAboutMetadata, OhosError, OhosItemKind, OhosItemSpec, OhosMenuItem,
    },
    util::{AddOp, Counter},
    IsMenuItem, MenuId, MenuItemType,
};
use keyboard_types::{Key, Modifiers};
use openharmony_ability::OpenHarmonyApp;
use openharmony_ability_plugin_menu::{
    AboutMetadataData, MenuClickEvent, MenuClient, MenuItemData,
    MenuOpenEvent as PluginMenuOpenEvent, MenuPopupRequest, MenuSetMenubarRequest,
    MenuSetVisibleRequest,
};
use std::{
    cell::RefCell,
    collections::HashMap,
    fmt,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    sync::{Arc, Mutex, MutexGuard, RwLock},
};

/// Event emitted when the OHOS menubar is opened.
pub use crate::ohos_pure::MenuOpenEvent;

impl fmt::Display for KeyAccelerator {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.mods.contains(Modifiers::CONTROL) {
            write!(f, "Ctrl+")?;
        }
        if self.mods.contains(Modifiers::SHIFT) {
            write!(f, "Shift+")?;
        }
        if self.mods.contains(Modifiers::ALT) {
            write!(f, "Alt+")?;
        }
        if self.mods.contains(Modifiers::SUPER) {
            write!(f, "Super+")?;
        }
        match &self.key {
            Key::Character(s) => match s.as_str() {
                " " => write!(f, "Space"),
                c => write!(f, "{}", c.to_uppercase()),
            },
            Key::Tab => write!(f, "Tab"),
            Key::Escape => write!(f, "Esc"),
            Key::Delete => write!(f, "Del"),
            Key::Insert => write!(f, "Ins"),
            Key::PageUp => write!(f, "PgUp"),
            Key::PageDown => write!(f, "PgDn"),
            Key::ArrowLeft => write!(f, "Left"),
            Key::ArrowRight => write!(f, "Right"),
            Key::ArrowUp => write!(f, "Up"),
            Key::ArrowDown => write!(f, "Down"),
            key => write!(f, "{:?}", key),
        }
    }
}

static COUNTER: Counter = Counter::new();

static CHECK_ITEMS: once_cell::sync::Lazy<Mutex<HashMap<String, Arc<AtomicBool>>>> =
    once_cell::sync::Lazy::new(|| Mutex::new(HashMap::new()));

// Check-state source: CHECK_ITEMS maps item id to the same Arc<AtomicBool> the
// user's CheckMenuItem reads, so any click (menubar/popup or tray-icon's
// `toggle_check_item`) flips the flag observed via `CheckMenuItem::is_checked()`.

fn lock_check_items() -> MutexGuard<'static, HashMap<String, Arc<AtomicBool>>> {
    CHECK_ITEMS.lock().unwrap_or_else(|p| p.into_inner())
}

// MenuClient state: `set_ohos_app` owns the single client; embedders reuse
// clones through `menu_client()`. It is replaced only when a new session
// becomes active after the old one closed (`AbilityDestroyed`).
static MENU_CLIENT: Mutex<Option<MenuClient>> = Mutex::new(None);

fn lock_menu_client() -> MutexGuard<'static, Option<MenuClient>> {
    MENU_CLIENT.lock().unwrap_or_else(|p| p.into_inner())
}

/// Binds muda to the active OpenHarmony bridge session.
///
/// Call after the embedder registered `MenuBridgePlugin` (e.g. `launch_ohos.rs`)
/// and before any `Menu::popup`/`refresh_menubar`. Never registers plugins and
/// never creates a second client: an active client logs a warning and returns
/// `Ok(())`; a closed one (`is_active() == false`) is replaced and the senders
/// re-injected (event thread reused); a missing plugin/session returns
/// `Err(Error::Ohos(OhosError::BridgeUnavailable(_)))` without storing a client
/// so the call can be retried.
pub fn set_ohos_app(app: OpenHarmonyApp) -> crate::Result<()> {
    let mut guard = lock_menu_client();
    if let Some(existing) = guard.as_ref() {
        if existing.is_active() {
            log::warn!(
                "[muda] set_ohos_app called while an active menu client is bound; keeping the existing client"
            );
            return Ok(());
        }
    }

    let client = MenuClient::new(&app)
        .map_err(|e| crate::Error::Ohos(OhosError::BridgeUnavailable(e.to_string())))?;
    start_event_listener()?;
    client
        .set_click_sender(CLICK_CHANNEL.0.clone())
        .map_err(|e| crate::Error::Ohos(OhosError::BridgeCallFailed(e.to_string())))?;
    client
        .set_open_sender(OPEN_CHANNEL.0.clone())
        .map_err(|e| crate::Error::Ohos(OhosError::BridgeCallFailed(e.to_string())))?;
    *guard = Some(client);
    Ok(())
}

/// Returns a clone of the active `MenuClient` (shared by embedders and
/// tray-icon for calls not wrapped by `muda` itself). Fails with
/// `OhosError::BridgeUnavailable` when uninitialized or the session closed.
pub fn menu_client() -> crate::Result<MenuClient> {
    let guard = lock_menu_client();
    match guard.as_ref() {
        Some(client) if client.is_active() => Ok(client.clone()),
        _ => Err(crate::Error::Ohos(OhosError::BridgeUnavailable(
            "muda OHOS menu client is not initialized".to_string(),
        ))),
    }
}

/// Requires an active client, recording failure into `LAST_BRIDGE_ERROR`.
fn require_client(op: &str) -> crate::Result<MenuClient> {
    match menu_client() {
        Ok(client) => Ok(client),
        Err(e) => {
            record_bridge_error(op, &e);
            Err(e)
        }
    }
}

/// Runs `f` with the active client on the calling (worker) thread. A missing
/// client is recorded, not panicked: a panicking worker dies permanently.
fn with_menu_client(op: &str, f: impl FnOnce(&MenuClient)) {
    match menu_client() {
        Ok(client) => f(&client),
        Err(e) => {
            log::error!("[muda] {} skipped: {}", op, e);
            record_bridge_error(op, &e);
        }
    }
}

// Last bridge error for fire-and-forget worker calls (diagnostics-only,
// last-wins, never cleared by reads): exposed via `muda::last_bridge_error()`.
static LAST_BRIDGE_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Returns the last OHOS menu bridge error (if any), without clearing it.
pub fn last_bridge_error() -> Option<String> {
    LAST_BRIDGE_ERROR
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
}

/// Records a bridge failure from the worker thread.
fn record_bridge_error(op: &str, err: &impl fmt::Display) {
    log::warn!("[muda] {} error in worker: {}", op, err);
    *LAST_BRIDGE_ERROR.lock().unwrap_or_else(|p| p.into_inner()) = Some(format!("{}: {}", op, err));
}

// Event channels: `set_ohos_app` injects their senders via
// `MenuClient::set_click_sender`/`set_open_sender`; tray-icon forwards
// status-bar clicks through `send_menu_event`. One thread selects both.
static CLICK_CHANNEL: once_cell::sync::Lazy<(
    crossbeam_channel::Sender<MenuClickEvent>,
    crossbeam_channel::Receiver<MenuClickEvent>,
)> = once_cell::sync::Lazy::new(crossbeam_channel::unbounded);

static OPEN_CHANNEL: once_cell::sync::Lazy<(
    crossbeam_channel::Sender<PluginMenuOpenEvent>,
    crossbeam_channel::Receiver<PluginMenuOpenEvent>,
)> = once_cell::sync::Lazy::new(crossbeam_channel::unbounded);

static MENU_EVENT_THREAD_STARTED: AtomicBool = AtomicBool::new(false);

type MenuOpenHandler = Arc<dyn Fn(MenuOpenEvent) + Send + Sync>;

static MENU_OPEN_HANDLER: RwLock<Option<MenuOpenHandler>> = RwLock::new(None);

/// Installs (or clears, with `None`) the menubar-open handler. Runs on muda's
/// event thread; the event carries the window id of the opened menubar.
pub fn set_menu_open_handler<F>(handler: Option<F>)
where
    F: Fn(MenuOpenEvent) + Send + Sync + 'static,
{
    let handler = handler.map(|f| Arc::new(f) as MenuOpenHandler);
    *MENU_OPEN_HANDLER.write().unwrap_or_else(|p| p.into_inner()) = handler;
}

fn dispatch_menu_open(event: MenuOpenEvent) {
    let handler = MENU_OPEN_HANDLER
        .read()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    match handler {
        Some(handler) => handler(event),
        None => log::debug!(
            "[muda] menu open event for window '{}' ignored: no handler registered",
            event.window_id
        ),
    }
}

/// Emits a menu click for `menu_id`: registered check items flip via
/// [`toggle_check_item`]; any other id emits a plain [`crate::MenuEvent`].
pub fn emit_menu_click(menu_id: &str) {
    if toggle_check_item(menu_id).is_none() {
        crate::MenuEvent::send(crate::MenuEvent {
            id: MenuId::new(menu_id),
        });
    }
}

/// Sends a menu event into muda's event stream (used by tray-icon).
pub fn send_menu_event(menu_id: String) {
    emit_menu_click(&menu_id);
}

fn start_event_listener() -> crate::Result<()> {
    if MENU_EVENT_THREAD_STARTED.swap(true, Ordering::AcqRel) {
        return Ok(());
    }

    let spawn = std::thread::Builder::new()
        .name("muda-ohos-events".to_string())
        .spawn(|| {
            let click_rx = &CLICK_CHANNEL.1;
            let open_rx = &OPEN_CHANNEL.1;
            loop {
                crossbeam_channel::select! {
                    recv(click_rx) -> msg => match msg {
                        Ok(ev) => emit_menu_click(&ev.menu_id),
                        Err(_) => break,
                    },
                    recv(open_rx) -> msg => match msg {
                        Ok(ev) => dispatch_menu_open(MenuOpenEvent { window_id: ev.window_id }),
                        Err(_) => break,
                    },
                }
            }
        });
    if let Err(e) = spawn {
        MENU_EVENT_THREAD_STARTED.store(false, Ordering::Release);
        return Err(OhosError::ChannelClosed(format!(
            "failed to spawn muda-ohos-events thread: {e}"
        ))
        .into());
    }
    Ok(())
}

// Bridge worker: all MenuClient calls run here, never on the ArkTS/N-API main
// thread (block_on there stalls the TSFN callbacks that deliver responses →
// THREAD_BLOCK_6S deadlock). One FIFO queue also serialises menu operations.
type MenuBridgeCommand = Box<dyn FnOnce() + Send + 'static>;

fn menu_bridge_worker_tx() -> Result<&'static std::sync::mpsc::Sender<MenuBridgeCommand>, OhosError>
{
    static WORKER: once_cell::sync::OnceCell<std::sync::mpsc::Sender<MenuBridgeCommand>> =
        once_cell::sync::OnceCell::new();
    WORKER.get_or_try_init(|| -> Result<_, OhosError> {
        let (tx, rx) = std::sync::mpsc::channel::<MenuBridgeCommand>();
        std::thread::Builder::new()
            .name("menu-bridge".to_string())
            .spawn(move || {
                log::debug!("[muda] menu bridge worker started");
                while let Ok(cmd) = rx.recv() {
                    cmd();
                }
                log::debug!("[muda] menu bridge worker exiting");
            })
            .map_err(|e| {
                OhosError::ChannelClosed(format!("failed to spawn menu-bridge worker thread: {e}"))
            })?;
        Ok(tx)
    })
}

/// Dispatches a menu bridge call to the worker thread (fire-and-forget).
/// Returns `Err(OhosError::ChannelClosed)` if the worker cannot spawn or is closed.
pub fn dispatch_menu_bridge_call(f: impl FnOnce() + Send + 'static) -> crate::Result<()> {
    let tx = menu_bridge_worker_tx()?;
    tx.send(Box::new(f)).map_err(|_| {
        crate::Error::Ohos(OhosError::ChannelClosed(
            "menu bridge worker channel closed".to_string(),
        ))
    })
}

/// Sets menubar visibility via the worker (same FIFO order as `refresh_menubar`).
pub fn set_menubar_visible(visible: bool, window_id: &str) -> crate::Result<()> {
    require_client("set_menubar_visible")?;
    validate_window_id(window_id)?;
    let request = MenuSetVisibleRequest {
        visible,
        window_id: window_id.to_string(),
    };
    dispatch_menu_bridge_call(move || {
        with_menu_client("set_menubar_visible", |client| {
            if let Err(e) = futures_executor::block_on(client.set_menubar_visible(request)) {
                record_bridge_error("set_menubar_visible", &e);
            }
        });
    })
}

// Menu-change hook: runs on the menu bridge worker after any data mutation.
type MenuChangeHandler = Box<dyn Fn() + Send + Sync>;

static MENU_CHANGE_HANDLER: RwLock<Option<MenuChangeHandler>> = RwLock::new(None);

/// Registers (or, with `None`, clears) the menu-change handler.
pub fn set_on_menu_change(handler: Option<MenuChangeHandler>) {
    *MENU_CHANGE_HANDLER
        .write()
        .unwrap_or_else(|p| p.into_inner()) = handler;
}

// Coalescing flag: a burst of mutations enqueues one notification task.
static MENU_CHANGE_PENDING: AtomicBool = AtomicBool::new(false);

/// Notifies the menu-change handler (does not re-push the snapshot).
fn notify_menu_change() {
    if !MENU_CHANGE_PENDING.swap(true, Ordering::AcqRel) {
        let result = dispatch_menu_bridge_call(|| {
            MENU_CHANGE_PENDING.store(false, Ordering::Release);
            if let Some(handler) = MENU_CHANGE_HANDLER
                .read()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref()
            {
                handler();
            }
        });
        if let Err(e) = result {
            MENU_CHANGE_PENDING.store(false, Ordering::Release);
            log::warn!("[muda] notify_menu_change dispatch failed: {}", e);
        }
    }
}

pub struct Menu {
    id: MenuId,
    children: Vec<Rc<RefCell<MenuChild>>>,
}

impl Menu {
    pub fn new(id: Option<MenuId>) -> Self {
        Self {
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            children: Vec::new(),
        }
    }

    pub fn id(&self) -> &MenuId {
        &self.id
    }

    pub fn add_menu_item(&mut self, item: &dyn IsMenuItem, op: AddOp) -> crate::Result<()> {
        match op {
            AddOp::Append => self.children.push(item.child()),
            AddOp::Insert(position) => {
                let position = position.min(self.children.len());
                self.children.insert(position, item.child());
            }
        }
        notify_menu_change();
        Ok(())
    }

    pub fn remove(&mut self, item: &dyn IsMenuItem) -> crate::Result<()> {
        let index = self
            .children
            .iter()
            .position(|e: &Rc<RefCell<MenuChild>>| e.borrow().id == item.id())
            .ok_or(crate::Error::NotAChildOfThisMenu)?;
        if index < self.children.len() {
            self.children.remove(index);
        }
        notify_menu_change();
        Ok(())
    }

    pub fn items(&self) -> Vec<crate::MenuItemKind> {
        self.children
            .iter()
            .map(|c: &Rc<RefCell<MenuChild>>| c.borrow().kind(c.clone()))
            .collect()
    }

    /// Replaces the process-wide check-state source with this menu's check
    /// items (used by tray-icon via `muda::register_check_items`).
    pub fn register_check_items(&self) {
        collect_check_items(&self.children);
    }

    /// Converts the current tree to structured OHOS menu items (snapshot).
    pub fn to_ohos_items(&self) -> crate::Result<Vec<OhosMenuItem>> {
        to_ohos_items(&self.children)
    }

    /// Converts the tree to `MenuItemData`; failures are logged as an empty
    /// list (use [`Menu::to_ohos_items`] for the error).
    pub fn to_menu_items(&self) -> Vec<MenuItemData> {
        match self.to_ohos_items() {
            Ok(items) => items.into_iter().map(MenuItemData::from).collect(),
            Err(e) => {
                log::warn!("[muda] failed to convert menu items: {}", e);
                Vec::new()
            }
        }
    }

    /// Pops up the current snapshot. Empty menus are not dispatched; invalid
    /// window ids, non-finite coordinates or invalid icon payloads fail
    /// synchronously without dispatching.
    pub fn popup(&self, x: Option<f64>, y: Option<f64>, window_id: &str) -> crate::Result<()> {
        dispatch_popup(&self.children, x, y, window_id)
    }

    /// Replaces the window's menubar with the current snapshot (empty clears).
    pub fn refresh_menubar(&self, window_id: &str) -> crate::Result<()> {
        require_client("set_menubar")?;
        validate_window_id(window_id)?;
        // Rebuilds the shared check flags so clicks flip `is_checked()`.
        collect_check_items(&self.children);
        let items: Vec<MenuItemData> = self
            .to_ohos_items()?
            .into_iter()
            .map(MenuItemData::from)
            .collect();
        let request = MenuSetMenubarRequest {
            items,
            window_id: window_id.to_string(),
        };
        // Fire-and-forget: blocking the main thread on the response deadlocks.
        dispatch_menu_bridge_call(move || {
            with_menu_client("set_menubar", |client| {
                if let Err(e) = futures_executor::block_on(client.set_menubar(request)) {
                    record_bridge_error("set_menubar", &e);
                }
            });
        })
    }
}

/// Shared [`Menu::popup`]/[`MenuChild::popup`] implementation: validates
/// arguments, registers check items, converts the tree, and dispatches the
/// popup call on the worker (fire-and-forget; failures land in
/// `LAST_BRIDGE_ERROR`). An empty snapshot is not dispatched.
fn dispatch_popup(
    children: &[Rc<RefCell<MenuChild>>],
    x: Option<f64>,
    y: Option<f64>,
    window_id: &str,
) -> crate::Result<()> {
    require_client("popup")?;
    validate_window_id(window_id)?;
    validate_popup_position(x, y)?;
    collect_check_items(children);
    let items = to_ohos_items(children)?;
    if items.is_empty() {
        return Ok(());
    }
    let items: Vec<MenuItemData> = items.into_iter().map(MenuItemData::from).collect();
    let window_id = window_id.to_string();
    dispatch_menu_bridge_call(move || {
        with_menu_client("popup", |client| {
            let request = MenuPopupRequest {
                items,
                x,
                y,
                window_id,
            };
            if let Err(e) = futures_executor::block_on(client.popup(request)) {
                record_bridge_error("popup", &e);
            }
        });
    })
}

pub(crate) fn to_ohos_items(
    children: &[Rc<RefCell<MenuChild>>],
) -> crate::Result<Vec<OhosMenuItem>> {
    children.iter().map(|c| to_ohos_item(&c.borrow())).collect()
}

fn to_ohos_item(child: &MenuChild) -> crate::Result<OhosMenuItem> {
    let kind = match child.item_type {
        MenuItemType::MenuItem => OhosItemKind::Item,
        MenuItemType::Submenu => OhosItemKind::Submenu,
        MenuItemType::Predefined => OhosItemKind::Predefined,
        MenuItemType::Check => OhosItemKind::Check,
        MenuItemType::Icon => OhosItemKind::Icon,
    };
    let predefined = child
        .predefined_item_type
        .as_ref()
        .map(predefined_type_from_muda);
    let accelerator = child.accelerator.as_ref().map(|a| a.to_string());
    let checked = if child.item_type == MenuItemType::Check {
        Some(child.is_checked())
    } else {
        None
    };
    let icon = child
        .icon
        .as_ref()
        .map(|i| (i.inner.raw.as_slice(), i.inner.width, i.inner.height));
    let submenu_items = match &child.children {
        Some(children) => Some(to_ohos_items(children)?),
        None => None,
    };
    let about = match &child.predefined_item_type {
        Some(PredefinedMenuItemType::About(meta)) => meta.as_ref(),
        _ => None,
    };
    Ok(build_menu_item(OhosItemSpec {
        id: &child.id.0,
        kind,
        text: &child.text,
        enabled: child.enabled,
        accelerator: accelerator.as_deref(),
        predefined,
        checked,
        icon,
        native_icon: child.native_icon.as_deref(),
        submenu_items,
        about,
    })?)
}

impl From<OhosAboutMetadata> for AboutMetadataData {
    fn from(meta: OhosAboutMetadata) -> Self {
        AboutMetadataData {
            name: meta.name,
            version: meta.version,
            short_version: meta.short_version,
            authors: meta.authors,
            comments: meta.comments,
            copyright: meta.copyright,
            license: meta.license,
            website: meta.website,
        }
    }
}

impl From<OhosMenuItem> for MenuItemData {
    fn from(item: OhosMenuItem) -> Self {
        MenuItemData {
            id: item.id,
            item_type: item.item_type,
            text: item.text,
            enabled: item.enabled,
            accelerator: item.accelerator,
            accelerator_display_only: item.accelerator_display_only,
            predefined_type: item.predefined_type,
            checked: item.checked,
            icon: item.icon,
            native_icon: item.native_icon,
            submenu_items: item
                .submenu_items
                .map(|children| children.into_iter().map(MenuItemData::from).collect()),
            about_metadata: item.about_metadata.map(AboutMetadataData::from),
        }
    }
}

#[derive(Debug, Default)]
pub struct MenuChild {
    item_type: MenuItemType,
    text: String,
    enabled: bool,
    id: MenuId,
    accelerator: Option<KeyAccelerator>,
    predefined_item_type: Option<PredefinedMenuItemType>,
    checked: Option<Arc<AtomicBool>>,
    icon: Option<Icon>,
    native_icon: Option<String>,
    pub children: Option<Vec<Rc<RefCell<MenuChild>>>>,
}

impl MenuChild {
    pub fn new(
        text: &str,
        enabled: bool,
        key_accelerator: Option<KeyAccelerator>,
        id: Option<MenuId>,
    ) -> Self {
        Self {
            text: text.to_string(),
            enabled,
            accelerator: key_accelerator,
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            item_type: MenuItemType::MenuItem,
            checked: None,
            children: None,
            icon: None,
            native_icon: None,
            predefined_item_type: None,
        }
    }

    pub fn new_submenu(text: &str, enabled: bool, id: Option<MenuId>) -> Self {
        Self {
            text: text.to_string(),
            enabled,
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            children: Some(Vec::new()),
            item_type: MenuItemType::Submenu,
            icon: None,
            native_icon: None,
            predefined_item_type: None,
            accelerator: None,
            checked: None,
        }
    }

    pub(crate) fn new_predefined(item_type: PredefinedMenuItemType, text: Option<String>) -> Self {
        Self {
            text: text.unwrap_or_else(|| item_type.text().to_string()),
            enabled: true,
            accelerator: item_type.accelerator().map(Into::into),
            id: MenuId(COUNTER.next().to_string()),
            item_type: MenuItemType::Predefined,
            predefined_item_type: Some(item_type),
            checked: None,
            children: None,
            icon: None,
            native_icon: None,
        }
    }

    pub fn new_check(
        text: &str,
        enabled: bool,
        checked: bool,
        key_accelerator: Option<KeyAccelerator>,
        id: Option<MenuId>,
    ) -> Self {
        Self {
            text: text.to_string(),
            enabled,
            checked: Some(Arc::new(AtomicBool::new(checked))),
            accelerator: key_accelerator,
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            item_type: MenuItemType::Check,
            children: None,
            icon: None,
            native_icon: None,
            predefined_item_type: None,
        }
    }

    pub fn new_icon(
        text: &str,
        enabled: bool,
        icon: Option<Icon>,
        key_accelerator: Option<KeyAccelerator>,
        id: Option<MenuId>,
    ) -> Self {
        Self {
            text: text.to_string(),
            enabled,
            icon,
            native_icon: None,
            accelerator: key_accelerator,
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            item_type: MenuItemType::Icon,
            children: None,
            checked: None,
            predefined_item_type: None,
        }
    }

    pub fn new_native_icon(
        text: &str,
        enabled: bool,
        native_icon: Option<NativeIcon>,
        key_accelerator: Option<KeyAccelerator>,
        id: Option<MenuId>,
    ) -> Self {
        Self {
            text: text.to_string(),
            enabled,
            accelerator: key_accelerator,
            id: id.unwrap_or_else(|| MenuId(COUNTER.next().to_string())),
            item_type: MenuItemType::Icon,
            children: None,
            checked: None,
            icon: None,
            native_icon: native_icon
                .and_then(native_icon_to_ohos)
                .map(|s| s.to_string()),
            predefined_item_type: None,
        }
    }
}

/// Maps NativeIcon variants to OHOS system symbol resource names.
///
/// Names must exist in the minimum supported SDK's `sysResource.js` table
/// (5.0.0(12)) or the ArkTS `$r()` build fails; the ArkTS whitelist
/// (`MenuBarComponent.nativeIconResource`) needs a matching case per entry —
/// keep both sides in sync. `person_3` (`Everyone`) and `circle_fill`
/// (`StatusAvailable`) exist only from API 20, so they cross the bridge but
/// render no icon. Status* color semantics are applied on the ArkTS side via
/// fontColor; macOS-only concepts use the closest visual analog.
fn native_icon_to_ohos(icon: NativeIcon) -> Option<&'static str> {
    match icon {
        NativeIcon::Add => Some("sys.symbol.plus"),
        NativeIcon::Advanced => Some("sys.symbol.slider_horizontal_2_1"),
        NativeIcon::Bluetooth => Some("sys.symbol.bluetooth"),
        NativeIcon::Bookmarks => Some("sys.symbol.bookmark"),
        NativeIcon::Caution => Some("sys.symbol.exclamationmark_triangle"),
        NativeIcon::ColorPanel => Some("sys.symbol.paintbrush_pointed"),
        NativeIcon::ColumnView => Some("sys.symbol.rectangle_split_3x1"),
        NativeIcon::Computer => Some("sys.symbol.monitor_fill"),
        NativeIcon::EnterFullScreen => Some("sys.symbol.fullscreen"),
        // API 20+ only — missing in min SDK 5.0.0(12); the ArkTS whitelist renders it as no icon.
        NativeIcon::Everyone => Some("sys.symbol.person_3"),
        NativeIcon::ExitFullScreen => Some("sys.symbol.arrow_down_right_and_arrow_up_left"),
        NativeIcon::FlowView => Some("sys.symbol.square_stack_3d"),
        NativeIcon::Folder => Some("sys.symbol.folder"),
        NativeIcon::FolderBurnable => Some("sys.symbol.flame"),
        NativeIcon::FolderSmart => Some("sys.symbol.folder_badge_eye"),
        NativeIcon::FollowLinkFreestanding => Some("sys.symbol.link"),
        NativeIcon::FontPanel => Some("sys.symbol.textformat"),
        NativeIcon::GoLeft => Some("sys.symbol.chevron_left"),
        NativeIcon::GoRight => Some("sys.symbol.chevron_right"),
        NativeIcon::Home => Some("sys.symbol.house"),
        NativeIcon::IChatTheater => Some("sys.symbol.video_fill"),
        NativeIcon::IconView => Some("sys.symbol.square_grid_2x2"),
        NativeIcon::Info => Some("sys.symbol.info_circle"),
        NativeIcon::InvalidDataFreestanding => Some("sys.symbol.nosign"),
        NativeIcon::LeftFacingTriangle => Some("sys.symbol.triangleshape_left"),
        NativeIcon::ListView => Some("sys.symbol.list_bullet"),
        NativeIcon::LockLocked => Some("sys.symbol.ohos_lock"),
        NativeIcon::LockUnlocked => Some("sys.symbol.lock_open"),
        NativeIcon::MenuMixedState => Some("sys.symbol.minus"),
        NativeIcon::MenuOnState => Some("sys.symbol.checkmark"),
        NativeIcon::MobileMe => Some("sys.symbol.cloud"),
        NativeIcon::MultipleDocuments => Some("sys.symbol.rectangle_stack"),
        NativeIcon::Network => Some("sys.symbol.ohos_wifi"),
        NativeIcon::Path => Some("sys.symbol.route"),
        NativeIcon::PreferencesGeneral => Some("sys.symbol.gearshape"),
        NativeIcon::QuickLook => Some("sys.symbol.eye"),
        NativeIcon::RefreshFreestanding => Some("sys.symbol.arrow_clockwise"),
        NativeIcon::Refresh => Some("sys.symbol.arrow_clockwise"),
        NativeIcon::Remove => Some("sys.symbol.minus_circle"),
        NativeIcon::RevealFreestanding => Some("sys.symbol.magnifyingglass"),
        NativeIcon::RightFacingTriangle => Some("sys.symbol.triangleshape_fill"),
        NativeIcon::Share => Some("sys.symbol.share"),
        NativeIcon::Slideshow => Some("sys.symbol.play_video"),
        NativeIcon::SmartBadge => Some("sys.symbol.wand_and_stars"),
        // API 20+ only — missing in min SDK 5.0.0(12); the ArkTS whitelist renders it as no icon.
        NativeIcon::StatusAvailable => Some("sys.symbol.circle_fill"),
        NativeIcon::StatusNone => Some("sys.symbol.circle"),
        NativeIcon::StatusPartiallyAvailable => Some("sys.symbol.circle_lefthalf_inset_filled"),
        NativeIcon::StatusUnavailable => Some("sys.symbol.xmark_circle"),
        NativeIcon::StopProgressFreestanding => Some("sys.symbol.onehand"),
        NativeIcon::StopProgress => Some("sys.symbol.onehand"),
        NativeIcon::TrashEmpty => Some("sys.symbol.ohos_trash"),
        NativeIcon::TrashFull => Some("sys.symbol.trash_fill"),
        NativeIcon::User => Some("sys.symbol.person"),
        NativeIcon::UserAccounts => Some("sys.symbol.person_badge_checkmark"),
        NativeIcon::UserGroup => Some("sys.symbol.person_2"),
        NativeIcon::UserGuest => Some("sys.symbol.person_badge_nosign"),
    }
}

impl MenuChild {
    pub(crate) fn item_type(&self) -> MenuItemType {
        self.item_type
    }
    pub fn id(&self) -> &MenuId {
        &self.id
    }
    pub fn text(&self) -> String {
        self.text.clone()
    }
    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_string();
        notify_menu_change();
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        notify_menu_change();
    }
    pub fn set_key_accelerator(
        &mut self,
        accelerator: Option<KeyAccelerator>,
    ) -> crate::Result<()> {
        self.accelerator = accelerator;
        notify_menu_change();
        Ok(())
    }
    pub fn is_checked(&self) -> bool {
        self.checked
            .as_ref()
            .map(|c| c.load(Ordering::Relaxed))
            .unwrap_or(false)
    }
    pub fn set_checked(&mut self, checked: bool) {
        if let Some(c) = &self.checked {
            c.store(checked, Ordering::Release);
        }
        notify_menu_change();
    }
    pub fn set_icon(&mut self, icon: Option<Icon>) {
        self.icon = icon;
        notify_menu_change();
    }
    pub fn set_native_icon(&mut self, icon: Option<NativeIcon>) {
        self.native_icon = icon.and_then(native_icon_to_ohos).map(|s| s.to_string());
        notify_menu_change();
    }
    pub fn add_menu_item(&mut self, item: &dyn IsMenuItem, op: AddOp) -> crate::Result<()> {
        let children = self.children.get_or_insert_with(Vec::new);
        match op {
            AddOp::Append => children.push(item.child()),
            AddOp::Insert(position) => {
                let position = position.min(children.len());
                children.insert(position, item.child());
            }
        }
        notify_menu_change();
        Ok(())
    }
    pub fn remove(&mut self, item: &dyn IsMenuItem) -> crate::Result<()> {
        let index = self
            .children
            .as_ref()
            .and_then(|children| {
                children
                    .iter()
                    .position(|e: &Rc<RefCell<MenuChild>>| e.borrow().id == item.id())
            })
            .ok_or(crate::Error::NotAChildOfThisMenu)?;
        if let Some(children) = self.children.as_mut() {
            if index < children.len() {
                children.remove(index);
            }
        }
        notify_menu_change();
        Ok(())
    }

    pub fn items(&self) -> Vec<crate::MenuItemKind> {
        self.children
            .as_ref()
            .map(|children| {
                children
                    .iter()
                    .map(|c: &Rc<RefCell<MenuChild>>| c.borrow().kind(c.clone()))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pops up this submenu's children; a non-submenu item is a no-op.
    pub fn popup(&self, x: Option<f64>, y: Option<f64>, window_id: &str) -> crate::Result<()> {
        if let Some(ref children) = self.children {
            dispatch_popup(children, x, y, window_id)?;
        }
        Ok(())
    }
}

fn collect_check_items(children: &[Rc<RefCell<MenuChild>>]) {
    let mut guard = lock_check_items();
    guard.clear();
    for child in children {
        collect_check_item_recursive(&child.borrow(), &mut guard);
    }
}

fn collect_check_item_recursive(child: &MenuChild, map: &mut HashMap<String, Arc<AtomicBool>>) {
    if child.item_type == MenuItemType::Check {
        if let Some(ref checked) = child.checked {
            map.insert(child.id.0.clone(), checked.clone());
        }
    }
    if let Some(ref sub_children) = child.children {
        for sub in sub_children {
            collect_check_item_recursive(&sub.borrow(), map);
        }
    }
}

/// Toggles the registered check item `id`, emits its [`MenuEvent`](crate::MenuEvent),
/// and returns the new state (`None` if not registered). This is the single-state
/// flip tray-icon uses for status-bar check items.
pub fn toggle_check_item(id: &str) -> Option<bool> {
    let new_checked = {
        let guard = lock_check_items();
        let checked = guard.get(id)?;
        let old = checked.load(Ordering::Relaxed);
        checked.store(!old, Ordering::Release);
        !old
    };
    crate::MenuEvent::send(crate::MenuEvent {
        id: MenuId::new(id),
    });
    Some(new_checked)
}

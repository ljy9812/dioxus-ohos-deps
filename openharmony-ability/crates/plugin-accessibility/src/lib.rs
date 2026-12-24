//! Accessibility bridge plugin facade.
//!
//! Provides `get-font-scale`, `is-open-accessibility`, `is-touch-explore-enabled`, and
//! `subscribe-state-change`/`unsubscribe-state-change` actions through the bridge plugin
//! model, typed announcements, focus requests, and reduced-motion observation.
//! The ArkTS side reads `abilityContext.config.fontSizeScale` (no permission) and calls
//! `@kit.AccessibilityKit` `accessibility.*` for screen-reader state; state changes flow back
//! through the `accessibility-state-changed` main-thread event.

use std::sync::{Arc, RwLock};

use napi_derive_ohos::napi;
use napi_ohos::{bindgen_prelude::Unknown, Error, Result};
use openharmony_ability::{
    impl_bridge_napi_type, AsyncBridge, BridgeCallOptions, BridgeContextRequirement,
    BridgeMainThreadEvent, BridgeNapiType, BridgePlugin, BridgeRuntime, OpenHarmonyApp,
};

mod events;
mod motion;
mod motion_routes;
pub use events::{AccessibilityLiveAnnouncement, AccessibilitySendEventRequest};
pub use motion::{
    AccessibilityMotionObservation, AccessibilityMotionRequest, AccessibilityMotionState,
};

/// Rust-owned routes survive session recreation; ArkTS reconciles them during installation.
#[derive(Default)]
pub struct AccessibilityBridgePlugin {
    state_change_handler: RwLock<Option<StateChangeHandler>>,
    motion: Arc<motion_routes::MotionRoutes>,
}

impl AccessibilityBridgePlugin {
    pub fn new(_app: &OpenHarmonyApp) -> Self {
        Self::default()
    }

    fn subscriptions(&self) -> Result<AccessibilitySubscriptions> {
        let screen_reader = self
            .state_change_handler
            .read()
            .map_err(|_| Error::from_reason("accessibility state-change lock poisoned"))?
            .is_some();
        Ok(AccessibilitySubscriptions {
            screen_reader,
            motion_ids: self.motion.ids().map_err(Error::from_reason)?,
        })
    }

    fn dispatch_state_change(&self, enabled: bool) -> Result<()> {
        let handler = self
            .state_change_handler
            .read()
            .map_err(|_| Error::from_reason("accessibility state-change lock poisoned"))?
            .clone();
        if let Some(handler) = handler {
            handler(enabled);
        }
        Ok(())
    }
}

impl BridgePlugin for AccessibilityBridgePlugin {
    type Mode = AsyncBridge;

    const ID: &'static str = "ohos.accessibility";
    const REQUIRED_CONTEXTS: &'static [BridgeContextRequirement] =
        &[BridgeContextRequirement::Ability];

    fn on_main_thread_event<'env>(
        &self,
        event: BridgeMainThreadEvent<'env>,
    ) -> Result<Unknown<'env>> {
        match event.name() {
            "subscriptions-ready" => {
                let _: AccessibilitySubscriptionsRequest = event.decode()?;
                event.respond(self.subscriptions()?)
            }
            "reduce-motion-changed" => {
                let state = event.decode::<AccessibilityMotionState>()?;
                let accepted = self
                    .motion
                    .dispatch(&state.id, state.enabled)
                    .map_err(Error::from_reason)?;
                event.respond(AccessibilityEventAcknowledgement { accepted })
            }
            "accessibility-state-changed" => {
                let state = event.decode::<AccessibilityStateChangedEvent>()?;
                self.dispatch_state_change(state.enabled)?;
                event.respond(AccessibilityEventAcknowledgement { accepted: true })
            }
            _ => Err(Error::from_reason(format!(
                "Unsupported ohos.accessibility main-thread event '{}'",
                event.name()
            ))),
        }
    }
}

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilitySubscriptionsRequest {}
impl_bridge_napi_type!(
    AccessibilitySubscriptionsRequest,
    "ohos.accessibility.SubscriptionsRequest"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilitySubscriptions {
    pub screen_reader: bool,
    pub motion_ids: Vec<String>,
}
impl_bridge_napi_type!(
    AccessibilitySubscriptions,
    "ohos.accessibility.Subscriptions"
);

// ── get-font-scale ───────────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilityGetFontScaleRequest {}

impl_bridge_napi_type!(
    AccessibilityGetFontScaleRequest,
    "ohos.accessibility.GetFontScaleRequest"
);

// NOTE: field names are snake_case here; `#[napi(object)]` converts them to camelCase
// on the wire (`font_scale` -> `fontScale`), matching the ArkTS interfaces.

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityGetFontScaleResponse {
    pub font_scale: f64,
}

impl_bridge_napi_type!(
    AccessibilityGetFontScaleResponse,
    "ohos.accessibility.GetFontScaleResponse"
);

// ── is-open-accessibility ────────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilityIsOpenRequest {}

impl_bridge_napi_type!(
    AccessibilityIsOpenRequest,
    "ohos.accessibility.IsOpenAccessibilityRequest"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityIsOpenResponse {
    pub enabled: bool,
}

impl_bridge_napi_type!(
    AccessibilityIsOpenResponse,
    "ohos.accessibility.IsOpenAccessibilityResponse"
);

// ── is-touch-explore-enabled ─────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilityIsTouchExploreRequest {}

impl_bridge_napi_type!(
    AccessibilityIsTouchExploreRequest,
    "ohos.accessibility.IsTouchExploreRequest"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityIsTouchExploreResponse {
    pub enabled: bool,
}

impl_bridge_napi_type!(
    AccessibilityIsTouchExploreResponse,
    "ohos.accessibility.IsTouchExploreResponse"
);

// ── subscribe / unsubscribe ──────────────────────────────────────────────────────

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilitySubscribeRequest {}

impl_bridge_napi_type!(
    AccessibilitySubscribeRequest,
    "ohos.accessibility.SubscribeRequest"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilitySubscribeResponse {
    pub accepted: bool,
}

impl_bridge_napi_type!(
    AccessibilitySubscribeResponse,
    "ohos.accessibility.SubscribeResponse"
);

#[napi(object)]
#[derive(Clone, Debug, Default)]
pub struct AccessibilityUnsubscribeRequest {}

impl_bridge_napi_type!(
    AccessibilityUnsubscribeRequest,
    "ohos.accessibility.UnsubscribeRequest"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityUnsubscribeResponse {
    pub accepted: bool,
}

impl_bridge_napi_type!(
    AccessibilityUnsubscribeResponse,
    "ohos.accessibility.UnsubscribeResponse"
);

// ── accessibility-state-changed event ────────────────────────────────────────────

/// Payload of the `accessibility-state-changed` main-thread event, pushed from the ArkTS
/// `accessibility.on("screenReaderStateChange")` callback via `invokeNativeSync`.
#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityStateChangedEvent {
    pub enabled: bool,
}

impl_bridge_napi_type!(
    AccessibilityStateChangedEvent,
    "ohos.accessibility.StateChangedEvent"
);

#[napi(object)]
#[derive(Clone, Debug)]
pub struct AccessibilityEventAcknowledgement {
    pub accepted: bool,
}

impl_bridge_napi_type!(
    AccessibilityEventAcknowledgement,
    "ohos.accessibility.EventAcknowledgement"
);

// ── error mapping ────────────────────────────────────────────────────────────────

/// Structured error surface for accessibility queries.
///
/// The ArkTS plugin re-throws system `BusinessError`s as `code=<n> msg=<...>` strings; the
/// bridge runtime surfaces them as napi `Err` reasons. `AccessibilityError::from_reason`
/// maps error code 201 (permission denied) to [`AccessibilityError::PermissionDenied`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccessibilityError {
    /// The system denied the query (BusinessError code 201 — `ohos.permission.ACCESSIBILITY`).
    PermissionDenied { code: i32, message: String },
    /// The query itself failed for any other reason.
    Unavailable { code: i32, message: String },
}

/// BusinessError code embedded in ArkTS `throw new Error("... code=<n> msg=<...>")`.
const BRIDGE_ERR_PERMISSION: i32 = 201;

impl AccessibilityError {
    fn from_reason(reason: &str) -> Self {
        let code = extract_code(reason).unwrap_or(0);
        let message = reason.to_string();
        if code == BRIDGE_ERR_PERMISSION {
            Self::PermissionDenied { code, message }
        } else {
            Self::Unavailable { code, message }
        }
    }
}

impl std::fmt::Display for AccessibilityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PermissionDenied { code, message } => {
                write!(
                    f,
                    "accessibility permission denied (code={code}): {message}"
                )
            }
            Self::Unavailable { code, message } => {
                write!(f, "accessibility query failed (code={code}): {message}")
            }
        }
    }
}

impl From<AccessibilityError> for Error {
    fn from(err: AccessibilityError) -> Self {
        Error::from_reason(err.to_string())
    }
}

/// Extracts `code=<n>` from a bridge error reason, if present.
fn extract_code(reason: &str) -> Option<i32> {
    let idx = reason.find("code=")?;
    let rest = &reason[idx + "code=".len()..];
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse().ok()
}

// ── state-change dispatch ────────────────────────────────────────────────────────

type StateChangeHandler = Arc<dyn Fn(bool) + Send + Sync + 'static>;

/// Issues an unsubscribe call after taking the registered handler out of `slot`.
/// When the call fails or is rejected, the previous handler is restored unless a
/// newer subscription has already claimed the slot.
async fn unsubscribe_with<F, Fut>(
    slot: &RwLock<Option<StateChangeHandler>>,
    call_fn: F,
) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<AccessibilityUnsubscribeResponse>>,
{
    let previous = {
        let mut guard = slot
            .write()
            .map_err(|_| Error::from_reason("accessibility state-change lock poisoned"))?;
        guard.take()
    };
    match call_fn().await {
        Ok(response) if response.accepted => Ok(()),
        result => {
            let error = match result {
                Ok(_) => {
                    Error::from_reason("Accessibility plugin rejected unsubscribe-state-change")
                }
                Err(error) => Error::from(AccessibilityError::from_reason(&error.reason)),
            };
            if let Some(previous) = previous {
                let mut guard = slot
                    .write()
                    .map_err(|_| Error::from_reason("accessibility state-change lock poisoned"))?;
                if guard.is_none() {
                    *guard = Some(previous);
                }
            }
            Err(error)
        }
    }
}

// ── client ───────────────────────────────────────────────────────────────────────

/// Worker-safe facade for accessibility state queries.
#[derive(Clone)]
pub struct AccessibilityClient {
    bridge: BridgeRuntime,
    app: OpenHarmonyApp,
}

impl AccessibilityClient {
    pub fn new(app: &OpenHarmonyApp) -> Result<Self> {
        Ok(Self {
            bridge: app.bridge()?,
            app: app.clone(),
        })
    }

    async fn call<Request, Response>(&self, action: &str, request: Request) -> Result<Response>
    where
        Request: BridgeNapiType,
        Response: BridgeNapiType,
    {
        self.bridge
            .call_async::<AccessibilityBridgePlugin, Request, Response>(
                action,
                request,
                BridgeCallOptions::default(),
            )
            .await
    }

    /// Returns the system font scale from the ability `Configuration` (default 1.0).
    /// Requires no permission.
    pub async fn get_font_scale(&self) -> Result<f64> {
        let response = self
            .call::<AccessibilityGetFontScaleRequest, AccessibilityGetFontScaleResponse>(
                "get-font-scale",
                AccessibilityGetFontScaleRequest {},
            )
            .await
            .map_err(|e| Error::from(AccessibilityError::from_reason(&e.reason)))?;
        Ok(response.font_scale)
    }

    /// Returns whether a screen reader is currently open.
    ///
    /// OHOS documents `ohos.permission.ACCESSIBILITY` (system_core) for this query; a
    /// third-party denial surfaces as `AccessibilityError::PermissionDenied` rather than
    /// a silent `false`.
    pub async fn is_open_accessibility(&self) -> Result<bool> {
        let response = self
            .call::<AccessibilityIsOpenRequest, AccessibilityIsOpenResponse>(
                "is-open-accessibility",
                AccessibilityIsOpenRequest {},
            )
            .await
            .map_err(|e| Error::from(AccessibilityError::from_reason(&e.reason)))?;
        Ok(response.enabled)
    }

    /// Returns whether touch exploration (touch guide) is enabled.
    pub async fn is_touch_explore_enabled(&self) -> Result<bool> {
        let response = self
            .call::<AccessibilityIsTouchExploreRequest, AccessibilityIsTouchExploreResponse>(
                "is-touch-explore-enabled",
                AccessibilityIsTouchExploreRequest {},
            )
            .await
            .map_err(|e| Error::from(AccessibilityError::from_reason(&e.reason)))?;
        Ok(response.enabled)
    }

    /// Subscribes to screen-reader state changes.
    ///
    /// `handler` runs on the NAPI main thread; keep it cheap (emit into a channel) —
    /// never call back into the bridge or block from inside it. Re-subscribing replaces
    /// the previous handler (the ArkTS side is idempotent).
    pub async fn subscribe_state_change<F>(&self, handler: F) -> Result<()>
    where
        F: Fn(bool) + Send + Sync + 'static,
    {
        // Annotate through the trait-object alias so Arc::clone/ptr_eq below
        // operate on the slot's type (Arc<F> would not coerce at those call sites).
        let handler: StateChangeHandler = Arc::new(handler);
        let plugin = self.plugin()?;
        let previous = {
            let mut slot = plugin
                .state_change_handler
                .write()
                .map_err(|_| Error::from_reason("accessibility state-change lock poisoned"))?;
            slot.replace(Arc::clone(&handler))
        };
        drop(previous);
        match self.issue_subscribe().await {
            Ok(response) if response.accepted => Ok(()),
            result => {
                let error = match result {
                    Ok(_) => {
                        Error::from_reason("Accessibility plugin rejected subscribe-state-change")
                    }
                    Err(error) => error,
                };
                // On failure drop the handler again — a stale slot would receive
                // events from a subscription that never completed. Only clear it
                // while the slot still holds OUR handler: a later subscribe may
                // have already replaced it, and clearing that one would silently
                // kill a live subscription.
                let removed = {
                    let mut slot = plugin.state_change_handler.write().map_err(|_| {
                        Error::from_reason("accessibility state-change lock poisoned")
                    })?;
                    if slot
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &handler))
                    {
                        slot.take()
                    } else {
                        None
                    }
                };
                drop(removed);
                Err(Error::from(AccessibilityError::from_reason(&error.reason)))
            }
        }
    }

    /// Issues the `subscribe-state-change` bridge call without touching the
    /// registered handler slot. Lifecycle reconciliation uses the inbound ready event instead.
    async fn issue_subscribe(&self) -> Result<AccessibilitySubscribeResponse> {
        self.call::<AccessibilitySubscribeRequest, AccessibilitySubscribeResponse>(
            "subscribe-state-change",
            AccessibilitySubscribeRequest {},
        )
        .await
    }

    /// Unsubscribes from screen-reader state changes and drops the handler.
    pub async fn unsubscribe_state_change(&self) -> Result<()> {
        let plugin = self.plugin()?;
        unsubscribe_with(&plugin.state_change_handler, || async {
            self.call::<AccessibilityUnsubscribeRequest, AccessibilityUnsubscribeResponse>(
                "unsubscribe-state-change",
                AccessibilityUnsubscribeRequest {},
            )
            .await
        })
        .await
    }
}

pub trait AccessibilityExt {
    fn accessibility(&self) -> Result<AccessibilityClient>;
}

impl AccessibilityExt for OpenHarmonyApp {
    fn accessibility(&self) -> Result<AccessibilityClient> {
        AccessibilityClient::new(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accessibility_plugin_targets_ability_context() {
        assert_eq!(AccessibilityBridgePlugin::ID, "ohos.accessibility");
        assert_eq!(
            AccessibilityBridgePlugin::REQUIRED_CONTEXTS,
            &[BridgeContextRequirement::Ability]
        );
    }

    #[test]
    fn accessibility_types_have_stable_named_napi_contracts() {
        assert_eq!(
            <AccessibilityGetFontScaleRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.GetFontScaleRequest"
        );
        assert_eq!(
            <AccessibilityGetFontScaleResponse as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.GetFontScaleResponse"
        );
        assert_eq!(
            <AccessibilityIsOpenRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.IsOpenAccessibilityRequest"
        );
        assert_eq!(
            <AccessibilityIsOpenResponse as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.IsOpenAccessibilityResponse"
        );
        assert_eq!(
            <AccessibilityIsTouchExploreRequest as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.IsTouchExploreRequest"
        );
        assert_eq!(
            <AccessibilityIsTouchExploreResponse as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.IsTouchExploreResponse"
        );
        assert_eq!(
            <AccessibilityStateChangedEvent as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.StateChangedEvent"
        );
        assert_eq!(
            <AccessibilityEventAcknowledgement as BridgeNapiType>::TYPE_NAME,
            "ohos.accessibility.EventAcknowledgement"
        );
        assert_eq!(
            AccessibilitySubscriptionsRequest::TYPE_NAME,
            "ohos.accessibility.SubscriptionsRequest"
        );
        assert_eq!(
            AccessibilitySubscriptions::TYPE_NAME,
            "ohos.accessibility.Subscriptions"
        );
    }

    #[test]
    fn ready_snapshot_and_screen_reader_routes_are_instance_owned() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let a = AccessibilityBridgePlugin::default();
        let b = AccessibilityBridgePlugin::default();
        let count = Arc::new(AtomicU64::new(0));
        let counter = count.clone();
        *a.state_change_handler.write().unwrap() = Some(Arc::new(move |_| {
            counter.fetch_add(1, Ordering::Relaxed);
        }));
        assert!(a.subscriptions().unwrap().screen_reader);
        assert!(!b.subscriptions().unwrap().screen_reader);
        b.dispatch_state_change(true).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 0);
        a.dispatch_state_change(true).unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 1);
        assert!(a.subscriptions().unwrap().motion_ids.is_empty());
    }

    #[test]
    fn error_reason_maps_permission_code() {
        let err = AccessibilityError::from_reason(
            "isScreenReaderOpenSync failed: code=201 msg=permission denied",
        );
        assert_eq!(
            err,
            AccessibilityError::PermissionDenied {
                code: 201,
                message: "isScreenReaderOpenSync failed: code=201 msg=permission denied"
                    .to_string()
            }
        );

        let err = AccessibilityError::from_reason(
            "on(screenReaderStateChange) failed: code=9300001 msg=inner error",
        );
        assert!(matches!(
            err,
            AccessibilityError::Unavailable { code: 9300001, .. }
        ));
    }

    #[test]
    fn extract_code_handles_missing_and_negative() {
        assert_eq!(extract_code("no code here"), None);
        assert_eq!(extract_code("failed: code=-1 msg=x"), Some(-1));
        assert_eq!(extract_code("code=201"), Some(201));
    }

    fn block_on_ready<F: std::future::Future>(future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        match future.as_mut().poll(&mut context) {
            std::task::Poll::Ready(output) => output,
            std::task::Poll::Pending => panic!("test future unexpectedly pending"),
        }
    }

    #[test]
    fn failed_unsubscribe_restores_previous_handler() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let slot = RwLock::new(None);
        let fired = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&fired);
        let handler: StateChangeHandler = Arc::new(move |_| {
            flag.store(true, Ordering::Relaxed);
        });
        *slot.write().unwrap() = Some(handler);

        let result = block_on_ready(unsubscribe_with(&slot, || async {
            Err(Error::from_reason("bridge unavailable"))
        }));
        assert!(result.is_err());
        let restored = slot
            .read()
            .unwrap()
            .clone()
            .expect("handler restored after failed call");
        restored(true);
        assert!(fired.load(Ordering::Relaxed));

        let result = block_on_ready(unsubscribe_with(&slot, || async {
            Ok(AccessibilityUnsubscribeResponse { accepted: false })
        }));
        assert!(result.is_err());
        assert!(slot.read().unwrap().is_some());

        let result = block_on_ready(unsubscribe_with(&slot, || async {
            Ok(AccessibilityUnsubscribeResponse { accepted: true })
        }));
        assert!(result.is_ok());
        assert!(slot.read().unwrap().is_none());
    }

    #[test]
    fn failed_unsubscribe_keeps_newer_handler() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let slot = RwLock::new(None);
        let old: StateChangeHandler = Arc::new(|_| {});
        *slot.write().unwrap() = Some(old);
        let new_fired = Arc::new(AtomicBool::new(false));
        let new_flag = Arc::clone(&new_fired);
        let new_handler: StateChangeHandler = Arc::new(move |_| {
            new_flag.store(true, Ordering::Relaxed);
        });

        let result = block_on_ready(unsubscribe_with(&slot, || async {
            *slot.write().unwrap() = Some(new_handler);
            Err(Error::from_reason("bridge unavailable"))
        }));
        assert!(result.is_err());
        let current = slot
            .read()
            .unwrap()
            .clone()
            .expect("newer handler stays registered after failed unsubscribe");
        current(true);
        assert!(new_fired.load(Ordering::Relaxed));
    }
}

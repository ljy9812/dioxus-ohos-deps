//! Worker-safe WebView bridge client and `OpenHarmonyApp` extension trait.

use std::sync::Arc;

use napi_ohos::{Error, Result};
use openharmony_ability::{BridgeCallOptions, BridgeNapiType, BridgeRuntime, OpenHarmonyApp};

use crate::{
    callbacks,
    contracts::{
        WebviewAcknowledgement, WebviewCreateRequest, WebviewCreateResponse,
        WebviewPrintStateEvent, WebviewResolveDownloadRequest, WebviewResolveHttpAuthRequest,
        WebviewResolvePermissionRequest, WebviewResolveSslErrorRequest,
    },
    handle::WebviewHandle,
    js_proxy,
    native::{NativeWebviewSettings, WebviewNativeCreateRequest},
    protocol::{self, WebviewProtocolRequest, WebviewProtocolResponder, WebviewProtocolResponse},
    session::WebviewSessionState,
    WebviewBridgePlugin,
};

/// Worker-safe facade for creating and driving this module's WebViews.
#[derive(Clone)]
pub struct WebviewClient {
    bridge: BridgeRuntime,
    session: Arc<WebviewSessionState>,
}

impl WebviewClient {
    /// Builds a webview client bound to `app`'s bridge session and registered
    /// [`WebviewBridgePlugin`] instance.
    pub fn new(app: &OpenHarmonyApp) -> Result<Self> {
        let plugin = app
            .registered_plugin::<WebviewBridgePlugin>()?
            .ok_or_else(|| Error::from_reason("WebView plugin is not registered"))?;
        app.with_active_bridge_session(|bridge| Self::from_plugin(bridge, &plugin))
    }

    /// Constructs a `WebviewClient` from an existing `BridgeRuntime` and the matching
    /// [`WebviewBridgePlugin`] instance registered for that session.
    pub fn from_plugin(bridge: BridgeRuntime, plugin: &WebviewBridgePlugin) -> Result<Self> {
        if bridge.is_closed() {
            return Err(Error::from_reason("WebView bridge session has been closed"));
        }
        let session = plugin.session();
        session.bind_runtime(&bridge)?;
        Ok(Self { bridge, session })
    }

    pub(crate) fn ensure_active(&self) -> Result<()> {
        if self.bridge.is_closed() {
            return Err(Error::from_reason("WebView bridge session has been closed"));
        }
        self.session.ensure_active()
    }

    pub(crate) fn bridge(&self) -> &BridgeRuntime {
        &self.bridge
    }

    pub(crate) fn session(&self) -> &WebviewSessionState {
        &self.session
    }

    pub(crate) fn session_arc(&self) -> Arc<WebviewSessionState> {
        Arc::clone(&self.session)
    }

    /// Resolves the live process-unique ArkWeb controller tag for `webview_id` in this session.
    pub fn native_tag_for(&self, webview_id: &str) -> Result<String> {
        self.ensure_active()?;
        self.session.native_tag_for(webview_id)
    }

    /// Registers a session-scoped handler for OHOS print-job terminal states
    /// (`succeed`/`fail`/`cancel`/`block`), replacing any previous session handler.
    pub fn set_print_state_handler(
        &self,
        callback: impl Fn(WebviewPrintStateEvent) + Send + Sync + 'static,
    ) -> Result<()> {
        self.ensure_active()?;
        self.session.set_print_state_handler(callback)
    }

    /// Clears the session-scoped print-state handler.
    pub fn clear_print_state_handler(&self) -> Result<()> {
        self.ensure_active()?;
        self.session.clear_print_state_handler()
    }

    /// Creates an ArkTS-owned WebView under a live native attachment target.
    pub async fn create_native(
        &self,
        target_id: u32,
        request: WebviewCreateRequest,
        settings: NativeWebviewSettings,
    ) -> Result<WebviewHandle> {
        self.ensure_active()?;
        if target_id == 0 || request.parent_handle.is_some() || request.window_id.is_some() {
            return Err(Error::from_reason(
                "native WebView requires a target and no ArkTS parent/window override",
            ));
        }
        request.validate()?;
        if request.id != settings.id {
            return Err(Error::from_reason("native settings controller ID mismatch"));
        }
        let id = request.id.clone();
        let response: WebviewCreateResponse =
            create_with_call(&self.session, request, |request| async move {
                self.call(
                    "create-native",
                    WebviewNativeCreateRequest {
                        target_id,
                        webview: request,
                        settings,
                    },
                )
                .await
            })
            .await?;
        if response.id != id {
            return Err(Error::from_reason(
                "WebView plugin returned a mismatched controller ID",
            ));
        }
        Ok(WebviewHandle::new(self.clone(), id))
    }

    /// Creates the WebView described by `request` and returns its handle.
    pub async fn create(&self, request: WebviewCreateRequest) -> Result<WebviewHandle> {
        let request_id = request.id.clone();
        let response: WebviewCreateResponse =
            create_with_call(&self.session, request, |request| async move {
                self.call::<WebviewCreateRequest, WebviewCreateResponse>("create", request)
                    .await
            })
            .await?;
        if response.id != request_id {
            return Err(Error::from_reason(
                "WebView plugin returned a mismatched controller ID",
            ));
        }
        Ok(WebviewHandle::new(self.clone(), response.id))
    }

    /// Creates a WebView using ArkWeb's native keyboard input directly.
    pub async fn create_with_native_keyboard(
        &self,
        request: WebviewCreateRequest,
    ) -> Result<WebviewHandle> {
        self.create(request.native_keyboard(true)).await
    }

    /// Reopens a controller-ID facade for a WebView created in the current session.
    pub fn handle(&self, id: impl Into<String>) -> WebviewHandle {
        WebviewHandle::new(self.clone(), id.into())
    }

    /// Declares a custom-scheme handler by module-local WebView ID within this session.
    pub fn custom_protocol<S, F>(
        &self,
        webview_id: impl Into<String>,
        scheme: S,
        callback: F,
    ) -> Result<()>
    where
        S: AsRef<str>,
        F: Fn(&str, WebviewProtocolRequest, bool) -> Option<WebviewProtocolResponse>
            + Send
            + Sync
            + 'static,
    {
        self.ensure_active()?;
        protocol::bind_custom_protocol_in_session(&self.session, webview_id, scheme, callback)
    }

    /// Async custom-scheme handler variant within this session.
    pub fn custom_protocol_async<S, F>(
        &self,
        webview_id: impl Into<String>,
        scheme: S,
        callback: F,
    ) -> Result<()>
    where
        S: AsRef<str>,
        F: Fn(&str, WebviewProtocolRequest, bool, WebviewProtocolResponder) + Send + Sync + 'static,
    {
        self.ensure_active()?;
        protocol::bind_custom_protocol_async_in_session(&self.session, webview_id, scheme, callback)
    }

    /// Assigns https-scheme protocols to the given WebView for native interception.
    pub async fn register_https_intercept(
        &self,
        webview_id: impl Into<String>,
        protocols: Vec<String>,
    ) -> Result<()> {
        self.ensure_active()?;
        let webview_id = webview_id.into();
        let session = Arc::clone(&self.session);
        if self.bridge.is_main_thread() {
            return protocol::bind_https_intercept(&session, webview_id, protocols);
        }
        self.bridge
            .main_thread()
            .run(move || protocol::bind_https_intercept(&session, webview_id, protocols))
            .await?
    }

    pub async fn resolve_download(&self, request: WebviewResolveDownloadRequest) -> Result<()> {
        self.call::<WebviewResolveDownloadRequest, WebviewAcknowledgement>(
            "resolve-download",
            request,
        )
        .await?
        .ensure()
    }

    pub async fn resolve_permission_request(
        &self,
        request: WebviewResolvePermissionRequest,
    ) -> Result<()> {
        self.call::<WebviewResolvePermissionRequest, WebviewAcknowledgement>(
            "resolve-permission-request",
            request,
        )
        .await?
        .ensure()
    }

    pub async fn resolve_http_auth(&self, request: WebviewResolveHttpAuthRequest) -> Result<()> {
        self.call::<WebviewResolveHttpAuthRequest, WebviewAcknowledgement>(
            "resolve-http-auth",
            request,
        )
        .await?
        .ensure()
    }

    pub async fn resolve_ssl_error(&self, request: WebviewResolveSslErrorRequest) -> Result<()> {
        self.call::<WebviewResolveSslErrorRequest, WebviewAcknowledgement>(
            "resolve-ssl-error",
            request,
        )
        .await?
        .ensure()
    }

    /// Removes the callback bundle registered for `webview_id` in this session.
    pub fn remove_callbacks(&self, webview_id: &str) -> Result<bool> {
        self.ensure_active()?;
        callbacks::remove(&self.session, webview_id)
    }

    /// Drops queued JavaScript proxy declarations for `webview_id` in this session.
    pub fn remove_proxy_declarations(&self, webview_id: &str) -> Result<usize> {
        self.ensure_active()?;
        js_proxy::remove_declarations(&self.session, webview_id)
    }

    /// Drops per-WebView protocol handler declarations for `webview_id` in this session.
    pub fn remove_protocol_declarations(&self, webview_id: &str) -> Result<usize> {
        self.ensure_active()?;
        protocol::remove_declarations(&self.session, webview_id)
    }

    /// Rolls back callbacks, JS proxy declarations, and per-WebView protocol declarations
    /// staged before a failed `create` in this session.
    pub fn rollback_registrations(&self, webview_id: &str) -> Result<()> {
        self.ensure_active()?;
        rollback_registrations_in(&self.session, webview_id)
    }

    pub(crate) async fn call<Request, Response>(
        &self,
        action: &str,
        request: Request,
    ) -> Result<Response>
    where
        Request: BridgeNapiType,
        Response: BridgeNapiType,
    {
        self.call_with_options(action, request, BridgeCallOptions::default())
            .await
    }

    pub(crate) async fn call_with_options<Request, Response>(
        &self,
        action: &str,
        request: Request,
        options: BridgeCallOptions,
    ) -> Result<Response>
    where
        Request: BridgeNapiType,
        Response: BridgeNapiType,
    {
        self.ensure_active()?;
        self.bridge
            .call_async::<WebviewBridgePlugin, Request, Response>(action, request, options)
            .await
    }
}

/// Rolls back callbacks, JS proxy declarations, and per-WebView protocol declarations
/// staged for `webview_id` in `session`.
pub(crate) fn rollback_registrations_in(
    session: &WebviewSessionState,
    webview_id: &str,
) -> Result<()> {
    session.ensure_active()?;
    let callbacks_removed = callbacks::remove(session, webview_id)?;
    let proxies_dropped = js_proxy::remove_declarations(session, webview_id)?;
    let schemes_dropped = protocol::remove_declarations(session, webview_id)?;
    openharmony_ability::debug!(
        "[webview] rolled back registrations for failed create of '{}': \
         callbacks={}, proxy declarations={}, protocol schemes={}",
        webview_id,
        callbacks_removed,
        proxies_dropped,
        schemes_dropped
    );
    Ok(())
}

/// Stages per-WebView registrations, then invokes `call_fn` to create the controller.
///
/// When `call_fn` fails, the registrations staged before the call are rolled back.
/// A rollback failure is logged and does not mask the original creation error.
pub(crate) async fn create_with_call<F, Fut>(
    session: &Arc<WebviewSessionState>,
    mut request: WebviewCreateRequest,
    call_fn: F,
) -> Result<WebviewCreateResponse>
where
    F: FnOnce(WebviewCreateRequest) -> Fut,
    Fut: std::future::Future<Output = Result<WebviewCreateResponse>>,
{
    session.ensure_active()?;
    request.validate()?;
    if let Some(protocols) = request.https_intercept_protocol_list.clone() {
        protocol::record_https_intercept(session, &request.id, protocols)?;
    }
    request.event_options = callbacks::options_for(session, &request.id)?;
    let request_id = request.id.clone();
    match call_fn(request).await {
        Ok(response) => Ok(response),
        Err(error) => {
            if let Err(rollback_error) = rollback_registrations_in(session, &request_id) {
                openharmony_ability::warn!(
                    "[webview] rollback after failed create of '{}' failed: {}",
                    request_id,
                    rollback_error
                );
            }
            Err(error)
        }
    }
}

pub(crate) fn snapshot_call_options() -> BridgeCallOptions {
    BridgeCallOptions::default().with_timeout_ms(60_000)
}

pub(crate) fn async_script_call_options(js_timeout_ms: u32) -> BridgeCallOptions {
    BridgeCallOptions::default().with_timeout_ms(js_timeout_ms.saturating_add(5_000))
}

/// Extension trait that adds [`WebviewClient`] access to the app handle.
pub trait WebviewExt {
    /// Returns the webview client bound to this app's bridge session.
    fn webview(&self) -> Result<WebviewClient>;
}

impl WebviewExt for OpenHarmonyApp {
    fn webview(&self) -> Result<WebviewClient> {
        WebviewClient::new(self)
    }
}

#[cfg(test)]
mod tests {
    use std::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};

    use super::*;
    use crate::{callbacks::WebviewCallbacks, WebviewJavascriptProxyBuilder};

    fn block_on_ready<F: std::future::Future>(future: F) -> F::Output {
        fn raw_waker() -> RawWaker {
            unsafe fn clone(_: *const ()) -> RawWaker {
                raw_waker()
            }
            unsafe fn noop(_: *const ()) {}
            static VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        // SAFETY: the vtable callbacks ignore the null data pointer and only clone or drop it.
        let waker = unsafe { Waker::from_raw(raw_waker()) };
        let mut context = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        match future.as_mut().poll(&mut context) {
            Poll::Ready(output) => output,
            Poll::Pending => panic!("test future unexpectedly pending"),
        }
    }

    fn stage_registrations(session: &Arc<WebviewSessionState>, id: &str) {
        session
            .callbacks
            .write()
            .unwrap()
            .insert(id.to_owned(), WebviewCallbacks::default());
        WebviewJavascriptProxyBuilder::new(id, "bridge")
            .add_method("ping", |_, _| {})
            .build_in_session(session)
            .unwrap();
        protocol::stage_test_declaration(session, id, "app").unwrap();
    }

    fn request_with_https_intercept(id: &str) -> WebviewCreateRequest {
        let mut request = WebviewCreateRequest::new(id).url("https://example.com");
        request.https_intercept_protocol_list = Some(vec!["asset".to_owned()]);
        request
    }

    #[test]
    fn create_failure_rolls_back_registrations() {
        let session = Arc::new(WebviewSessionState::default());
        stage_registrations(&session, "web");
        let request = request_with_https_intercept("web");

        let result = block_on_ready(create_with_call(&session, request, |_request| {
            std::future::ready(Err(Error::from_reason("create failed")))
        }));

        let error = result.expect_err("create call failure must propagate");
        assert!(error.to_string().contains("create failed"));
        assert!(
            session.callbacks.read().unwrap().get("web").is_none(),
            "callbacks must be rolled back"
        );
        assert_eq!(
            js_proxy::remove_declarations(&session, "web").unwrap(),
            0,
            "proxy declarations must be rolled back"
        );
        assert_eq!(
            protocol::remove_declarations(&session, "web").unwrap(),
            0,
            "protocol declarations must be rolled back"
        );
        assert!(
            !protocol::https_intercept_recorded(&session, "web"),
            "https intercept assignment must be rolled back"
        );
    }

    #[test]
    fn create_success_keeps_registrations() {
        let session = Arc::new(WebviewSessionState::default());
        stage_registrations(&session, "web");
        let request = request_with_https_intercept("web");

        let response = block_on_ready(create_with_call(&session, request, |request| {
            std::future::ready(Ok(WebviewCreateResponse { id: request.id }))
        }))
        .expect("create call success must propagate");

        assert_eq!(response.id, "web");
        assert!(session.callbacks.read().unwrap().contains_key("web"));
        assert!(
            protocol::https_intercept_recorded(&session, "web"),
            "https intercept assignment must be kept"
        );
        assert_eq!(
            js_proxy::remove_declarations(&session, "web").unwrap(),
            1,
            "proxy declarations must be kept"
        );
        assert_eq!(
            protocol::remove_declarations(&session, "web").unwrap(),
            1,
            "protocol declarations must be kept"
        );
    }
}

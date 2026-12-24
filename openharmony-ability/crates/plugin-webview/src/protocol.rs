//! Native custom-protocol support owned by the WebView plugin.
//!
//! Process-global ArkWeb scheme declarations (`WebviewProtocol::register`) are collected before
//! `WebviewController.initializeWebEngine()` and flushed during `before-engine-init`.
//! Per-WebView custom-protocol handlers, attached tags, and https-intercept assignments are
//! session-scoped on [`WebviewSessionState`] and cleared on session teardown.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, Mutex, Weak},
};

use http::{HeaderName, HeaderValue, Request, Response};
use napi_ohos::{Error, Result};
use ohos_web_binding::{ArkWebResponse, CustomProtocol, CustomProtocolHandler, NetError, Web};
use openharmony_ability::OpenHarmonyApp;

use crate::{
    callbacks,
    contracts::{WebviewHttpsInterceptRequest, WebviewHttpsInterceptResponse},
    session::WebviewSessionState,
};

const HTTPS_INTERCEPT_SCHEME: &str = "https";

type NativeResponse = Response<Cow<'static, [u8]>>;
type NativeRequest = Request<Vec<u8>>;
type Responder = Box<dyn FnOnce(NativeResponse)>;
type ProtocolCallback = Arc<
    dyn Fn(&str, WebviewProtocolRequest, bool, WebviewProtocolResponder) + Send + Sync + 'static,
>;

#[derive(Clone)]
struct ProtocolDeclaration {
    scheme: String,
    callback: ProtocolCallback,
}

/// Process-global ArkWeb scheme registration state (required before `initializeWebEngine()`).
#[derive(Default)]
struct EngineSchemeState {
    schemes: BTreeMap<String, u32>,
    sealed: bool,
    flushed: bool,
    engine_initialized: bool,
}

static ENGINE_SCHEMES: LazyLock<Mutex<EngineSchemeState>> =
    LazyLock::new(|| Mutex::new(EngineSchemeState::default()));

/// Session-scoped per-WebView protocol handlers and controller-generation bookkeeping.
#[derive(Default)]
pub(crate) struct SessionProtocolState {
    declarations: BTreeMap<String, BTreeMap<String, ProtocolDeclaration>>,
    attached_webviews: BTreeMap<String, String>,
    installing_schemes: BTreeMap<String, BTreeSet<String>>,
    installed_schemes: BTreeMap<String, BTreeSet<String>>,
    https_intercepts: BTreeMap<String, BTreeSet<String>>,
}

/// ArkWeb scheme flags re-exported under the WebView plugin API.
pub use ohos_web_binding::CustomProtocolOption as WebviewProtocolOptions;

/// Registers a named custom-scheme declaration before ArkTS initializes the Web engine.
pub struct WebviewProtocol;

impl WebviewProtocol {
    /// Declares `scheme` with ArkWeb's process-global custom-protocol options.
    ///
    /// Idempotent: registering the same `scheme` again with identical options
    /// returns `Ok(())` without a second native registration. Registering the
    /// same `scheme` with different options returns an explicit error
    /// ("already registered with different options"), as does registering a new
    /// scheme after the engine was initialized, sealed, or flushed.
    pub fn register(scheme: impl AsRef<str>, options: WebviewProtocolOptions) -> Result<()> {
        let scheme = scheme.as_ref();
        validate_scheme(scheme)?;

        let mut state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        let options_bits = options.bits();
        if !scheme_registration_needed(&state, scheme, options_bits)? {
            return Ok(());
        }

        CustomProtocol::add_protocol_with_option(scheme, options);
        state.schemes.insert(scheme.to_owned(), options_bits);
        Ok(())
    }

    pub(crate) fn flush_before_engine_init() -> Result<()> {
        let mut state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        if state.engine_initialized || state.flushed {
            return Ok(());
        }
        if !state.sealed {
            return Err(Error::from_reason(
                "WebView scheme declarations must be sealed before platform registration",
            ));
        }
        CustomProtocol::register();
        state.flushed = true;
        Ok(())
    }

    pub(crate) fn seal_before_engine_init() -> Result<()> {
        let mut state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        state.sealed = true;
        Ok(())
    }

    pub(crate) fn validate_process_schemes(registered_schemes: &[(String, u32)]) -> Result<()> {
        let state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        ensure_schemes_registered(&state, registered_schemes)
    }

    pub(crate) fn mark_engine_initialized(registered_schemes: &[(String, u32)]) -> Result<()> {
        let mut state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        ensure_schemes_registered(&state, registered_schemes)?;
        if state.engine_initialized {
            return Ok(());
        }
        state.sealed = true;
        state.flushed = true;
        state.engine_initialized = true;
        Ok(())
    }

    pub(crate) fn declared_schemes() -> Result<Vec<(String, u32)>> {
        let state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        Ok(state
            .schemes
            .iter()
            .map(|(scheme, options)| (scheme.clone(), *options))
            .collect())
    }

    pub(crate) fn is_engine_initialized() -> Result<bool> {
        let state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        Ok(state.engine_initialized)
    }

    fn require_declared(scheme: &str) -> Result<()> {
        validate_scheme(scheme)?;
        let state = ENGINE_SCHEMES
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView engine scheme state"))?;
        if !state.schemes.contains_key(scheme) {
            return Err(Error::from_reason(format!(
                "WebView scheme '{scheme}' was not declared with WebviewProtocol::register"
            )));
        }
        Ok(())
    }
}

fn ensure_schemes_registered(
    state: &EngineSchemeState,
    registered_schemes: &[(String, u32)],
) -> Result<()> {
    for (scheme, options) in &state.schemes {
        if registered_schemes
            .iter()
            .any(|(registered, registered_options)| {
                registered == scheme && registered_options == options
            })
        {
            continue;
        }
        return Err(Error::from_reason(format!(
            "WebView scheme '{scheme}' from this native module was not registered with matching options before the process-global engine initialized"
        )));
    }
    Ok(())
}

fn scheme_registration_needed(
    state: &EngineSchemeState,
    scheme: &str,
    options_bits: u32,
) -> Result<bool> {
    if let Some(existing) = state.schemes.get(scheme) {
        if *existing != options_bits {
            return Err(Error::from_reason(format!(
                "WebView scheme '{scheme}' was already registered with different options"
            )));
        }
        return Ok(false);
    }
    if state.engine_initialized {
        return Err(Error::from_reason(format!(
            "WebView scheme '{scheme}' must be registered before Web engine initialization"
        )));
    }
    if state.sealed || state.flushed {
        return Err(Error::from_reason(format!(
            "WebView scheme '{scheme}' must be registered before WebviewBridgePlugin begins Web engine initialization"
        )));
    }
    Ok(true)
}

/// An HTTP-style request delivered for a custom WebView scheme.
pub type WebviewProtocolRequest = NativeRequest;

/// An HTTP-style response consumed by a custom WebView scheme.
pub type WebviewProtocolResponse = NativeResponse;

/// One-shot responder for a custom-scheme request.
pub struct WebviewProtocolResponder {
    responder: Option<Responder>,
    shared: Option<SharedResourceHandle>,
}

// SAFETY: `Responder` only moves into the single thread that completes the request;
// any captured handle state is synchronized behind `SharedResourceHandle`.
unsafe impl Send for WebviewProtocolResponder {}

impl WebviewProtocolResponder {
    pub fn respond<T: Into<Cow<'static, [u8]>>>(mut self, response: Response<T>) {
        let (parts, body) = response.into_parts();
        if let Some(responder) = self.responder.take() {
            responder(Response::from_parts(parts, body.into()));
        }
        self.shared = None;
    }
}

impl Drop for WebviewProtocolResponder {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.take() {
            abort_shared_resource_handle(&shared);
        }
    }
}

struct SharedResourceHandleState {
    handle: Option<ohos_web_binding::ResourceHandle>,
    completed: bool,
    stop_pending: bool,
}

// SAFETY: Synchronized behind `Mutex` and transitioned atomically between completion and `on_request_stop`.
unsafe impl Send for SharedResourceHandleState {}

impl SharedResourceHandleState {
    fn begin_completion(&mut self) -> Option<ohos_web_binding::ResourceHandle> {
        if self.completed || self.stop_pending {
            return None;
        }
        self.completed = true;
        self.handle.take()
    }

    fn finish_completion(
        &mut self,
        handle: ohos_web_binding::ResourceHandle,
    ) -> Option<ohos_web_binding::ResourceHandle> {
        if self.stop_pending {
            return Some(handle);
        }
        self.handle = Some(handle);
        None
    }

    fn take_on_stop(&mut self) -> Option<ohos_web_binding::ResourceHandle> {
        self.completed = true;
        self.stop_pending = true;
        self.handle.take()
    }
}

type SharedResourceHandle = Arc<Mutex<SharedResourceHandleState>>;

#[cfg(target_env = "ohos")]
unsafe extern "C" {
    fn OH_ArkWebResourceRequest_Destroy(request: *const core::ffi::c_void) -> i32;
}

/// Declares a custom-scheme handler on the `WebviewBridgePlugin` registered on `app`.
pub fn bind_custom_protocol<S, F>(
    app: &OpenHarmonyApp,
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
    let session = WebviewSessionState::from_app(app)?;
    bind_custom_protocol_in_session(&session, webview_id, scheme, callback)
}

/// Asynchronous custom-scheme variant bound to the `WebviewBridgePlugin` registered on `app`.
pub fn bind_custom_protocol_async<S, F>(
    app: &OpenHarmonyApp,
    webview_id: impl Into<String>,
    scheme: S,
    callback: F,
) -> Result<()>
where
    S: AsRef<str>,
    F: Fn(&str, WebviewProtocolRequest, bool, WebviewProtocolResponder) + Send + Sync + 'static,
{
    let session = WebviewSessionState::from_app(app)?;
    bind_custom_protocol_async_in_session(&session, webview_id, scheme, callback)
}

pub(crate) fn bind_custom_protocol_in_session<S, F>(
    session: &Arc<WebviewSessionState>,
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
    bind_custom_protocol_async_in_session(
        session,
        webview_id,
        scheme,
        move |url, request, is_main_frame, responder| match callback(url, request, is_main_frame) {
            Some(response) => responder.respond(response),
            None => responder.respond(not_found_response()),
        },
    )
}

pub(crate) fn bind_custom_protocol_async_in_session<S, F>(
    session: &Arc<WebviewSessionState>,
    webview_id: impl Into<String>,
    scheme: S,
    callback: F,
) -> Result<()>
where
    S: AsRef<str>,
    F: Fn(&str, WebviewProtocolRequest, bool, WebviewProtocolResponder) + Send + Sync + 'static,
{
    bind_custom_protocol_async_in_session_with(
        session,
        webview_id,
        scheme,
        callback,
        install_and_record,
    )
}

/// Testable seam for [`bind_custom_protocol_async_in_session`] with an injected
/// native install step, so rollback on install failure can be exercised on host.
pub(crate) fn bind_custom_protocol_async_in_session_with<S, F, I>(
    session: &Arc<WebviewSessionState>,
    webview_id: impl Into<String>,
    scheme: S,
    callback: F,
    install: I,
) -> Result<()>
where
    S: AsRef<str>,
    F: Fn(&str, WebviewProtocolRequest, bool, WebviewProtocolResponder) + Send + Sync + 'static,
    I: FnOnce(&Arc<WebviewSessionState>, &str, &str, &str) -> Result<()>,
{
    let webview_id = webview_id.into();
    let scheme = scheme.as_ref().to_owned();
    validate_webview_id(&webview_id)?;
    WebviewProtocol::require_declared(&scheme)?;

    let declaration = ProtocolDeclaration {
        scheme: scheme.clone(),
        callback: Arc::new(callback),
    };
    let (install_target, previous) =
        record_declaration_and_reserve(session, &webview_id, declaration)?;

    if let Some(native_tag) = install_target {
        if let Err(error) = install(session, &webview_id, &native_tag, &scheme) {
            match session.protocols.lock() {
                Ok(mut state) => {
                    restore_declaration_entry(
                        &mut state.declarations,
                        &webview_id,
                        &scheme,
                        previous,
                    );
                }
                Err(_) => {
                    openharmony_ability::warn!(
                        "[webview] failed to lock protocol state to roll back declaration for '{scheme}'"
                    );
                }
            }
            return Err(error);
        }
    }
    Ok(())
}

/// Inserts a declaration, returning the declaration it replaced (if any).
pub(crate) fn record_declaration_entry<D>(
    declarations: &mut BTreeMap<String, BTreeMap<String, D>>,
    webview_id: &str,
    scheme: &str,
    declaration: D,
) -> Option<D> {
    declarations
        .entry(webview_id.to_owned())
        .or_default()
        .insert(scheme.to_owned(), declaration)
}

/// Restores a declaration entry after a failed install: puts the previous
/// declaration back when present, otherwise removes the newly inserted entry.
pub(crate) fn restore_declaration_entry<D>(
    declarations: &mut BTreeMap<String, BTreeMap<String, D>>,
    webview_id: &str,
    scheme: &str,
    previous: Option<D>,
) {
    match previous {
        Some(previous) => {
            declarations
                .entry(webview_id.to_owned())
                .or_default()
                .insert(scheme.to_owned(), previous);
        }
        None => {
            remove_declaration_entry(declarations, webview_id, scheme);
        }
    }
}

/// Removes a single declaration entry, returning it when present.
pub(crate) fn remove_declaration_entry<D>(
    declarations: &mut BTreeMap<String, BTreeMap<String, D>>,
    webview_id: &str,
    scheme: &str,
) -> Option<D> {
    let removed = declarations
        .get_mut(webview_id)
        .and_then(|schemes| schemes.remove(scheme));
    if declarations
        .get(webview_id)
        .is_some_and(|schemes| schemes.is_empty())
    {
        declarations.remove(webview_id);
    }
    removed
}

fn record_declaration_and_reserve(
    session: &WebviewSessionState,
    webview_id: &str,
    declaration: ProtocolDeclaration,
) -> Result<(Option<String>, Option<ProtocolDeclaration>)> {
    let mut state = session
        .protocols
        .lock()
        .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
    session.ensure_active()?;
    let scheme = declaration.scheme.clone();
    let previous =
        record_declaration_entry(&mut state.declarations, webview_id, &scheme, declaration);
    let native_tag = state.attached_webviews.get(webview_id).cloned();
    let install_target =
        native_tag.filter(|native_tag| reserve_installation(&mut state, native_tag, &scheme));
    Ok((install_target, previous))
}

/// Test seam: records a custom-scheme declaration without requiring process-wide
/// engine registration or a native attachment.
#[cfg(test)]
pub(crate) fn stage_test_declaration(
    session: &WebviewSessionState,
    webview_id: &str,
    scheme: &str,
) -> Result<()> {
    let declaration = ProtocolDeclaration {
        scheme: scheme.to_owned(),
        callback: Arc::new(|_, _, _, _| {}),
    };
    let mut state = session
        .protocols
        .lock()
        .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
    record_declaration_entry(&mut state.declarations, webview_id, scheme, declaration);
    Ok(())
}

/// Records https-scheme protocol assignments for `webview_id` without touching an
/// already-attached controller.
pub(crate) fn record_https_intercept(
    session: &WebviewSessionState,
    webview_id: &str,
    protocols: Vec<String>,
) -> Result<()> {
    validate_webview_id(webview_id)?;
    let mut accepted = BTreeSet::new();
    for protocol in protocols {
        accepted.insert(normalize_https_protocol(&protocol)?);
    }
    if accepted.is_empty() {
        return Ok(());
    }
    let mut state = session
        .protocols
        .lock()
        .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
    session.ensure_active()?;
    state
        .https_intercepts
        .entry(webview_id.to_owned())
        .or_default()
        .extend(accepted);
    Ok(())
}

/// Assigns https-scheme protocols to a WebView for native interception within `session`.
pub(crate) fn bind_https_intercept(
    session: &Arc<WebviewSessionState>,
    webview_id: impl Into<String>,
    protocols: Vec<String>,
) -> Result<()> {
    session.ensure_active()?;
    let webview_id = webview_id.into();
    record_https_intercept(session, &webview_id, protocols)?;
    let install_target = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
        session.ensure_active()?;
        if state
            .https_intercepts
            .get(&webview_id)
            .is_none_or(|protocols| protocols.is_empty())
        {
            return Ok(());
        }
        let native_tag = state.attached_webviews.get(&webview_id).cloned();
        native_tag.filter(|native_tag| {
            reserve_installation(&mut state, native_tag, HTTPS_INTERCEPT_SCHEME)
        })
    };
    if let Some(native_tag) = install_target {
        install_https_and_record(session, &webview_id, &native_tag)?;
    }
    Ok(())
}

/// Flushes queued handlers for a controller whose ArkTS Web component has attached.
pub(crate) fn on_controller_attached(
    session: &Arc<WebviewSessionState>,
    webview_id: &str,
    native_tag: &str,
) -> Result<()> {
    validate_webview_id(webview_id)?;
    validate_webview_id(native_tag)?;
    if !WebviewProtocol::is_engine_initialized()? {
        return Err(Error::from_reason(
            "WebView custom protocol handler cannot attach before Web engine initialization",
        ));
    }
    let (retired_previous_tag, declarations, install_https) = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
        let previous_tag = state
            .attached_webviews
            .insert(webview_id.to_owned(), native_tag.to_owned());
        let retired_previous_tag = previous_tag
            .filter(|previous| previous != native_tag)
            .filter(|previous| {
                let had_installing = state.installing_schemes.remove(previous).is_some();
                let had_installed = state.installed_schemes.remove(previous).is_some();
                had_installing || had_installed
            });
        let declared = state
            .declarations
            .get(webview_id)
            .map(|declarations| declarations.values().cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let install_https = state
            .https_intercepts
            .get(webview_id)
            .is_some_and(|protocols| !protocols.is_empty())
            && reserve_installation(&mut state, native_tag, HTTPS_INTERCEPT_SCHEME);
        (
            retired_previous_tag,
            declared
                .into_iter()
                .filter(|declaration| {
                    reserve_installation(&mut state, native_tag, &declaration.scheme)
                })
                .collect::<Vec<_>>(),
            install_https,
        )
    };

    if let Some(previous_tag) = retired_previous_tag {
        if let Err(error) = clear_tag_scheme_handlers(&previous_tag) {
            openharmony_ability::warn!(
                "[webview] failed to clear retired scheme handlers: {error}"
            );
        }
    }

    for declaration in declarations {
        install_and_record(session, webview_id, native_tag, &declaration.scheme)?;
    }
    if install_https {
        install_https_and_record(session, webview_id, native_tag)?;
    }
    Ok(())
}

/// Marks a controller detached within `session`.
pub(crate) fn on_controller_removed(
    session: &WebviewSessionState,
    webview_id: &str,
    native_tag: &str,
) -> Result<()> {
    let should_clear = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
        if state.attached_webviews.get(webview_id).map(String::as_str) != Some(native_tag) {
            return Ok(());
        }
        state.attached_webviews.remove(webview_id);
        let had_installing = state.installing_schemes.remove(native_tag).is_some();
        let had_installed = state.installed_schemes.remove(native_tag).is_some();
        had_installing || had_installed
    };
    if should_clear {
        if let Err(error) = clear_tag_scheme_handlers(native_tag) {
            openharmony_ability::warn!(
                "[webview] failed to clear detached scheme handlers: {error}"
            );
        }
    }
    Ok(())
}

/// Clears controller-generation state at component detachment (`UiContextDestroyed`).
pub(crate) fn clear_attached(session: &WebviewSessionState) -> Result<()> {
    let retired_tags = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to clear WebView protocol controller state"))?;
        drain_handler_tags(&mut state)
    };
    clear_tags(retired_tags)
}

/// Clears all per-session protocol handlers when the Ability session ends (`AbilityDestroyed`).
pub(crate) fn clear_all(session: &WebviewSessionState) -> Result<()> {
    let retired_tags = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to clear WebView protocol state"))?;
        let tags = drain_handler_tags(&mut state);
        state.declarations.clear();
        state.https_intercepts.clear();
        tags
    };
    clear_tags(retired_tags)
}

/// Clears every tag's scheme handlers, aggregating failures while still
/// attempting the remaining tags.
fn clear_tags(tags: impl IntoIterator<Item = String>) -> Result<()> {
    clear_tags_with(tags, clear_tag_scheme_handlers)
}

fn clear_tags_with<F>(tags: impl IntoIterator<Item = String>, mut clear: F) -> Result<()>
where
    F: FnMut(&str) -> Result<()>,
{
    let mut first_error = None;
    for tag in tags {
        if let Err(error) = clear(&tag) {
            if first_error.is_none() {
                first_error = Some(error);
            }
        }
    }
    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn drain_handler_tags(state: &mut SessionProtocolState) -> BTreeSet<String> {
    let mut retired = BTreeSet::new();
    retired.extend(state.installed_schemes.keys().cloned());
    retired.extend(state.installing_schemes.keys().cloned());
    state.attached_webviews.clear();
    state.installing_schemes.clear();
    state.installed_schemes.clear();
    retired
}

/// Clears all custom-scheme handlers attached to `native_tag`, surfacing
/// platform errors instead of discarding them.
fn clear_tag_scheme_handlers(native_tag: &str) -> Result<()> {
    clear_tag_scheme_handlers_with(native_tag, |tag| {
        #[cfg(target_env = "ohos")]
        {
            Web::new(tag.to_owned())
                .clear_scheme_handlers()
                .map_err(|error| {
                    Error::from_reason(format!(
                        "Failed to clear WebView scheme handlers for '{tag}': {error}"
                    ))
                })
        }
        #[cfg(not(target_env = "ohos"))]
        {
            let _ = tag;
            Ok(())
        }
    })
}

/// Testable seam for [`clear_tag_scheme_handlers`] with an injected clear fn.
pub(crate) fn clear_tag_scheme_handlers_with<F>(native_tag: &str, clear: F) -> Result<()>
where
    F: FnOnce(&str) -> Result<()>,
{
    clear(native_tag)
}

/// Drops per-WebView protocol handler declarations and https-scheme assignments for `webview_id`.
#[cfg(test)]
pub(crate) fn https_intercept_recorded(session: &WebviewSessionState, webview_id: &str) -> bool {
    session
        .protocols
        .lock()
        .map(|state| state.https_intercepts.contains_key(webview_id))
        .unwrap_or(false)
}

pub(crate) fn remove_declarations(
    session: &WebviewSessionState,
    webview_id: &str,
) -> Result<usize> {
    let mut state = session
        .protocols
        .lock()
        .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
    session.ensure_active()?;
    state.https_intercepts.remove(webview_id);
    let dropped = state
        .declarations
        .remove(webview_id)
        .map(|schemes| schemes.len())
        .unwrap_or(0);
    Ok(dropped)
}

fn reserve_installation(state: &mut SessionProtocolState, native_tag: &str, scheme: &str) -> bool {
    if state
        .installed_schemes
        .get(native_tag)
        .is_some_and(|schemes| schemes.contains(scheme))
        || state
            .installing_schemes
            .get(native_tag)
            .is_some_and(|schemes| schemes.contains(scheme))
    {
        return false;
    }
    state
        .installing_schemes
        .entry(native_tag.to_owned())
        .or_default()
        .insert(scheme.to_owned())
}

fn install_and_record(
    session: &Arc<WebviewSessionState>,
    webview_id: &str,
    native_tag: &str,
    scheme: &str,
) -> Result<()> {
    match install_declaration(session, webview_id, native_tag, scheme) {
        Ok(()) => finish_installation(session, webview_id, native_tag, scheme, true),
        Err(error) => {
            let _ = finish_installation(session, webview_id, native_tag, scheme, false);
            Err(error)
        }
    }
}

fn finish_installation(
    session: &WebviewSessionState,
    webview_id: &str,
    native_tag: &str,
    scheme: &str,
    installed: bool,
) -> Result<()> {
    let stale_installed = {
        let mut state = session
            .protocols
            .lock()
            .map_err(|_| Error::from_reason("Failed to lock WebView protocol state"))?;
        let remove_installing_entry = state
            .installing_schemes
            .get_mut(native_tag)
            .map(|schemes| {
                schemes.remove(scheme);
                schemes.is_empty()
            })
            .unwrap_or(false);
        if remove_installing_entry {
            state.installing_schemes.remove(native_tag);
        }
        if installed {
            if state.attached_webviews.get(webview_id).map(String::as_str) == Some(native_tag) {
                state
                    .installed_schemes
                    .entry(native_tag.to_owned())
                    .or_default()
                    .insert(scheme.to_owned());
                false
            } else {
                true
            }
        } else {
            false
        }
    };
    if stale_installed {
        if let Err(error) = clear_tag_scheme_handlers(native_tag) {
            openharmony_ability::warn!(
                "[webview] failed to clear stale scheme handlers for tag '{native_tag}': {error}"
            );
        }
    }
    Ok(())
}

fn resolve_protocol_callback(
    weak_session: &Weak<WebviewSessionState>,
    webview_id: &str,
    native_tag: &str,
    scheme: &str,
) -> Option<ProtocolCallback> {
    let session = weak_session.upgrade()?;
    if session.is_retired() {
        return None;
    }
    let state = session.protocols.lock().ok()?;
    if state.attached_webviews.get(webview_id).map(String::as_str) != Some(native_tag) {
        return None;
    }
    state
        .declarations
        .get(webview_id)
        .and_then(|schemes| schemes.get(scheme))
        .map(|declaration| Arc::clone(&declaration.callback))
}

// `ohos-web-binding` intentionally leaks the thin `CustomProtocolHandler` allocation because
// `OH_ArkWeb_ClearSchemeHandlers` has no IO-thread drain callback for concurrent IO-thread
// dispatch; capturing only `Weak<WebviewSessionState>`, tag identifiers, and the zero-sized
// `handle_request_stop` fn item guarantees zero session, callback, or request-table retention.
fn install_declaration(
    session: &Arc<WebviewSessionState>,
    webview_id: &str,
    native_tag: &str,
    scheme: &str,
) -> Result<()> {
    let weak_session = Arc::downgrade(session);
    let webview_id = webview_id.to_owned();
    let native_tag_owned = native_tag.to_owned();
    let scheme_owned = scheme.to_owned();
    let handler = CustomProtocolHandler::new();
    handler.on_request_start(move |request, request_handle| {
        let Some(callback) =
            resolve_protocol_callback(&weak_session, &webview_id, &native_tag_owned, &scheme_owned)
        else {
            return false;
        };
        let url = request.url();
        let method = request.method().as_str().to_owned();
        let headers = request.headers();
        let is_main_frame = request.is_main_frame();
        let body_stream = request.http_body_stream();

        let shared = new_shared_resource_handle(request_handle);
        if !attach_request_handle(&request, &shared) {
            return false;
        }

        if let Some(body) = body_stream {
            drop(callback);
            let weak_session = Weak::clone(&weak_session);
            let webview_id = webview_id.clone();
            let native_tag = native_tag_owned.clone();
            let scheme = scheme_owned.clone();
            body.read_to_end(move |body| {
                let Some(callback) =
                    resolve_protocol_callback(&weak_session, &webview_id, &native_tag, &scheme)
                else {
                    abort_shared_resource_handle(&shared);
                    return;
                };
                let responder = responder_for(shared);
                let body = match body {
                    Ok(body) => body,
                    Err(_) => {
                        responder.respond(invalid_request_response());
                        return;
                    }
                };
                match build_request(&method, &url, headers.iter(), body) {
                    Ok(native_request) => callback(&url, native_request, is_main_frame, responder),
                    Err(_) => responder.respond(invalid_request_response()),
                }
            });
        } else {
            let responder = responder_for(shared);
            match build_request(&method, &url, headers.iter(), Vec::new()) {
                Ok(native_request) => callback(&url, native_request, is_main_frame, responder),
                Err(_) => responder.respond(invalid_request_response()),
            }
        }
        true
    });
    handler.on_request_stop(handle_request_stop);

    let attached = Web::new(native_tag.to_owned())
        .custom_protocol(scheme.to_owned(), handler)
        .map_err(|error| {
            Error::from_reason(format!("Failed to bind WebView custom protocol: {error}"))
        })?;
    if attached {
        Ok(())
    } else {
        Err(Error::from_reason(
            "ArkWeb rejected the custom protocol handler for this WebView tag",
        ))
    }
}

fn build_request<'a>(
    method: &str,
    url: &str,
    headers: impl Iterator<Item = (&'a String, &'a String)>,
    body: Vec<u8>,
) -> std::result::Result<WebviewProtocolRequest, http::Error> {
    let mut builder = Request::builder().method(method).uri(url);
    for (key, value) in headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(key.as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            builder = builder.header(name, value);
        }
    }
    builder.body(body)
}

fn invalid_request_response() -> WebviewProtocolResponse {
    let mut response = Response::new(Cow::Borrowed(&b"Invalid custom-scheme request"[..]));
    *response.status_mut() = http::StatusCode::BAD_REQUEST;
    response
}

fn not_found_response() -> WebviewProtocolResponse {
    let mut response = Response::new(Cow::Borrowed(&[][..]));
    *response.status_mut() = http::StatusCode::NOT_FOUND;
    response
}

fn new_shared_resource_handle(handle: ohos_web_binding::ResourceHandle) -> SharedResourceHandle {
    Arc::new(Mutex::new(SharedResourceHandleState {
        handle: Some(handle),
        completed: false,
        stop_pending: false,
    }))
}

fn attach_request_handle(
    request: &ohos_web_binding::ResourceRequest,
    shared: &SharedResourceHandle,
) -> bool {
    let raw = Arc::into_raw(Arc::clone(shared))
        .cast_mut()
        .cast::<core::ffi::c_void>();
    // SAFETY: `raw` transfers one `Arc` reference into ArkWeb's request user-data slot until
    // `handle_request_stop` reclaims it, or immediately below if `set_user_data` fails.
    if unsafe { request.set_user_data(raw) }.is_err() {
        // SAFETY: `set_user_data` rejected `raw`, so ArkWeb will never pass it to `on_request_stop`.
        unsafe {
            drop(Arc::from_raw(
                raw.cast::<Mutex<SharedResourceHandleState>>(),
            ));
        }
        return false;
    }
    true
}

fn handle_request_stop(request: ohos_web_binding::ResourceRequest) {
    let raw = request.user_data();
    if raw.is_null() {
        return;
    }
    // SAFETY: Clear user-data before reclaiming the `Arc` so a repeated stop is a no-op.
    let _ = unsafe { request.set_user_data(std::ptr::null_mut()) };
    // SAFETY: `raw` was stored by `attach_request_handle` via `Arc::into_raw`.
    let shared: SharedResourceHandle =
        unsafe { Arc::from_raw(raw.cast::<Mutex<SharedResourceHandleState>>()) };
    let handle = shared
        .lock()
        .ok()
        .and_then(|mut state| state.take_on_stop());
    if let Some(handle) = handle {
        let _ = handle.destroy();
    }
    drop(shared);
    #[cfg(target_env = "ohos")]
    unsafe {
        let _ = OH_ArkWebResourceRequest_Destroy(request.raw().cast_const().cast());
    }
}

fn deliver_response(handle: &ohos_web_binding::ResourceHandle, response: NativeResponse) {
    let (parts, body) = response.into_parts();
    let response = ArkWebResponse::new();
    let (headers, content_type) = response_headers_checked(&parts.headers);
    for (name, value) in &headers {
        response.set_header(name.as_str(), value.as_str(), true);
    }
    response.set_status(parts.status.as_u16() as _);
    let content_type = content_type.unwrap_or_else(|| "application/octet-stream".to_owned());
    let mut parts = content_type.split(';');
    let mime = parts.next().unwrap_or_default().trim();
    response.set_mime_type(if mime.is_empty() {
        "application/octet-stream"
    } else {
        mime
    });
    for param in parts {
        let Some((name, value)) = param.split_once('=') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("charset") {
            continue;
        }
        let charset = value.trim().trim_matches('"');
        if !charset.is_empty() {
            response.set_charset(charset);
        }
    }
    handle.receive_response(response);
    handle.receive_data(body.as_ref());
    handle.finish();
}

/// Converts raw header bytes to UTF-8, returning `None` for invalid values so
/// callers can skip the header and warn.
pub(crate) fn header_value_str(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes).ok()
}

/// Validates response headers before delivery.
///
/// Returns the valid `(name, value)` pairs in iteration order and the valid
/// `content-type` header value (if any). Non-UTF-8 header values are skipped
/// with a warning instead of being forwarded as empty strings.
pub(crate) fn response_headers_checked(
    headers: &http::HeaderMap,
) -> (Vec<(String, String)>, Option<String>) {
    let mut pairs = Vec::new();
    let mut content_type = None;
    for (name, value) in headers {
        let Some(value_str) = header_value_str(value.as_bytes()) else {
            openharmony_ability::warn!(
                "[webview] skipping non-UTF-8 response header '{}'",
                name.as_str()
            );
            continue;
        };
        pairs.push((name.as_str().to_owned(), value_str.to_owned()));
        if name == http::header::CONTENT_TYPE {
            content_type = Some(value_str.to_owned());
        }
    }
    (pairs, content_type)
}

fn respond_with_shared_handle(shared: &SharedResourceHandle, response: NativeResponse) {
    let Some(handle) = shared
        .lock()
        .ok()
        .and_then(|mut state| state.begin_completion())
    else {
        return;
    };
    deliver_response(&handle, response);
    let to_destroy = shared
        .lock()
        .ok()
        .and_then(|mut state| state.finish_completion(handle));
    if let Some(to_destroy) = to_destroy {
        let _ = to_destroy.destroy();
    }
}

fn abort_shared_resource_handle(shared: &SharedResourceHandle) {
    let Some(handle) = shared
        .lock()
        .ok()
        .and_then(|mut state| state.begin_completion())
    else {
        return;
    };
    let _ = handle.fail_with_error(NetError::Aborted);
    let to_destroy = shared
        .lock()
        .ok()
        .and_then(|mut state| state.finish_completion(handle));
    if let Some(to_destroy) = to_destroy {
        let _ = to_destroy.destroy();
    }
}

fn responder_for(shared: SharedResourceHandle) -> WebviewProtocolResponder {
    let shared_for_respond = Arc::clone(&shared);
    WebviewProtocolResponder {
        responder: Some(Box::new(move |response| {
            respond_with_shared_handle(&shared_for_respond, response);
        })),
        shared: Some(shared),
    }
}

fn install_https_and_record(
    session: &Arc<WebviewSessionState>,
    webview_id: &str,
    native_tag: &str,
) -> Result<()> {
    match install_https_declaration(session, native_tag, webview_id.to_owned()) {
        Ok(()) => finish_installation(
            session,
            webview_id,
            native_tag,
            HTTPS_INTERCEPT_SCHEME,
            true,
        ),
        Err(error) => {
            let _ = finish_installation(
                session,
                webview_id,
                native_tag,
                HTTPS_INTERCEPT_SCHEME,
                false,
            );
            Err(error)
        }
    }
}

/// Builds a [`WebviewHttpsInterceptRequest`] from the extracted request parts.
///
/// Pure helper so host tests can assert the `body` field wiring without an
/// ArkWeb `ResourceRequest`.
pub(crate) fn https_request_parts(
    id: String,
    native_tag: String,
    url: String,
    method: Option<String>,
    header_names: Option<Vec<String>>,
    header_values: Option<Vec<String>>,
    body: Option<Vec<u8>>,
) -> WebviewHttpsInterceptRequest {
    WebviewHttpsInterceptRequest {
        id,
        native_tag,
        url,
        method,
        header_names,
        header_values,
        body,
    }
}

fn install_https_declaration(
    session: &Arc<WebviewSessionState>,
    native_tag: &str,
    webview_id: String,
) -> Result<()> {
    let handler = CustomProtocolHandler::new();
    let native_tag_owned = native_tag.to_owned();
    // Hold a Weak reference so a leaked ArkWeb handler closure never keeps a destroyed session alive.
    let weak_session = Arc::downgrade(session);
    handler.on_request_start(move |request, request_handle| {
        let Some(session) = weak_session.upgrade() else {
            return false;
        };
        if session.is_retired() {
            return false;
        }
        let url = request.url();
        let Some(protocol) = https_protocol_for_url(&url) else {
            return false;
        };
        let assigned = match session.protocols.lock() {
            Ok(state) => state
                .https_intercepts
                .get(&webview_id)
                .is_some_and(|protocols| {
                    protocols
                        .iter()
                        .any(|assigned| assigned.eq_ignore_ascii_case(protocol))
                }),
            Err(_) => false,
        };
        if !assigned {
            return false;
        }
        let method = request.method();
        let method = (!method.is_empty()).then_some(method);
        let (header_names, header_values) = request_header_arrays(request.headers());
        let body_stream = request.http_body_stream();

        let shared = new_shared_resource_handle(request_handle);
        if !attach_request_handle(&request, &shared) {
            return false;
        }

        if let Some(body_stream) = body_stream {
            drop(session);
            let weak_session = Weak::clone(&weak_session);
            let webview_id = webview_id.clone();
            let native_tag = native_tag_owned.clone();
            body_stream.read_to_end(move |body| {
                let Some(session) = weak_session.upgrade() else {
                    abort_shared_resource_handle(&shared);
                    return;
                };
                if session.is_retired() {
                    // Controller detached while the body was streaming: drop the
                    // stale request instead of invoking a retired session.
                    abort_shared_resource_handle(&shared);
                    return;
                }
                let body = match body {
                    Ok(body) => Some(body),
                    Err(_) => {
                        responder_for(shared).respond(invalid_request_response());
                        return;
                    }
                };
                let request = https_request_parts(
                    webview_id.clone(),
                    native_tag.clone(),
                    url.clone(),
                    method.clone(),
                    header_names.clone(),
                    header_values.clone(),
                    body,
                );
                let decision = callbacks::https_intercept_decision(&session, request);
                respond_https_decision(decision, responder_for(shared));
            });
        } else {
            let request = https_request_parts(
                webview_id.clone(),
                native_tag_owned.clone(),
                url,
                method,
                header_names,
                header_values,
                None,
            );
            let decision = callbacks::https_intercept_decision(&session, request);
            respond_https_decision(decision, responder_for(shared));
        }
        true
    });
    handler.on_request_stop(handle_request_stop);

    let attached = Web::new(native_tag.to_owned())
        .custom_protocol(HTTPS_INTERCEPT_SCHEME, handler)
        .map_err(|error| {
            Error::from_reason(format!(
                "Failed to bind WebView https scheme handler: {error}"
            ))
        })?;
    if attached {
        Ok(())
    } else {
        Err(Error::from_reason(
            "ArkWeb rejected the https scheme handler for this WebView tag",
        ))
    }
}

fn request_header_arrays(
    headers: std::collections::HashMap<String, String>,
) -> (Option<Vec<String>>, Option<Vec<String>>) {
    if headers.is_empty() {
        return (None, None);
    }
    let mut entries: Vec<(String, String)> = headers.into_iter().collect();
    entries.sort_by_key(|(name, _)| name.to_ascii_lowercase());
    let (names, values) = entries.into_iter().unzip();
    (Some(names), Some(values))
}

fn https_protocol_for_url(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    // Bracketed IPv6 literals (closed or unclosed) are rejected: the custom
    // protocol scheme is extracted only from `<label>.localhost` hostnames.
    if host_port.starts_with('[') {
        return None;
    }
    let host = match host_port.rsplit_once(':') {
        Some((host, port)) => {
            if port.is_empty()
                || !port.bytes().all(|byte| byte.is_ascii_digit())
                || port.parse::<u16>().is_err()
            {
                return None;
            }
            host
        }
        None => host_port,
    };
    let label = host.strip_suffix(".localhost")?;
    if label.is_empty() || label.contains('.') {
        return None;
    }
    Some(label)
}

/// Delivers the https-intercept decision to `responder`.
///
/// Unhandled decisions (passthrough, stale controller, callback error) are
/// converted to a 404 response in both the body and no-body branches; the
/// native handler always claims the request (`return true`) instead of
/// passing it through to the network.
fn respond_https_decision(
    decision: Result<WebviewHttpsInterceptResponse>,
    responder: WebviewProtocolResponder,
) {
    match decision {
        Ok(decision) if decision.handled => responder.respond(https_intercept_response(decision)),
        _ => responder.respond(not_found_response()),
    }
}

fn https_intercept_response(response: WebviewHttpsInterceptResponse) -> WebviewProtocolResponse {
    let status = if response.status == 0 {
        http::StatusCode::OK
    } else {
        http::StatusCode::from_u16(response.status).unwrap_or(http::StatusCode::OK)
    };
    let mime_type = if response.mime_type.is_empty() {
        "application/octet-stream"
    } else {
        response.mime_type.as_str()
    };
    let mut builder = Response::builder().status(status);
    let mut explicit_content_type = None;
    match (
        response.header_names.as_deref(),
        response.header_values.as_deref(),
    ) {
        (Some(names), Some(values)) => {
            if names.len() != values.len() {
                openharmony_ability::warn!(
                    "[https-intercept] applying only the shortest response header array ({} names, {} values)",
                    names.len(),
                    values.len()
                );
            }
            for (name, value) in names.iter().zip(values) {
                let (Ok(name), Ok(value)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_bytes(value.as_bytes()),
                ) else {
                    openharmony_ability::warn!(
                        "[https-intercept] skipping invalid response header"
                    );
                    continue;
                };
                if name == http::header::CONTENT_TYPE {
                    explicit_content_type = Some(value);
                } else {
                    builder = builder.header(name, value);
                }
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            openharmony_ability::warn!(
                "[https-intercept] ignoring response headers without a matching name/value array"
            );
        }
        (None, None) => {}
    }
    if let Some(value) = explicit_content_type {
        builder = builder.header(http::header::CONTENT_TYPE, value);
    } else if let Ok(value) = HeaderValue::from_str(mime_type) {
        builder = builder.header(http::header::CONTENT_TYPE, value);
    }
    builder.body(Cow::Owned(response.body)).unwrap_or_else(|_| {
        let mut fallback = Response::new(Cow::Borrowed(&b"Invalid https intercept response"[..]));
        *fallback.status_mut() = http::StatusCode::INTERNAL_SERVER_ERROR;
        fallback
    })
}

fn normalize_https_protocol(protocol: &str) -> Result<String> {
    if protocol.is_empty() {
        return Err(Error::from_reason(
            "WebView https intercept protocol must not be empty",
        ));
    }
    if !protocol
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Error::from_reason(
            "WebView https intercept protocol must contain only ASCII letters, digits, '-' or '_'",
        ));
    }
    Ok(protocol.to_ascii_lowercase())
}

fn validate_scheme(scheme: &str) -> Result<()> {
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return Err(Error::from_reason("WebView scheme must not be empty"));
    };
    if !first.is_ascii_alphabetic()
        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'-' | b'.'))
    {
        return Err(Error::from_reason(
            "WebView scheme must start with a letter and contain only ASCII letters, digits, '+', '-' or '.'",
        ));
    }
    Ok(())
}

fn validate_webview_id(webview_id: &str) -> Result<()> {
    if webview_id.trim().is_empty() {
        return Err(Error::from_reason(
            "WebView custom protocol id must not be empty",
        ));
    }
    if webview_id.contains('\0') {
        return Err(Error::from_reason(
            "WebView custom protocol id must not contain a NUL byte",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_headers_capture_as_sorted_parallel_arrays() {
        let mut headers = std::collections::HashMap::new();
        headers.insert("X-B".to_owned(), "2".to_owned());
        headers.insert("accept".to_owned(), "*/*".to_owned());
        let (names, values) = request_header_arrays(headers);
        assert_eq!(names, Some(vec!["accept".to_owned(), "X-B".to_owned()]));
        assert_eq!(values, Some(vec!["*/*".to_owned(), "2".to_owned()]));
        assert_eq!(
            request_header_arrays(std::collections::HashMap::new()),
            (None, None)
        );
    }

    #[test]
    fn https_intercept_request_includes_body() {
        let request = https_request_parts(
            "webview".to_owned(),
            "tag".to_owned(),
            "https://asset.localhost/api".to_owned(),
            Some("POST".to_owned()),
            Some(vec!["content-type".to_owned()]),
            Some(vec!["application/json".to_owned()]),
            Some(vec![1, 2, 3]),
        );
        assert_eq!(request.body, Some(vec![1, 2, 3]));
        assert_eq!(request.method.as_deref(), Some("POST"));
        assert_eq!(request.url, "https://asset.localhost/api");

        let without_body = https_request_parts(
            "webview".to_owned(),
            "tag".to_owned(),
            "https://asset.localhost/api".to_owned(),
            None,
            None,
            None,
            None,
        );
        assert_eq!(without_body.body, None);
    }

    #[test]
    fn https_intercept_response_writes_captured_headers_and_content_type() {
        let converted = https_intercept_response(WebviewHttpsInterceptResponse {
            handled: true,
            status: 201,
            mime_type: "text/plain".to_owned(),
            body: b"ok".to_vec(),
            header_names: Some(vec!["X-Test".to_owned(), "Cache-Control".to_owned()]),
            header_values: Some(vec!["1".to_owned(), "no-store".to_owned()]),
        });
        assert_eq!(converted.status(), http::StatusCode::CREATED);
        assert_eq!(converted.headers()["x-test"], "1");
        assert_eq!(converted.headers()["cache-control"], "no-store");
        assert_eq!(
            converted.headers()[http::header::CONTENT_TYPE],
            "text/plain"
        );
        assert_eq!(&converted.body()[..], b"ok");
    }

    #[test]
    fn https_intercept_response_explicit_content_type_wins_and_invalid_headers_are_skipped() {
        let converted = https_intercept_response(WebviewHttpsInterceptResponse {
            handled: true,
            status: 200,
            mime_type: "text/html".to_owned(),
            body: Vec::new(),
            header_names: Some(vec![
                "Content-Type".to_owned(),
                "bad header".to_owned(),
                "X-Ok".to_owned(),
            ]),
            header_values: Some(vec![
                "application/json".to_owned(),
                "x".to_owned(),
                "1".to_owned(),
            ]),
        });
        assert_eq!(
            converted
                .headers()
                .get_all(http::header::CONTENT_TYPE)
                .iter()
                .count(),
            1
        );
        assert_eq!(
            converted.headers()[http::header::CONTENT_TYPE],
            "application/json"
        );
        assert_eq!(converted.headers()["x-ok"], "1");
        assert_eq!(converted.headers().len(), 2);
    }

    #[test]
    fn https_intercept_matches_localhost_subdomain_urls_only() {
        assert_eq!(
            https_protocol_for_url("https://asset.localhost/main.js"),
            Some("asset")
        );
        assert_eq!(
            https_protocol_for_url("https://asset.localhost:8443/main.js?x=1"),
            Some("asset")
        );
        assert_eq!(
            https_protocol_for_url("https://asset.localhost"),
            Some("asset")
        );
        assert_eq!(https_protocol_for_url("https://example.com/"), None);
        assert_eq!(https_protocol_for_url("https://localhost/"), None);
        assert_eq!(https_protocol_for_url("http://asset.localhost/"), None);
        assert_eq!(https_protocol_for_url("https://[::1]:8443/"), None);
        assert_eq!(https_protocol_for_url("not a url"), None);
    }

    #[test]
    fn https_protocol_for_url_handles_userinfo_and_ipv6() {
        assert_eq!(
            https_protocol_for_url("https://user:pass@asset.localhost:8443/x"),
            Some("asset")
        );
        assert_eq!(
            https_protocol_for_url("https://user@asset.localhost/x"),
            Some("asset")
        );
        assert_eq!(https_protocol_for_url("https://[::1]:8443/x"), None);
        assert_eq!(https_protocol_for_url("https://[2001:db8::1]/x"), None);
        assert_eq!(https_protocol_for_url("https://[::1/x"), None);
        assert_eq!(https_protocol_for_url("https://user@[::1]:80/x"), None);
        assert_eq!(
            https_protocol_for_url("https://asset.localhost?q=1"),
            Some("asset")
        );
        assert_eq!(
            https_protocol_for_url("https://asset.localhost#frag"),
            Some("asset")
        );
    }

    #[test]
    fn https_protocol_for_url_rejects_bad_port_and_nested_labels() {
        assert_eq!(
            https_protocol_for_url("https://asset.localhost:abc/x"),
            None
        );
        assert_eq!(https_protocol_for_url("https://asset.localhost:/x"), None);
        assert_eq!(
            https_protocol_for_url("https://asset.localhost:99999/x"),
            None
        );
        assert_eq!(https_protocol_for_url("https://asset.localhost:-1/x"), None);
        assert_eq!(https_protocol_for_url("https://a.b.localhost/x"), None);
        assert_eq!(https_protocol_for_url("https://asset.LOCALHOST/x"), None);
        assert_eq!(https_protocol_for_url("https://.localhost/x"), None);
        assert_eq!(https_protocol_for_url("https://.localhost:8443/x"), None);
    }

    #[test]
    fn https_intercept_unhandled_body_responds_404() {
        let captured = Arc::new(Mutex::new(None));
        let captured_for_cb = Arc::clone(&captured);
        let responder = WebviewProtocolResponder {
            responder: Some(Box::new(move |response| {
                if let Ok(mut slot) = captured_for_cb.lock() {
                    *slot = Some(response);
                }
            })),
            shared: None,
        };
        let decision = Ok(WebviewHttpsInterceptResponse::passthrough());
        respond_https_decision(decision, responder);
        let response = captured
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .expect("responder receives the response");
        assert_eq!(response.status(), http::StatusCode::NOT_FOUND);
        assert!(response.body().is_empty());
    }

    #[test]
    fn https_intercept_unhandled_no_body_responds_404() {
        let captured = Arc::new(Mutex::new(None));
        let captured_for_cb = Arc::clone(&captured);
        let responder = WebviewProtocolResponder {
            responder: Some(Box::new(move |response| {
                if let Ok(mut slot) = captured_for_cb.lock() {
                    *slot = Some(response);
                }
            })),
            shared: None,
        };
        let decision = Err(Error::from_reason("callback failed"));
        respond_https_decision(decision, responder);
        let response = captured
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .expect("responder receives the response");
        assert_eq!(response.status(), http::StatusCode::NOT_FOUND);
        assert!(response.body().is_empty());
    }

    #[test]
    fn https_intercept_handler_has_no_passthrough_return_false() {
        let source = include_str!("protocol.rs");
        let production = source
            .split("\n#[cfg(test)]\nmod tests {")
            .next()
            .unwrap_or(source);
        assert!(production.contains("respond_https_decision("));
        assert!(!production.contains("_ => return false,"));
    }

    #[test]
    fn scheme_registration_needed_same_options_is_idempotent() {
        let mut state = EngineSchemeState::default();
        state.schemes.insert("asset".to_owned(), 7);
        assert!(!scheme_registration_needed(&state, "asset", 7).unwrap());
        assert_eq!(state.schemes.len(), 1);
    }

    #[test]
    fn scheme_registration_needed_rejects_different_options() {
        let mut state = EngineSchemeState::default();
        state.schemes.insert("asset".to_owned(), 7);
        let error = scheme_registration_needed(&state, "asset", 8).unwrap_err();
        assert!(error
            .to_string()
            .contains("already registered with different options"));
    }

    #[test]
    fn scheme_registration_needed_rejects_sealed_and_engine_initialized() {
        let mut sealed = EngineSchemeState {
            sealed: true,
            ..EngineSchemeState::default()
        };
        assert!(scheme_registration_needed(&sealed, "late", 7).is_err());

        let mut flushed = EngineSchemeState {
            flushed: true,
            ..EngineSchemeState::default()
        };
        assert!(scheme_registration_needed(&flushed, "late", 7).is_err());

        let mut initialized = EngineSchemeState {
            engine_initialized: true,
            ..EngineSchemeState::default()
        };
        assert!(scheme_registration_needed(&initialized, "late", 7).is_err());

        sealed.schemes.insert("asset".to_owned(), 7);
        assert!(!scheme_registration_needed(&sealed, "asset", 7).unwrap());
        initialized.schemes.insert("asset".to_owned(), 7);
        assert!(!scheme_registration_needed(&initialized, "asset", 7).unwrap());
        flushed.schemes.insert("asset".to_owned(), 7);
        assert!(!scheme_registration_needed(&flushed, "asset", 7).unwrap());
    }

    #[test]
    fn record_declaration_overwrites_previous() {
        let mut declarations: BTreeMap<String, BTreeMap<String, u32>> = BTreeMap::new();
        assert_eq!(
            record_declaration_entry(&mut declarations, "w1", "app", 1),
            None
        );
        assert_eq!(
            record_declaration_entry(&mut declarations, "w1", "app", 2),
            Some(1)
        );
        assert_eq!(declarations["w1"]["app"], 2);
    }

    #[test]
    fn install_failure_restores_previous_declaration() {
        let mut declarations: BTreeMap<String, BTreeMap<String, u32>> = BTreeMap::new();
        let previous = record_declaration_entry(&mut declarations, "w1", "app", 1);
        let replaced = record_declaration_entry(&mut declarations, "w1", "app", 2);
        assert_eq!(replaced, Some(1));
        // Simulate the install failure rollback path.
        restore_declaration_entry(&mut declarations, "w1", "app", replaced);
        assert_eq!(declarations["w1"]["app"], 1);
        assert_eq!(previous, None);
    }

    #[test]
    fn restore_declaration_removes_new_entry() {
        let mut declarations: BTreeMap<String, BTreeMap<String, u32>> = BTreeMap::new();
        assert_eq!(
            record_declaration_entry(&mut declarations, "w1", "app", 1),
            None
        );
        restore_declaration_entry(&mut declarations, "w1", "app", None);
        assert!(declarations.is_empty());
        assert!(!declarations.contains_key("w1"));
    }

    #[test]
    fn clear_tag_scheme_handlers_propagates_failure() {
        let result =
            clear_tag_scheme_handlers_with("tag", |_| Err(Error::from_reason("clear failed")));
        assert!(result.is_err());
        let ok = clear_tag_scheme_handlers_with("tag", |_| Ok(()));
        assert!(ok.is_ok());
    }

    #[test]
    fn deliver_response_skips_non_utf8_header() {
        let mut headers = http::HeaderMap::new();
        headers.insert(
            http::header::HeaderName::from_static("x-ok"),
            http::HeaderValue::from_static("yes"),
        );
        headers.insert(
            http::header::HeaderName::from_static("x-bad"),
            http::HeaderValue::from_bytes(b"\xff\xfe").unwrap(),
        );
        headers.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("text/plain; charset=utf-8"),
        );
        let (pairs, content_type) = response_headers_checked(&headers);
        assert!(pairs.contains(&("x-ok".to_owned(), "yes".to_owned())));
        assert!(!pairs.iter().any(|(name, _)| name == "x-bad"));
        assert_eq!(content_type.as_deref(), Some("text/plain; charset=utf-8"));

        let mut bad_ct = http::HeaderMap::new();
        bad_ct.insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_bytes(b"\xff").unwrap(),
        );
        let (pairs, content_type) = response_headers_checked(&bad_ct);
        assert!(pairs.is_empty());
        assert_eq!(content_type, None);
    }

    #[test]
    fn https_intercept_protocol_names_normalize_and_validate() {
        assert_eq!(normalize_https_protocol("Asset").unwrap(), "asset");
        assert_eq!(normalize_https_protocol("asset-v1").unwrap(), "asset-v1");
        assert_eq!(normalize_https_protocol("asset_v1").unwrap(), "asset_v1");
        assert!(normalize_https_protocol("").is_err());
        assert!(normalize_https_protocol("asset.v1").is_err());
        assert!(normalize_https_protocol("asset/v1").is_err());
    }

    #[test]
    fn empty_https_assignment_never_installs_a_scheme_handler() {
        let session = Arc::new(WebviewSessionState::default());
        const WEBVIEW: &str = "empty-assignment-webview";
        const TAG: &str = "empty-assignment-native-tag";
        session
            .protocols
            .lock()
            .unwrap()
            .attached_webviews
            .insert(WEBVIEW.to_owned(), TAG.to_owned());

        bind_https_intercept(&session, WEBVIEW, Vec::new()).unwrap();
        let state = session.protocols.lock().unwrap();
        assert!(!state.https_intercepts.contains_key(WEBVIEW));
        assert!(!state.installing_schemes.contains_key(TAG));
        assert!(!state.installed_schemes.contains_key(TAG));
    }

    #[test]
    fn protocol_declarations_validate_scheme_and_webview_tag_before_arkweb() {
        assert!(validate_scheme("asset+v1").is_ok());
        assert!(validate_scheme("1asset").is_err());
        assert!(validate_webview_id("article-view").is_ok());
        assert!(validate_webview_id(" ").is_err());
        assert!(validate_webview_id("article\0view").is_err());
    }

    #[test]
    fn per_controller_installation_is_reserved_only_once() {
        let mut state = SessionProtocolState::default();
        assert!(reserve_installation(&mut state, "native-tag-a", "asset"));
        assert!(!reserve_installation(&mut state, "native-tag-a", "asset"));
        assert!(reserve_installation(&mut state, "native-tag-b", "asset"));

        state.installing_schemes.clear();
        state
            .installed_schemes
            .entry("native-tag-a".to_owned())
            .or_default()
            .insert("asset".to_owned());
        assert!(!reserve_installation(&mut state, "native-tag-a", "asset"));
    }

    #[test]
    fn identical_scheme_registration_is_idempotent_after_engine_initialization() {
        let mut state = EngineSchemeState::default();
        state.schemes.insert("asset".to_owned(), 7);
        state.flushed = true;
        state.engine_initialized = true;

        assert!(!scheme_registration_needed(&state, "asset", 7).unwrap());
        assert!(scheme_registration_needed(&state, "asset", 8).is_err());
        assert!(scheme_registration_needed(&state, "late", 7).is_err());
    }

    #[test]
    fn late_module_can_join_only_with_process_registered_schemes() {
        let mut state = EngineSchemeState::default();
        state.schemes.insert("asset".to_owned(), 7);

        assert!(ensure_schemes_registered(&state, &[("asset".to_owned(), 7)]).is_ok());
        assert!(ensure_schemes_registered(&state, &[("asset".to_owned(), 8)]).is_err());
        assert!(ensure_schemes_registered(&state, &[]).is_err());
    }

    #[test]
    fn protocol_callback_lookup_uses_weak_session_and_enforces_active_tag_and_retirement() {
        let session = Arc::new(WebviewSessionState::default());
        let weak_session = Arc::downgrade(&session);
        let sentinel = Arc::new(());
        let sentinel_weak = Arc::downgrade(&sentinel);
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_for_cb = Arc::clone(&hits);

        {
            let mut state = session.protocols.lock().unwrap();
            state
                .attached_webviews
                .insert("web".to_owned(), "tag-1".to_owned());
            state
                .declarations
                .entry("web".to_owned())
                .or_default()
                .insert(
                    "app".to_owned(),
                    ProtocolDeclaration {
                        scheme: "app".to_owned(),
                        callback: Arc::new(move |_url, _req, _main, _resp| {
                            let _keep = &sentinel;
                            hits_for_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        }),
                    },
                );
        }

        // Active session + matching tag resolves the callback.
        let cb = resolve_protocol_callback(&weak_session, "web", "tag-1", "app").unwrap();
        let req = Request::builder()
            .uri("app://index")
            .body(Vec::new())
            .unwrap();
        cb(
            "app://index",
            req,
            true,
            WebviewProtocolResponder {
                responder: Some(Box::new(|_| {})),
                shared: None,
            },
        );
        drop(cb);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Stale native tag cannot resolve the replacement controller's callback.
        assert!(resolve_protocol_callback(&weak_session, "web", "tag-2", "app").is_none());

        // Retiring the session immediately suppresses resolution (e.g. after async body reads).
        session.mark_retired();
        assert!(resolve_protocol_callback(&weak_session, "web", "tag-1", "app").is_none());

        // Clearing declarations drops user callback captures even while weak_session remains alive.
        session.clear_all().unwrap();
        assert!(sentinel_weak.upgrade().is_none());
        assert!(resolve_protocol_callback(&weak_session, "web", "tag-1", "app").is_none());
    }

    #[test]
    fn not_found_response_returns_empty_404() {
        let response = not_found_response();
        assert_eq!(response.status(), http::StatusCode::NOT_FOUND);
        assert!(response.body().is_empty());
    }

    #[test]
    fn shared_resource_handle_enforces_single_completion_and_post_stop_noop() {
        let mut sentinel_a = 1u8;
        let handle_a = ohos_web_binding::ResourceHandle::new((&mut sentinel_a as *mut u8).cast());
        let shared = new_shared_resource_handle(handle_a);

        {
            let handle = shared.lock().unwrap().begin_completion().unwrap();
            assert!(shared.lock().unwrap().begin_completion().is_none());
            assert!(shared.lock().unwrap().handle.is_none());
            // Completion restores the handle for `on_request_stop` to destroy when no stop occurred.
            assert!(shared.lock().unwrap().finish_completion(handle).is_none());
            let mut state = shared.lock().unwrap();
            assert!(state.handle.is_some());
            assert!(state.take_on_stop().is_some());
            assert!(state.handle.is_none());
            assert!(state.take_on_stop().is_none());
        }

        // Re-entrant `take_on_stop` while completion owns the handle defers destruction to `finish_completion`.
        let mut sentinel_reentrant = 3u8;
        let handle_reentrant =
            ohos_web_binding::ResourceHandle::new((&mut sentinel_reentrant as *mut u8).cast());
        let reentrant = new_shared_resource_handle(handle_reentrant);
        let in_flight = reentrant.lock().unwrap().begin_completion().unwrap();
        assert!(reentrant.lock().unwrap().handle.is_none());
        assert!(reentrant.lock().unwrap().take_on_stop().is_none());
        assert!(reentrant.lock().unwrap().stop_pending);
        assert!(reentrant
            .lock()
            .unwrap()
            .finish_completion(in_flight)
            .is_some());
        assert!(reentrant.lock().unwrap().handle.is_none());
        assert!(reentrant.lock().unwrap().take_on_stop().is_none());
        assert!(reentrant.lock().unwrap().begin_completion().is_none());

        // Stop before response marks completed and removes the handle so late response/abort are no-ops.
        let mut sentinel_b = 2u8;
        let handle_b = ohos_web_binding::ResourceHandle::new((&mut sentinel_b as *mut u8).cast());
        let stopped_first = new_shared_resource_handle(handle_b);
        assert!(stopped_first.lock().unwrap().take_on_stop().is_some());
        assert!(stopped_first.lock().unwrap().completed);
        assert!(stopped_first.lock().unwrap().stop_pending);
        assert!(stopped_first.lock().unwrap().begin_completion().is_none());
        responder_for(Arc::clone(&stopped_first)).respond(not_found_response());
        abort_shared_resource_handle(&stopped_first);
        assert!(stopped_first.lock().unwrap().handle.is_none());

        // Dropping an unused responder marks the shared handle completed cleanly.
        let dropped_shared = Arc::new(Mutex::new(SharedResourceHandleState {
            handle: None,
            completed: false,
            stop_pending: false,
        }));
        drop(responder_for(Arc::clone(&dropped_shared)));
        assert!(dropped_shared.lock().unwrap().completed);
    }

    #[test]
    fn drain_handler_tags_collects_installed_and_installing_tags_once() {
        let mut state = SessionProtocolState::default();
        state
            .attached_webviews
            .insert("w1".to_owned(), "tag-1".to_owned());
        state
            .attached_webviews
            .insert("w2".to_owned(), "tag-2".to_owned());
        state
            .installed_schemes
            .entry("tag-1".to_owned())
            .or_default()
            .insert("app".to_owned());
        state
            .installing_schemes
            .entry("tag-1".to_owned())
            .or_default()
            .insert("https".to_owned());
        state
            .installing_schemes
            .entry("tag-2".to_owned())
            .or_default()
            .insert("app".to_owned());

        let retired = drain_handler_tags(&mut state);
        assert_eq!(
            retired,
            BTreeSet::from(["tag-1".to_owned(), "tag-2".to_owned()])
        );
        assert!(state.attached_webviews.is_empty());
        assert!(state.installed_schemes.is_empty());
        assert!(state.installing_schemes.is_empty());
    }

    #[test]
    fn custom_protocol_retry_reserves_after_failed_install_and_skips_installed() {
        let session = Arc::new(WebviewSessionState::default());
        const WEBVIEW: &str = "retry-webview";
        const TAG: &str = "retry-native-tag";
        const SCHEME: &str = "app";
        session
            .protocols
            .lock()
            .unwrap()
            .attached_webviews
            .insert(WEBVIEW.to_owned(), TAG.to_owned());

        let make_decl = || ProtocolDeclaration {
            scheme: SCHEME.to_owned(),
            callback: Arc::new(|_url, _req, _main, _resp| {}),
        };

        assert_eq!(
            record_declaration_and_reserve(&session, WEBVIEW, make_decl())
                .unwrap()
                .0,
            Some(TAG.to_owned())
        );
        assert!(session
            .protocols
            .lock()
            .unwrap()
            .installing_schemes
            .get(TAG)
            .is_some_and(|schemes| schemes.contains(SCHEME)));

        finish_installation(&session, WEBVIEW, TAG, SCHEME, false).unwrap();
        {
            let state = session.protocols.lock().unwrap();
            assert!(!state.installing_schemes.contains_key(TAG));
            assert!(!state.installed_schemes.contains_key(TAG));
        }

        assert_eq!(
            record_declaration_and_reserve(&session, WEBVIEW, make_decl())
                .unwrap()
                .0,
            Some(TAG.to_owned())
        );

        finish_installation(&session, WEBVIEW, TAG, SCHEME, true).unwrap();
        assert_eq!(
            record_declaration_and_reserve(&session, WEBVIEW, make_decl())
                .unwrap()
                .0,
            None
        );
    }

    #[test]
    fn clear_tags_aggregates_first_failure_and_continues() {
        let mut cleared = Vec::new();
        let result = clear_tags_with(["tag-1".to_owned(), "tag-2".to_owned()], |tag| {
            cleared.push(tag.to_owned());
            if tag == "tag-1" {
                Err(Error::from_reason("first failure"))
            } else {
                Ok(())
            }
        });
        assert_eq!(cleared, vec!["tag-1".to_owned(), "tag-2".to_owned()]);
        assert!(result.is_err());
        assert!(clear_tags(Vec::<String>::new()).is_ok());
        assert!(clear_tags_with(["tag".to_owned()], |_| Ok(())).is_ok());
    }

    #[test]
    fn clear_attached_and_clear_all_drain_controller_state() {
        let session = WebviewSessionState::default();
        {
            let mut state = session.protocols.lock().unwrap();
            state
                .attached_webviews
                .insert("w1".to_owned(), "tag-1".to_owned());
            state
                .installed_schemes
                .entry("tag-1".to_owned())
                .or_default()
                .insert("app".to_owned());
            state
                .installing_schemes
                .entry("tag-1".to_owned())
                .or_default()
                .insert("https".to_owned());
        }
        clear_attached(&session).unwrap();
        {
            let state = session.protocols.lock().unwrap();
            assert!(state.attached_webviews.is_empty());
            assert!(state.installed_schemes.is_empty());
            assert!(state.installing_schemes.is_empty());
        }

        stage_test_declaration(&session, "w2", "app").unwrap();
        {
            let mut state = session.protocols.lock().unwrap();
            state
                .attached_webviews
                .insert("w2".to_owned(), "tag-2".to_owned());
            state
                .installed_schemes
                .entry("tag-2".to_owned())
                .or_default()
                .insert("app".to_owned());
            state
                .https_intercepts
                .entry("w2".to_owned())
                .or_default()
                .insert("asset".to_owned());
        }
        clear_all(&session).unwrap();
        let state = session.protocols.lock().unwrap();
        assert!(state.attached_webviews.is_empty());
        assert!(state.installed_schemes.is_empty());
        assert!(state.installing_schemes.is_empty());
        assert!(state.declarations.is_empty());
        assert!(state.https_intercepts.is_empty());
    }

    #[test]
    fn custom_protocol_install_failure_rolls_back_declaration() {
        {
            let mut state = ENGINE_SCHEMES.lock().unwrap();
            state.schemes.insert("rollback".to_owned(), 0);
        }
        let session = Arc::new(WebviewSessionState::default());
        {
            let mut state = session.protocols.lock().unwrap();
            state
                .attached_webviews
                .insert("rollback-webview".to_owned(), "rollback-tag".to_owned());
        }

        let result = bind_custom_protocol_async_in_session_with(
            &session,
            "rollback-webview",
            "rollback",
            |_, _, _, _| {},
            |session, webview_id, native_tag, scheme| {
                finish_installation(session, webview_id, native_tag, scheme, false)?;
                Err(Error::from_reason("injected native install failure"))
            },
        );
        assert!(result.is_err());
        let state = session.protocols.lock().unwrap();
        assert!(!state.declarations.contains_key("rollback-webview"));
        assert!(!state.installing_schemes.contains_key("rollback-tag"));
        assert!(!state.installed_schemes.contains_key("rollback-tag"));
        assert_eq!(
            state
                .attached_webviews
                .get("rollback-webview")
                .map(String::as_str),
            Some("rollback-tag")
        );
        drop(state);

        // The public wrapper path without an attached controller queues the declaration.
        bind_custom_protocol_async_in_session(
            &session,
            "queued-webview",
            "rollback",
            |_, _, _, _| {},
        )
        .unwrap();
        let state = session.protocols.lock().unwrap();
        assert!(state
            .declarations
            .get("queued-webview")
            .is_some_and(|schemes| schemes.contains_key("rollback")));
    }

    #[test]
    fn stop_callback_is_stateless_zero_sized_function_item() {
        assert_eq!(std::mem::size_of_val(&handle_request_stop), 0);
    }
}

//! Pure, host-testable helpers for the OpenHarmony wry backend.
//!
//! Compiled for OHOS targets and for host unit tests via
//! `#[cfg(any(target_env = "ohos", test))]`. This module depends only on `std`
//! and crate-local public types (no tokio, no `openharmony-ability`), so
//! `cargo test -p wry --lib` can exercise it on the host while the `ohos`
//! module itself remains OHOS-target-only.

use std::collections::BTreeMap;

use crate::Rect;

/// Names of `WebViewAttributes` fields that the OHOS backend explicitly
/// ignores: `context`, `accept_first_mouse`, `back_forward_navigation_gestures`,
/// `proxy_config`, `background_throttling`, `general_autofill_enabled`.
/// Sorted lexicographically. `focused` is NOT listed: it is consumed through
/// `creation_plan` and applied via `handle.focus()` after creation.
///
/// Consumed by `new_inner` in a debug log so the ignored attributes are
/// observable at build time (no longer dead code).
pub(crate) fn unsupported_attr_names() -> &'static [&'static str] {
  &[
    "accept_first_mouse",
    "background_throttling",
    "context",
    "general_autofill_enabled",
    "proxy_config",
    "back_forward_navigation_gestures",
  ]
}

/// Stable error message for `WebView::delete_cookie` on OHOS: the platform
/// exposes no single-cookie deletion API.
///
/// Evaluation conclusion (design D11): keep the explicit `Err` instead of
/// simulating deletion by overwriting the cookie with an expired value.
/// ArkWeb's `CookieManager` has no single-cookie delete API; expiry-overwrite
/// relies on unverified `configCookieSync` delete semantics and needs exact
/// Domain/Path/Secure/HttpOnly matching that `wry::Cookie` callers may not
/// provide, so a failed overwrite would silently leave the cookie in place
/// (HttpOnly cookies cannot be reliably overwritten) and the failure would be
/// unobservable. `cookies_for_url` can still read cookies and
/// `clear_all_browsing_data` remains available; revisit only after on-device
/// verification of the overwrite semantics.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn delete_cookie_unsupported_message() -> &'static str {
  "delete_cookie is not supported on OHOS: the platform exposes no single-cookie deletion API"
}

/// Stable error message for `WebView::focus_parent` on OHOS: the bridge
/// exposes no blur or parent-focus operation.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn focus_parent_unsupported_message() -> &'static str {
  "focus_parent is not supported on OHOS: the bridge exposes no blur or parent-focus operation"
}

/// Input subset of `WebViewAttributes` + `PlatformSpecificWebViewAttributes`
/// consumed by the OHOS create path.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CreationInput {
  /// Whether the webview should be focused after creation.
  pub focused: bool,
  /// Whether the webview should be transparent.
  pub transparent: bool,
  /// Background color already formatted as an ArkWeb color string.
  pub background_color: Option<String>,
  /// Optional opaque parent container handle.
  pub parent_handle: Option<u32>,
  /// ArkWeb DOM storage access flag.
  pub dom_storage_access: Option<bool>,
  /// Mount into the underlay layer behind the native surface.
  pub underlay: Option<bool>,
  /// Use ArkWeb's native keyboard input directly.
  pub native_keyboard: Option<bool>,
}

/// Normalized creation attributes applied to the OHOS create request and the
/// post-create focus queue.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CreationPlan {
  /// Whether the webview should be focused after creation.
  pub focused: bool,
  /// Whether the webview should be transparent.
  pub transparent: bool,
  /// Background color already formatted as an ArkWeb color string.
  pub background_color: Option<String>,
  /// Optional opaque parent container handle.
  pub parent_handle: Option<u32>,
  /// ArkWeb DOM storage access flag.
  pub dom_storage_access: Option<bool>,
  /// Mount into the underlay layer behind the native surface.
  pub underlay: Option<bool>,
  /// Use ArkWeb's native keyboard input directly.
  pub native_keyboard: Option<bool>,
}

/// Maps the OHOS creation input onto the normalized creation plan.
pub(crate) fn creation_plan(input: &CreationInput) -> CreationPlan {
  CreationPlan {
    focused: input.focused,
    transparent: input.transparent,
    background_color: input.background_color.clone(),
    parent_handle: input.parent_handle,
    dom_storage_access: input.dom_storage_access,
    underlay: input.underlay,
    native_keyboard: input.native_keyboard,
  }
}

/// Geometry portion of a `NewWindowFeatures` value, split out so host tests
/// can construct it without a platform opener handle.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NewWindowGeometry {
  /// Requested content-area size.
  pub size: Option<dpi::LogicalSize<f64>>,
  /// Requested window position.
  pub position: Option<dpi::LogicalPosition<f64>>,
}

/// Maps optional new-window geometry parts onto `NewWindowGeometry`.
///
/// A size or position is only produced when both of its components are
/// present; a partial pair degrades to `None`.
pub(crate) fn new_window_features_from_parts(
  width: Option<f64>,
  height: Option<f64>,
  x: Option<f64>,
  y: Option<f64>,
) -> NewWindowGeometry {
  let size = match (width, height) {
    (Some(w), Some(h)) => Some(dpi::LogicalSize::new(w, h)),
    _ => None,
  };
  let position = match (x, y) {
    (Some(x), Some(y)) => Some(dpi::LogicalPosition::new(x, y)),
    _ => None,
  };
  NewWindowGeometry { size, position }
}

/// Payload of a drag-enter event: coordinates are preserved and the path list
/// is always empty because ArkWeb only exposes drag data on drop.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DragEnterPayload {
  /// Horizontal position relative to the webview.
  pub x: f64,
  /// Vertical position relative to the webview.
  pub y: f64,
  /// Always empty: ArkWeb's drag-enter event carries no path list.
  pub paths: Vec<String>,
}

/// Builds the OHOS drag-enter payload. Paths are never fabricated on enter
/// because ArkWeb's `onDragEnter` carries no path list; paths are only
/// available from `onDragDrop`.
pub(crate) fn drag_enter_payload(x: f64, y: f64) -> DragEnterPayload {
  DragEnterPayload {
    x,
    y,
    paths: Vec::new(),
  }
}

/// Merges initialization script bodies into a single `ScriptItem` body.
///
/// Empty input yields `None`; a single script is returned verbatim; multiple
/// scripts are joined in order with `";\n"` to preserve the dependency chain
/// and avoid ASI hazards.
pub(crate) fn merge_initialization_scripts(scripts: &[String]) -> Option<String> {
  match scripts {
    [] => None,
    [single] => Some(single.clone()),
    many => Some(many.join(";\n")),
  }
}

/// Builds a process-unique temporary PDF file name for printing.
#[cfg(test)]
pub(crate) fn print_temp_file_name(pid: u32, seq: u64) -> String {
  format!("wry_print_{pid}_{seq}.pdf")
}

/// Computes the per-webview `devtools_open` flag after a close attempt.
///
/// A successful `set_web_debugging_access(false)` clears the flag; a failed
/// attempt keeps the previous value.
pub(crate) fn devtools_state_after_close(success: bool, current: bool) -> bool {
  if success {
    false
  } else {
    current
  }
}

/// ArkWeb cookie configuration URL builder.
///
/// The `https://` scheme is fixed because ArkWeb's `configCookieSync` only
/// accepts an HTTP(S) target URL and the OHOS backend serves custom-protocol
/// pages through the `https://<label>.localhost` origin.
///
/// Normalization: `domain` is trimmed, leading dots are stripped, and the host
/// is lowercased. The host must not be empty or contain whitespace or any of
/// `; / ? # @ \`. A `host:port` suffix is accepted when the port is a decimal
/// number in `1..=65535`; bracketed IPv6 literals (`[::1]`, `[::1]:8443`) are
/// preserved with the same port validation. The path defaults to `/`, gains a
/// leading `/` when missing, and drops trailing slashes (except for `/`).
pub(crate) fn cookie_target_url(domain: &str, path: Option<&str>) -> Option<String> {
  let host = domain.trim().trim_start_matches('.').to_ascii_lowercase();
  if host.is_empty() || has_illegal_cookie_host_char(&host) {
    return None;
  }
  let host = normalize_cookie_host(&host)?;
  let raw_path = path.unwrap_or("");
  let normalized_path = if raw_path.is_empty() {
    "/".to_string()
  } else if raw_path.starts_with('/') {
    raw_path.to_string()
  } else {
    format!("/{raw_path}")
  };
  let trimmed_path = normalized_path.trim_end_matches('/');
  let normalized_path = if trimmed_path.is_empty() {
    "/".to_string()
  } else {
    trimmed_path.to_string()
  };
  Some(format!("https://{host}{normalized_path}"))
}

fn has_illegal_cookie_host_char(host: &str) -> bool {
  host.chars().any(|ch| {
    ch.is_whitespace() || matches!(ch, ';' | '/' | '?' | '#' | '@' | '\\')
  })
}

fn is_valid_cookie_port(port: &str) -> bool {
  !port.is_empty()
    && port.bytes().all(|byte| byte.is_ascii_digit())
    && port.parse::<u16>().is_ok_and(|value| value != 0)
}

fn normalize_cookie_host(host: &str) -> Option<String> {
  if host.starts_with('[') {
    let end = host.find(']')?;
    let inner = &host[1..end];
    if inner.is_empty()
      || !inner
        .bytes()
        .all(|byte| byte.is_ascii_hexdigit() || byte == b':' || byte == b'.')
    {
      return None;
    }
    let rest = &host[end + 1..];
    if rest.is_empty() {
      return Some(host.to_owned());
    }
    let port = rest.strip_prefix(':')?;
    return is_valid_cookie_port(port).then(|| host.to_owned());
  }
  match host.rsplit_once(':') {
    Some((name, port)) => {
      if name.is_empty() || !is_valid_cookie_port(port) {
        return None;
      }
      Some(host.to_owned())
    }
    None => Some(host.to_owned()),
  }
}

/// Converts a download destination path to a UTF-8 string for the bridge.
///
/// An empty path yields `None`. A valid UTF-8 path is returned verbatim; a
/// non-UTF-8 path is converted lossily with a warning on OHOS targets.
pub(crate) fn download_temp_path(path: &std::path::Path) -> Option<String> {
  if path.as_os_str().is_empty() {
    return None;
  }
  match path.to_str() {
    Some(text) if !text.is_empty() => Some(text.to_owned()),
    Some(_) => None,
    None => {
      #[cfg(target_env = "ohos")]
      log::warn!("[wry] download temp path is not valid UTF-8; using lossy conversion");
      let lossy = path.to_string_lossy().into_owned();
      if lossy.is_empty() {
        None
      } else {
        Some(lossy)
      }
    }
  }
}

/// Parses an IPC message URL, falling back to `about:blank` with a warning
/// when the URL is empty or not a valid URI.
pub(crate) fn ipc_uri_or_fallback(url: &str) -> http::Uri {
  if url.is_empty() {
    #[cfg(target_env = "ohos")]
    log::warn!("[wry] IPC message URL is empty; falling back to about:blank");
    return http::Uri::from_static("about:blank");
  }
  match url.parse::<http::Uri>() {
    Ok(uri) => uri,
    Err(error) => {
      #[cfg(target_env = "ohos")]
      log::warn!(
        "[wry] IPC message URL {url:?} is invalid ({error}); falling back to about:blank"
      );
      #[cfg(not(target_env = "ohos"))]
      let _ = error;
      http::Uri::from_static("about:blank")
    }
  }
}

/// Decision returned by [`print_gate`] for `print`/`create_pdf` dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrintGate {
  /// The page is loaded; dispatch without a warning.
  Proceed,
  /// The page is not loaded yet; warn and still dispatch the pending op.
  ProceedWithWarn,
}

/// Decides whether `print`/`create_pdf` should proceed with a warning.
pub(crate) fn print_gate(page_loaded: bool) -> PrintGate {
  if page_loaded {
    PrintGate::Proceed
  } else {
    PrintGate::ProceedWithWarn
  }
}

/// OHOS main-window id, aligned with tao's `WindowId(0)`.
pub(crate) const OHOS_MAIN_WINDOW_ID: i64 = 0;

/// Validates a requested zoom level and clamps positive finite values into
/// ArkWeb's effective result window `[1.0, 4.0]`.
///
/// Non-finite (`NaN`, `±inf`) and non-positive (`<= 0.0`) levels are rejected
/// with an explicit error instead of being forwarded to the handle layer.
/// Positive finite values keep the existing `clamp_zoom_target` semantics:
/// clamped into `[1.0, 4.0]` (webview2 `SetZoomFactor` parity: clamp instead of
/// reject).
pub(crate) fn validate_zoom_level(level: f64) -> Result<f64, String> {
  if !level.is_finite() || level <= 0.0 {
    return Err("zoom level must be a positive finite number".to_string());
  }
  Ok(level.clamp(1.0, 4.0))
}

/// Create-time bounds decision: whether the create request carries initial
/// style geometry and whether the bounds cache is seeded.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BoundsSeed {
  /// Initial style geometry for the create request. Present for both main and
  /// child webviews whenever `with_bounds` was called.
  pub style: Option<Rect>,
  /// Cache seed for `bounds()`. Present only when the style geometry is
  /// written; sentinel (`i32::MIN`) and non-finite components are screened
  /// out so they never enter the cache.
  pub cache: Option<Rect>,
}

/// Decides the create-time bounds write and cache seed.
///
/// Both main and child webviews apply an explicit `with_bounds` rect at
/// creation (previously only child webviews wrote the create style). The
/// cache is seeded only when the style is actually written; a bounds-less
/// webview keeps the default cache without a requested-but-never-applied rect.
pub(crate) fn bounds_seed(bounds: Option<Rect>) -> BoundsSeed {
  match bounds {
    Some(rect) => {
      let mut cache = Rect::default();
      merge_bounds_into_cache(&mut cache, rect);
      BoundsSeed {
        style: Some(rect),
        cache: Some(cache),
      }
    }
    None => BoundsSeed {
      style: None,
      cache: None,
    },
  }
}

// --- ability-F6: sentinel-safe bounds cache merge --------------------------------

/// The "component not set by this call" sentinel of the cross-repo OHOS wire
/// contract (tauri-runtime-wry `OHOS_BOUNDS_UNSET`, issue
/// Eulogizethesun/tauri#241): `i32::MIN` widened to f64. tauri-runtime-wry
/// sends it as a LOGICAL whole-axis pair (`ohos_unspecified_position` /
/// `ohos_unspecified_size`). wry keeps the exact value for its cache merge and
/// translates it to `None` in `PendingOp::SetBounds`; the ability layer treats
/// a `None` component as untouched and applies only the set ones.
pub(crate) const I32_MIN_SENTINEL: f64 = i32::MIN as f64;

/// Raw (x, y) components of a `dpi::Position` with NO logical/physical
/// conversion; sentinel screening must compare the caller's own units.
pub(crate) fn position_components(p: dpi::Position) -> (f64, f64) {
  match p {
    dpi::Position::Physical(v) => (f64::from(v.x), f64::from(v.y)),
    dpi::Position::Logical(v) => (v.x, v.y),
  }
}

/// Raw (width, height) components of a `dpi::Size` with NO logical/physical
/// conversion.
pub(crate) fn size_components(s: dpi::Size) -> (f64, f64) {
  match s {
    dpi::Size::Physical(v) => (f64::from(v.width), f64::from(v.height)),
    dpi::Size::Logical(v) => (v.width, v.height),
  }
}

/// ability-F6: the cache write of `InnerWebView::set_bounds` and the
/// create-time seed. A request carrying the [`I32_MIN_SENTINEL`] in a
/// component is a partial update for that component ("this component is not
/// set"); writing it into the public bounds cache would hand `bounds()`
/// readers -2147483648.0 as a real position/size.
///
/// Gate F5 (PR#26 review round 2): the merge is per COMPONENT, matching the
/// ability `set_bounds` wire's granularity (sentinel components become `None`
/// and are left untouched while the set ones apply). Whether a
/// single-component sentinel can arrive splits by input surface. The internal
/// producers -
/// tauri-runtime-wry's own construction sites - never emit a
/// single-component sentinel: the `SetSize` and `SetPosition` construction
/// sites send whole-axis sentinel pairs (`SetSize` rides
/// `ohos_unspecified_position()`, `SetPosition` rides
/// `ohos_unspecified_size()`, issue Eulogizethesun/tauri#241) while the
/// auto-resize re-apply leg sends all-real components (every rate times the
/// new window size, zero sentinels); no internal site hand-mixes a
/// single-component sentinel. But the public `set_bounds`
/// surface - a direct-wry consumer, or an application author whose request
/// passes through tauri core unchanged - can hand-craft a mixed partial such
/// as `Position::Logical(i32::MIN, 100.0)` today. Such a request is
/// REACHABLE input, not a hypothetical: per the wire contract (`i32::MIN` =
/// this component unset) a deliberate hand-crafted mix is a legal request,
/// so the per-component merge handles reachable input rather than being
/// purely defensive. Second-hop disclosure (review round 5): that legality
/// and this merge hold at the wry hop; the same input, relayed through
/// tauri core, also reaches runtime-wry's `WebviewMessage::SetBounds`
/// rate-cache write, which does NOT screen sentinels - it writes all four
/// rates (`x_rate`/`y_rate`/`width_rate`/`height_rate`) unconditionally for
/// a webview holding a rate cache, whereas the `SetSize` arm writes only
/// the width/height rates and the `SetPosition` arm only the x/y rates (the
/// sentinel component is not written). A hand-mixed sentinel therefore puts
/// `i32::MIN`-derived garbage values into that rate cache (only for a
/// webview holding a rate cache: on OHOS that is one created with explicit
/// bounds AND auto_resize armed at create; runtime arming never creates a
/// holder there because the `SetAutoResize` enable leg is a no-op on OHOS -
/// only desktop's enable leg re-derives rates from the live bounds), and the
/// next `TaoWindowEvent::Resized` fires the
/// auto-resize re-apply leg, which multiplies the garbage rates by the new
/// window size into a full real `Rect` and re-sends it - applied as usual.
/// The consequence is bounded and recoverable (any later real `set_bounds`
/// overwrites the rates), and the trigger requires an application author to
/// deliberately hand-craft `i32::MIN` components (pathological input); the
/// wry-side bounds-cache read-back invariant is unaffected. That second-hop
/// screening gap is a disclosed cross-repo limitation (issue
/// Eulogizethesun/tauri#241), not a defensive failure of this merge. Future
/// per-axis protocol growth is a further motive for the same behavior; the
/// F5 UT exists to pin this formula's correctness for that input class, not
/// to describe a production defect.
/// Per-component updates stay within one dpi variant
/// (a variant switch would mix units without a scale factor); a cross-variant
/// axis is only replaced when ALL of its components are set, otherwise the
/// cached axis is kept wholesale (conservative, the pre-F5 whole-axis
/// behavior).
///
/// Review #29 (NaN / ±inf screening): a NON-FINITE component counts as "not
/// set", exactly like the sentinel. The merge used to judge only
/// `!= I32_MIN_SENTINEL`, so a NaN / ±inf component (reachable input class:
/// only a hand-crafted `LogicalPosition` / `LogicalSize` — a `Physical`
/// variant widens from i32/u32 and can never be non-finite) passed the
/// sentinel test and was written into the cache verbatim, leaving
/// `bounds()` readers with a NaN / ±inf component until some later real
/// `set_bounds` overwrote it. With the gate the component keeps its cached
/// value instead — the same "unset component" semantics the sentinel path
/// already documents. Boundary (disclosed): this gate governs the cache
/// read-back only, unlike the sentinel translation in `PendingOp::SetBounds` —
/// the dispatched `PendingOp::SetBounds` still carries non-finite components
/// as `Some(NaN/±inf)` through the raw vp conversion. The ability layer
/// rejects that deterministically: `WebviewSetBoundsRequest::validate` in the
/// Rust bridge errors on non-finite x/y and on non-finite or negative
/// width/height, and the ArkTS `parseSetBoundsPayload` throws on the same
/// conditions, so such a request never applies (wry only logs the error).
pub(crate) fn merge_bounds_into_cache(cache: &mut Rect, incoming: Rect) {
  let (ix, iy) = position_components(incoming.position);
  // Review #29: `is_finite` screens NaN / ±inf alongside the sentinel —
  // NaN != sentinel, so the old check alone classified non-finite input as
  // "set".
  let x_set = ix != I32_MIN_SENTINEL && ix.is_finite();
  let y_set = iy != I32_MIN_SENTINEL && iy.is_finite();
  match (&mut cache.position, incoming.position) {
    // Same-variant: true per-component merge - the units are comparable.
    (dpi::Position::Logical(c), dpi::Position::Logical(i)) => {
      if x_set {
        c.x = i.x;
      }
      if y_set {
        c.y = i.y;
      }
    }
    // Physical positions are i32 pairs, so the (negative) sentinel CAN ride
    // here; the screening above governs each component independently.
    (dpi::Position::Physical(c), dpi::Position::Physical(i)) => {
      if x_set {
        c.x = i.x;
      }
      if y_set {
        c.y = i.y;
      }
    }
    // Cross-variant: only a full-axis replace is unit-safe; a cross-variant
    // mixed partial keeps the cached axis wholesale.
    (cached, incoming) => {
      if x_set && y_set {
        *cached = incoming;
      }
    }
  }
  let (iw, ih) = size_components(incoming.size);
  let w_set = iw != I32_MIN_SENTINEL && iw.is_finite();
  let h_set = ih != I32_MIN_SENTINEL && ih.is_finite();
  match (&mut cache.size, incoming.size) {
    (dpi::Size::Logical(c), dpi::Size::Logical(i)) => {
      if w_set {
        c.width = i.width;
      }
      if h_set {
        c.height = i.height;
      }
    }
    // A PhysicalSize component is u32 widened to f64 and can never equal the
    // negative sentinel, so this arm is always a full replace.
    (dpi::Size::Physical(c), dpi::Size::Physical(i)) => {
      if w_set {
        c.width = i.width;
      }
      if h_set {
        c.height = i.height;
      }
    }
    (cached, incoming) => {
      if w_set && h_set {
        *cached = incoming;
      }
    }
  }
}

/// Converts a response header value to a string, preserving non-UTF-8 bytes
/// through lossy conversion instead of dropping the value. Invalid UTF-8 is
/// logged as a warning on OHOS targets.
pub(crate) fn header_value_lossy(value: &[u8]) -> String {
  if std::str::from_utf8(value).is_err() {
    #[cfg(target_env = "ohos")]
    log::warn!("[wry] response header value is not valid UTF-8; using lossy conversion");
  }
  String::from_utf8_lossy(value).into_owned()
}

/// Builds a JSON error object payload `{"error":"<escaped message>"}` for a
/// failed script evaluation.
pub(crate) fn json_error_payload(msg: &str) -> String {
  let mut escaped = String::with_capacity(msg.len() + 16);
  for ch in msg.chars() {
    match ch {
      '"' => escaped.push_str("\\\""),
      '\\' => escaped.push_str("\\\\"),
      '\n' => escaped.push_str("\\n"),
      '\r' => escaped.push_str("\\r"),
      '\t' => escaped.push_str("\\t"),
      c if (c as u32) < 0x20 => {
        use std::fmt::Write;
        let _ = write!(escaped, "\\u{:04x}", c as u32);
      }
      c => escaped.push(c),
    }
  }
  format!("{{\"error\":\"{escaped}\"}}")
}

/// Resolves the eval-callback payload for an evaluation outcome.
///
/// Success keeps the existing semantics (result text; `None` -> empty string),
/// while a failure yields a JSON error object so the awaiting promise settles
/// with an observable error.
pub(crate) fn eval_callback_payload<E: std::fmt::Display>(
  result: &Result<Option<String>, E>,
) -> String {
  match result {
    Ok(Some(s)) => s.clone(),
    Ok(None) => String::new(),
    Err(e) => json_error_payload(&e.to_string()),
  }
}

/// Formats the bridge runtime initialization error with its failure stage.
pub(crate) fn bridge_init_error(stage: &str, detail: impl std::fmt::Display) -> String {
  format!("wry bridge runtime initialization failed ({stage}): {detail}")
}

/// Returns the cached shared initialization result, running `init` only once.
///
/// The stored error is cloned on every later call so a failed shared
/// initialization keeps reporting the same error without re-running `init`.
pub(crate) fn shared_init_result<T: Clone>(
  cell: &std::sync::OnceLock<Result<T, String>>,
  init: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
  cell.get_or_init(init).clone()
}

/// Adjusts forwarded HTTPS intercept request headers and body.
///
/// With a body: `transfer-encoding` is removed (the body was already
/// de-chunked by `read_to_end`), `content-length` is preserved or inserted
/// from the body length, and the body is forwarded. Without a body both
/// framing headers are removed.
pub(crate) fn apply_https_intercept_body(
  headers: BTreeMap<String, String>,
  body: Option<&[u8]>,
) -> (BTreeMap<String, String>, Option<Vec<u8>>) {
  let mut headers = headers;
  match body {
    Some(bytes) => {
      headers.retain(|name, _| !name.eq_ignore_ascii_case("transfer-encoding"));
      let has_content_length = headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case("content-length"));
      if !has_content_length {
        headers.insert("content-length".to_string(), bytes.len().to_string());
      }
      (headers, Some(bytes.to_vec()))
    }
    None => {
      headers.retain(|name, _| {
        !name.eq_ignore_ascii_case("content-length")
          && !name.eq_ignore_ascii_case("transfer-encoding")
      });
      (headers, None)
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn creation_plan_applies_focus_and_geometry() {
    let input = CreationInput {
      focused: true,
      transparent: true,
      background_color: Some("#FF0000".to_string()),
      ..Default::default()
    };
    let plan = creation_plan(&input);
    assert!(plan.focused);
    assert!(plan.transparent);
    assert_eq!(plan.background_color.as_deref(), Some("#FF0000"));
  }

  #[test]
  fn creation_plan_carries_ohos_builder_fields() {
    let input = CreationInput {
      parent_handle: Some(7),
      dom_storage_access: Some(true),
      underlay: Some(true),
      native_keyboard: Some(true),
      ..Default::default()
    };
    let plan = creation_plan(&input);
    assert_eq!(plan.parent_handle, Some(7));
    assert_eq!(plan.dom_storage_access, Some(true));
    assert_eq!(plan.underlay, Some(true));
    assert_eq!(plan.native_keyboard, Some(true));
  }

  #[test]
  fn unsupported_attrs_are_listed() {
    let names = unsupported_attr_names();
    assert_eq!(
      names,
      &[
        "accept_first_mouse",
        "background_throttling",
        "context",
        "general_autofill_enabled",
        "proxy_config",
        "back_forward_navigation_gestures",
      ]
    );
    assert_eq!(names.len(), 6);
    assert!(!names.contains(&"focused"));
    assert!(!names.contains(&"bounds"));
    // Building a default plan must not panic.
    let _ = creation_plan(&CreationInput::default());
  }

  #[test]
  fn new_window_features_maps_optional_geometry() {
    let geom = new_window_features_from_parts(Some(800.0), Some(600.0), Some(10.0), Some(20.0));
    assert_eq!(geom.size, Some(dpi::LogicalSize::new(800.0, 600.0)));
    assert_eq!(geom.position, Some(dpi::LogicalPosition::new(10.0, 20.0)));

    let empty = new_window_features_from_parts(None, None, None, None);
    assert_eq!(empty.size, None);
    assert_eq!(empty.position, None);
  }

  #[test]
  fn drag_enter_payload_keeps_coords_and_empty_paths() {
    let payload = drag_enter_payload(12.0, 34.0);
    assert_eq!(payload.x, 12.0);
    assert_eq!(payload.y, 34.0);
    assert!(payload.paths.is_empty());

    let origin = drag_enter_payload(0.0, 0.0);
    assert_eq!(origin.x, 0.0);
    assert_eq!(origin.y, 0.0);
    assert!(origin.paths.is_empty());
  }

  #[test]
  fn initialization_scripts_merge_in_order() {
    let scripts = vec!["a()".to_string(), "b()".to_string()];
    assert_eq!(
      merge_initialization_scripts(&scripts).as_deref(),
      Some("a();\nb()")
    );
    assert_eq!(
      merge_initialization_scripts(&["x()".to_string()]).as_deref(),
      Some("x()")
    );
    assert_eq!(merge_initialization_scripts(&[]), None);
  }

  #[test]
  fn print_temp_file_name_is_unique_per_sequence() {
    let first = print_temp_file_name(1234, 1);
    let second = print_temp_file_name(1234, 2);
    assert_eq!(first, "wry_print_1234_1.pdf");
    assert_eq!(second, "wry_print_1234_2.pdf");
    assert_ne!(first, second);
    assert!(first.starts_with("wry_print_1234_"));
    assert!(first.ends_with(".pdf"));
    assert!(second.ends_with(".pdf"));
  }

  #[test]
  fn devtools_close_success_clears_state() {
    assert!(!devtools_state_after_close(true, true));
    assert!(!devtools_state_after_close(true, false));
  }

  #[test]
  fn devtools_close_failure_keeps_state() {
    assert!(devtools_state_after_close(false, true));
    assert!(!devtools_state_after_close(false, false));
  }

  #[test]
  fn cookie_target_url_includes_path_and_dot() {
    assert_eq!(
      cookie_target_url("example.com", Some("/app")).as_deref(),
      Some("https://example.com/app")
    );
    assert_eq!(
      cookie_target_url(".example.com", Some("/app")).as_deref(),
      Some("https://example.com/app")
    );
    assert_eq!(
      cookie_target_url("example.com", Some("app")).as_deref(),
      Some("https://example.com/app")
    );
    assert_eq!(
      cookie_target_url("example.com", Some("")).as_deref(),
      Some("https://example.com/")
    );
    assert_eq!(
      cookie_target_url("example.com", None).as_deref(),
      Some("https://example.com/")
    );
  }

  #[test]
  fn cookie_target_url_without_domain_is_none() {
    assert_eq!(cookie_target_url("", None), None);
    assert_eq!(cookie_target_url("   ", Some("/x")), None);
    assert_eq!(cookie_target_url(".", Some("/x")), None);
  }

  #[test]
  fn header_value_lossy_preserves_non_utf8() {
    let value = header_value_lossy(&[0x66, 0xff, 0x6f]);
    assert_eq!(value, "f\u{FFFD}o");
    assert!(!value.is_empty());
    assert!(value.contains('\u{FFFD}'));
    assert_eq!(header_value_lossy(b"ok"), "ok");
  }

  #[test]
  fn eval_callback_payload_error_is_json_object() {
    let err: Result<Option<String>, &str> = Err("bridge gone");
    assert_eq!(eval_callback_payload(&err), "{\"error\":\"bridge gone\"}");
    let escaped: Result<Option<String>, &str> = Err("a\"b\n");
    assert_eq!(eval_callback_payload(&escaped), "{\"error\":\"a\\\"b\\n\"}");
  }

  #[test]
  fn json_error_payload_escapes_backslash_and_control_chars() {
    assert_eq!(
      json_error_payload("a\\b\rc\td\u{1}"),
      "{\"error\":\"a\\\\b\\rc\\td\\u0001\"}"
    );
  }

  #[test]
  fn eval_callback_payload_success_passthrough() {
    let some: Result<Option<String>, &str> = Ok(Some("42".to_string()));
    let none: Result<Option<String>, &str> = Ok(None);
    assert_eq!(eval_callback_payload(&some), "42");
    assert_eq!(eval_callback_payload(&none), "");
  }

  #[test]
  fn bridge_init_error_includes_stage_and_detail() {
    assert_eq!(
      bridge_init_error("create runtime", "os error 11"),
      "wry bridge runtime initialization failed (create runtime): os error 11"
    );
  }

  #[test]
  fn shared_init_retries_return_same_error() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::OnceLock;

    let cell: OnceLock<Result<u32, String>> = OnceLock::new();
    let calls = AtomicUsize::new(0);
    let init = || {
      calls.fetch_add(1, Ordering::SeqCst);
      Err("boom".to_string())
    };
    assert_eq!(shared_init_result(&cell, init), Err("boom".to_string()));
    assert_eq!(shared_init_result(&cell, init), Err("boom".to_string()));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
  }

  #[test]
  fn https_intercept_body_keeps_content_length() {
    let mut headers = BTreeMap::new();
    headers.insert("content-length".to_string(), "3".to_string());
    headers.insert("transfer-encoding".to_string(), "chunked".to_string());
    let (forwarded_headers, body) = apply_https_intercept_body(headers, Some(b"abc"));
    assert_eq!(body.as_deref(), Some(&b"abc"[..]));
    assert_eq!(
      forwarded_headers.get("content-length").map(String::as_str),
      Some("3")
    );
    assert!(!forwarded_headers.contains_key("transfer-encoding"));

    let mut missing = BTreeMap::new();
    missing.insert("transfer-encoding".to_string(), "chunked".to_string());
    let (forwarded_headers, body) = apply_https_intercept_body(missing, Some(b"abc"));
    assert_eq!(body.as_deref(), Some(&b"abc"[..]));
    assert_eq!(
      forwarded_headers.get("content-length").map(String::as_str),
      Some("3")
    );
    assert!(!forwarded_headers.contains_key("transfer-encoding"));
  }

  #[test]
  fn https_intercept_without_body_drops_framing() {
    let mut headers = BTreeMap::new();
    headers.insert("content-length".to_string(), "5".to_string());
    headers.insert("transfer-encoding".to_string(), "chunked".to_string());
    headers.insert("x-keep".to_string(), "1".to_string());
    let (forwarded_headers, body) = apply_https_intercept_body(headers, None);
    assert!(body.is_none());
    assert!(!forwarded_headers.contains_key("content-length"));
    assert!(!forwarded_headers.contains_key("transfer-encoding"));
    assert_eq!(
      forwarded_headers.get("x-keep").map(String::as_str),
      Some("1")
    );
  }

  #[test]
  fn delete_cookie_error_message_is_stable() {
    let message = delete_cookie_unsupported_message();
    assert!(!message.is_empty());
    assert_eq!(
      message,
      "delete_cookie is not supported on OHOS: the platform exposes no single-cookie deletion API"
    );
  }

  #[test]
  fn delete_cookie_keeps_explicit_err_source() {
    let pure = include_str!("ohos_pure.rs");
    let doc_start = pure
      .find("/// Stable error message for `WebView::delete_cookie`")
      .unwrap();
    let doc_end = pure[doc_start..]
      .find("pub(crate) fn delete_cookie_unsupported_message")
      .unwrap()
      + doc_start;
    let doc = &pure[doc_start..doc_end];
    assert!(doc.contains("Evaluation conclusion"));
    assert!(doc.contains("explicit `Err`"));

    let ohos = include_str!("ohos/mod.rs");
    let start = ohos.find("pub fn delete_cookie(&self").unwrap();
    let end = ohos[start..].find("pub fn cookies_for_url").unwrap() + start;
    let body = &ohos[start..end];
    assert!(body.contains("Evaluation"));
    assert!(body.contains("unsupported_webview_error"));
    assert!(body.contains("delete_cookie_unsupported_message"));
    assert!(!body.contains("configCookieSync("));
  }

  #[test]
  fn cookie_target_url_normalizes_case_ports_and_paths() {
    assert_eq!(
      cookie_target_url("Example.COM", Some("foo/")).as_deref(),
      Some("https://example.com/foo")
    );
    assert_eq!(
      cookie_target_url("example.com:8443", Some("/bar")).as_deref(),
      Some("https://example.com:8443/bar")
    );
    assert_eq!(
      cookie_target_url("example.com:65535", Some("/")).as_deref(),
      Some("https://example.com:65535/")
    );
    assert_eq!(
      cookie_target_url("example.com:8443", Some("/bar/")).as_deref(),
      Some("https://example.com:8443/bar")
    );
    assert_eq!(
      cookie_target_url("example.com", Some("/")).as_deref(),
      Some("https://example.com/")
    );
    assert_eq!(
      cookie_target_url("example.com", Some("//")).as_deref(),
      Some("https://example.com/")
    );
    assert_eq!(
      cookie_target_url("  .Example.com  ", Some("app/")).as_deref(),
      Some("https://example.com/app")
    );
  }

  #[test]
  fn cookie_target_url_rejects_bad_ports_and_illegal_hosts() {
    for bad in [
      "example.com:0",
      "example.com:65536",
      "example.com:99999",
      "example.com:abc",
      "example.com:",
      ":8443",
      "exa mple.com",
      "example.com;x",
      "example.com/x",
      "example.com?x",
      "example.com#x",
      "example.com@x",
      "example.com\\x",
    ] {
      assert_eq!(
        cookie_target_url(bad, Some("/")),
        None,
        "host {bad:?} should be rejected"
      );
    }
    assert_eq!(cookie_target_url("   ", None), None);
    assert_eq!(cookie_target_url(".", None), None);
    assert_eq!(cookie_target_url("...", None), None);
  }

  #[test]
  fn cookie_target_url_keeps_ipv6_brackets() {
    assert_eq!(
      cookie_target_url("[::1]", Some("/x")).as_deref(),
      Some("https://[::1]/x")
    );
    assert_eq!(
      cookie_target_url("[::1]:8443", Some("/x")).as_deref(),
      Some("https://[::1]:8443/x")
    );
    assert_eq!(cookie_target_url("[::1]:0", Some("/x")), None);
    assert_eq!(cookie_target_url("[::1]:65536", Some("/x")), None);
    assert_eq!(cookie_target_url("[::1", Some("/x")), None);
    assert_eq!(cookie_target_url("[::1]extra", Some("/x")), None);
    assert_eq!(cookie_target_url("[]", Some("/x")), None);
  }

  #[test]
  fn download_temp_path_handles_empty_and_normal() {
    assert_eq!(download_temp_path(std::path::Path::new("")), None);
    assert_eq!(
      download_temp_path(std::path::Path::new("/data/x")),
      Some("/data/x".to_string())
    );
  }

  #[cfg(windows)]
  #[test]
  fn download_temp_path_lossy_for_non_utf8() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    let path = std::path::PathBuf::from(OsString::from_wide(&[0x66, 0xD800]));
    let result = download_temp_path(&path).expect("lossy path is still returned");
    assert!(result.contains('\u{FFFD}'));
    assert!(result.starts_with('f'));
  }

  #[cfg(unix)]
  #[test]
  fn download_temp_path_lossy_for_non_utf8() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let path = std::path::PathBuf::from(OsString::from_vec(vec![0x66, 0xff]));
    let result = download_temp_path(&path).expect("lossy path is still returned");
    assert!(result.contains('\u{FFFD}'));
    assert!(result.starts_with('f'));
  }

  #[test]
  fn ipc_uri_or_fallback_handles_empty_invalid_and_valid() {
    assert_eq!(ipc_uri_or_fallback("").to_string(), "about:blank");
    assert_eq!(ipc_uri_or_fallback("not a uri").to_string(), "about:blank");
    assert_eq!(
      ipc_uri_or_fallback("https://example.com/ipc").to_string(),
      "https://example.com/ipc"
    );
  }

  #[test]
  fn print_gate_warns_when_page_not_loaded() {
    assert_eq!(print_gate(false), PrintGate::ProceedWithWarn);
    assert_eq!(print_gate(true), PrintGate::Proceed);
    assert_eq!(OHOS_MAIN_WINDOW_ID, 0);
  }

  #[test]
  fn focus_parent_error_message_is_stable() {
    let message = focus_parent_unsupported_message();
    assert!(!message.is_empty());
    assert_eq!(
      message,
      "focus_parent is not supported on OHOS: the bridge exposes no blur or parent-focus operation"
    );
  }

  #[test]
  fn validate_zoom_level_rejects_non_positive_and_non_finite() {
    for bad in [
      0.0,
      -0.0,
      -1.0,
      f64::NAN,
      f64::INFINITY,
      f64::NEG_INFINITY,
    ] {
      let err = validate_zoom_level(bad).expect_err("invalid zoom level must be rejected");
      assert!(
        err.contains("positive finite"),
        "error for {bad:?} should mention positive finite: {err}"
      );
    }
  }

  #[test]
  fn validate_zoom_level_clamps_positive_levels() {
    assert_eq!(validate_zoom_level(0.5), Ok(1.0));
    assert_eq!(validate_zoom_level(1.0), Ok(1.0));
    assert_eq!(validate_zoom_level(2.5), Ok(2.5));
    assert_eq!(validate_zoom_level(4.0), Ok(4.0));
    assert_eq!(validate_zoom_level(5.0), Ok(4.0));
    assert_eq!(validate_zoom_level(f64::MIN_POSITIVE), Ok(1.0));
  }

  fn logical_rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
    Rect {
      position: dpi::LogicalPosition::new(x, y).into(),
      size: dpi::LogicalSize::new(w, h).into(),
    }
  }

  #[test]
  fn bounds_seed_main_window_with_bounds_writes_style_and_cache() {
    let rect = logical_rect(10.0, 20.0, 800.0, 600.0);
    let seed = bounds_seed(Some(rect));
    assert_eq!(seed.style, Some(rect));
    let cache = seed.cache.expect("cache seed present");
    match cache.position {
      dpi::Position::Logical(p) => {
        assert_eq!(p.x, 10.0);
        assert_eq!(p.y, 20.0);
      }
      other => panic!("expected logical position, got {other:?}"),
    }
    match cache.size {
      dpi::Size::Logical(s) => {
        assert_eq!(s.width, 800.0);
        assert_eq!(s.height, 600.0);
      }
      other => panic!("expected logical size, got {other:?}"),
    }
  }

  #[test]
  fn bounds_seed_child_window_with_bounds_writes_style_and_cache() {
    let rect = logical_rect(1.0, 2.0, 300.0, 200.0);
    let seed = bounds_seed(Some(rect));
    assert_eq!(seed.style, Some(rect));
    assert!(seed.cache.is_some());
  }

  #[test]
  fn bounds_seed_without_bounds_writes_nothing_and_does_not_seed_cache() {
    let seed = bounds_seed(None);
    assert_eq!(seed.style, None);
    assert_eq!(seed.cache, None);
  }

  #[test]
  fn bounds_seed_screens_i32_min_sentinel_from_cache() {
    let rect = Rect {
      position: dpi::Position::Logical(dpi::LogicalPosition::new(i32::MIN as f64, 5.0)),
      size: dpi::Size::Logical(dpi::LogicalSize::new(400.0, i32::MIN as f64)),
    };
    let seed = bounds_seed(Some(rect));
    assert_eq!(seed.style, Some(rect));
    let cache = seed.cache.expect("cache seed present");
    match cache.position {
      dpi::Position::Logical(p) => {
        assert_eq!(p.x, 0.0);
        assert_eq!(p.y, 5.0);
      }
      other => panic!("expected logical position, got {other:?}"),
    }
    match cache.size {
      dpi::Size::Logical(s) => {
        assert_eq!(s.width, 400.0);
        assert_eq!(s.height, 0.0);
      }
      other => panic!("expected logical size, got {other:?}"),
    }
  }

  /// Returns the production half of an OHOS source file: everything before the
  /// device-target `#[cfg(test)] mod tests` module. `#[cfg(test)]` also appears
  /// on individual production items, so the split must anchor on the test
  /// module header rather than the first `#[cfg(test)]` marker.
  fn production_source(source: &str) -> &str {
    source
      .split("\n#[cfg(test)]\nmod tests {")
      .next()
      .unwrap_or(source)
  }

  #[test]
  fn wry_ohos_no_tokio_source() {
    let pure = production_source(include_str!("ohos_pure.rs"));
    assert!(!pure.contains("tokio::"), "ohos_pure must not reference tokio");
    let ohos = production_source(include_str!("ohos/mod.rs"));
    // The pre-existing BridgeExecutor background runtime is the one sanctioned
    // tokio user in wry's OHOS backend (design D14: p3 reuses it and adds no
    // new tokio usage). Strip that section and assert the rest is tokio-free.
    let start = ohos
      .find("// \u{2500}\u{2500}\u{2500} BridgeExecutor")
      .expect("BridgeExecutor section marker exists");
    let end = ohos
      .find("// \u{2500}\u{2500}\u{2500} PendingOp")
      .expect("PendingOp section marker exists");
    assert!(start < end, "BridgeExecutor section precedes PendingOp");
    let outside_bridge_executor = format!("{}{}", &ohos[..start], &ohos[end..]);
    assert!(
      !outside_bridge_executor.contains("tokio::"),
      "OHOS production code outside BridgeExecutor must not reference tokio::"
    );
  }

  #[test]
  fn wry_eval_comment_mentions_payload() {
    let source = production_source(include_str!("ohos/mod.rs"));
    let start = source.find("#194").expect("#194 eval comment exists");
    let snippet = &source[start..(start + 600).min(source.len())];
    assert!(snippet.contains("eval_callback_payload"));
    assert!(!snippet.contains("literal \"null\""));
  }

  #[test]
  fn wry_unsupported_attrs_used() {
    let pure = production_source(include_str!("ohos_pure.rs"));
    assert!(
      !pure.contains("#[cfg_attr(not(test), allow(dead_code))]\npub(crate) fn unsupported_attr_names"),
      "unsupported_attr_names must not be dead-code allowed"
    );
    let ohos = production_source(include_str!("ohos/mod.rs"));
    assert!(ohos.contains("unsupported_attr_names"));
  }

  #[test]
  fn wry_drag_return_doc_source() {
    let lib = production_source(include_str!("lib.rs"));
    assert!(lib.contains("OHOS ignores the return value"));
    let lib_flat = lib.replace("///", " ");
    let lib_normalized = lib_flat.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(lib_normalized.contains("always carry empty `paths`"));
    let ohos = production_source(include_str!("ohos/mod.rs"));
    assert!(ohos.contains("OHOS ignores the return value"));
    assert!(ohos.contains("carries no path list"));
  }

  #[test]
  fn wry_ohos_constants_and_logs_source() {
    let ohos = production_source(include_str!("ohos/mod.rs"));
    assert!(ohos.contains("OHOS_MAIN_WINDOW_ID"));
    assert!(!ohos.contains("window_id.unwrap_or(0)"));
    let send_start = ohos
      .find("tx.send(handle.cookies_with_url(url).await)")
      .expect("cookies worker send exists");
    let send_snippet = &ohos[send_start..(send_start + 300).min(ohos.len())];
    assert!(send_snippet.contains("log::warn!"));
    let close_start = ohos
      .find("fn devtools_close_intent")
      .expect("devtools_close_intent exists");
    let close_snippet = &ohos[close_start..(close_start + 500).min(ohos.len())];
    assert!(close_snippet.contains("log::debug!"));
  }

  #[test]
  fn wry_ohos_create_bounds_and_print_source() {
    let ohos = production_source(include_str!("ohos/mod.rs"));
    assert!(!ohos.contains("if is_child && bounds.is_some()"));
    assert!(ohos.contains("bounds_seed("));
    assert!(ohos.contains("print_gate("));
    assert!(ohos.contains("validate_zoom_level("));
    assert!(ohos.contains("download_temp_path("));
    assert!(ohos.contains("ipc_uri_or_fallback("));
  }
}

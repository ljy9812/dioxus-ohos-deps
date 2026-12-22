//! Pure, host-testable helpers for the OpenHarmony wry backend.
//!
//! Compiled for OHOS targets and for host unit tests via
//! `#[cfg(any(target_env = "ohos", test))]`. This module depends only on `std`
//! and crate-local public types (no tokio, no `openharmony-ability`), so
//! `cargo test -p wry --lib` can exercise it on the host while the `ohos`
//! module itself remains OHOS-target-only.

use std::collections::BTreeMap;

/// Names of `WebViewAttributes` fields that the OHOS backend explicitly
/// ignores. Sorted lexicographically. `focused` is NOT listed: it is consumed
/// through `creation_plan` and applied via `handle.focus()` after creation.
#[cfg_attr(not(test), allow(dead_code))]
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

/// Builds the OHOS drag-enter payload. Paths are never fabricated on enter.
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

/// Builds the ArkWeb cookie configuration URL from the cookie's domain and
/// path. Returns `None` when the domain is empty after trimming and removing
/// leading dots (the caller then falls back to the current page URL).
pub(crate) fn cookie_target_url(domain: &str, path: Option<&str>) -> Option<String> {
  let host = domain.trim().trim_start_matches('.');
  if host.is_empty() {
    return None;
  }
  let normalized_path = match path {
    None | Some("") => "/".to_string(),
    Some(path) if path.starts_with('/') => path.to_string(),
    Some(path) => format!("/{path}"),
  };
  Some(format!("https://{host}{normalized_path}"))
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
  fn focus_parent_error_message_is_stable() {
    let message = focus_parent_unsupported_message();
    assert!(!message.is_empty());
    assert_eq!(
      message,
      "focus_parent is not supported on OHOS: the bridge exposes no blur or parent-focus operation"
    );
  }
}

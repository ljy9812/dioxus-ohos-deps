//! Pure, host-testable helpers for the OpenHarmony tao backend.
//!
//! Compiled for OHOS targets and for host unit tests via
//! `#[cfg(any(target_env = "ohos", test))]`. This module depends only on `std`
//! and crate-local types (no tokio, no `openharmony-ability`), so
//! `cargo test -p tao --lib` can exercise it on the host while the `ohos`
//! module itself remains OHOS-target-only.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard};

use crate::event::ElementState;
use crate::keyboard::{KeyCode, NativeKeyCode};
use crate::window::UserAttentionType;

/// Input subset of `WindowAttributes` consumed by the OHOS creation seed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CreationInput {
  /// Requested inner size in physical pixels.
  pub inner_size: Option<(u32, u32)>,
  /// Requested outer position in physical pixels.
  pub position: Option<(i32, i32)>,
  /// Background color already formatted as `#RRGGBB`.
  pub background_color: Option<String>,
  /// Whether the window should be focused after creation.
  pub focused: bool,
  /// Whether the window should accept focus.
  pub focusable: bool,
  /// Whether the window should be visible.
  pub visible: bool,
  /// Preferred color theme (`"dark"` or `"light"`).
  pub preferred_theme: Option<String>,
  /// Presence indicates a window icon was requested (unsupported on OHOS).
  pub window_icon: Option<()>,
}

/// Normalized creation attributes applied by the OHOS creation seed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CreationPlan {
  /// Combined `(x, y, width, height)` bounds when both position and size are set.
  pub bounds: Option<(i32, i32, u32, u32)>,
  /// Requested inner size in physical pixels.
  pub inner_size: Option<(u32, u32)>,
  /// Requested outer position in physical pixels.
  pub position: Option<(i32, i32)>,
  /// Background color already formatted as `#RRGGBB`.
  pub background_color: Option<String>,
  /// Whether the window should be focused after creation.
  pub focused: bool,
  /// Whether the window should accept focus.
  pub focusable: bool,
  /// Whether the window should be visible.
  pub visible: bool,
  /// Preferred color theme (`"dark"` or `"light"`).
  pub preferred_theme: Option<String>,
  /// True when a window icon was requested and must be ignored with a warning.
  pub icon_ignored: bool,
}

/// Maps the OHOS creation input onto the normalized creation plan.
pub(crate) fn creation_plan(input: &CreationInput) -> CreationPlan {
  let bounds = match (input.position, input.inner_size) {
    (Some((x, y)), Some((width, height))) => Some((x, y, width, height)),
    _ => None,
  };
  CreationPlan {
    bounds,
    inner_size: input.inner_size,
    position: input.position,
    background_color: input.background_color.clone(),
    focused: input.focused,
    focusable: input.focusable,
    visible: input.visible,
    preferred_theme: input.preferred_theme.clone(),
    icon_ignored: input.window_icon.is_some(),
  }
}

/// Seeds the window title cache from the builder title.
pub(crate) fn initial_title_cache(title: Option<&str>) -> Option<String> {
  title.map(str::to_owned)
}

/// Locks `mutex`, recovering the inner value when the lock was poisoned.
pub(crate) fn lock_or_recover<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
  mutex
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Combined readiness predicate for queued window ops.
///
/// The window creation handshake must be complete for every window; in
/// addition, the primary window (id 0) has no ArkTS creation handshake to
/// await, so its ops are only ready once the ability window bridge client can
/// already be resolved (`app.window().is_ok()`). Without this gate the
/// creation seeds for id 0 would execute while the bridge is still down and be
/// dropped instead of being replayed once it becomes available.
pub(crate) fn window_ops_ready(window_id: i64, creation_ready: bool, bridge_ready: bool) -> bool {
  creation_ready && (window_id != 0 || bridge_ready)
}

/// Decision for an asynchronous window setter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeferredOutcome {
  /// Client available and window id present: dispatch now.
  Dispatch,
  /// Window id present but client unavailable: queue for replay.
  Queue,
  /// No window id: the operation is not supported.
  NotSupported,
}

/// Decides how an asynchronous setter should dispatch based on client
/// availability and the presence of a window id.
pub(crate) fn deferred_setter_outcome(has_client: bool, window_id: Option<i64>) -> DeferredOutcome {
  match (has_client, window_id) {
    (_, None) => DeferredOutcome::NotSupported,
    (true, Some(_)) => DeferredOutcome::Dispatch,
    (false, Some(_)) => DeferredOutcome::Queue,
  }
}

/// Snapshot of the sub-window visibility mirror bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct VisibilityMirror {
  pub visible: bool,
  pub minimized: bool,
}

/// Returns the mirror state to store after a hide attempt: on success the
/// hidden state, on failure the pre-call snapshot.
pub(crate) fn rollback_visibility<E>(
  before: VisibilityMirror,
  result: Result<(), E>,
) -> VisibilityMirror {
  match result {
    Ok(()) => VisibilityMirror {
      visible: false,
      minimized: true,
    },
    Err(_) => before,
  }
}

/// `set_cursor_position` remains unsupported on OHOS.
pub(crate) fn cursor_position_result() -> Result<(), &'static str> {
  Err("set_cursor_position is not supported on OHOS")
}

/// Origin of a window resize notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Window variant is exercised by host tests and WindowResize routing
pub(crate) enum ResizeSource {
  /// Outer window geometry change (`windowSizeChange`).
  Window,
  /// Render surface (drawable) geometry change.
  Surface,
}

/// Decision for a resize event after cache-based deduplication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResizeDispatch {
  /// Dispatch `WindowEvent::Resized` with the new inner size.
  Resized(u32, u32),
  /// Same inner size as the last dispatched one: skip.
  Dedup,
  /// Outer-only change: update outer cache, never dispatch `Resized`.
  UpdateOuterOnly,
}

/// Decides whether a resize should dispatch `Resized`, updating `cache` with
/// the last dispatched inner size when a surface resize is dispatched.
pub(crate) fn resize_dispatch(
  source: ResizeSource,
  inner_rect: (u32, u32),
  cache: &mut Option<(u32, u32)>,
) -> ResizeDispatch {
  match source {
    ResizeSource::Window => ResizeDispatch::UpdateOuterOnly,
    ResizeSource::Surface => {
      if *cache == Some(inner_rect) {
        ResizeDispatch::Dedup
      } else {
        *cache = Some(inner_rect);
        ResizeDispatch::Resized(inner_rect.0, inner_rect.1)
      }
    }
  }
}

/// Highest OHOS keycode scanned when building the reverse scancode table.
pub(crate) const MAX_OHOS_SCANCODE: u32 = 4096;

/// Element state for a key action, or `None` when the action is neither a
/// press nor a release (and must therefore be ignored).
pub(crate) fn key_state_for_action(down: bool, up: bool) -> Option<ElementState> {
  match (down, up) {
    (true, false) => Some(ElementState::Pressed),
    (false, true) => Some(ElementState::Released),
    _ => None,
  }
}

/// Pure subset of the ability IME event variants used for mapping decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
pub(crate) enum ImeEventKind {
  Text,
  Backspace,
  Enter,
  ImeHide,
  ImeShow,
  DeleteForward,
  MoveCursorUp,
  MoveCursorDown,
  MoveCursorLeft,
  MoveCursorRight,
  Preview,
  FinishPreview,
  Selection,
  ExtendAction,
}

/// Synthetic key emitted for IME actions that have no dedicated tao event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyntheticKey {
  Backspace,
  Enter,
  Delete,
  ArrowUp,
  ArrowDown,
  ArrowLeft,
  ArrowRight,
}

/// Mapping decision for one IME event kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ImeMapping {
  /// Forward the text as `ReceivedImeText`.
  ReceivedText,
  /// Emit a synthetic key event.
  Synthetic(SyntheticKey),
  /// Log only (tao 0.35 has no IME preview/selection event).
  LogOnly(&'static str),
}

/// Maps an IME event kind to its dispatch action.
pub(crate) fn ime_mapping(kind: ImeEventKind) -> ImeMapping {
  match kind {
    ImeEventKind::Text => ImeMapping::ReceivedText,
    ImeEventKind::Backspace => ImeMapping::Synthetic(SyntheticKey::Backspace),
    ImeEventKind::Enter => ImeMapping::Synthetic(SyntheticKey::Enter),
    ImeEventKind::ImeHide => ImeMapping::Synthetic(SyntheticKey::Enter),
    ImeEventKind::ImeShow => ImeMapping::LogOnly("ime-show"),
    ImeEventKind::DeleteForward => ImeMapping::Synthetic(SyntheticKey::Delete),
    ImeEventKind::MoveCursorUp => ImeMapping::Synthetic(SyntheticKey::ArrowUp),
    ImeEventKind::MoveCursorDown => ImeMapping::Synthetic(SyntheticKey::ArrowDown),
    ImeEventKind::MoveCursorLeft => ImeMapping::Synthetic(SyntheticKey::ArrowLeft),
    ImeEventKind::MoveCursorRight => ImeMapping::Synthetic(SyntheticKey::ArrowRight),
    ImeEventKind::Preview => ImeMapping::LogOnly("ime-preview"),
    ImeEventKind::FinishPreview => ImeMapping::LogOnly("ime-finish-preview"),
    ImeEventKind::Selection => ImeMapping::LogOnly("ime-selection"),
    ImeEventKind::ExtendAction => ImeMapping::LogOnly("ime-extend-action"),
  }
}

/// Builds the reverse (tao `KeyCode` → raw OHOS scancode) table by scanning
/// `0..=max_scancode` and skipping unidentified entries. First match wins.
pub(crate) fn build_reverse_scancode_table(
  to_physical: impl Fn(u32) -> KeyCode,
  max_scancode: u32,
) -> HashMap<KeyCode, u32> {
  let mut table = HashMap::new();
  for raw in 0..=max_scancode {
    let keycode = to_physical(raw);
    if matches!(keycode, KeyCode::Unidentified(_)) {
      continue;
    }
    table.entry(keycode).or_insert(raw);
  }
  table
}

/// Looks up the raw scancode for a tao `KeyCode` in the reverse table.
pub(crate) fn find_scancode_for_keycode(
  table: &HashMap<KeyCode, u32>,
  keycode: &KeyCode,
) -> Option<u32> {
  table.get(keycode).copied()
}

/// Converts a raw scancode to a tao `KeyCode`, preserving the raw OHOS code
/// when the forward mapping yields `Unidentified`.
pub(crate) fn keycode_from_scancode_with(
  scancode: u32,
  to_keycode: impl FnOnce(u32) -> KeyCode,
) -> KeyCode {
  match to_keycode(scancode) {
    KeyCode::Unidentified(_) => KeyCode::Unidentified(NativeKeyCode::Ohos(
      i32::try_from(scancode).unwrap_or(i32::MAX),
    )),
    keycode => keycode,
  }
}

/// Maps a requested user-attention type to the plugin-window kind string.
pub(crate) fn attention_kind_str(request_type: Option<UserAttentionType>) -> &'static str {
  match request_type {
    None => "cancel",
    Some(UserAttentionType::Informational) => "information",
    Some(UserAttentionType::Critical) => "critical",
  }
}

/// Initialization error recorded when `EventLoop::new` has no ability app.
pub(crate) fn event_loop_init_error() -> String {
  "EventLoop requires an OpenHarmonyApp (pass one via with_openharmony_app or initialize the ability session)".to_owned()
}

/// Formats a bridge runtime initialization failure with stage and detail.
#[cfg_attr(not(target_env = "ohos"), allow(dead_code))]
pub(crate) fn bridge_init_error(stage: &str, detail: impl std::fmt::Display) -> String {
  format!("bridge runtime initialization failed ({stage}): {detail}")
}

/// Parses a `NewWant` URI: an empty URI still yields `Some(vec![])` so the
/// warm-start signal is preserved; unparseable URIs yield `None`.
pub(crate) fn newwant_uris(uri: &str) -> Option<Vec<String>> {
  if uri.is_empty() {
    return Some(Vec::new());
  }
  url::Url::parse(uri).ok().map(|url| vec![url.to_string()])
}

/// Display name fallback when the snapshot has no usable name.
pub(crate) fn display_name_or_fallback(id: u32, name: Option<&str>) -> String {
  match name {
    Some(name) if !name.is_empty() => name.to_owned(),
    _ => format!("Display {id}"),
  }
}

/// Sanitizes a display scale factor, falling back to `1.0` for non-finite or
/// non-positive values.
pub(crate) fn sanitize_scale(scale: f64) -> f64 {
  if scale.is_finite() && scale > 0.0 {
    scale
  } else {
    1.0
  }
}

/// Sanitizes a display size, replacing zero sides with `1`.
pub(crate) fn sanitize_size(width: u32, height: u32) -> (u32, u32) {
  (width.max(1), height.max(1))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn creation_plan_applies_geometry_and_background() {
    let input = CreationInput {
      inner_size: Some((800, 600)),
      position: Some((10, 20)),
      background_color: Some("#FF0000".to_owned()),
      ..Default::default()
    };
    let plan = creation_plan(&input);
    assert_eq!(plan.bounds, Some((10, 20, 800, 600)));
    assert_eq!(plan.background_color.as_deref(), Some("#FF0000"));
  }

  #[test]
  fn creation_plan_applies_focus_and_theme() {
    let input = CreationInput {
      focused: true,
      focusable: false,
      visible: true,
      preferred_theme: Some("dark".to_owned()),
      ..Default::default()
    };
    let plan = creation_plan(&input);
    assert!(plan.focused);
    assert!(!plan.focusable);
    assert!(plan.visible);
    assert_eq!(plan.preferred_theme.as_deref(), Some("dark"));
  }

  #[test]
  fn creation_plan_records_icon_ignore() {
    let with_icon = CreationInput {
      window_icon: Some(()),
      ..Default::default()
    };
    assert!(creation_plan(&with_icon).icon_ignored);
    assert!(!creation_plan(&CreationInput::default()).icon_ignored);
  }

  #[test]
  fn title_cache_seeded_from_builder() {
    assert_eq!(
      initial_title_cache(Some("My App")),
      Some("My App".to_owned())
    );
    assert_eq!(initial_title_cache(None), None);
  }

  #[test]
  fn title_cache_survives_poison() {
    let mutex = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
    let poisoner = std::sync::Arc::clone(&mutex);
    let _ = std::thread::spawn(move || {
      let _guard = poisoner.lock().expect("lock before poisoning");
      panic!("poison the title cache");
    })
    .join();
    {
      let mut guard = lock_or_recover(&mutex);
      *guard = "ok".to_owned();
    }
    assert_eq!(lock_or_recover(&mutex).as_str(), "ok");
  }

  #[test]
  fn window_ops_ready_gates_primary_window_on_bridge() {
    assert!(!window_ops_ready(0, true, false));
    assert!(window_ops_ready(0, true, true));
    assert!(!window_ops_ready(0, false, true));
    assert!(window_ops_ready(7, true, false));
    assert!(!window_ops_ready(7, false, false));
  }

  #[test]
  fn deferred_setter_queues_when_client_missing() {
    assert_eq!(
      deferred_setter_outcome(false, Some(1)),
      DeferredOutcome::Queue
    );
    assert_eq!(
      deferred_setter_outcome(true, Some(1)),
      DeferredOutcome::Dispatch
    );
  }

  #[test]
  fn deferred_setter_without_window_id_is_not_supported() {
    assert_eq!(
      deferred_setter_outcome(false, None),
      DeferredOutcome::NotSupported
    );
    assert_eq!(
      deferred_setter_outcome(true, None),
      DeferredOutcome::NotSupported
    );
  }

  #[test]
  fn cursor_position_remains_not_supported() {
    let error = cursor_position_result().expect_err("cursor position stays unsupported");
    assert_eq!(error, "set_cursor_position is not supported on OHOS");
  }

  #[test]
  fn surface_resize_emits_resized_and_updates_cache() {
    let mut cache = None;
    let outcome = resize_dispatch(ResizeSource::Surface, (800, 600), &mut cache);
    assert_eq!(outcome, ResizeDispatch::Resized(800, 600));
    assert_eq!(cache, Some((800, 600)));
  }

  #[test]
  fn duplicate_resize_is_deduplicated() {
    let mut cache = Some((800, 600));
    let outcome = resize_dispatch(ResizeSource::Surface, (800, 600), &mut cache);
    assert_eq!(outcome, ResizeDispatch::Dedup);
    assert_eq!(cache, Some((800, 600)));
  }

  #[test]
  fn window_source_resize_updates_outer_only() {
    let mut cache = None;
    let outcome = resize_dispatch(ResizeSource::Window, (800, 600), &mut cache);
    assert_eq!(outcome, ResizeDispatch::UpdateOuterOnly);
    assert_eq!(cache, None);
  }

  #[test]
  fn subwindow_visibility_failure_restores_mirror() {
    let before = VisibilityMirror {
      visible: true,
      minimized: false,
    };
    let failed: Result<(), &str> = Err("hide failed");
    assert_eq!(rollback_visibility(before, failed), before);
    let succeeded: Result<(), &str> = Ok(());
    assert_eq!(
      rollback_visibility(before, succeeded),
      VisibilityMirror {
        visible: false,
        minimized: true,
      }
    );
  }

  #[test]
  fn ime_delete_forward_and_cursor_move_map_to_synthetic_keys() {
    assert_eq!(
      ime_mapping(ImeEventKind::DeleteForward),
      ImeMapping::Synthetic(SyntheticKey::Delete)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::MoveCursorUp),
      ImeMapping::Synthetic(SyntheticKey::ArrowUp)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::MoveCursorDown),
      ImeMapping::Synthetic(SyntheticKey::ArrowDown)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::MoveCursorLeft),
      ImeMapping::Synthetic(SyntheticKey::ArrowLeft)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::MoveCursorRight),
      ImeMapping::Synthetic(SyntheticKey::ArrowRight)
    );
  }

  #[test]
  fn ime_preview_and_selection_are_log_only() {
    assert_eq!(
      ime_mapping(ImeEventKind::Preview),
      ImeMapping::LogOnly("ime-preview")
    );
    assert_eq!(
      ime_mapping(ImeEventKind::FinishPreview),
      ImeMapping::LogOnly("ime-finish-preview")
    );
    assert_eq!(
      ime_mapping(ImeEventKind::Selection),
      ImeMapping::LogOnly("ime-selection")
    );
    assert_eq!(
      ime_mapping(ImeEventKind::ExtendAction),
      ImeMapping::LogOnly("ime-extend-action")
    );
  }

  #[test]
  fn ime_text_backspace_enter_and_visibility_map() {
    assert_eq!(ime_mapping(ImeEventKind::Text), ImeMapping::ReceivedText);
    assert_eq!(
      ime_mapping(ImeEventKind::Backspace),
      ImeMapping::Synthetic(SyntheticKey::Backspace)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::Enter),
      ImeMapping::Synthetic(SyntheticKey::Enter)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::ImeHide),
      ImeMapping::Synthetic(SyntheticKey::Enter)
    );
    assert_eq!(
      ime_mapping(ImeEventKind::ImeShow),
      ImeMapping::LogOnly("ime-show")
    );
  }

  #[test]
  fn bridge_init_error_includes_stage_and_detail() {
    assert_eq!(
      bridge_init_error("create bridge", "permission denied"),
      "bridge runtime initialization failed (create bridge): permission denied"
    );
  }

  #[test]
  fn unknown_key_action_is_ignored() {
    use crate::event::ElementState;
    assert_eq!(
      key_state_for_action(true, false),
      Some(ElementState::Pressed)
    );
    assert_eq!(
      key_state_for_action(false, true),
      Some(ElementState::Released)
    );
    assert_eq!(key_state_for_action(false, false), None);
  }

  #[test]
  fn keycode_scancode_roundtrip() {
    use crate::keyboard::{KeyCode, NativeKeyCode};
    let table = build_reverse_scancode_table(
      |raw| match raw {
        2017 => KeyCode::KeyA,
        2018 => KeyCode::KeyB,
        _ => KeyCode::Unidentified(NativeKeyCode::Unidentified),
      },
      MAX_OHOS_SCANCODE,
    );
    assert_eq!(
      find_scancode_for_keycode(&table, &KeyCode::KeyA),
      Some(2017)
    );
    assert_eq!(
      find_scancode_for_keycode(&table, &KeyCode::KeyB),
      Some(2018)
    );
  }

  #[test]
  fn unknown_scancode_is_unidentified_ohos() {
    use crate::keyboard::{KeyCode, NativeKeyCode};
    let unknown = keycode_from_scancode_with(9999, |raw| {
      KeyCode::Unidentified(NativeKeyCode::Ohos(raw as i32))
    });
    assert_eq!(unknown, KeyCode::Unidentified(NativeKeyCode::Ohos(9999)));
    let known = keycode_from_scancode_with(2017, |raw| {
      if raw == 2017 {
        KeyCode::KeyA
      } else {
        KeyCode::Unidentified(NativeKeyCode::Unidentified)
      }
    });
    assert_eq!(known, KeyCode::KeyA);
  }

  #[test]
  fn attention_kind_maps_information_and_critical() {
    use crate::window::UserAttentionType;
    assert_eq!(
      attention_kind_str(Some(UserAttentionType::Informational)),
      "information"
    );
    assert_eq!(
      attention_kind_str(Some(UserAttentionType::Critical)),
      "critical"
    );
  }

  #[test]
  fn attention_kind_none_cancels() {
    assert_eq!(attention_kind_str(None), "cancel");
  }

  #[test]
  fn event_loop_init_error_message() {
    assert_eq!(
      event_loop_init_error(),
      "EventLoop requires an OpenHarmonyApp (pass one via with_openharmony_app or initialize the ability session)"
    );
  }

  #[test]
  fn newwant_parse_failure_yields_none() {
    assert_eq!(newwant_uris("::bad"), None);
  }

  #[test]
  fn newwant_empty_uri_emits_empty_opened() {
    assert_eq!(newwant_uris(""), Some(Vec::<String>::new()));
    let uris = newwant_uris("https://a.example/").expect("valid url");
    assert_eq!(uris.len(), 1);
  }

  #[test]
  fn unnamed_display_uses_id_name() {
    assert_eq!(display_name_or_fallback(3, None), "Display 3");
    assert_eq!(display_name_or_fallback(3, Some("")), "Display 3");
    assert_eq!(display_name_or_fallback(3, Some("Built-in")), "Built-in");
  }

  #[test]
  fn monitor_scale_and_size_fallbacks() {
    assert_eq!(sanitize_scale(0.0), 1.0);
    assert_eq!(sanitize_scale(-1.0), 1.0);
    assert_eq!(sanitize_scale(f64::NAN), 1.0);
    assert_eq!(sanitize_scale(2.5), 2.5);
    assert_eq!(sanitize_size(0, 0), (1, 1));
    assert_eq!(sanitize_size(800, 0), (800, 1));
    assert_eq!(sanitize_size(0, 600), (1, 600));
  }
}

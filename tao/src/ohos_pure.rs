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
use crate::event_loop::ControlFlow;
use crate::keyboard::{KeyCode, NativeKeyCode};
use crate::window::UserAttentionType;

/// Input subset of `WindowAttributes` consumed by the OHOS creation seed.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CreationInput {
  /// Requested inner size in physical pixels.
  pub inner_size: Option<(u32, u32)>,
  /// Requested outer position in physical pixels.
  pub position: Option<(i32, i32)>,
  /// Background color encoded as `0xAARRGGBB` (alpha preserved).
  pub background_color: Option<u32>,
  /// Whether the window should be focused after creation.
  pub focused: bool,
  /// Whether the window should accept focus.
  pub focusable: bool,
  /// Whether the window should be visible.
  pub visible: bool,
  /// Preferred color theme (`"dark"` or `"light"`).
  pub preferred_theme: Option<String>,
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
  /// Background color encoded as `0xAARRGGBB` (alpha preserved).
  pub background_color: Option<u32>,
  /// Whether the window should be focused after creation.
  pub focused: bool,
  /// Whether the window should accept focus.
  pub focusable: bool,
  /// Whether the window should be visible.
  pub visible: bool,
  /// Preferred color theme (`"dark"` or `"light"`).
  pub preferred_theme: Option<String>,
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
    background_color: input.background_color,
    focused: input.focused,
    focusable: input.focusable,
    visible: input.visible,
    preferred_theme: input.preferred_theme.clone(),
  }
}

/// RGBA pixels for a window icon (row-major, 4 bytes per pixel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct IconPixels {
  /// Raw RGBA bytes.
  pub rgba: Vec<u8>,
  /// Icon width in pixels.
  pub width: u32,
  /// Icon height in pixels.
  pub height: u32,
}

/// Maximum supported window icon edge length in pixels.
pub(crate) const WINDOW_ICON_MAX_SIZE: u32 = 1024;
/// Skip reason when the window has no platform window id.
pub(crate) const WINDOW_ICON_NO_WINDOW_ID_REASON: &str = "set_window_icon: no window id";
/// Skip reason when the window is not a UIAbility window.
pub(crate) const WINDOW_ICON_SUBWINDOW_REASON: &str = "Window icons require a UIAbility window";
/// Skip reason when the device is not API 22+ desktop (PC/2in1).
pub(crate) const WINDOW_ICON_API_REASON: &str = "Runtime window icons require API 22+ on PC/2in1";
/// Skip reason when the icon pixels are not square RGBA.
pub(crate) const WINDOW_ICON_SQUARE_REASON: &str = "Window icon requires square RGBA pixels";
/// Skip reason when the icon size is zero or exceeds the maximum.
pub(crate) const WINDOW_ICON_SIZE_REASON: &str =
  "Window icon requires square RGBA pixels up to 1024";

/// Decision for `set_window_icon` on OHOS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowIconPlan {
  /// Dispatch a `WindowIconRequest` to the ArkTS bridge.
  Request {
    /// Target window id.
    window_id: i64,
    /// Raw RGBA bytes (empty when restoring the default icon).
    rgba: Vec<u8>,
    /// Square icon edge in pixels (`0` restores the default ability icon).
    size: u32,
  },
  /// Skip the request with a warning carrying this reason.
  Skip(&'static str),
}

/// Plans the OHOS `set_window_icon` request.
///
/// `icon == None` restores the packaged Ability icon by sending `size == 0`
/// (requires a valid window id, a UIAbility window and API 22+ PC/2in1).
pub(crate) fn window_icon_plan(
  window_id: Option<i64>,
  is_ui_ability_window: bool,
  api: i32,
  is_desktop_form: bool,
  icon: Option<IconPixels>,
) -> WindowIconPlan {
  let window_id = match window_id {
    Some(id) => id,
    None => return WindowIconPlan::Skip(WINDOW_ICON_NO_WINDOW_ID_REASON),
  };
  if !is_ui_ability_window {
    return WindowIconPlan::Skip(WINDOW_ICON_SUBWINDOW_REASON);
  }
  if api < 22 || !is_desktop_form {
    return WindowIconPlan::Skip(WINDOW_ICON_API_REASON);
  }
  match icon {
    None => WindowIconPlan::Request {
      window_id,
      rgba: Vec::new(),
      size: 0,
    },
    Some(pixels) => {
      if pixels.width != pixels.height {
        return WindowIconPlan::Skip(WINDOW_ICON_SQUARE_REASON);
      }
      if pixels.width == 0 || pixels.width > WINDOW_ICON_MAX_SIZE {
        return WindowIconPlan::Skip(WINDOW_ICON_SIZE_REASON);
      }
      let expected = (pixels.width as usize) * (pixels.width as usize) * 4;
      if pixels.rgba.len() != expected {
        return WindowIconPlan::Skip(WINDOW_ICON_SQUARE_REASON);
      }
      WindowIconPlan::Request {
        window_id,
        rgba: pixels.rgba,
        size: pixels.width,
      }
    }
  }
}

/// Skip reason when `set_always_on_top` has no window id.
pub(crate) const ALWAYS_ON_TOP_NO_WINDOW_ID_REASON: &str = "set_always_on_top: no window id";
/// Error reason when `set_always_on_top` targets a SubWindow-kind window.
pub(crate) const ALWAYS_ON_TOP_SUBWINDOW_REASON: &str = "setWindowTopmostForWindow requires a UIAbility window on OHOS (SubWindow-kind windows have no topmost control)";
/// Warning reason when `set_always_on_top` runs on an API level below 14.
pub(crate) const ALWAYS_ON_TOP_LOW_API_REASON: &str =
  "setWindowTopmost requires API 14+ (set_always_on_top skipped)";
/// Warning reason when `drag_resize_window` runs on an API level below 20.
pub(crate) const DRAG_RESIZE_LOW_API_REASON: &str = "drag_resize_window requires API 20+ on OHOS";

/// Window kind input for the pure OHOS planning helpers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlanWindowKind {
  /// UIAbility-kind window (`window_id == Some(0)` is the main window).
  UiAbility,
  /// Sub-window created through `windowStage.createSubWindow`.
  SubWindow,
}

/// Decision for `set_always_on_top` on OHOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TopmostPlan {
  /// Window id present, UIAbility kind and API 14+: record intent and dispatch.
  Dispatch,
  /// Window id missing: skip without dispatching.
  SkipNoWindowId,
  /// SubWindow-kind window: log an error and skip (no intent bit, no dispatch).
  SkipSubWindow,
  /// API level below 14: log a warning and skip (mirror unchanged).
  SkipLowApi,
}

/// Plans the OHOS `set_always_on_top` operation.
pub(crate) fn topmost_plan(
  kind: PlanWindowKind,
  api_version: u32,
  window_id: Option<i64>,
) -> TopmostPlan {
  if kind == PlanWindowKind::SubWindow {
    return TopmostPlan::SkipSubWindow;
  }
  if api_version < 14 {
    return TopmostPlan::SkipLowApi;
  }
  match window_id {
    None => TopmostPlan::SkipNoWindowId,
    Some(_) => TopmostPlan::Dispatch,
  }
}

/// Decision for `drag_resize_window` on OHOS.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DragResizePlan {
  /// API 20+: dispatch the resize request.
  Dispatch,
  /// API level below 20: log a warning and skip.
  SkipLowApi,
}

/// Plans the OHOS `drag_resize_window` operation.
pub(crate) fn drag_resize_plan(api_version: u32) -> DragResizePlan {
  if api_version < 20 {
    DragResizePlan::SkipLowApi
  } else {
    DragResizePlan::Dispatch
  }
}

/// Result for `drag_window` on OHOS: the platform exposes no window-drag API.
pub(crate) fn drag_window_result() -> Result<(), crate::error::ExternalError> {
  Err(crate::error::ExternalError::NotSupported(
    crate::error::NotSupportedError::new(),
  ))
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
#[cfg(test)]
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
#[cfg(test)]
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
    ImeEventKind::ImeHide => ImeMapping::LogOnly("ime-hide"),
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

/// Parses a `NewWant` URI.
///
/// Empty or whitespace-only URIs yield `None` (a warm-start signal without a
/// URI no longer emits `Event::Opened`; `want.parameters` are still stored by
/// the ability and remain readable via `take_want_parameters()` /
/// `latest_uri()`). Unparseable URIs yield `None`; valid URIs yield the
/// normalized URL string.
pub(crate) fn newwant_uris(uri: &str) -> Option<Vec<String>> {
  let trimmed = uri.trim();
  if trimmed.is_empty() {
    return None;
  }
  url::Url::parse(trimmed)
    .ok()
    .map(|url| vec![url.to_string()])
}

/// Maps a tao `ControlFlow` to the exit code passed to
/// `AppControlExt::terminate`, if the loop should exit. `ControlFlow::Exit` is
/// the associated constant `ExitWithCode(0)`, so the single `ExitWithCode` arm
/// covers both.
pub(crate) fn exit_code_from_control_flow(control_flow: &ControlFlow) -> Option<i32> {
  match *control_flow {
    ControlFlow::ExitWithCode(code) => Some(code),
    ControlFlow::Poll | ControlFlow::Wait | ControlFlow::WaitUntil(_) => None,
  }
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
      background_color: Some(0xFFFF0000),
      ..Default::default()
    };
    let plan = creation_plan(&input);
    assert_eq!(plan.bounds, Some((10, 20, 800, 600)));
    assert_eq!(plan.background_color, Some(0xFFFF0000));
  }

  #[test]
  fn creation_plan_preserves_alpha() {
    let translucent = CreationInput {
      background_color: Some(0x80FF0000),
      ..Default::default()
    };
    assert_eq!(
      creation_plan(&translucent).background_color,
      Some(0x80FF0000)
    );
    let transparent = CreationInput {
      background_color: Some(0),
      ..Default::default()
    };
    assert_eq!(creation_plan(&transparent).background_color, Some(0));
    let none = CreationInput::default();
    assert_eq!(creation_plan(&none).background_color, None);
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
      ImeMapping::LogOnly("ime-hide")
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
  fn newwant_invalid_uri_is_none() {
    assert_eq!(newwant_uris("::bad"), None);
    assert_eq!(newwant_uris("not a url"), None);
  }

  #[test]
  fn newwant_empty_uri_is_none() {
    assert_eq!(newwant_uris(""), None);
    assert_eq!(newwant_uris("   "), None);
  }

  #[test]
  fn newwant_normalizes_url() {
    assert_eq!(
      newwant_uris("https://a.example"),
      Some(vec!["https://a.example/".to_owned()])
    );
  }

  #[test]
  fn exit_code_from_control_flow_exit_is_zero() {
    assert_eq!(exit_code_from_control_flow(&ControlFlow::Exit), Some(0));
  }

  #[test]
  fn exit_code_from_control_flow_exit_with_code() {
    assert_eq!(
      exit_code_from_control_flow(&ControlFlow::ExitWithCode(7)),
      Some(7)
    );
  }

  #[test]
  fn exit_code_from_control_flow_wait_poll_none() {
    assert_eq!(exit_code_from_control_flow(&ControlFlow::Wait), None);
    assert_eq!(exit_code_from_control_flow(&ControlFlow::Poll), None);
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

  #[test]
  fn drag_window_result_is_not_supported() {
    let error = drag_window_result().expect_err("drag_window must report NotSupported");
    assert!(matches!(
      error,
      crate::error::ExternalError::NotSupported(_)
    ));
    assert_eq!(
      error.to_string(),
      "the requested operation is not supported by Tao"
    );
  }

  #[test]
  fn window_icon_plan_dispatches_square_rgba() {
    let plan = window_icon_plan(
      Some(0),
      true,
      22,
      true,
      Some(IconPixels {
        rgba: vec![255; 16],
        width: 2,
        height: 2,
      }),
    );
    assert_eq!(
      plan,
      WindowIconPlan::Request {
        window_id: 0,
        rgba: vec![255; 16],
        size: 2,
      }
    );
    let big = window_icon_plan(
      Some(0),
      true,
      22,
      true,
      Some(IconPixels {
        rgba: vec![0; 512 * 512 * 4],
        width: 512,
        height: 512,
      }),
    );
    assert_eq!(
      big,
      WindowIconPlan::Request {
        window_id: 0,
        rgba: vec![0; 512 * 512 * 4],
        size: 512,
      }
    );
  }

  #[test]
  fn window_icon_plan_none_restores_default() {
    assert_eq!(
      window_icon_plan(Some(0), true, 22, true, None),
      WindowIconPlan::Request {
        window_id: 0,
        rgba: Vec::new(),
        size: 0,
      }
    );
  }

  #[test]
  fn window_icon_plan_skips_sub_window() {
    assert_eq!(
      window_icon_plan(Some(3), false, 22, true, None),
      WindowIconPlan::Skip(WINDOW_ICON_SUBWINDOW_REASON)
    );
    assert_eq!(
      WINDOW_ICON_SUBWINDOW_REASON,
      "Window icons require a UIAbility window"
    );
  }

  #[test]
  fn window_icon_plan_skips_old_api_or_non_desktop() {
    assert_eq!(
      window_icon_plan(Some(0), true, 21, true, None),
      WindowIconPlan::Skip(WINDOW_ICON_API_REASON)
    );
    assert_eq!(
      window_icon_plan(Some(0), true, 22, false, None),
      WindowIconPlan::Skip(WINDOW_ICON_API_REASON)
    );
    assert_eq!(
      WINDOW_ICON_API_REASON,
      "Runtime window icons require API 22+ on PC/2in1"
    );
  }

  #[test]
  fn window_icon_plan_skips_non_square_or_oversized() {
    assert_eq!(
      window_icon_plan(
        Some(0),
        true,
        22,
        true,
        Some(IconPixels {
          rgba: vec![0; 2 * 1 * 4],
          width: 2,
          height: 1,
        })
      ),
      WindowIconPlan::Skip(WINDOW_ICON_SQUARE_REASON)
    );
    assert_eq!(
      window_icon_plan(
        Some(0),
        true,
        22,
        true,
        Some(IconPixels {
          rgba: Vec::new(),
          width: 1025,
          height: 1025,
        })
      ),
      WindowIconPlan::Skip(WINDOW_ICON_SIZE_REASON)
    );
    assert_eq!(
      window_icon_plan(
        Some(0),
        true,
        22,
        true,
        Some(IconPixels {
          rgba: Vec::new(),
          width: 2048,
          height: 2048,
        })
      ),
      WindowIconPlan::Skip(WINDOW_ICON_SIZE_REASON)
    );
    assert_eq!(
      window_icon_plan(
        Some(0),
        true,
        22,
        true,
        Some(IconPixels {
          rgba: vec![0; 15],
          width: 2,
          height: 2,
        })
      ),
      WindowIconPlan::Skip(WINDOW_ICON_SQUARE_REASON)
    );
    assert_eq!(
      window_icon_plan(
        Some(0),
        true,
        22,
        true,
        Some(IconPixels {
          rgba: Vec::new(),
          width: 0,
          height: 0,
        })
      ),
      WindowIconPlan::Skip(WINDOW_ICON_SIZE_REASON)
    );
    assert!(WINDOW_ICON_SQUARE_REASON.contains("square RGBA pixels"));
  }

  #[test]
  fn window_icon_plan_skips_missing_window_id() {
    assert_eq!(
      window_icon_plan(None, true, 22, true, None),
      WindowIconPlan::Skip(WINDOW_ICON_NO_WINDOW_ID_REASON)
    );
    assert_eq!(
      WINDOW_ICON_NO_WINDOW_ID_REASON,
      "set_window_icon: no window id"
    );
  }

  #[test]
  fn topmost_plan_dispatches_uiability() {
    assert_eq!(
      topmost_plan(PlanWindowKind::UiAbility, 14, Some(0)),
      TopmostPlan::Dispatch
    );
  }

  #[test]
  fn topmost_plan_skips_sub_window() {
    assert_eq!(
      topmost_plan(PlanWindowKind::SubWindow, 14, Some(1)),
      TopmostPlan::SkipSubWindow
    );
    assert!(ALWAYS_ON_TOP_SUBWINDOW_REASON.contains("setWindowTopmostForWindow"));
    assert!(ALWAYS_ON_TOP_SUBWINDOW_REASON.contains("UIAbility"));
  }

  #[test]
  fn topmost_plan_skips_low_api() {
    assert_eq!(
      topmost_plan(PlanWindowKind::UiAbility, 13, Some(0)),
      TopmostPlan::SkipLowApi
    );
    assert!(ALWAYS_ON_TOP_LOW_API_REASON.contains("API 14"));
  }

  #[test]
  fn topmost_plan_skips_missing_window_id() {
    assert_eq!(
      topmost_plan(PlanWindowKind::UiAbility, 14, None),
      TopmostPlan::SkipNoWindowId
    );
    assert_eq!(
      ALWAYS_ON_TOP_NO_WINDOW_ID_REASON,
      "set_always_on_top: no window id"
    );
  }

  #[test]
  fn drag_resize_plan_skips_low_api() {
    assert_eq!(drag_resize_plan(19), DragResizePlan::SkipLowApi);
    assert!(DRAG_RESIZE_LOW_API_REASON.contains("API 20"));
  }

  #[test]
  fn drag_resize_plan_dispatches_api20() {
    assert_eq!(drag_resize_plan(20), DragResizePlan::Dispatch);
    assert_eq!(drag_resize_plan(22), DragResizePlan::Dispatch);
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
  fn event_loop_terminate_uses_stored_exit_code() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    assert!(source.contains("app.terminate(&env, window_target.p.exit_code.get())"));
    assert!(!source.contains("app.terminate(&env, 0)"));
  }

  #[test]
  fn event_loop_run_checks_run_return() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    assert!(!source.contains("let _ = self.run_return(event_handler)"));
    assert!(source.contains("let code = self.run_return(event_handler);"));
    assert!(source.contains("if code != 0"));
  }

  #[test]
  fn event_loop_handle_new_want_skips_empty() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    let start = source
      .find("fn handle_new_want")
      .expect("handle_new_want exists");
    let body = &source[start..start + 2500.min(source.len() - start)];
    assert!(body.contains("newwant_uris"));
    assert!(body.contains("log::warn!"));
    assert!(body.contains("urls.is_empty()"));
  }

  #[test]
  fn main_window_set_visible_uses_app_control() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let start = source
      .find("fn set_visible_checked")
      .expect("set_visible_checked exists");
    let body = &source[start..start + 4000.min(source.len() - start)];
    assert!(body.contains("hide_ability"));
    assert!(body.contains("show_ability"));
    assert!(body.contains("ohos_main_thread_env"));
    assert!(body.contains("main-thread Env unavailable"));
    assert!(body.contains("hide/show is not supported for non-main UIAbility windows"));
  }

  #[test]
  fn main_window_request_close_uses_terminate() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let start = source
      .find("fn request_close")
      .expect("request_close exists");
    let body = &source[start..start + 2500.min(source.len() - start)];
    assert!(body.contains("terminate(&env, 0)"));
    assert!(!body.contains("destroy_window(0)"));
  }

  #[test]
  fn sub_window_close_keeps_window_plugin() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let start = source
      .find("fn request_close")
      .expect("request_close exists");
    let body = &source[start..start + 2500.min(source.len() - start)];
    assert!(body.contains("close_os_window"));
    let close_start = source
      .find("fn close_os_window")
      .expect("close_os_window exists");
    let close_body = &source[close_start..close_start + 3000.min(source.len() - close_start)];
    assert!(close_body.contains("destroy_window(window_id)"));
  }

  #[test]
  fn independent_ui_ability_hide_returns_err() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let start = source
      .find("fn set_visible_checked")
      .expect("set_visible_checked exists");
    let body = &source[start..start + 4000.min(source.len() - start)];
    assert!(body.contains("window_id != 0"));
    assert!(body.contains("hide/show is not supported for non-main UIAbility windows"));
  }

  #[test]
  fn bridge_runtime_has_no_expect() {
    // The legacy panicking `bridge_runtime` accessor has been removed after the
    // p4 `webview.rs` caller switched to `try_bridge_runtime`; the only
    // remaining accessor returns `Result` and must not use `expect`.
    let source = production_source(include_str!("platform/ohos.rs"));
    assert!(source.contains("fn try_bridge_runtime"));
    assert!(!source.contains("fn bridge_runtime("));
    assert!(!source.contains("#[deprecated"));
    assert!(!source.contains("expect(\"BridgeRuntime"));
    let trait_pos = source
      .find("pub trait WindowExtOpenHarmony")
      .expect("trait exists");
    let trait_section = &source[trait_pos..];
    let method_pos = trait_section
      .find("fn try_bridge_runtime(")
      .expect("try_bridge_runtime trait method exists");
    let signature = &trait_section[method_pos..method_pos + 200.min(trait_section.len() - method_pos)];
    assert!(signature.contains("Result<openharmony_ability::BridgeRuntime>"));
    let impl_pos = source
      .find("impl WindowExtOpenHarmony for Window")
      .expect("impl exists");
    let impl_section = &source[impl_pos..];
    let new_pos = impl_section
      .find("fn try_bridge_runtime")
      .expect("try_bridge_runtime impl exists");
    let new_body = &impl_section[new_pos..new_pos + 400.min(impl_section.len() - new_pos)];
    assert!(!new_body.contains("expect("));
    assert!(new_body.contains("self.window.bridge_runtime()"));
    let window_source = production_source(include_str!("window.rs"));
    assert!(window_source.contains("pub fn try_bridge_runtime("));
    assert!(!window_source.contains("pub fn bridge_runtime("));
  }

  #[test]
  fn set_title_cache_write_precedes_dispatch_source() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let start = source
      .find("fn set_title")
      .expect("set_title exists");
    let body = &source[start..start + 1400.min(source.len() - start)];
    let cache_pos = body
      .find("ohos_pure::lock_or_recover(&self.title)")
      .expect("set_title writes the title cache");
    let dispatch_pos = body
      .find("spawn_or_queue_deferred(\"set_title\"")
      .expect("set_title uses the deferred dispatch");
    assert!(
      cache_pos < dispatch_pos,
      "set_title must write the title cache before the deferred dispatch"
    );
  }

  #[test]
  fn bridge_not_ready_setters_deferred() {
    let source = production_source(include_str!("platform_impl/ohos/window.rs"));
    let needle = "self.bridge_client(";
    let mut rest = source;
    let mut inspected = 0usize;
    while let Some(pos) = rest.find(needle) {
      let after_call = &rest[pos + needle.len()..];
      if let Some(else_pos) = after_call.find("else {") {
        let head = &after_call[..else_pos];
        // Same statement: the call's closing paren and `else` follow closely.
        if head.len() < 120 && head.contains(')') {
          let block_end = after_call[else_pos..]
            .find("};")
            .map(|i| else_pos + i + 2)
            .unwrap_or(after_call.len());
          let block = &after_call[else_pos..block_end];
          inspected += 1;
          if block.contains("return;") {
            assert!(
              block.contains("spawn_or_queue_deferred")
                || block.contains("enqueue_destroy_failure"),
              "eager bridge_client fallback must defer or account instead of silently returning: {block}"
            );
          }
        }
      }
      rest = &rest[pos + needle.len()..];
    }
    assert!(inspected > 0, "expected at least one eager bridge_client call");
    assert!(source.contains("spawn_or_queue_deferred"));
    assert!(!source.contains("fn dispatch_setter"));
  }

  #[test]
  fn event_loop_sub_window_closed_handled() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    assert!(source.contains("MainEvent::SubWindowClosed(window_id) =>"));
    assert!(source.contains("handle_window_closed"));
    let start = source
      .find("fn handle_window_closed")
      .expect("handle_window_closed exists");
    let body = &source[start..start + 2000.min(source.len() - start)];
    assert!(body.contains("WindowEvent::Destroyed"));
  }

  #[test]
  fn event_loop_window_resize_wired() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    assert!(source.contains("MainEvent::WindowResize"));
    assert!(source.contains("handle_window_resize"));
  }

  #[test]
  fn event_loop_save_state_handled() {
    let source = production_source(include_str!("platform_impl/ohos/event_loop.rs"));
    assert!(source.contains("MainEvent::SaveState"));
    assert!(source.contains("handle_save_state"));
  }
}

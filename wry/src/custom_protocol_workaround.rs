//! - WebView2 supports non-standard protocols only on Windows 10+, so we have to use a workaround.
//!   See <https://github.com/MicrosoftEdge/WebView2Feedback/issues/73>
//! - On Android, there's no API for registering custom protocols, so this workaround is also used.
//!
//! The process looks like this:
//!
//! 1. Use [`apply_uri_work_around`] to convert the URI we want to navigate to
//! 2. Intercept http(s) requests, test the request URI against [`is_work_around_uri`],
//!    if it matches, we apply [`revert_uri_work_around`] to the URI and feed it to the custom protocol handler

/// If the URI is a work around URI for this protocol whose host is exactly
/// `{protocol}.localhost`.
///
/// Cross-platform fix: the previous matcher only checked the `{protocol}.`
/// prefix, so `https://tauri.com/`, `https://tauri.localhost.evil.com/` and
/// `https://user@tauri.localhost/` were wrongly treated as work-around URIs.
/// The host segment must now be followed by `/`, `?`, `#`, `:` or the end of
/// the URI.
pub fn is_work_around_uri(uri: &str, http_or_https: &str, protocol: &str) -> bool {
  let Some(rest) = uri
    .strip_prefix(http_or_https)
    .and_then(|rest| rest.strip_prefix("://"))
  else {
    return false;
  };
  let Some(after_host) = rest
    .strip_prefix(protocol)
    .and_then(|rest| rest.strip_prefix(".localhost"))
  else {
    return false;
  };
  after_host.is_empty() || after_host.starts_with(['/', '?', '#', ':'])
}

/// Converts `{protocol}://localhost/abc` to `{http_or_https}://{protocol}.localhost/abc`.
///
/// Only a single leading prefix is replaced (`strip_prefix`), so query or
/// fragment occurrences of the same string are preserved.
pub fn apply_uri_work_around(uri: &str, http_or_https: &str, protocol: &str) -> String {
  match uri.strip_prefix(&original_uri_prefix(protocol)) {
    Some(rest) => format!("{}{rest}", work_around_uri_prefix(http_or_https, protocol)),
    None => uri.to_owned(),
  }
}

/// Converts `{http_or_https}://{protocol}.localhost/abc` back to `{protocol}://localhost/abc`.
///
/// Only URIs matching [`is_work_around_uri`] are rewritten; anything else is
/// returned unchanged. Only a single leading prefix is replaced
/// (`strip_prefix`), so query or fragment occurrences of the same string are
/// preserved.
pub fn revert_uri_work_around(uri: &str, http_or_https: &str, protocol: &str) -> String {
  if !is_work_around_uri(uri, http_or_https, protocol) {
    return uri.to_owned();
  }
  match uri.strip_prefix(&work_around_uri_prefix(http_or_https, protocol)) {
    Some(rest) => format!("{}{rest}", original_uri_prefix(protocol)),
    None => uri.to_owned(),
  }
}

pub fn original_uri_prefix(protocol: &str) -> String {
  format!("{protocol}://")
}

pub fn work_around_uri_prefix(http_or_https: &str, protocol: &str) -> String {
  format!("{http_or_https}://{protocol}.")
}

#[cfg(test)]
mod tests {
  use super::{
    apply_uri_work_around, is_work_around_uri, original_uri_prefix, revert_uri_work_around,
    work_around_uri_prefix,
  };

  #[test]
  fn checks_if_custom_protocol_uri() {
    let scheme = "http";
    let uri = "http://wry.localhost/path/to/page";
    assert!(is_work_around_uri(uri, scheme, "wry"));
    assert!(!is_work_around_uri(uri, scheme, "asset"));
  }

  #[test]
  fn https_work_around_roundtrip() {
    // OHOS uses https scheme for secure-context support
    let original = "tauri://localhost/index.html";
    let worked = apply_uri_work_around(original, "https", "tauri");
    assert_eq!(worked, "https://tauri.localhost/index.html");
    assert!(is_work_around_uri(&worked, "https", "tauri"));
    let reverted = revert_uri_work_around(&worked, "https", "tauri");
    assert_eq!(reverted, original);
  }

  #[test]
  fn https_work_around_does_not_match_external() {
    // External https URLs with an unrelated host must NOT be matched.
    // Cross-platform bug fix: the strict host-segment check rejects
    // `https://tauri.com/`, `https://tauri.localhost.evil.com/` and
    // `https://user@tauri.localhost/` (previously prefix-matched).
    assert!(!is_work_around_uri(
      "https://example.com/page",
      "https",
      "tauri"
    ));
    assert!(!is_work_around_uri("https://tauri.com/", "https", "tauri"));
    assert!(!is_work_around_uri(
      "https://tauri.localhost.evil.com/",
      "https",
      "tauri"
    ));
    assert!(!is_work_around_uri(
      "https://user@tauri.localhost/",
      "https",
      "tauri"
    ));
    assert!(!is_work_around_uri(
      "https://tauri.localhost2/",
      "https",
      "tauri"
    ));
    // Only https://tauri.localhost/... matches
    assert!(is_work_around_uri(
      "https://tauri.localhost/page",
      "https",
      "tauri"
    ));
  }

  #[test]
  fn is_work_around_uri_accepts_host_delimiters() {
    assert!(is_work_around_uri("https://tauri.localhost", "https", "tauri"));
    assert!(is_work_around_uri("https://tauri.localhost/", "https", "tauri"));
    assert!(is_work_around_uri(
      "https://tauri.localhost:8443/page",
      "https",
      "tauri"
    ));
    assert!(is_work_around_uri(
      "https://tauri.localhost?x=1",
      "https",
      "tauri"
    ));
    assert!(is_work_around_uri(
      "https://tauri.localhost#frag",
      "https",
      "tauri"
    ));
    assert!(is_work_around_uri(
      "http://asset.localhost:8080/x",
      "http",
      "asset"
    ));
  }

  #[test]
  fn uri_work_around_roundtrip_preserves_embedded_prefix_in_query_and_fragment() {
    let original =
      "tauri://localhost/page?next=https://tauri.localhost/x#https://tauri.localhost/frag";
    let worked = apply_uri_work_around(original, "https", "tauri");
    assert_eq!(
      worked,
      "https://tauri.localhost/page?next=https://tauri.localhost/x#https://tauri.localhost/frag"
    );
    assert_eq!(revert_uri_work_around(&worked, "https", "tauri"), original);
  }

  #[test]
  fn apply_and_revert_do_not_replace_non_prefix_occurrences() {
    let url = "https://example.com/?next=https://tauri.localhost/x";
    assert_eq!(apply_uri_work_around(url, "https", "tauri"), url);
    assert_eq!(revert_uri_work_around(url, "https", "tauri"), url);
  }

  #[test]
  fn is_work_around_uri_rejects_non_http_scheme() {
    // A URL with a non-http(s) scheme should not match even if the host looks right
    assert!(!is_work_around_uri(
      "ftp://wry.localhost/path",
      "http",
      "wry"
    ));
    assert!(!is_work_around_uri("wry://localhost/path", "http", "wry"));
  }

  #[test]
  fn is_work_around_uri_rejects_wrong_protocol() {
    // URL registered for "wry" but checked against "asset"
    assert!(!is_work_around_uri(
      "http://wry.localhost/path",
      "http",
      "asset"
    ));
    // URL registered for "tauri" but checked against "wry"
    assert!(!is_work_around_uri(
      "https://tauri.localhost/path",
      "https",
      "wry"
    ));
  }

  #[test]
  fn is_work_around_uri_root_path() {
    // Root path (no trailing path) should still match
    assert!(is_work_around_uri("http://wry.localhost", "http", "wry"));
    assert!(is_work_around_uri("http://wry.localhost/", "http", "wry"));
  }

  #[test]
  fn apply_uri_work_around_noop_when_prefix_absent() {
    // If the URL doesn't start with `{protocol}://`, it's returned unchanged
    let url = "https://example.com/page";
    assert_eq!(apply_uri_work_around(url, "https", "tauri"), url);
  }

  #[test]
  fn revert_uri_work_around_noop_when_prefix_absent() {
    // If the URL doesn't contain the workaround prefix, it's returned unchanged
    let url = "tauri://localhost/index.html";
    assert_eq!(revert_uri_work_around(url, "https", "tauri"), url);
  }

  #[test]
  fn revert_uri_work_around_requires_strict_localhost_match() {
    // Non-localhost or subdomain-spoofed hosts must not be reverted.
    for url in [
      "https://tauri.com/",
      "https://tauri.localhost.evil.com/",
      "https://user@tauri.localhost/",
    ] {
      assert_eq!(revert_uri_work_around(url, "https", "tauri"), url);
    }
  }

  #[test]
  fn uri_work_around_preserves_query_and_fragment() {
    let original = "tauri://localhost/page?foo=bar#section";
    let worked = apply_uri_work_around(original, "https", "tauri");
    assert_eq!(worked, "https://tauri.localhost/page?foo=bar#section");
    assert!(is_work_around_uri(&worked, "https", "tauri"));
    let reverted = revert_uri_work_around(&worked, "https", "tauri");
    assert_eq!(reverted, original);
  }

  #[test]
  fn original_uri_prefix_format() {
    assert_eq!(original_uri_prefix("tauri"), "tauri://");
    assert_eq!(original_uri_prefix("wry"), "wry://");
  }

  #[test]
  fn work_around_uri_prefix_format() {
    assert_eq!(work_around_uri_prefix("https", "tauri"), "https://tauri.");
    assert_eq!(work_around_uri_prefix("http", "wry"), "http://wry.");
  }

  #[test]
  fn apply_and_revert_are_inverses() {
    // Round-trip across multiple protocols
    for protocol in &["tauri", "wry", "asset", "custom"] {
      for scheme in &["http", "https"] {
        let original = format!("{}://localhost/path/to/resource", protocol);
        let worked = apply_uri_work_around(&original, scheme, protocol);
        assert!(is_work_around_uri(&worked, scheme, protocol));
        let reverted = revert_uri_work_around(&worked, scheme, protocol);
        assert_eq!(reverted, original);
      }
    }
  }
}

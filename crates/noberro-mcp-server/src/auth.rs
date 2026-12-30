//! Bearer token checks for the MCP routes: an `Authorization: Bearer` header, or the token as the last path segment
//! for clients that cannot send a header.

use axum::body::Body;
use axum::http::Request;
use axum::http::header::AUTHORIZATION;

/// True when both byte strings are equal, in time that depends only on their lengths.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
  if left.len() != right.len() {
    return false;
  }
  left.iter().zip(right).fold(0_u8, |diff, (a, b)| diff | (a ^ b)) == 0
}

/// The token in an `Authorization` header value, when its scheme is Bearer (any case).
pub fn bearer_token(header: &str) -> Option<&str> {
  let (scheme, token) = header.trim().split_once(' ')?;
  let token = token.trim();
  (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token)
}

/// The token in a `/mcp/{token}` path.
fn path_token(path: &str) -> Option<&str> {
  path
    .strip_prefix("/mcp/")
    .filter(|token| !token.is_empty() && !token.contains('/'))
}

/// Use a single credential for routing: a bearer header takes precedence over the path.
pub(crate) fn request_token(request: &Request<Body>) -> Option<&str> {
  match request.headers().get(AUTHORIZATION) {
    Some(value) => bearer_token(value.to_str().ok()?),
    None => path_token(request.uri().path()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn request(path: &str, authorization: Option<&str>) -> Request<Body> {
    let mut builder = Request::builder().uri(path);
    if let Some(value) = authorization {
      builder = builder.header(AUTHORIZATION, value);
    }
    builder.body(Body::empty()).unwrap()
  }

  #[test]
  fn constant_time_eq_compares_whole_strings() {
    assert!(constant_time_eq(b"abc", b"abc"));
    assert!(!constant_time_eq(b"abc", b"abd"));
    assert!(!constant_time_eq(b"abc", b"abcd"));
    assert!(constant_time_eq(b"", b""));
  }

  #[test]
  fn bearer_header_parsing_accepts_only_a_nonempty_bearer() {
    assert_eq!(bearer_token("Bearer secret"), Some("secret"));
    assert_eq!(bearer_token("bearer   secret "), Some("secret"));
    assert_eq!(bearer_token("Basic secret"), None);
    assert_eq!(bearer_token("Bearer "), None);
    assert_eq!(bearer_token("secret"), None);
  }

  #[test]
  fn header_or_path_authorizes_and_anything_else_does_not() {
    let is_authorized = |request: &Request<Body>, expected: &str| request_token(request) == Some(expected);
    assert!(is_authorized(&request("/mcp", Some("Bearer tok")), "tok"));
    assert!(is_authorized(&request("/mcp/tok", None), "tok"));
    assert!(is_authorized(&request("/mcp/wrong", Some("Bearer tok")), "tok"));
    assert!(!is_authorized(&request("/mcp", Some("Bearer wrong")), "tok"));
    assert!(!is_authorized(&request("/mcp", None), "tok"));
    assert!(!is_authorized(&request("/mcp/", None), "tok"));
    assert!(!is_authorized(&request("/mcp/tok/extra", None), "tok"));
    assert!(!is_authorized(&request("/other/tok", None), "tok"));
  }
}

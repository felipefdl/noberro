//! Bearer token checks for the MCP routes: an `Authorization: Bearer` header, or the token as the last path segment
//! for clients that cannot send a header.

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::header::{AUTHORIZATION, WWW_AUTHENTICATE};
use axum::http::{Request, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use crate::token::TokenFile;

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

/// Whether `request` carries `expected`, in its header or its path.
pub fn is_authorized(request: &Request<Body>, expected: &str) -> bool {
  let matches = |provided: &str| constant_time_eq(provided.as_bytes(), expected.as_bytes());
  let header = request
    .headers()
    .get(AUTHORIZATION)
    .and_then(|value| value.to_str().ok())
    .and_then(bearer_token);
  // Both are compared so neither form's presence changes the timing of the other's check.
  let by_header = header.is_some_and(matches);
  let by_path = path_token(request.uri().path()).is_some_and(matches);
  by_header | by_path
}

/// Middleware: lets a request through only with the token as the file holds it now, so a rotation applies at once.
/// Never logs the token or a path that holds one.
pub async fn require_token(State(token): State<Arc<TokenFile>>, request: Request<Body>, next: Next) -> Response {
  let expected = match token.load() {
    Ok(expected) => expected,
    Err(error) => {
      tracing::error!(file = %token.path().display(), %error, "cannot read the token file");
      return (StatusCode::SERVICE_UNAVAILABLE, "the token file cannot be read").into_response();
    }
  };
  if is_authorized(&request, &expected) {
    next.run(request).await
  } else {
    tracing::debug!(method = %request.method(), "rejected a request without a valid token");
    (
      StatusCode::UNAUTHORIZED,
      [(WWW_AUTHENTICATE, "Bearer")],
      "missing or invalid bearer token",
    )
      .into_response()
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

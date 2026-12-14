//! The callers that present a key of their own instead of a token (docs/boundary-api.md, 「Who may call」): which
//! object and which relation a route asks of the account service, so a key is judged by what it holds on the kind
//! of route it calls.

use axum::http::Method;

/// What a route asks of a key: the relation, and the object of the route's kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
  pub relation: &'static str,
  pub object: String,
}

/// The relation a method asks: `viewer` for a read, `editor` for anything else.
fn relation(method: &Method) -> &'static str {
  if method == Method::GET || method == Method::HEAD { "viewer" } else { "editor" }
}

/// What the call at this method and path asks of the account service. A brain's own routes name it, the other kinds
/// of route stand for their whole kind.
pub fn asked(method: &Method, path: &str) -> Asked {
  let mut parts = path.trim_matches('/').split('/');
  let object = match (parts.next(), parts.next()) {
    (Some("health"), _) => "brain/health:root".to_owned(),
    (Some("events"), _) => "brain/stream:events".to_owned(),
    (Some("console-manifest" | "console-bundle"), _) => "brain/console:bundle".to_owned(),
    (Some("declarations" | "holders"), _) => "brain/declaration:*".to_owned(),
    (Some("accounts" | "org-units"), _) => "brain/removal:*".to_owned(),
    (Some("room-moves"), _) => "brain/room:*".to_owned(),
    (Some("person-joins"), _) => "brain/person:*".to_owned(),
    (Some("brains"), Some(id)) if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) => {
      format!("brain/brain:{id}")
    }
    _ => "brain/brain:*".to_owned(),
  };

  Asked {
    relation: relation(method),
    object,
  }
}

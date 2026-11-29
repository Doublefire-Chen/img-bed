//! The JSON API under the Reserved Prefix `api/`, versioned as `api/v1/`.
//!
//! Public endpoints: `GET info`, `POST session` (login). `POST images`
//! (upload) takes an Owner session or an API Token. Everything else,
//! including unknown paths, requires an Owner session (401 otherwise).

pub mod images;
mod info;
mod session;
mod settings;
mod tags;
mod tokens;
mod trash;

use axum::Router;
use axum::routing::{delete, get, post, put};

use crate::auth::Owner;
use crate::error::ApiError;
use crate::state::AppState;

/// Which Images in the Library a listing or bulk action is about, as sent by
/// the client: a Tag (or `untagged`) and/or search text.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilterRequest {
    /// Keeps Images carrying this Tag (letter case ignored).
    pub tag: Option<String>,
    /// Keeps Images carrying no Tag. Not together with `tag`.
    #[serde(default)]
    pub untagged: bool,
    /// Keeps Images whose original filename or any Path contains this text
    /// (ASCII case ignored). Blank means no search.
    pub q: Option<String>,
}

impl FilterRequest {
    pub fn into_filter(self) -> Result<crate::store::Filter, ApiError> {
        use crate::store::{Filter, TagFilter};
        let tag = match (self.tag, self.untagged) {
            (Some(_), true) => {
                return Err(ApiError::BadRequest(
                    "give either tag or untagged, not both".into(),
                ));
            }
            (None, true) => TagFilter::Untagged,
            // A name that breaks the rules is a Tag no Image carries: its
            // raw text is not the key of any Tag.
            (Some(name), false) => TagFilter::Tag(match crate::tags::TagName::parse(&name) {
                Ok(tag) => tag.key().to_owned(),
                Err(_) => name,
            }),
            (None, false) => TagFilter::Any,
        };
        let search = self
            .q
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_owned);
        Ok(Filter { search, tag })
    }
}

/// The Images a bulk action is for: `ids`, or everything in the Library
/// that matches `filter`.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetRequest {
    pub ids: Option<Vec<i64>>,
    pub filter: Option<FilterRequest>,
}

/// A checked [`TargetRequest`].
pub enum Target {
    Ids(Vec<i64>),
    /// Never the whole Library: the filter names a Tag, untagged or a search.
    Filter(crate::store::Filter),
}

impl TargetRequest {
    pub fn into_target(self) -> Result<Target, ApiError> {
        match (self.ids, self.filter) {
            (Some(ids), None) => Ok(Target::Ids(ids)),
            (None, Some(filter)) => {
                let filter = filter.into_filter()?;
                if filter.is_everything() {
                    return Err(ApiError::BadRequest(
                        "the filter must name a Tag, untagged or a search".into(),
                    ));
                }
                Ok(Target::Filter(filter))
            }
            _ => Err(ApiError::BadRequest("give either ids or filter".into())),
        }
    }
}

pub fn router() -> Router<AppState> {
    let v1 = Router::new()
        .route("/info", get(info::info))
        .route(
            "/session",
            get(session::current)
                .post(session::login)
                .delete(session::logout),
        )
        .route("/session/password", put(session::change_password))
        .route("/session/username", put(session::change_username))
        .route("/images", get(images::list).post(images::upload))
        .route("/images/{id}", get(images::detail).delete(trash::trash_one))
        .route("/images/{id}/file", get(images::file))
        .route("/images/{id}/paths", post(images::add_path))
        .route("/images/{id}/paths/{*path}", delete(images::remove_path))
        .route("/images/{id}/primary", put(images::set_primary))
        .route("/images/{id}/tags", post(tags::add))
        .route("/images/{id}/tags/{*tag}", delete(tags::remove))
        .route("/tags", get(tags::list))
        .route("/tags/add", post(tags::add_many))
        .route("/tags/remove", post(tags::remove_many))
        .route("/tags/rename", post(tags::rename))
        .route("/trash", get(trash::list).post(trash::trash_many))
        .route("/trash/restore", post(trash::restore))
        .route("/trash/delete", post(trash::delete_many))
        .route("/trash/{id}", delete(trash::delete_one))
        .route("/settings", get(settings::get).put(settings::update))
        .route("/settings/preview", post(settings::preview))
        .route("/tokens", get(tokens::list).post(tokens::create))
        .route("/tokens/{id}", put(tokens::update).delete(tokens::revoke))
        .method_not_allowed_fallback(method_not_allowed);
    Router::new().nest("/v1", v1).fallback(not_found)
}

/// Unknown API paths answer 401 before 404, so the API reveals nothing to
/// someone without a session.
async fn not_found(_owner: Owner) -> ApiError {
    ApiError::NotFound
}

/// Likewise for a known path with the wrong method.
async fn method_not_allowed(_owner: Owner) -> ApiError {
    ApiError::MethodNotAllowed
}

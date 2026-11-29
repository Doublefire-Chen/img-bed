//! Tags: `GET /api/v1/tags` (the Tags in use), `POST
//! /api/v1/images/{id}/tags` and `DELETE /api/v1/images/{id}/tags/{tag}`
//! (one Image), `POST /api/v1/tags/add` and `POST /api/v1/tags/remove`
//! (many Images) and `POST /api/v1/tags/rename`. Owner session for all.

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use serde::{Deserialize, Serialize};

use super::images::{ImageView, image_id};
use super::{FilterRequest, Target, TargetRequest};
use crate::auth::Owner;
use crate::error::ApiError;
use crate::state::AppState;
use crate::store;
use crate::tags::{self, Renamed, TagList, TagName};

/// `GET /api/v1/tags`: every Tag carried by at least one Image in the
/// Library as `tags` (each `name` and `count`, most-used first), and
/// `untagged_count`. Trashed Images are not counted.
pub async fn list(State(state): State<AppState>, _owner: Owner) -> Result<Json<TagList>, ApiError> {
    Ok(Json(tags::list(&state.db).await?))
}

#[derive(Deserialize)]
pub struct TagRequest {
    /// The Tag's name; letter case does not matter for an existing Tag.
    pub tag: String,
}

/// `POST /api/v1/images/{id}/tags` with `{"tag": "test"}`: puts a Tag on
/// the Image, creating the Tag if no Image carries it yet. Answers the
/// updated Image (unchanged if it carried the Tag already); 400
/// `invalid_tag` for a name that breaks the rules, 400 `too_many_tags`
/// past the limit, 409 `image_in_trash` for a trashed Image.
pub async fn add(
    State(state): State<AppState>,
    _owner: Owner,
    Path(id): Path<String>,
    body: Result<Json<TagRequest>, JsonRejection>,
) -> Result<Json<ImageView>, ApiError> {
    let id = image_id(&id)?;
    let Json(request) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let tag = TagName::parse(&request.tag)?;
    tags::add_to_image(&state.db, id, &tag).await?;
    image_view(&state, id).await
}

/// `DELETE /api/v1/images/{id}/tags/{tag}` (the name percent-encoded):
/// takes a Tag off the Image. Answers the updated Image; 404 when the Image
/// does not carry the Tag, 409 `image_in_trash` for a trashed Image.
pub async fn remove(
    State(state): State<AppState>,
    _owner: Owner,
    Path((id, tag)): Path<(String, String)>,
) -> Result<Json<ImageView>, ApiError> {
    let id = image_id(&id)?;
    // A name that breaks the rules is a Tag no Image can carry.
    let tag = TagName::parse(&tag).map_err(|_| ApiError::NotFound)?;
    tags::remove_from_image(&state.db, id, &tag).await?;
    image_view(&state, id).await
}

async fn image_view(state: &AppState, id: i64) -> Result<Json<ImageView>, ApiError> {
    let image = store::find_by_id(&state.db, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(Json(ImageView::new(image, &state.config.public_url)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BulkRequest {
    pub tag: String,
    pub ids: Option<Vec<i64>>,
    pub filter: Option<FilterRequest>,
}

#[derive(Serialize)]
pub struct Changed {
    /// How many Images gained or lost the Tag.
    pub changed: u64,
}

/// The Tag and the Images (as a JSON array of ids) a bulk request is for.
/// Unknown ids are 404; a filter is resolved now.
async fn bulk_target(
    state: &AppState,
    body: Result<Json<BulkRequest>, JsonRejection>,
) -> Result<(TagName, String), ApiError> {
    let Json(request) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let tag = TagName::parse(&request.tag)?;
    let target = TargetRequest {
        ids: request.ids,
        filter: request.filter,
    };
    let ids_json = match target.into_target()? {
        Target::Ids(ids) => {
            let (json, wanted) = crate::trash::distinct_ids(&ids)?;
            if tags::count_images(&state.db, &json).await? != wanted as i64 {
                return Err(ApiError::NotFound);
            }
            json
        }
        Target::Filter(filter) => store::matching_ids(&state.db, &filter).await?.0,
    };
    Ok((tag, ids_json))
}

/// `POST /api/v1/tags/add` with `{"tag": "test", "ids": [..]}` or
/// `{"tag": "test", "filter": {"tag" | "untagged", "q"}}`: puts the Tag on
/// those Images in the Library (never on trashed ones) and answers
/// `{"changed": n}`, not counting Images that carried it already. All or
/// nothing: 400 `too_many_tags` if one of them is at the limit, 404 if an
/// id is unknown. A filter must name a Tag, untagged or a search.
pub async fn add_many(
    State(state): State<AppState>,
    _owner: Owner,
    body: Result<Json<BulkRequest>, JsonRejection>,
) -> Result<Json<Changed>, ApiError> {
    let (tag, ids_json) = bulk_target(&state, body).await?;
    let changed = tags::add_to_images(&state.db, &ids_json, &tag).await?;
    Ok(Json(Changed { changed }))
}

/// `POST /api/v1/tags/remove`, same body as `tags/add`: takes the Tag off
/// those Images in the Library that carry it and answers `{"changed": n}`.
pub async fn remove_many(
    State(state): State<AppState>,
    _owner: Owner,
    body: Result<Json<BulkRequest>, JsonRejection>,
) -> Result<Json<Changed>, ApiError> {
    let (tag, ids_json) = bulk_target(&state, body).await?;
    let changed = tags::remove_from_images(&state.db, &ids_json, &tag).await?;
    Ok(Json(Changed { changed }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameRequest {
    /// The Tag to rename.
    pub tag: String,
    /// Its new name.
    pub name: String,
    /// Allow a Merge when `name` is another existing Tag.
    #[serde(default)]
    pub merge: bool,
}

/// `POST /api/v1/tags/rename` with `{"tag": "tset", "name": "test"}`:
/// renames the Tag on every Image that carries it (trashed ones included)
/// and in API Tokens' Default Tags. Answers `name`, `count` (Images in the
/// Library carrying it) and `merged`.
///
/// When `name` is another existing Tag this would Merge the two, which
/// can't be undone: 409 `tag_exists` (with that Tag's `name` and `count` in
/// the error) unless the body has `"merge": true`. 404 for a Tag no Image
/// carries, 400 `invalid_tag` for a new name that breaks the rules.
pub async fn rename(
    State(state): State<AppState>,
    _owner: Owner,
    body: Result<Json<RenameRequest>, JsonRejection>,
) -> Result<Json<Renamed>, ApiError> {
    let Json(request) = body.map_err(|e| ApiError::BadRequest(e.body_text()))?;
    let from = TagName::parse(&request.tag).map_err(|_| ApiError::NotFound)?;
    let to = TagName::parse(&request.name)?;
    Ok(Json(
        tags::rename(&state.db, &from, &to, request.merge).await?,
    ))
}

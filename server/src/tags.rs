//! Tags: labels the Owner puts on Images to group them for management.
//!
//! A Tag is identified by its name regardless of letter case and shown with
//! the casing the Owner first gave it. It is never created or deleted on its
//! own: it exists for as long as at least one Image (trashed ones included)
//! carries it. The database drops a Tag when its last Image lets go of it
//! (see the `image_tags_drop_unused_tag` trigger), so nothing here has to.

use std::collections::HashMap;

use serde::Serialize;
use sqlx::SqlitePool;

use crate::error::ApiError;
use crate::store;

/// The longest Tag name, in characters.
pub const MAX_NAME_CHARS: usize = 50;
/// The most Tags one Image can carry.
pub const MAX_TAGS_PER_IMAGE: i64 = 20;

/// Why a Tag name was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TagError {
    #[error("a Tag name can't be empty")]
    Empty,
    #[error("a Tag name can be at most {MAX_NAME_CHARS} characters")]
    TooLong,
    #[error("a Tag name can't contain a comma")]
    Comma,
    #[error("a Tag name can't contain control characters")]
    Control,
}

/// A Tag name that passed the rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagName {
    name: String,
    key: String,
}

impl TagName {
    /// Cleans up and checks a name the Owner typed: surrounding whitespace
    /// is dropped and runs of whitespace inside become one space; what is
    /// left must be 1 to [`MAX_NAME_CHARS`] characters with no comma (the
    /// separator when several Tags are given at once).
    pub fn parse(raw: &str) -> Result<Self, TagError> {
        let name = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() {
            return Err(TagError::Empty);
        }
        if name.chars().count() > MAX_NAME_CHARS {
            return Err(TagError::TooLong);
        }
        if name.contains(',') {
            return Err(TagError::Comma);
        }
        if name.chars().any(char::is_control) {
            return Err(TagError::Control);
        }
        let key = name.to_lowercase();
        Ok(Self { name, key })
    }

    /// The name as typed (cleaned up); used when the Tag does not exist yet.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What identifies the Tag: the name lower-cased, so `Test` and `test`
    /// are the same Tag.
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// Puts a Tag on an Image. A Tag that already exists keeps its casing; one
/// the Image already carries changes nothing. The Tags of a trashed Image
/// can't be changed until it is Restored.
pub async fn add_to_image(db: &SqlitePool, image_id: i64, tag: &TagName) -> Result<(), ApiError> {
    // Write first, so the transaction holds the write lock before it reads.
    let mut tx = db.begin().await?;
    sqlx::query!(
        "INSERT INTO tags (name, name_key) VALUES (?, ?) ON CONFLICT (name_key) DO NOTHING",
        tag.name,
        tag.key,
    )
    .execute(&mut *tx)
    .await?;
    let linked = sqlx::query!(
        "INSERT INTO image_tags (image_id, tag_id)
         SELECT i.id, t.id FROM images i, tags t
         WHERE i.id = ? AND i.trashed_at IS NULL AND t.name_key = ?
         ON CONFLICT DO NOTHING",
        image_id,
        tag.key,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if linked == 0 {
        // Unknown or trashed Image, or it carries the Tag already. Rolling
        // back takes a Tag made just now for nothing with it.
        drop(tx);
        return store::check_live(db, image_id).await;
    }
    let carried = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM image_tags WHERE image_id = ?"#,
        image_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if carried > MAX_TAGS_PER_IMAGE {
        return Err(ApiError::TooManyTags);
    }
    tx.commit().await?;
    Ok(())
}

/// Takes a Tag off an Image; `NotFound` when the Image does not carry it.
/// The Tags of a trashed Image can't be changed until it is Restored.
pub async fn remove_from_image(
    db: &SqlitePool,
    image_id: i64,
    tag: &TagName,
) -> Result<(), ApiError> {
    let removed = sqlx::query!(
        "DELETE FROM image_tags
         WHERE image_id = ?
           AND tag_id = (SELECT id FROM tags WHERE name_key = ?)
           AND EXISTS (SELECT 1 FROM images WHERE id = image_id AND trashed_at IS NULL)",
        image_id,
        tag.key,
    )
    .execute(db)
    .await?
    .rows_affected();
    if removed == 0 {
        store::check_live(db, image_id).await?;
        return Err(ApiError::NotFound);
    }
    Ok(())
}

/// The Tags of one Image, in alphabetical order ignoring case.
pub(crate) async fn of_image(db: &SqlitePool, image_id: i64) -> Result<Vec<String>, ApiError> {
    Ok(sqlx::query_scalar!(
        "SELECT t.name FROM image_tags it JOIN tags t ON t.id = it.tag_id
         WHERE it.image_id = ? ORDER BY t.name_key",
        image_id
    )
    .fetch_all(db)
    .await?)
}

/// The Tags of several Images (`ids_json` is a JSON array of ids), each
/// list in alphabetical order ignoring case. Images without Tags are absent.
pub(crate) async fn of_images(
    db: &SqlitePool,
    ids_json: &str,
) -> Result<HashMap<i64, Vec<String>>, ApiError> {
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    for row in sqlx::query!(
        "SELECT it.image_id, t.name FROM image_tags it JOIN tags t ON t.id = it.tag_id
         WHERE it.image_id IN (SELECT value FROM json_each(?))
         ORDER BY t.name_key",
        ids_json
    )
    .fetch_all(db)
    .await?
    {
        tags.entry(row.image_id).or_default().push(row.name);
    }
    Ok(tags)
}

/// A Tag and how many Images in the Library carry it.
#[derive(Debug, Serialize)]
pub struct TagCount {
    pub name: String,
    pub count: i64,
}

/// The Tags in use in the Library.
#[derive(Debug, Serialize)]
pub struct TagList {
    /// Most-used first, then alphabetically ignoring case.
    pub tags: Vec<TagCount>,
    /// Images in the Library that carry no Tag.
    pub untagged_count: i64,
}

/// Every Tag carried by at least one Image in the Library, with its count.
/// Trashed Images are not counted, so a Tag carried only by them is left
/// out (it still exists).
pub async fn list(db: &SqlitePool) -> Result<TagList, ApiError> {
    let tags = sqlx::query_as!(
        TagCount,
        r#"SELECT t.name AS "name!", COUNT(*) AS "count!: i64"
           FROM tags t
           JOIN image_tags it ON it.tag_id = t.id
           JOIN images i ON i.id = it.image_id
           WHERE i.trashed_at IS NULL
           GROUP BY t.id
           ORDER BY COUNT(*) DESC, t.name_key"#
    )
    .fetch_all(db)
    .await?;
    let untagged_count = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM images i
           WHERE i.trashed_at IS NULL
             AND NOT EXISTS (SELECT 1 FROM image_tags it WHERE it.image_id = i.id)"#
    )
    .fetch_one(db)
    .await?;
    Ok(TagList {
        tags,
        untagged_count,
    })
}

/// Several names given at once, separated by commas (as in the upload's
/// `tags` field). Blank entries are skipped.
pub fn parse_list(raw: &str) -> Result<Vec<TagName>, TagError> {
    raw.split(',')
        .filter(|part| !part.trim().is_empty())
        .map(TagName::parse)
        .collect()
}

/// Adds `more` to `tags`, skipping Tags already there (in any casing, the
/// first one given wins). Refuses to go past [`MAX_TAGS_PER_IMAGE`].
pub fn merge(tags: &mut Vec<TagName>, more: Vec<TagName>) -> Result<(), ApiError> {
    for tag in more {
        if !tags.iter().any(|t| t.key == tag.key) {
            tags.push(tag);
        }
    }
    if tags.len() as i64 > MAX_TAGS_PER_IMAGE {
        return Err(ApiError::TooManyTags);
    }
    Ok(())
}

/// Puts Tags on an Image that was just inserted, inside its transaction.
pub(crate) async fn put_on_new_image(
    conn: &mut sqlx::SqliteConnection,
    image_id: i64,
    tags: &[TagName],
) -> Result<(), ApiError> {
    for tag in tags {
        sqlx::query!(
            "INSERT INTO tags (name, name_key) VALUES (?, ?) ON CONFLICT (name_key) DO NOTHING",
            tag.name,
            tag.key,
        )
        .execute(&mut *conn)
        .await?;
        sqlx::query!(
            "INSERT INTO image_tags (image_id, tag_id)
             SELECT ?, id FROM tags WHERE name_key = ?
             ON CONFLICT DO NOTHING",
            image_id,
            tag.key,
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Puts a Tag on every Image in the Library among `ids_json` (a JSON array
/// of ids); trashed Images are left alone. All or nothing: if one of them
/// would carry more than [`MAX_TAGS_PER_IMAGE`] Tags, none changes. Returns
/// how many Images gained the Tag (those carrying it already don't count).
pub async fn add_to_images(
    db: &SqlitePool,
    ids_json: &str,
    tag: &TagName,
) -> Result<u64, ApiError> {
    // Write first, so the transaction holds the write lock before it reads.
    let mut tx = db.begin().await?;
    sqlx::query!(
        "INSERT INTO tags (name, name_key) VALUES (?, ?) ON CONFLICT (name_key) DO NOTHING",
        tag.name,
        tag.key,
    )
    .execute(&mut *tx)
    .await?;
    let changed = sqlx::query!(
        "INSERT INTO image_tags (image_id, tag_id)
         SELECT i.id, t.id FROM images i, tags t
         WHERE i.id IN (SELECT value FROM json_each(?))
           AND i.trashed_at IS NULL AND t.name_key = ?
         ON CONFLICT DO NOTHING",
        ids_json,
        tag.key,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 0 {
        // Rolling back takes a Tag made just now for nothing with it.
        return Ok(0);
    }
    let over = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM (
               SELECT image_id FROM image_tags
               WHERE image_id IN (SELECT value FROM json_each(?))
               GROUP BY image_id HAVING COUNT(*) > ?)"#,
        ids_json,
        MAX_TAGS_PER_IMAGE,
    )
    .fetch_one(&mut *tx)
    .await?;
    if over > 0 {
        return Err(ApiError::TooManyTags);
    }
    tx.commit().await?;
    Ok(changed)
}

/// Takes a Tag off every Image in the Library among `ids_json` that carries
/// it; trashed Images are left alone. Returns how many Images lost it.
pub async fn remove_from_images(
    db: &SqlitePool,
    ids_json: &str,
    tag: &TagName,
) -> Result<u64, ApiError> {
    Ok(sqlx::query!(
        "DELETE FROM image_tags
         WHERE tag_id = (SELECT id FROM tags WHERE name_key = ?)
           AND image_id IN (SELECT i.id FROM images i
                            WHERE i.id IN (SELECT value FROM json_each(?))
                              AND i.trashed_at IS NULL)",
        tag.key,
        ids_json,
    )
    .execute(db)
    .await?
    .rows_affected())
}

/// How many of `ids_json` (a JSON array of ids) are Images, trashed or not.
pub(crate) async fn count_images(db: &SqlitePool, ids_json: &str) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM images WHERE id IN (SELECT value FROM json_each(?))"#,
        ids_json
    )
    .fetch_one(db)
    .await?)
}

/// A Tag after a Rename or Merge.
#[derive(Debug, Serialize)]
pub struct Renamed {
    /// The Tag's name as it is shown now.
    pub name: String,
    /// How many Images in the Library carry it now.
    pub count: i64,
    /// Whether two Tags were merged into this one.
    pub merged: bool,
}

/// Renames the Tag `from` to `to` on every Image that carries it, trashed
/// ones included, and in the Default Tags of every API Token.
///
/// - `to` differing only in letter case changes how the Tag is shown.
/// - `to` naming another existing Tag is a Merge: every Image that carried
///   either carries that other Tag (which keeps its casing) and `from` stops
///   existing. It can't be undone, so it only happens with `merge`; without
///   it the answer is `TagExists`.
///
/// `NotFound` when no Image carries `from`.
pub async fn rename(
    db: &SqlitePool,
    from: &TagName,
    to: &TagName,
    merge: bool,
) -> Result<Renamed, ApiError> {
    // Write first, so the transaction holds the write lock before it reads.
    let mut tx = db.begin().await?;
    let from_id = sqlx::query_scalar!(
        r#"UPDATE tags SET name = name WHERE name_key = ? RETURNING id AS "id!""#,
        from.key
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let target = if to.key == from.key {
        None
    } else {
        sqlx::query!(
            r#"SELECT id AS "id!", name FROM tags WHERE name_key = ?"#,
            to.key
        )
        .fetch_optional(&mut *tx)
        .await?
    };
    let (name, merged) = match target {
        None => {
            sqlx::query!(
                "UPDATE tags SET name = ?, name_key = ? WHERE id = ?",
                to.name,
                to.key,
                from_id,
            )
            .execute(&mut *tx)
            .await?;
            (to.name.clone(), false)
        }
        Some(target) => {
            if !merge {
                let count = library_count(&mut tx, &to.key).await?;
                return Err(ApiError::TagExists {
                    name: target.name,
                    count,
                });
            }
            sqlx::query!(
                "INSERT INTO image_tags (image_id, tag_id)
                 SELECT image_id, ? FROM image_tags WHERE tag_id = ?
                 ON CONFLICT DO NOTHING",
                target.id,
                from_id,
            )
            .execute(&mut *tx)
            .await?;
            // The Tag goes with its last link (the trigger).
            sqlx::query!("DELETE FROM image_tags WHERE tag_id = ?", from_id)
                .execute(&mut *tx)
                .await?;
            (target.name, true)
        }
    };

    // Default Tags follow, so the next upload through a token does not bring
    // the old name back. A token that had both names keeps one.
    if to.key != from.key {
        sqlx::query!(
            "DELETE FROM api_token_default_tags
             WHERE name_key = ?1
               AND token_id IN (SELECT token_id FROM api_token_default_tags WHERE name_key = ?2)",
            from.key,
            to.key,
        )
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query!(
        "UPDATE api_token_default_tags SET name = ?, name_key = ? WHERE name_key IN (?, ?)",
        name,
        to.key,
        from.key,
        to.key,
    )
    .execute(&mut *tx)
    .await?;

    let count = library_count(&mut tx, &to.key).await?;
    tx.commit().await?;
    Ok(Renamed {
        name,
        count,
        merged,
    })
}

/// How many Images in the Library carry the Tag with this key.
async fn library_count(conn: &mut sqlx::SqliteConnection, key: &str) -> Result<i64, ApiError> {
    Ok(sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64"
           FROM image_tags it
           JOIN tags t ON t.id = it.tag_id
           JOIN images i ON i.id = it.image_id
           WHERE t.name_key = ? AND i.trashed_at IS NULL"#,
        key
    )
    .fetch_one(&mut *conn)
    .await?)
}

/// The Default Tags of an API Token, in alphabetical order ignoring case.
pub(crate) async fn token_defaults(
    conn: &mut sqlx::SqliteConnection,
    token_id: i64,
) -> Result<Vec<TagName>, ApiError> {
    Ok(sqlx::query!(
        "SELECT name, name_key FROM api_token_default_tags WHERE token_id = ? ORDER BY name_key",
        token_id
    )
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .map(|row| TagName {
        name: row.name,
        key: row.name_key,
    })
    .collect())
}

/// Replaces the Default Tags of an API Token, inside a transaction.
pub(crate) async fn set_token_defaults(
    conn: &mut sqlx::SqliteConnection,
    token_id: i64,
    tags: &[TagName],
) -> Result<(), ApiError> {
    sqlx::query!(
        "DELETE FROM api_token_default_tags WHERE token_id = ?",
        token_id
    )
    .execute(&mut *conn)
    .await?;
    for tag in tags {
        sqlx::query!(
            "INSERT INTO api_token_default_tags (token_id, name, name_key) VALUES (?, ?, ?)
             ON CONFLICT DO NOTHING",
            token_id,
            tag.name,
            tag.key,
        )
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The Default Tags of every API Token, by token id, each list in
/// alphabetical order ignoring case.
pub(crate) async fn all_token_defaults(
    db: &SqlitePool,
) -> Result<HashMap<i64, Vec<String>>, ApiError> {
    let mut tags: HashMap<i64, Vec<String>> = HashMap::new();
    for row in sqlx::query!("SELECT token_id, name FROM api_token_default_tags ORDER BY name_key")
        .fetch_all(db)
        .await?
    {
        tags.entry(row.token_id).or_default().push(row.name);
    }
    Ok(tags)
}

/// Names given as a list (e.g. a token's `default_tags`), checked and with
/// repeats dropped.
pub fn parse_all(names: &[String]) -> Result<Vec<TagName>, ApiError> {
    let mut tags = Vec::new();
    let parsed = names
        .iter()
        .map(|name| TagName::parse(name))
        .collect::<Result<Vec<_>, _>>()?;
    merge(&mut tags, parsed)?;
    Ok(tags)
}

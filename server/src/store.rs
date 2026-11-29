//! The Image store: ingesting uploads and looking up Images and their Paths.
//!
//! Files live under `<data_dir>/images/<aa>/<bb>/<sha256>` (sharded by the
//! first two bytes of the hash) and are written byte-for-byte as uploaded,
//! atomically: to a temporary file in `<data_dir>/tmp`, synced, then renamed
//! into place. The database only refers to them by hash.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;

use crate::error::ApiError;
use crate::image_type::ImageType;
use crate::path;
use crate::path_template::{Template, UploadFacts};
use crate::state::AppState;
use crate::tags::TagName;

/// How often a Path Template is rendered again after a collision or a
/// Reserved Prefix hit before the upload fails. Only a template with almost
/// no randomness left (e.g. `{random:1}` after 62 uploads) gets near this.
const MAX_PATH_DRAWS: usize = 1000;

/// Where the file with this hash is stored.
pub fn file_path(data_dir: &Path, sha256: &str) -> PathBuf {
    data_dir
        .join("images")
        .join(&sha256[0..2])
        .join(&sha256[2..4])
        .join(sha256)
}

/// An Image record with its Paths (Primary first, then oldest first).
#[derive(Debug, Clone)]
pub struct Image {
    pub id: i64,
    pub sha256: String,
    pub size: i64,
    pub mime: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub original_filename: String,
    /// Unix seconds.
    pub uploaded_at: i64,
    /// Unix seconds; `None` unless the Image is in the Trash.
    pub trashed_at: Option<i64>,
    pub paths: Vec<ImagePath>,
    /// The Image's Tags, in alphabetical order ignoring case.
    pub tags: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct ImagePath {
    pub path: String,
    pub is_primary: bool,
}

/// The outcome of a successful ingest.
#[derive(Debug)]
pub struct Ingested {
    pub image: Image,
    /// The bytes matched an existing Image; nothing new was created.
    pub duplicate: bool,
    /// The matching Image was in the Trash and has been Restored with all
    /// its Paths (only with `duplicate`).
    pub restored: bool,
}

/// Stores one uploaded file: checks its size and type, writes it to disk and
/// records the Image with its first Path from the Path Template.
///
/// Identical bytes are always the same Image: uploading them again is a
/// Duplicate Upload, which returns the existing Image (with its original
/// upload date and existing Paths) and `duplicate: true`, without writing a
/// file, drawing a Path or touching the record. If that Image is in the
/// Trash, it is Restored with all its Paths (`restored: true`).
///
/// `tags` are put on a new Image. A Duplicate Upload changes nothing about
/// the existing Image, so it does not get them.
pub async fn ingest(
    state: &AppState,
    original_filename: &str,
    bytes: Vec<u8>,
    tags: &[TagName],
) -> Result<Ingested, ApiError> {
    let limit = state.config.upload_limit_bytes;
    if bytes.len() as u64 > limit {
        return Err(ApiError::TooLarge {
            limit_mb: limit / (1024 * 1024),
        });
    }
    let image_type = ImageType::detect(&bytes).ok_or(ApiError::UnsupportedType)?;
    let sha256 = hex_sha256(&bytes);

    // Held until the record is in place; see `AppState::files_lock`.
    let _files = state.files_lock.lock().await;

    // Checked before anything is written or a Path is drawn.
    if let Some(image) = find_by_sha256(&state.db, &sha256).await? {
        if image.trashed_at.is_none() {
            return Ok(Ingested {
                image,
                duplicate: true,
                restored: false,
            });
        }
        crate::trash::restore(&state.db, &[image.id]).await?;
        return Ok(Ingested {
            image: find_by_id(&state.db, image.id)
                .await?
                .context("restored image not found")?,
            duplicate: true,
            restored: true,
        });
    }

    let (width, height) = match image_type.dimensions(&bytes) {
        Some((w, h)) => (Some(i64::from(w)), Some(i64::from(h))),
        None => (None, None),
    };
    let size = bytes.len() as i64;
    let created_file = write_file(&state.config.data_dir, &sha256, bytes).await?;

    let now = state.now();
    let record = NewImage {
        sha256: &sha256,
        size,
        mime: image_type.mime(),
        width,
        height,
        original_filename,
        uploaded_at: now.unix_timestamp(),
    };
    let facts = UploadFacts {
        image_type,
        original_filename,
        sha256: &sha256,
        uploaded_at: now,
    };
    match insert_image(state, &record, &facts, tags).await {
        Ok(Some(id)) => Ok(Ingested {
            image: find_by_id(&state.db, id)
                .await?
                .context("image vanished after insert")?,
            duplicate: false,
            restored: false,
        }),
        // Another upload of the same bytes won the race (can't happen while
        // `files_lock` is held, but the insert is safe on its own anyway).
        Ok(None) => Ok(Ingested {
            image: find_by_sha256(&state.db, &sha256)
                .await?
                .context("duplicate image not found")?,
            duplicate: true,
            restored: false,
        }),
        Err(e) => {
            if created_file {
                let _ = tokio::fs::remove_file(file_path(&state.config.data_dir, &sha256)).await;
            }
            Err(e)
        }
    }
}

struct NewImage<'a> {
    sha256: &'a str,
    size: i64,
    mime: &'a str,
    width: Option<i64>,
    height: Option<i64>,
    original_filename: &'a str,
    uploaded_at: i64,
}

/// Inserts the Image, its first (Primary) Path and its Tags in one
/// transaction. Returns `None` if an Image with the same hash already exists.
async fn insert_image(
    state: &AppState,
    image: &NewImage<'_>,
    facts: &UploadFacts<'_>,
    tags: &[TagName],
) -> Result<Option<i64>, ApiError> {
    let template = crate::settings::path_template(state).await;
    let mut tx = state.db.begin().await?;
    let id = sqlx::query_scalar!(
        r#"INSERT INTO images (sha256, size, mime, width, height, original_filename, uploaded_at)
           VALUES (?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT (sha256) DO NOTHING
           RETURNING id AS "id!""#,
        image.sha256,
        image.size,
        image.mime,
        image.width,
        image.height,
        image.original_filename,
        image.uploaded_at,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(id) = id else {
        return Ok(None);
    };

    let template = template.as_ref();
    for _ in 0..MAX_PATH_DRAWS {
        let candidate = template.render(facts, state.random.as_ref());
        if path::is_reserved(&candidate) {
            continue;
        }
        let inserted = sqlx::query!(
            "INSERT INTO paths (path, image_id, is_primary, created_at) VALUES (?, ?, 1, ?)
             ON CONFLICT (path) DO NOTHING",
            candidate,
            id,
            image.uploaded_at,
        )
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 1 {
            crate::tags::put_on_new_image(&mut tx, id, tags).await?;
            tx.commit().await?;
            return Ok(Some(id));
        }
    }
    Err(anyhow::anyhow!(
        "no free Path after {MAX_PATH_DRAWS} draws of template {}",
        Template::as_str(template)
    )
    .into())
}

async fn find_by_sha256(db: &SqlitePool, sha256: &str) -> Result<Option<Image>, ApiError> {
    let id = sqlx::query_scalar!(r#"SELECT id AS "id!" FROM images WHERE sha256 = ?"#, sha256)
        .fetch_optional(db)
        .await?;
    match id {
        Some(id) => find_by_id(db, id).await,
        None => Ok(None),
    }
}

/// The Image with this id and its Paths.
pub async fn find_by_id(db: &SqlitePool, id: i64) -> Result<Option<Image>, ApiError> {
    let Some(row) = sqlx::query!(
        r#"SELECT id AS "id!", sha256, size, mime, width, height, original_filename, uploaded_at,
                  trashed_at
           FROM images WHERE id = ?"#,
        id
    )
    .fetch_optional(db)
    .await?
    else {
        return Ok(None);
    };
    let paths = sqlx::query!(
        r#"SELECT path, is_primary AS "is_primary: bool" FROM paths
           WHERE image_id = ? ORDER BY is_primary DESC, id"#,
        id
    )
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|p| ImagePath {
        path: p.path,
        is_primary: p.is_primary,
    })
    .collect();
    Ok(Some(Image {
        id: row.id,
        sha256: row.sha256,
        size: row.size,
        mime: row.mime,
        width: row.width,
        height: row.height,
        original_filename: row.original_filename,
        uploaded_at: row.uploaded_at,
        trashed_at: row.trashed_at,
        paths,
        tags: crate::tags::of_image(db, id).await?,
    }))
}

/// Adds a Path (already checked with [`path::parse`]) to an Image. It
/// serves the Image at once; the Image's other Paths are untouched.
///
/// A Path belongs to at most one Image: one held by any Image, trashed
/// Images included, is refused as taken (saying so when the holder is in
/// the Trash). The Paths of a trashed Image can't be changed until it is
/// Restored.
pub async fn add_path(
    db: &SqlitePool,
    image_id: i64,
    new_path: &str,
    now: i64,
) -> Result<Image, ApiError> {
    // One statement: the Image can't be trashed between check and insert.
    let inserted = sqlx::query!(
        "INSERT INTO paths (path, image_id, is_primary, created_at)
         SELECT ?, id, 0, ? FROM images WHERE id = ? AND trashed_at IS NULL
         ON CONFLICT (path) DO NOTHING",
        new_path,
        now,
        image_id,
    )
    .execute(db)
    .await?
    .rows_affected();
    if inserted == 0 {
        check_live(db, image_id).await?;
        let holder = sqlx::query!(
            r#"SELECT p.image_id, i.trashed_at IS NOT NULL AS "in_trash!: bool"
               FROM paths p JOIN images i ON i.id = p.image_id WHERE p.path = ?"#,
            new_path
        )
        .fetch_optional(db)
        .await?;
        let held_by = match holder {
            Some(h) if h.image_id == image_id => PathHolder::ThisImage,
            Some(h) if h.in_trash => PathHolder::ImageInTrash,
            _ => PathHolder::AnotherImage,
        };
        return Err(ApiError::PathTaken {
            path: new_path.to_owned(),
            held_by,
        });
    }
    find_by_id(db, image_id).await?.ok_or(ApiError::NotFound)
}

/// Who holds a Path that was refused as taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathHolder {
    ThisImage,
    AnotherImage,
    /// Another Image, which is in the Trash.
    ImageInTrash,
}

/// `NotFound` for an unknown Image, `ImageInTrash` for a trashed one.
pub(crate) async fn check_live(db: &SqlitePool, image_id: i64) -> Result<(), ApiError> {
    let trashed_at = sqlx::query_scalar!("SELECT trashed_at FROM images WHERE id = ?", image_id)
        .fetch_optional(db)
        .await?;
    match trashed_at {
        None => Err(ApiError::NotFound),
        Some(Some(_)) => Err(ApiError::ImageInTrash),
        Some(None) => Ok(()),
    }
}

/// Removes one of an Image's Paths; it is free for any Image at once.
///
/// An Image always keeps at least one Path, so removing the last one is
/// refused. Removing the Primary Path makes the oldest remaining Path
/// Primary. A trashed Image's Paths stay as they are until it is Restored.
pub async fn remove_path(db: &SqlitePool, image_id: i64, path: &str) -> Result<Image, ApiError> {
    // Write first, so the transaction holds the write lock before it reads.
    let mut tx = db.begin().await?;
    let removed = sqlx::query_scalar!(
        r#"DELETE FROM paths WHERE image_id = ? AND path = ?
             AND EXISTS (SELECT 1 FROM images WHERE id = image_id AND trashed_at IS NULL)
           RETURNING is_primary AS "is_primary: bool""#,
        image_id,
        path,
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(was_primary) = removed else {
        drop(tx);
        check_live(db, image_id).await?;
        return Err(ApiError::NotFound);
    };
    let left = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM paths WHERE image_id = ?"#,
        image_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if left == 0 {
        // Dropping `tx` rolls the delete back.
        return Err(ApiError::LastPath(path.to_owned()));
    }
    if was_primary {
        sqlx::query!(
            "UPDATE paths SET is_primary = 1
             WHERE id = (SELECT id FROM paths WHERE image_id = ? ORDER BY id LIMIT 1)",
            image_id
        )
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    find_by_id(db, image_id).await?.ok_or(ApiError::NotFound)
}

/// Makes one of an Image's Paths its Primary Path (the only one). Refused
/// for a trashed Image until it is Restored.
pub async fn set_primary(db: &SqlitePool, image_id: i64, path: &str) -> Result<Image, ApiError> {
    let mut tx = db.begin().await?;
    // Clear the old marker first: at most one Primary per Image is enforced
    // by a unique index.
    sqlx::query!(
        "UPDATE paths SET is_primary = 0 WHERE image_id = ? AND is_primary = 1 AND path <> ?",
        image_id,
        path,
    )
    .execute(&mut *tx)
    .await?;
    let updated = sqlx::query!(
        "UPDATE paths SET is_primary = 1 WHERE image_id = ? AND path = ?
           AND EXISTS (SELECT 1 FROM images WHERE id = image_id AND trashed_at IS NULL)",
        image_id,
        path,
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated == 0 {
        drop(tx);
        check_live(db, image_id).await?;
        return Err(ApiError::NotFound);
    }
    tx.commit().await?;
    find_by_id(db, image_id).await?.ok_or(ApiError::NotFound)
}

/// Which Images in the Library a listing or a bulk action is about. Every
/// part that is set must match.
#[derive(Debug, Clone, Default)]
pub struct Filter {
    /// Text the original filename or one of the Paths contains (ASCII case
    /// ignored).
    pub search: Option<String>,
    pub tag: TagFilter,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TagFilter {
    /// Whatever Tags the Image carries.
    #[default]
    Any,
    /// Images carrying the Tag with this key (see [`crate::tags::TagName::key`]).
    Tag(String),
    /// Images carrying no Tag.
    Untagged,
}

impl Filter {
    /// Whether the filter matches the whole Library.
    pub fn is_everything(&self) -> bool {
        self.search.is_none() && self.tag == TagFilter::Any
    }

    /// The filter as query parameters: the `LIKE` pattern, the Tag key and
    /// whether only untagged Images match.
    fn params(&self) -> (Option<String>, Option<&str>, bool) {
        let pattern = self.search.as_deref().map(like_pattern);
        match &self.tag {
            TagFilter::Any => (pattern, None, false),
            TagFilter::Tag(key) => (pattern, Some(key), false),
            TagFilter::Untagged => (pattern, None, true),
        }
    }
}

/// One page of the Library: live (not trashed) Images, newest first.
#[derive(Debug)]
pub struct LibraryPage {
    pub images: Vec<Image>,
    /// How many Images match the search across all pages.
    pub total: i64,
}

/// Lists live Images newest first (by upload time, then by id, so Images
/// uploaded in the same second keep a stable order), `limit` at a time from
/// `offset`.
///
/// `filter` keeps only the Images it matches. Its search matches Images
/// whose original filename or any of whose Paths contains the text, ignoring
/// ASCII case; `%`, `_` and `\` in it match literally.
pub async fn list_library(
    db: &SqlitePool,
    filter: &Filter,
    limit: i64,
    offset: i64,
) -> Result<LibraryPage, ApiError> {
    let (pattern, tag, untagged) = filter.params();
    let total = sqlx::query_scalar!(
        r#"SELECT COUNT(*) AS "n!: i64" FROM images i
           WHERE i.trashed_at IS NULL
             AND (?1 IS NULL
                  OR i.original_filename LIKE ?1 ESCAPE '\'
                  OR EXISTS (SELECT 1 FROM paths p
                             WHERE p.image_id = i.id AND p.path LIKE ?1 ESCAPE '\'))
             AND (?2 IS NULL
                  OR EXISTS (SELECT 1 FROM image_tags it JOIN tags t ON t.id = it.tag_id
                             WHERE it.image_id = i.id AND t.name_key = ?2))
             AND (NOT ?3
                  OR NOT EXISTS (SELECT 1 FROM image_tags it WHERE it.image_id = i.id))"#,
        pattern,
        tag,
        untagged
    )
    .fetch_one(db)
    .await?;
    let rows = sqlx::query_as!(
        ImageRow,
        r#"SELECT i.id AS "id!", i.sha256, i.size, i.mime, i.width, i.height,
                  i.original_filename, i.uploaded_at, i.trashed_at
           FROM images i
           WHERE i.trashed_at IS NULL
             AND (?1 IS NULL
                  OR i.original_filename LIKE ?1 ESCAPE '\'
                  OR EXISTS (SELECT 1 FROM paths p
                             WHERE p.image_id = i.id AND p.path LIKE ?1 ESCAPE '\'))
             AND (?2 IS NULL
                  OR EXISTS (SELECT 1 FROM image_tags it JOIN tags t ON t.id = it.tag_id
                             WHERE it.image_id = i.id AND t.name_key = ?2))
             AND (NOT ?3
                  OR NOT EXISTS (SELECT 1 FROM image_tags it WHERE it.image_id = i.id))
           ORDER BY i.uploaded_at DESC, i.id DESC
           LIMIT ?4 OFFSET ?5"#,
        pattern,
        tag,
        untagged,
        limit,
        offset
    )
    .fetch_all(db)
    .await?;
    let images = with_paths(db, rows).await?;
    Ok(LibraryPage { images, total })
}

/// The ids of every Image in the Library that `filter` matches, newest
/// first, as a JSON array (for `json_each`) and their number.
pub async fn matching_ids(db: &SqlitePool, filter: &Filter) -> Result<(String, usize), ApiError> {
    let (pattern, tag, untagged) = filter.params();
    let ids = sqlx::query_scalar!(
        r#"SELECT i.id AS "id!" FROM images i
           WHERE i.trashed_at IS NULL
             AND (?1 IS NULL
                  OR i.original_filename LIKE ?1 ESCAPE '\'
                  OR EXISTS (SELECT 1 FROM paths p
                             WHERE p.image_id = i.id AND p.path LIKE ?1 ESCAPE '\'))
             AND (?2 IS NULL
                  OR EXISTS (SELECT 1 FROM image_tags it JOIN tags t ON t.id = it.tag_id
                             WHERE it.image_id = i.id AND t.name_key = ?2))
             AND (NOT ?3
                  OR NOT EXISTS (SELECT 1 FROM image_tags it WHERE it.image_id = i.id))
           ORDER BY i.uploaded_at DESC, i.id DESC"#,
        pattern,
        tag,
        untagged
    )
    .fetch_all(db)
    .await?;
    let json = serde_json::to_string(&ids).context("encoding image ids")?;
    Ok((json, ids.len()))
}

/// The Images with these ids (a JSON array), newest first; unknown ids are
/// skipped.
pub async fn find_many(db: &SqlitePool, ids_json: &str) -> Result<Vec<Image>, ApiError> {
    let rows = sqlx::query_as!(
        ImageRow,
        r#"SELECT id AS "id!", sha256, size, mime, width, height, original_filename,
                  uploaded_at, trashed_at
           FROM images WHERE id IN (SELECT value FROM json_each(?))
           ORDER BY uploaded_at DESC, id DESC"#,
        ids_json
    )
    .fetch_all(db)
    .await?;
    with_paths(db, rows).await
}

/// An `images` row without its Paths.
pub(crate) struct ImageRow {
    pub id: i64,
    pub sha256: String,
    pub size: i64,
    pub mime: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub original_filename: String,
    pub uploaded_at: i64,
    pub trashed_at: Option<i64>,
}

/// Fetches the Paths and Tags of every Image in `rows` (one query each) and
/// keeps the order of `rows`.
pub(crate) async fn with_paths(
    db: &SqlitePool,
    rows: Vec<ImageRow>,
) -> Result<Vec<Image>, ApiError> {
    let ids = serde_json::to_string(&rows.iter().map(|r| r.id).collect::<Vec<_>>())
        .context("encoding image ids")?;
    let mut paths: std::collections::HashMap<i64, Vec<ImagePath>> = Default::default();
    for p in sqlx::query!(
        r#"SELECT image_id, path, is_primary AS "is_primary: bool" FROM paths
           WHERE image_id IN (SELECT value FROM json_each(?))
           ORDER BY is_primary DESC, id"#,
        ids
    )
    .fetch_all(db)
    .await?
    {
        paths.entry(p.image_id).or_default().push(ImagePath {
            path: p.path,
            is_primary: p.is_primary,
        });
    }

    let mut tags = crate::tags::of_images(db, &ids).await?;

    let images = rows
        .into_iter()
        .map(|row| Image {
            paths: paths.remove(&row.id).unwrap_or_default(),
            tags: tags.remove(&row.id).unwrap_or_default(),
            id: row.id,
            sha256: row.sha256,
            size: row.size,
            mime: row.mime,
            width: row.width,
            height: row.height,
            original_filename: row.original_filename,
            uploaded_at: row.uploaded_at,
            trashed_at: row.trashed_at,
        })
        .collect();
    Ok(images)
}

/// A `LIKE` pattern matching `text` anywhere, with `\` as the escape
/// character so `%` and `_` in the search match themselves.
fn like_pattern(text: &str) -> String {
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    pattern
}

/// Library totals.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct Stats {
    /// Images in the Library (the Trash not included).
    pub image_count: i64,
    /// Bytes of every stored file, the Trash included: its files stay on
    /// disk until they are Permanently Deleted.
    pub disk_usage: i64,
}

pub async fn stats(db: &SqlitePool) -> Result<Stats, ApiError> {
    let row = sqlx::query!(
        r#"SELECT COUNT(*) FILTER (WHERE trashed_at IS NULL) AS "image_count!: i64",
                  COALESCE(SUM(size), 0) AS "disk_usage!: i64"
           FROM images"#
    )
    .fetch_one(db)
    .await?;
    Ok(Stats {
        image_count: row.image_count,
        disk_usage: row.disk_usage,
    })
}

/// What is needed to serve a Path to a Visitor.
#[derive(Debug, Clone)]
pub struct Resolved {
    pub sha256: String,
    pub mime: String,
    pub size: i64,
}

/// Maps a Path (exact, case-sensitive, without the leading `/`) to the live
/// Image it points at. Trashed Images are not served.
pub async fn resolve(db: &SqlitePool, path: &str) -> Result<Option<Resolved>, ApiError> {
    let row = sqlx::query_as!(
        Resolved,
        "SELECT i.sha256, i.mime, i.size FROM paths p JOIN images i ON i.id = p.image_id
         WHERE p.path = ? AND i.trashed_at IS NULL",
        path
    )
    .fetch_optional(db)
    .await?;
    Ok(row)
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Writes the file atomically unless it is already there. Returns whether
/// this call created it.
async fn write_file(data_dir: &Path, sha256: &str, bytes: Vec<u8>) -> anyhow::Result<bool> {
    let target = file_path(data_dir, sha256);
    let tmp_dir = data_dir.join("tmp");
    tokio::task::spawn_blocking(move || -> anyhow::Result<bool> {
        if target.is_file() {
            return Ok(false);
        }
        let parent = target.parent().expect("sharded path has a parent");
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        std::fs::create_dir_all(&tmp_dir)
            .with_context(|| format!("creating {}", tmp_dir.display()))?;
        let mut tmp = tempfile::NamedTempFile::new_in(&tmp_dir).context("creating temp file")?;
        tmp.write_all(&bytes).context("writing upload")?;
        tmp.as_file().sync_all().context("syncing upload")?;
        tmp.persist(&target)
            .with_context(|| format!("moving upload to {}", target.display()))?;
        Ok(true)
    })
    .await
    .context("file write task")?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_patterns_escape_wildcards() {
        assert_eq!(like_pattern("cat"), "%cat%");
        assert_eq!(like_pattern("100%_a\\b"), "%100\\%\\_a\\\\b%");
    }

    #[test]
    fn files_are_sharded_by_hash() {
        let sha = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        assert_eq!(
            file_path(Path::new("/d"), sha),
            Path::new("/d/images/9f/86").join(sha)
        );
    }
}

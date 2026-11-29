-- Tags: labels the Owner puts on Images to group them for management.
--
-- A Tag is identified by `name_key`, its name lower-cased by the server
-- (Unicode-aware; SQLite's NOCASE only folds ASCII), and shown as `name`,
-- the casing the Owner gave it.
CREATE TABLE tags (
    id       INTEGER PRIMARY KEY,
    name     TEXT NOT NULL,
    name_key TEXT NOT NULL UNIQUE
);

-- Which Images carry which Tags.
CREATE TABLE image_tags (
    image_id INTEGER NOT NULL REFERENCES images (id) ON DELETE CASCADE,
    tag_id   INTEGER NOT NULL REFERENCES tags (id) ON DELETE CASCADE,
    PRIMARY KEY (image_id, tag_id)
) WITHOUT ROWID;

CREATE INDEX image_tags_tag_id ON image_tags (tag_id);

-- A Tag exists only while at least one Image (trashed ones included)
-- carries it: when its last link goes, however that happens (the Tag is
-- removed from the Image, or the Image is Permanently Deleted), so does
-- the Tag.
CREATE TRIGGER image_tags_drop_unused_tag
AFTER DELETE ON image_tags
BEGIN
    DELETE FROM tags
    WHERE id = OLD.tag_id
      AND NOT EXISTS (SELECT 1 FROM image_tags WHERE tag_id = OLD.tag_id);
END;

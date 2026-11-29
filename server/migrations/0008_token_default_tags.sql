-- Default Tags: Tags an API Token puts on every Image uploaded with it.
--
-- These are names kept with the token, not references to `tags`: a Default
-- Tag need not exist as a Tag until an Image carries it. `name_key` is the
-- name lower-cased by the server, as in `tags`.
CREATE TABLE api_token_default_tags (
    token_id INTEGER NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    name     TEXT    NOT NULL,
    name_key TEXT    NOT NULL,
    PRIMARY KEY (token_id, name_key)
) WITHOUT ROWID;

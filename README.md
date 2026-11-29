# img-bed

A self-hosted, single-Owner image host: the Owner uploads images and gets public
links to paste into Markdown, HTML or chat. A Rust server (`server/`) plus a
separately built React admin frontend (`web/`) served under `/admin/`.

See [CONTEXT.md](CONTEXT.md) for the domain language and [docs/adr](docs/adr) for decisions.

## Build

Server (Rust; SQL queries are checked at compile time against the committed
`server/.sqlx/` data, so no database is needed to build):

```sh
cd server
cargo build --release          # binary: target/release/img-bed
cargo test
```

Admin frontend (Node + pnpm):

```sh
cd web
pnpm install
pnpm build                     # output: web/dist
pnpm typecheck
```

Keep `version` in `web/package.json` equal to `version` in `server/Cargo.toml`;
the admin area shows a warning banner when they differ.

## Run locally

```sh
cd server
cp img-bed.example.toml img-bed.toml      # paths are relative to this file
cargo run -- set-password --username me   # prompts twice; or: echo 'pw' | cargo run -- set-password --username me
cargo run -- serve                        # http://127.0.0.1:8080/admin/
```

Every subcommand takes `--config <file>` (default `img-bed.toml`, or `$IMG_BED_CONFIG`).
For frontend development, run `pnpm dev` in `web/` while the server runs; Vite
proxies `/api` to `127.0.0.1:8080`. Open `http://localhost:5173/admin/`.

The session cookie is `Secure`; browsers accept it on `http://localhost`, but in
production serve img-bed over HTTPS (nginx terminates TLS and proxies to `listen`).

## Deploy

[deploy/README.md](deploy/README.md) covers running img-bed on a Linux server
with systemd behind nginx (unit, production config and nginx server block in
`deploy/`), plus upgrade, rollback and backup. Pushing a `vX.Y.Z` tag builds
static Linux binaries (x86_64 and aarch64, musl) and the admin frontend and
attaches them to a GitHub Release; CI also runs the server and web checks on
every push and pull request to `main`.

## Configuration

See `server/img-bed.example.toml`. Keys: `listen`, `data_dir` (database and
Image files), `frontend_dir`, `upload_limit_mb` (largest accepted file,
default 20) and `public_url` (scheme and host of the links handed out after
an upload, e.g. `https://img.aka.cy`; defaults to `http://<listen>`). A request
may carry 1 MiB of form overhead on top of the limit, so nginx's
`client_max_body_size` must be at least `upload_limit_mb` + 1M.

## Uploading and serving

The admin area opens on the Upload page: drop files, paste from the clipboard
or pick several at once; each gets its link with copy buttons (URL, Markdown,
HTML, BBCode). The API equivalent is `POST /api/v1/images` with
`multipart/form-data` (Owner session or an API Token, see below), returning
one entry per file in `results`.

Only JPEG, PNG, GIF, WebP, AVIF and SVG are accepted, judged by content. Files
are stored unmodified under `data_dir/images/` by SHA-256, and each new Image
gets a first Path from the Path Template (see Settings; `{random:6}.{ext}` by
default). Every Path
outside the Reserved Prefixes `admin/` and `api/` serves its Image directly
with the headers required by [ADR 0001](docs/adr/0001-admin-on-image-origin.md).

Uploading bytes that are already stored is a Duplicate Upload: nothing new is
created, and the result has `"duplicate": true`, the first upload's date in
`original_uploaded_at`, and the existing Image with all its Paths. The Upload
page shows "Already uploaded on <date>" with copy buttons for each Path. If
that Image is in the Trash, it is Restored with all its Paths and the result
also has `"restored": true` ("Restored from Trash" on the Upload page).

An upload can name Tags for its new Images: the Upload page has a Tags field
(kept until cleared), and the API takes a text field `tags`, comma-separated,
which applies to the file parts after it (send it first; it may be repeated):
`curl ... -F "tags=test,blog" -F "file=@photo.png" ...`. A name that breaks
the Tag rules fails the request with 400 `invalid_tag`, more than 20 Tags with
400 `too_many_tags`. A Duplicate Upload never changes the existing Image's
Tags. See Tags.

## Library

The Library page lists every Image not in the Trash, newest first, 60 per
page, with a search by Path or original filename (a case-insensitive
substring) and the total Image count and disk usage in its header. Above the
grid, the Tags in use are shown with their Image counts, plus "Untagged":
clicking one shows only those Images (one Tag at a time, combined with the
search); each Image shows its Tags. Clicking
an Image opens its detail view: preview, size, dimensions, type, SHA-256,
upload date and every Path with copy buttons, the Primary Path marked.

API (Owner session): `GET /api/v1/images?page=1&per_page=60&q=text` returns
`images`, `page`, `per_page`, `total` (matches), `pages` and `stats`. Add
`tag=name` for the Images carrying a Tag (a Tag no Image carries gives an
empty page) or `untagged=true` for those carrying none (not both: 400); `q`
never looks at Tag names. `stats` is `image_count`, and `disk_usage` in
bytes, which includes the Trash's files, both for the whole Library;
`GET /api/v1/images/{id}` returns one Image with all its Paths. `GET
/api/v1/info` also carries `image_count` and `disk_usage` for the Owner.

## Paths

In an Image's detail view the Owner can add a Path (e.g. `cat.png`), remove
one (after an in-page confirmation) or make any Path Primary. Every Path serves
the Image directly; a removed Path answers 404 and is free for any Image at
once. An added Path may use letters and digits of any script and `- _ . ~ /`
(at most 255 characters, no leading/trailing or double `/`, no `.`/`..`
segments, nothing under `admin/` or `api/`); percent-encoded input is decoded.

API (Owner session), each answering the updated Image:

- `POST /api/v1/images/{id}/paths` with `{"path": "cat.png"}` (201). Errors:
  400 `invalid_path`, 400 `reserved_path`, 409 `path_taken`, 409
  `path_in_trash` (held by an Image in Trash).
- `DELETE /api/v1/images/{id}/paths/{path}` (the Path percent-encoded as in
  its URL). 409 `last_path` for the Image's only Path. Removing the Primary
  Path makes the oldest remaining Path Primary.
- `PUT /api/v1/images/{id}/primary` with `{"path": "cat.png"}`.

A Path that is not one of the Image's answers 404. The Paths of an Image in
the Trash can't be changed until it is Restored (409 `image_in_trash`).

## Tags

A Tag is a label the Owner puts on Images to group them; it never affects an
Image's Paths or what Visitors see. In an Image's detail view the Owner adds
Tags (with the Tags already in use suggested) and removes them; the Trash
shows each Image's Tags. An Image can carry up to 20 Tags. Tags can also be
given at upload and as an API Token's Default Tags.

In the Library, the Images selected on a page can get a Tag or lose one
together. With a Tag filter or a search active, "Select all N matching" widens
the selection to every matching Image on all pages, to delete them (to the
Trash, with Undo), tag them or untag them: filter by `test`, select all,
Delete. It is never offered for the whole Library. With a Tag filter active
the Tag can be Renamed; renaming it to the name of another Tag merges the two
after a confirmation, which can't be undone.

A name is trimmed and runs of whitespace inside become one space; it must then
be 1–50 characters with no comma. Letter case does not distinguish Tags
(`Test` and `test` are the same Tag) and a Tag is shown with the casing it was
first given. A Tag is not created or deleted on its own: it exists while at
least one Image, trashed ones included, carries it.

API (Owner session):

- Every Image carries `tags`: the names, in alphabetical order ignoring case.
- `GET /api/v1/tags`: `tags`, each `name` and `count`, most-used first, for
  every Tag carried by an Image in the Library (Images in the Trash are not
  counted), and `untagged_count`.
- `POST /api/v1/images/{id}/tags` with `{"tag": "test"}`: answers the updated
  Image, unchanged if it carried the Tag already. Errors: 400 `invalid_tag`,
  400 `too_many_tags`.
- `DELETE /api/v1/images/{id}/tags/{tag}` (the name percent-encoded): answers
  the updated Image; 404 when the Image does not carry the Tag.

- `POST /api/v1/tags/add` and `POST /api/v1/tags/remove` with `{"tag":
  "test", "ids": [..]}` (at most 1000 ids; 404 if one is unknown) or `{"tag":
  "test", "filter": {"tag": "..", "q": ".."}}` (also `"untagged": true`; every
  Image in the Library the filter matches): answer `{"changed": n}`, the
  Images that gained or lost the Tag. Adding is all or nothing: 400
  `too_many_tags` if one of them is at the limit. A filter must name a Tag,
  untagged or a search (400 otherwise), so it never means the whole Library.
- `POST /api/v1/trash` takes the same `filter` in place of `ids` to move every
  matching Image to the Trash; it answers them in `images`.
- `POST /api/v1/tags/rename` with `{"tag": "tset", "name": "test"}`: renames
  the Tag on every Image carrying it, trashed ones included, and in API
  Tokens' Default Tags; answers `name`, `count` and `merged`. If `name` is
  another existing Tag: 409 `tag_exists` (the error also has that Tag's `name`
  and `count`) unless the body has `"merge": true`, which merges the two. 404
  for a Tag no Image carries.

The Tags of an Image in the Trash can't be changed until it is Restored (409
`image_in_trash`), and the bulk endpoints leave trashed Images alone; only a
Rename or Merge reaches them.

## Trash

Deleting Images (one from its detail view, or several selected in the
Library, after a confirmation saying how many Images and Paths stop working)
moves them to the Trash: their Paths answer 404 but stay held. The Trash page
lists them with the date each will be Permanently Deleted, 30 days after it
was deleted; the Owner can Restore one (every Path serves it again) or delete
it permanently (record and file erased, Paths free). The server Permanently
Deletes Images trashed over 30 days ago at startup and then hourly.

API (Owner session); bulk requests are all or nothing, at most 1000 ids:

- `DELETE /api/v1/images/{id}` or `POST /api/v1/trash` with `{"ids": [..]}`:
  move to the Trash. Images carry `trashed_at` and `permanent_delete_at`.
- `GET /api/v1/trash?page=&per_page=`: the Trash, most recently deleted first.
- `POST /api/v1/trash/restore` with `{"ids": [..]}`.
- `POST /api/v1/trash/delete` with `{"ids": [..]}` or `DELETE
  /api/v1/trash/{id}`: Permanent Delete; 409 `not_in_trash` for an Image not
  in the Trash.
- `GET /api/v1/images/{id}/file`: the Image's file for previews, also while
  it is in the Trash.

## Settings

The Settings page chooses the Path Template: one of the Presets Short
`{random:6}`, Short with extension `{random:6}.{ext}` (the default), Dated
`{Y}/{m}/{d}/{random:13}.{ext}` and Filename `{name}-{random:4}.{ext}`, or a
Custom template, with an example Path for each. It is stored in the database
and applies from the next upload on; existing Paths never change. Variables:
`{random:N}`, `{hash:N}` (N from 1 to 64), `{Y}`, `{m}`, `{d}`, `{name}`,
`{ext}`; a template must contain `{random:N}` or `{hash:N}`.

API (Owner session):

- `GET /api/v1/settings`: `path_template`, `preset` (its id, or null for
  Custom), `example`, and `presets` (`id`, `name`, `template`, `example`).
- `PUT /api/v1/settings` with `{"path_template": "..."}`: saves it and answers
  like `GET`.
- `POST /api/v1/settings/preview` with `{"path_template": "..."}`: checks it
  without saving and answers `path_template`, `preset` and `example`.

Errors (400): `template_not_unique` (neither `{random:N}` nor `{hash:N}`),
`unknown_variable`, `invalid_template` (anything else, e.g. bad characters,
a missing length, a leading `api/` or `admin/`).

## API Tokens

Tools such as PicGo, ShareX, Typora or a script upload with an API Token. On
the API Tokens page, create a named token; its secret (`imgbed_` followed by
43 characters) is shown once with a copy button and stored only as a SHA-256
hash. The list shows each token's created, last-used (updated at most once a
minute) and revoked dates; Revoke stops a token at once. A token can have
Default Tags, set when creating it and editable while it is active: every new
Image uploaded with the token carries them, on top of the Tags the upload
itself names. Changing them affects only later uploads. Revoked tokens stay
listed as revoked, and an active token's name must be unique.

A token can call the upload endpoint and nothing else; every other endpoint
answers 401 to it. Send it as `Authorization: Bearer <secret>`:

```sh
curl -H "Authorization: Bearer imgbed_..." \
  -F "file=@photo.png" \
  https://img.example.com/api/v1/images
```

The response is the same as for a browser upload (Duplicate Upload and
Restore included); the link is at `results[0].image.url`. An unknown or
revoked token gets 401 with code `invalid_token`.

Custom uploaders (PicGo's web-uploader plugin, ShareX custom uploader, etc.):

| Setting | Value |
| --- | --- |
| URL / endpoint | `https://<your host>/api/v1/images`, method `POST` |
| Header | `Authorization: Bearer <secret>` |
| Body | `multipart/form-data`, file form name `file` |
| Tags (optional) | the token's Default Tags; or a text form field `tags` (comma-separated) if the tool can send one before the file |
| URL in the response (JSON path) | `results[0].image.url` (ShareX: `{json:results[0].image.url}`) |

API (Owner session; a token can't manage tokens):

- `GET /api/v1/tokens`: `tokens`, each `id`, `name`, `created_at`,
  `last_used_at`, `revoked_at` (unix seconds or null), `default_tags`; active first, then
  newest first. Never includes secrets.
- `POST /api/v1/tokens` with `{"name": "..."}` (trimmed, 1–100 characters)
  and optionally `"default_tags": ["..."]`: 201 with the token and its
  `secret`, the only time it is returned. 400 `invalid_tag` or
  `too_many_tags` for Default Tags that break the Tag rules.
  `token_name_taken` (409) if an active token has that name.
- `PUT /api/v1/tokens/{id}` with `{"default_tags": ["..."]}`: replaces the
  Default Tags and answers the token. 409 `token_revoked` for a revoked token.
- `DELETE /api/v1/tokens/{id}`: revokes it and answers the token.

Tokens are not affected by changing the password (`set-password` or the
Settings page), which ends sessions only.

## Username and password

The Owner logs in with a username and a password.
`img-bed set-password [--username <name>]` sets or changes them in the data
directory's database and ends every existing session. There is no first-run
web page: until it has been run, nobody can log in.

- The username is required the first time. Later runs keep the stored one
  unless `--username` gives a new one. On a terminal without `--username`,
  it prompts `Username [current]:` (Enter keeps it).
- The password (minimum 8 characters) comes from a terminal prompt (asked
  twice), or from the first line of standard input when that is not a
  terminal: `echo 'pw' | img-bed set-password --username me`.
- Usernames are stored as entered (trimmed): 1–64 characters, no spaces or
  control characters. Login matches them ignoring case (Unicode lower case).
- Login is `POST /api/v1/session` with
  `{"username": "...", "password": "...", "remember_me": false}`. A wrong
  username and a wrong password both answer `wrong_credentials` (401), and
  both count toward the failed-login limit (5 per 15 minutes). A database
  from before usernames answers `no_username` (401) until
  `set-password --username` has been run.

Once logged in, the Owner can change the username on the Settings page with
the current password: `PUT /api/v1/session/username` with
`{"current_password": "...", "username": "..."}` answers `{"username": ...}`.
No session ends. Errors: `invalid_username` (400), `wrong_current_password`
(403), `too_many_attempts` (429); a wrong current password counts toward the
failed-login limit. `GET /api/v1/session` includes the `username`.

The password can also be changed on the Settings page (current password,
then the new one twice). That signs out every other session; the
current one stays logged in until its original expiry. API:
`PUT /api/v1/session/password` with
`{"current_password": "...", "new_password": "..."}` (Owner session only;
API Tokens are refused) answers `{"ended_sessions": n}`. Errors:
`wrong_current_password` (403), `password_too_short` (400), and
`too_many_attempts` (429): a wrong current password counts toward the same
failed-login limit as logging in (5 per 15 minutes).

## Changing queries or migrations

Migrations live in `server/migrations/` and are applied at startup. After
changing a `query!`, refresh the offline data:

```sh
cd server
export DATABASE_URL="sqlite:$PWD/target/sqlx-dev.db"
sqlx database create && sqlx migrate run
cargo sqlx prepare -- --all-targets
```

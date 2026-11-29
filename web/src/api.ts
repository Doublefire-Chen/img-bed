// Thin client for the img-bed JSON API under /api/v1/.

export const APP_VERSION = __APP_VERSION__;

/** An error response: `{"error": {"code", "message"}}` plus the HTTP status. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: string;
  /** For `tag_exists`: how many Images in the Library carry the existing Tag. */
  readonly count: number | null;

  constructor(status: number, code: string, message: string, count: number | null = null) {
    super(message);
    this.name = "ApiError";
    this.status = status;
    this.code = code;
    this.count = count;
  }
}

async function errorFrom(response: Response): Promise<ApiError> {
  let code = "http_error";
  let message = `${response.status} ${response.statusText}`;
  let count: number | null = null;
  if (response.status === 413) {
    // A proxy in front of img-bed (e.g. nginx) may refuse before img-bed sees it.
    code = "too_large";
    message = "file is larger than the upload limit";
  }
  try {
    const data = (await response.json()) as {
      error?: { code?: string; message?: string; count?: number };
    };
    code = data.error?.code ?? code;
    message = data.error?.message ?? message;
    count = data.error?.count ?? null;
  } catch {
    // Not a JSON error body; keep the generic message.
  }
  return new ApiError(response.status, code, message, count);
}

async function request<T>(method: string, path: string, body?: unknown): Promise<T> {
  const response = await fetch(`/api/v1${path}`, {
    method,
    credentials: "same-origin",
    headers: body === undefined ? undefined : { "Content-Type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) {
    throw await errorFrom(response);
  }
  if (response.status === 204) {
    return undefined as T;
  }
  return (await response.json()) as T;
}

export interface Info {
  version: string;
}

export interface SessionInfo {
  /** Unix seconds; fixed at login, never extended. */
  expires_at: number;
  /** The Owner's username as stored (login matches it in any case). */
  username: string | null;
}

export interface UsernameChanged {
  username: string;
}

/** Maximum username length in characters, as enforced by the server. */
export const MAX_USERNAME_LEN = 64;

export interface PasswordChanged {
  /** How many other sessions were signed out. */
  ended_sessions: number;
}

/** Minimum password length in characters, as enforced by the server. */
export const MIN_PASSWORD_LEN = 8;

export interface ImagePath {
  path: string;
  /** Full public URL: the server's public_url + "/" + the encoded Path. */
  url: string;
  is_primary: boolean;
}

export interface Image {
  id: number;
  sha256: string;
  size: number;
  /** Detected MIME type, e.g. "image/png". */
  type: string;
  width: number | null;
  height: number | null;
  original_filename: string;
  /** Unix seconds. */
  uploaded_at: number;
  /** Unix seconds; null unless the Image is in the Trash. */
  trashed_at: number | null;
  /** When a trashed Image will be Permanently Deleted (unix seconds); null unless in the Trash. */
  permanent_delete_at: number | null;
  /** The Primary Path and its URL. */
  path: string;
  url: string;
  paths: ImagePath[];
  /** The Image's Tags, in alphabetical order ignoring case. */
  tags: string[];
}

/** Maximum Tag name length in characters, as enforced by the server. */
export const MAX_TAG_LEN = 50;
/** The most Tags one Image can carry, as enforced by the server. */
export const MAX_TAGS_PER_IMAGE = 20;

/** The Tags in use in the Library. */
export interface TagList {
  /** Most-used first; `count` leaves out Images in the Trash. */
  tags: { name: string; count: number }[];
  /** Images in the Library that carry no Tag. */
  untagged_count: number;
}

export interface Stats {
  /** Images in the Library (the Trash not included). */
  image_count: number;
  /** Bytes of every stored file, the Trash included. */
  disk_usage: number;
}

/** One page of the Library, newest first. */
export interface LibraryPage {
  images: Image[];
  page: number;
  per_page: number;
  /** Images matching the search, across all pages. */
  total: number;
  pages: number;
  /** Library totals, independent of the search. */
  stats: Stats;
}

/** Query-key prefix of everything Library-related; invalidate it after a change. */
export const LIBRARY_KEY = ["library"] as const;

/** Query key of the Tag list. Under the Library key: whatever changes Images can change it. */
export const TAGS_KEY = [...LIBRARY_KEY, "tags"] as const;

/**
 * Which Images in the Library a listing or bulk action is about: a search
 * and one Tag (or the Images without any). Everything set must match.
 */
export interface LibraryFilter {
  /** Text in a Path or the original filename; blank for none. */
  search: string;
  /** The Tag the Images carry; null for any. */
  tag: string | null;
  /** Only Images carrying no Tag (not together with `tag`). */
  untagged: boolean;
}

/** Whether the filter narrows the Library at all. */
export function filterIsActive(filter: LibraryFilter): boolean {
  return filter.search.trim() !== "" || filter.tag !== null || filter.untagged;
}

function libraryPage(page: number, perPage: number, filter: LibraryFilter): Promise<LibraryPage> {
  const params = new URLSearchParams({ page: String(page), per_page: String(perPage) });
  if (filter.search.trim()) params.set("q", filter.search.trim());
  if (filter.tag !== null) params.set("tag", filter.tag);
  else if (filter.untagged) params.set("untagged", "true");
  return request<LibraryPage>("GET", `/images?${params}`);
}

/** The Images a bulk action is for: these ids, or everything a filter matches. */
export type Target = { ids: number[] } | { filter: LibraryFilter };

function targetBody(target: Target): Record<string, unknown> {
  if ("ids" in target) return { ids: target.ids };
  const { search, tag, untagged } = target.filter;
  const filter: Record<string, unknown> = {};
  if (search.trim()) filter.q = search.trim();
  if (tag !== null) filter.tag = tag;
  else if (untagged) filter.untagged = true;
  return { filter };
}

/** A Tag after a Rename or Merge. */
export interface RenamedTag {
  name: string;
  /** Images in the Library carrying it now. */
  count: number;
  merged: boolean;
}

/** The most Images one request may name by id, as enforced by the server. */
const MAX_IDS = 1000;

/** Restores Images from the Trash, however many (the server takes 1000 ids at a time). */
async function restore(ids: number[]): Promise<{ images: Image[] }> {
  const images: Image[] = [];
  for (let i = 0; i < ids.length; i += MAX_IDS) {
    const part = await request<{ images: Image[] }>("POST", "/trash/restore", {
      ids: ids.slice(i, i + MAX_IDS),
    });
    images.push(...part.images);
  }
  return { images };
}

/** A stored file: a new Image, or a Duplicate Upload of an existing one. */
export interface Uploaded {
  /** The bytes matched an existing Image; nothing new was created. */
  duplicate: boolean;
  /** For a Duplicate Upload, when the Image was first uploaded (unix seconds); otherwise null. */
  original_uploaded_at: number | null;
  /** The Duplicate Upload matched an Image in the Trash, which was Restored with all its Paths. */
  restored: boolean;
  image: Image;
}

export type UploadResult =
  | ({ filename: string } & Uploaded)
  | { filename: string; error: { code: string; message: string } };

/**
 * Uploads one file, with Tags for the new Image (a Duplicate Upload never
 * gets them); resolves with its outcome or throws an ApiError.
 */
async function uploadFile(file: File, tags: readonly string[] = []): Promise<Uploaded> {
  const form = new FormData();
  // Before the file: the server reads the body as a stream.
  if (tags.length > 0) form.append(TAGS_FIELD, tags.join(","));
  form.append("file", file, file.name);
  const response = await fetch("/api/v1/images", {
    method: "POST",
    credentials: "same-origin",
    body: form,
  });
  if (!response.ok) {
    throw await errorFrom(response);
  }
  const data = (await response.json()) as { results: UploadResult[] };
  const result = data.results[0];
  if (!result) throw new ApiError(500, "no_result", "the server returned no result");
  if ("error" in result) throw new ApiError(400, result.error.code, result.error.message);
  return {
    duplicate: result.duplicate,
    original_uploaded_at: result.original_uploaded_at,
    restored: result.restored,
    image: result.image,
  };
}

/** One page of the Trash, most recently trashed first. */
export interface TrashPage {
  images: Image[];
  page: number;
  per_page: number;
  /** Images in the Trash. */
  total: number;
  pages: number;
  /** Days an Image stays in the Trash before it is Permanently Deleted. */
  trash_days: number;
}

/**
 * Query-key prefix of the Trash. It lives under the Library key, so changes
 * that invalidate the Library refresh the Trash too.
 */
export const TRASH_KEY = [...LIBRARY_KEY, "trash"] as const;

function trashPage(page: number, perPage: number): Promise<TrashPage> {
  const params = new URLSearchParams({ page: String(page), per_page: String(perPage) });
  return request<TrashPage>("GET", `/trash?${params}`);
}

/** A ready-made Path Template. */
export interface Preset {
  id: string;
  name: string;
  template: string;
  /** An example Path it makes for an upload of "holiday photo.jpg" now. */
  example: string;
}

export interface Settings {
  /** The Path Template new uploads get their first Path from. */
  path_template: string;
  /** The Preset the template is, or null for a Custom template. */
  preset: string | null;
  example: string;
  presets: Preset[];
}

export interface TemplatePreview {
  path_template: string;
  preset: string | null;
  example: string;
}

export const SETTINGS_KEY = ["settings"] as const;

/** An API Token as listed; the secret is never included. */
export interface ApiToken {
  id: number;
  name: string;
  /** Unix seconds. */
  created_at: number;
  /** Unix seconds; null until first used. Updated at most once a minute. */
  last_used_at: number | null;
  /** Unix seconds; null while the token is active. */
  revoked_at: number | null;
  /** Default Tags: every Image uploaded with the token carries them. */
  default_tags: string[];
}

/** A newly created API Token with its secret, which is shown only this once. */
export interface CreatedApiToken extends ApiToken {
  secret: string;
}

export const TOKENS_KEY = ["tokens"] as const;

/** The upload endpoint, the only one an API Token may call. */
export const UPLOAD_ENDPOINT = "/api/v1/images";
/** The multipart field the upload endpoint reads files from. */
export const UPLOAD_FIELD = "file";
/** The multipart field the upload endpoint reads Tags (comma-separated) from. */
export const TAGS_FIELD = "tags";

export const api = {
  info: () => request<Info>("GET", "/info"),
  session: () => request<SessionInfo>("GET", "/session"),
  login: (username: string, password: string, rememberMe: boolean) =>
    request<SessionInfo>("POST", "/session", { username, password, remember_me: rememberMe }),
  logout: () => request<void>("DELETE", "/session"),
  /** Changes the Owner's username; no session ends. */
  changeUsername: (currentPassword: string, username: string) =>
    request<UsernameChanged>("PUT", "/session/username", {
      current_password: currentPassword,
      username,
    }),
  /** Changes the Owner's password; every other session ends, this one continues. */
  changePassword: (currentPassword: string, newPassword: string) =>
    request<PasswordChanged>("PUT", "/session/password", {
      current_password: currentPassword,
      new_password: newPassword,
    }),
  uploadFile,
  libraryPage,
  image: (id: number) => request<Image>("GET", `/images/${id}`),
  addPath: (id: number, path: string) => request<Image>("POST", `/images/${id}/paths`, { path }),
  removePath: (id: number, path: string) =>
    request<Image>("DELETE", `/images/${id}/paths/${encodePath(path)}`),
  setPrimary: (id: number, path: string) => request<Image>("PUT", `/images/${id}/primary`, { path }),
  tags: () => request<TagList>("GET", "/tags"),
  /** Puts a Tag on an Image; an existing Tag keeps its casing. */
  addTag: (id: number, tag: string) => request<Image>("POST", `/images/${id}/tags`, { tag }),
  removeTag: (id: number, tag: string) =>
    request<Image>("DELETE", `/images/${id}/tags/${encodeURIComponent(tag)}`),
  /** Puts a Tag on Images in the Library; resolves with how many gained it. */
  addTagTo: (target: Target, tag: string) =>
    request<{ changed: number }>("POST", "/tags/add", { tag, ...targetBody(target) }),
  /** Takes a Tag off Images in the Library; resolves with how many lost it. */
  removeTagFrom: (target: Target, tag: string) =>
    request<{ changed: number }>("POST", "/tags/remove", { tag, ...targetBody(target) }),
  /**
   * Renames a Tag everywhere. Renaming to another existing Tag fails with
   * `tag_exists` (its `count` set) unless `merge`, which merges the two.
   */
  renameTag: (tag: string, name: string, merge: boolean) =>
    request<RenamedTag>("POST", "/tags/rename", { tag, name, merge }),
  /** Moves Images to the Trash. */
  trash: (target: Target) => request<{ images: Image[] }>("POST", "/trash", targetBody(target)),
  trashPage,
  restore,
  /** Permanently Deletes Images from the Trash. */
  deletePermanently: (ids: number[]) =>
    request<{ deleted: number }>("POST", "/trash/delete", { ids }),
  settings: () => request<Settings>("GET", "/settings"),
  savePathTemplate: (template: string) =>
    request<Settings>("PUT", "/settings", { path_template: template }),
  previewPathTemplate: (template: string) =>
    request<TemplatePreview>("POST", "/settings/preview", { path_template: template }),
  tokens: () => request<{ tokens: ApiToken[] }>("GET", "/tokens"),
  createToken: (name: string, defaultTags: string[]) =>
    request<CreatedApiToken>("POST", "/tokens", { name, default_tags: defaultTags }),
  /** Replaces a token's Default Tags; only uploads from now on get them. */
  setTokenDefaultTags: (id: number, defaultTags: string[]) =>
    request<ApiToken>("PUT", `/tokens/${id}`, { default_tags: defaultTags }),
  revokeToken: (id: number) => request<ApiToken>("DELETE", `/tokens/${id}`),
};

/** The Image's file for previews, also while it is in the Trash (Owner session). */
export function imageFileSrc(id: number): string {
  return `/api/v1/images/${id}/file`;
}

/** Percent-encodes each segment of a Path, keeping the `/` between them. */
function encodePath(path: string): string {
  return path.split("/").map(encodeURIComponent).join("/");
}

export function isUnauthorized(error: unknown): boolean {
  return error instanceof ApiError && error.status === 401;
}

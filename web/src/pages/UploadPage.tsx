import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "react-router";
import { type ChangeEvent, type DragEvent, useCallback, useEffect, useRef, useState } from "react";
import { ApiError, api, LIBRARY_KEY, TAGS_KEY, type Uploaded, isUnauthorized } from "../api";
import { TagListEditor, tagError } from "../components/TagInput";
import { CopyAllButtons } from "../components/CopyAllButtons";
import { CopyButtons } from "../components/CopyButtons";
import { formatDate, formatDateTime, formatSize, previewSrc } from "../format";
import { SESSION_KEY } from "../session";

/** How many files are sent at once. */
const PARALLEL_UPLOADS = 3;

/** Where the Upload page's Tags are kept while the tab is open. */
const TAGS_STORAGE_KEY = "img-bed.upload-tags";

function storedTags(): string[] {
  try {
    const value: unknown = JSON.parse(window.sessionStorage.getItem(TAGS_STORAGE_KEY) ?? "[]");
    return Array.isArray(value) ? value.filter((t): t is string => typeof t === "string") : [];
  } catch {
    return [];
  }
}

/** A file's name, size and the Tags that were set when it was added. */
interface Base {
  key: number;
  name: string;
  size: number;
  tags: readonly string[];
}

type Item =
  | (Base & { status: "waiting" | "uploading" })
  | (Base & { status: "done"; result: Uploaded })
  | (Base & { status: "error"; message: string });

function describe(error: unknown): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case "unsupported_type":
        return "Not a supported image. Accepted types are JPEG, PNG, GIF, WebP, AVIF and SVG.";
      case "too_large":
        return error.message.replace(/^file is larger/, "Larger") + ".";
      case "invalid_tag":
      case "too_many_tags":
        return tagError(error);
    }
    return error.message;
  }
  return "Could not reach the server.";
}

export function UploadPage() {
  const queryClient = useQueryClient();
  const [items, setItems] = useState<Item[]>([]);
  const [dragging, setDragging] = useState(false);
  const queue = useRef<{ key: number; file: File; tags: readonly string[] }[]>([]);
  // Tags for every file added while they are set; kept until cleared.
  const [tags, setTagsState] = useState<string[]>(storedTags);
  const tagsNow = useRef(tags);
  const setTags = (next: string[]) => {
    tagsNow.current = next;
    setTagsState(next);
    try {
      window.sessionStorage.setItem(TAGS_STORAGE_KEY, JSON.stringify(next));
    } catch {
      // Not kept across pages then; nothing else is lost.
    }
  };
  const existingTags = useQuery({ queryKey: TAGS_KEY, queryFn: api.tags }).data;
  const running = useRef(0);
  const nextKey = useRef(1);
  const input = useRef<HTMLInputElement>(null);

  const update = (key: number, item: Item) =>
    setItems((current) => current.map((i) => (i.key === key ? item : i)));

  const pump = useCallback(() => {
    while (running.current < PARALLEL_UPLOADS && queue.current.length > 0) {
      const { key, file, tags } = queue.current.shift()!;
      running.current += 1;
      const base = { key, name: file.name || "pasted image", size: file.size, tags };
      update(key, { ...base, status: "uploading" });
      api
        .uploadFile(file, tags)
        .then((result) => {
          update(key, { ...base, status: "done", result });
          void queryClient.invalidateQueries({ queryKey: LIBRARY_KEY });
        })
        .catch((error: unknown) => {
          if (isUnauthorized(error)) queryClient.setQueryData(SESSION_KEY, null);
          update(key, { ...base, status: "error", message: describe(error) });
        })
        .finally(() => {
          running.current -= 1;
          pump();
        });
    }
  }, [queryClient]);

  const addFiles = useCallback(
    (files: Iterable<File>) => {
      const added: Item[] = [];
      for (const file of files) {
        const key = nextKey.current++;
        const tags = tagsNow.current;
        queue.current.push({ key, file, tags });
        added.push({ key, name: file.name || "pasted image", size: file.size, tags, status: "waiting" });
      }
      if (added.length === 0) return;
      // Newest first, so fresh results appear at the top.
      setItems((current) => [...added.reverse(), ...current]);
      pump();
    },
    [pump],
  );

  // Paste anywhere on the page.
  useEffect(() => {
    const onPaste = (event: ClipboardEvent) => {
      const files = Array.from(event.clipboardData?.files ?? []);
      if (files.length === 0) return;
      event.preventDefault();
      addFiles(files);
    };
    window.addEventListener("paste", onPaste);
    return () => window.removeEventListener("paste", onPaste);
  }, [addFiles]);

  // Dropping anywhere on the page uploads instead of opening the file.
  useEffect(() => {
    const prevent = (event: globalThis.DragEvent) => {
      if (event.dataTransfer?.types.includes("Files")) event.preventDefault();
    };
    const onDrop = (event: globalThis.DragEvent) => {
      if (!event.dataTransfer?.files.length) return;
      event.preventDefault();
      setDragging(false);
      addFiles(Array.from(event.dataTransfer.files));
    };
    window.addEventListener("dragover", prevent);
    window.addEventListener("drop", onDrop);
    return () => {
      window.removeEventListener("dragover", prevent);
      window.removeEventListener("drop", onDrop);
    };
  }, [addFiles]);

  const onDragOver = (event: DragEvent) => {
    if (event.dataTransfer.types.includes("Files")) setDragging(true);
  };

  const onChoose = (event: ChangeEvent<HTMLInputElement>) => {
    addFiles(Array.from(event.target.files ?? []));
    event.target.value = "";
  };

  const finished = items.filter((i) => i.status === "done" || i.status === "error").length;
  // Every stored file (new, Duplicate Upload or restored) so far, in the order
  // added rather than the newest-first order shown; keys count up as files are added.
  const stored = items
    .flatMap((i) => (i.status === "done" ? [i] : []))
    .sort((a, b) => a.key - b.key)
    .map((i) => ({ url: i.result.image.url, filename: i.result.image.original_filename }));

  return (
    <section>
      <h1>Upload</h1>
      <div className="upload-tags" role="group" aria-label="Tags for new uploads">
        <p className="small">
          <strong>Tags</strong>{" "}
          <span className="muted">
            {tags.length > 0
              ? "put on every new Image uploaded while they are set here."
              : "to put on new Images (optional)."}
          </span>
          {tags.length > 0 && (
            <button type="button" className="button-small button-quiet" onClick={() => setTags([])}>
              Clear
            </button>
          )}
        </p>
        <TagListEditor
          tags={tags}
          onChange={setTags}
          suggestions={(existingTags?.tags ?? []).map((t) => t.name)}
        />
      </div>
      <div
        className={`dropzone${dragging ? " dropzone-active" : ""}`}
        onDragOver={onDragOver}
        onDragLeave={() => setDragging(false)}
        onClick={() => input.current?.click()}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            input.current?.click();
          }
        }}
        role="button"
        tabIndex={0}
      >
        <p>
          <strong>Drop images here</strong>, paste from the clipboard, or click to choose files.
        </p>
        <p className="muted small">JPEG, PNG, GIF, WebP, AVIF or SVG. Several at once is fine.</p>
      </div>
      {/* Outside the drop zone, so its click does not bubble back into it. */}
      <input
        ref={input}
        type="file"
        multiple
        accept="image/jpeg,image/png,image/gif,image/webp,image/avif,image/svg+xml"
        onChange={onChoose}
        hidden
      />

      {items.length > 0 && (
        <>
          <div className="results-header">
            <p className="muted small">
              {finished} of {items.length} finished
            </p>
            {finished === items.length && (
              <button type="button" className="button-quiet button-small" onClick={() => setItems([])}>
                Clear
              </button>
            )}
          </div>
          {stored.length >= 2 && (
            <CopyAllButtons label={`Copy all ${stored.length} links:`} items={stored} />
          )}
          <ul className="results">
            {items.map((item) => (
              <li
                key={item.key}
                className={`result result-${item.status}${
                  item.status === "done" && item.result.duplicate ? " result-duplicate" : ""
                }`}
              >
                {item.status === "done" ? (
                  <img className="thumb" src={previewSrc(item.result.image.url)} alt="" loading="lazy" />
                ) : (
                  <div className="thumb thumb-empty" aria-hidden="true" />
                )}
                <div className="result-body">
                  <p className="result-name">
                    {item.name} <span className="muted small">{formatSize(item.size)}</span>
                  </p>
                  {item.status === "waiting" && <p className="muted small">Waiting…</p>}
                  {item.status === "uploading" && <p className="muted small">Uploading…</p>}
                  {item.status === "error" && (
                    <p className="error small" role="alert">
                      {item.message}
                    </p>
                  )}
                  {item.status === "done" && (
                    <UploadedLinks name={item.name} result={item.result} wantedTags={item.tags} />
                  )}
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
    </section>
  );
}

/**
 * The links of a stored file: its Path for a new Image, or, for a Duplicate
 * Upload, an "Already uploaded" notice and every existing Path (Primary first).
 */
function UploadedLinks({
  name,
  result,
  wantedTags,
}: {
  name: string;
  result: Uploaded;
  /** The Tags that were set when the file was added. */
  wantedTags: readonly string[];
}) {
  const { image } = result;
  const paths = result.duplicate ? image.paths : image.paths.filter((p) => p.is_primary);
  const shown = paths.length > 0 ? paths : [{ path: image.path, url: image.url, is_primary: true }];
  const uploadedAt = result.original_uploaded_at ?? image.uploaded_at;
  return (
    <>
      {result.restored && (
        <p className="notice small" role="status">
          <strong>Restored from Trash.</strong> All {image.paths.length === 1 ? "its Path works" : `its ${image.paths.length} Paths work`} again.
        </p>
      )}
      {result.duplicate && (
        <p className="notice small" role="status">
          Already uploaded on <time title={formatDateTime(uploadedAt)}>{formatDate(uploadedAt)}</time>
          {image.original_filename && image.original_filename !== name && (
            <> as {image.original_filename}</>
          )}
          . Nothing new was created; use {shown.length === 1 ? "its existing Path" : "one of its existing Paths"}.
          {wantedTags.length > 0 && (
            <>
              {" "}
              <strong>
                {wantedTags.length === 1 ? "The Tag was" : "The Tags were"} not applied
              </strong>
              : a Duplicate Upload never changes the Image.{" "}
              <Link to={`/library/${image.id}`}>Open the Image</Link> to tag it.
            </>
          )}
        </p>
      )}
      {image.tags.length > 0 && (
        <p className="small result-tags">
          <span className="muted">{image.tags.length === 1 ? "Tag" : "Tags"}:</span>
          {image.tags.map((tag) => (
            <span key={tag} className="tag">
              {tag}
            </span>
          ))}
        </p>
      )}
      <ul className="path-links">
        {shown.map((p) => (
          <li key={p.path}>
            <p className="result-path">
              <code>/{p.path}</code>
              {result.duplicate && shown.length > 1 && p.is_primary && (
                <span className="badge small">Primary</span>
              )}
            </p>
            <input
              className="result-url"
              readOnly
              value={p.url}
              aria-label={`URL of ${name}${shown.length > 1 ? ` at /${p.path}` : ""}`}
              onFocus={(e) => e.target.select()}
            />
            <CopyButtons url={p.url} filename={image.original_filename} />
          </li>
        ))}
      </ul>
    </>
  );
}

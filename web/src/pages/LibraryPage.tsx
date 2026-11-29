import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Link, useLocation, useSearchParams } from "react-router";
import {
  ApiError,
  api,
  filterIsActive,
  type Image,
  LIBRARY_KEY,
  type LibraryFilter,
  MAX_TAG_LEN,
  type TagList,
  TAGS_KEY,
  type Target,
  TOKENS_KEY,
} from "../api";
import { CopyAllButtons } from "../components/CopyAllButtons";
import { DeleteConfirm } from "../components/DeleteConfirm";
import { cleanTag, sameTag, TagInput, tagError } from "../components/TagInput";
import { formatDate, formatDateTime, formatSize, previewSrc } from "../format";

/** Images per page in the grid. */
const PER_PAGE = 60;
/** How long typing pauses before the search runs. */
const SEARCH_DELAY_MS = 250;
/** Height of the Tag chips before "Show all": two rows. */
const CHIPS_COLLAPSED_PX = 68;
/** Thumbnails shown when confirming a delete of everything that matches. */
const SAMPLE_SIZE = 8;

function plural(n: number, one: string, many: string): string {
  return `${n} ${n === 1 ? one : many}`;
}

/** The filter as the URL's query parameters; page 1 and empty parts are left out. */
function toParams(filter: LibraryFilter, page: number): Record<string, string> {
  const p: Record<string, string> = {};
  if (filter.search.trim()) p.q = filter.search;
  if (filter.tag !== null) p.tag = filter.tag;
  else if (filter.untagged) p.untagged = "1";
  if (page > 1) p.page = String(page);
  return p;
}

/** The filter in words, to follow "Images": `tagged “test” and matching “2026”`. */
function describeFilter(filter: LibraryFilter): string {
  const parts: string[] = [];
  if (filter.tag !== null) parts.push(`tagged “${filter.tag}”`);
  else if (filter.untagged) parts.push("with no Tags");
  if (filter.search.trim()) parts.push(`matching “${filter.search.trim()}”`);
  return parts.join(" and ");
}

type Notice =
  | { kind: "trashed"; ids: number[] }
  | { kind: "done"; text: string };

/**
 * The Library: every Image (not in the Trash), newest first, in pages, with a
 * search by Path or original filename and a filter by Tag. The page, search
 * and Tag live in the URL, so coming back from an Image keeps the place.
 *
 * Images on the page can be selected to copy their links, tag them or delete
 * them (move to the Trash) together; with a search or Tag filter active, the
 * selection can be widened to every Image that matches, on all pages.
 */
export function LibraryPage() {
  const [params, setParams] = useSearchParams();
  const location = useLocation();
  const search = params.get("q") ?? "";
  const tag = params.get("tag");
  const untagged = tag === null && params.get("untagged") === "1";
  const page = Math.max(1, Number.parseInt(params.get("page") ?? "1", 10) || 1);
  const filter: LibraryFilter = useMemo(() => ({ search, tag, untagged }), [search, tag, untagged]);
  const filtered = filterIsActive(filter);
  const [typed, setTyped] = useState(search);

  // Follow the URL when it changes from outside (back/forward).
  useEffect(() => setTyped(search), [search]);

  // Run the search once typing pauses; a new search starts at page 1.
  useEffect(() => {
    if (typed === search) return;
    const timer = window.setTimeout(() => {
      setParams(toParams({ ...filter, search: typed.trim() ? typed : "" }, 1), { replace: true });
    }, SEARCH_DELAY_MS);
    return () => window.clearTimeout(timer);
  }, [typed, search, filter, setParams]);

  const goTo = (next: number) => {
    setParams(toParams(filter, next));
    window.scrollTo({ top: 0 });
  };
  /** Filters by a Tag (or by "untagged"), or clears that filter when it is the active one. */
  const pickTag = (next: { tag: string | null; untagged: boolean }) => {
    const same = next.untagged ? untagged : tag !== null && next.tag !== null && sameTag(tag, next.tag);
    setParams(toParams({ search, tag: same ? null : next.tag, untagged: same ? false : next.untagged }, 1));
  };

  const query = useQuery({
    queryKey: [...LIBRARY_KEY, "page", { page, search, tag, untagged }],
    queryFn: () => api.libraryPage(page, PER_PAGE, filter),
    placeholderData: keepPreviousData,
  });
  const data = query.data;
  const stats = data?.stats;
  const tagList = useQuery({ queryKey: TAGS_KEY, queryFn: api.tags }).data;

  // Selection is per page, or (with a filter) everything that matches. It is
  // cleared when the page, search or Tag changes.
  const [selected, setSelected] = useState<ReadonlySet<number>>(new Set());
  const [allMatching, setAllMatching] = useState(false);
  const [panel, setPanel] = useState<"delete" | "add" | "remove" | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const clearSelection = () => {
    setSelected(new Set());
    setAllMatching(false);
    setPanel(null);
  };
  useEffect(clearSelection, [page, search, tag, untagged]);

  const images = data?.images ?? [];
  const selectedImages = allMatching ? images : images.filter((image) => selected.has(image.id));
  const selectedCount = allMatching ? (data?.total ?? 0) : selectedImages.length;
  const target: Target = allMatching ? { filter } : { ids: selectedImages.map((image) => image.id) };
  const isSelected = (id: number) => allMatching || selected.has(id);
  const toggle = (id: number) => {
    // Unticking one Image of "all matching" falls back to this page without it.
    const base = allMatching ? new Set(images.map((image) => image.id)) : new Set(selected);
    if (base.has(id)) base.delete(id);
    else base.add(id);
    setAllMatching(false);
    setSelected(base);
    if (base.size === 0) setPanel(null);
  };

  const queryClient = useQueryClient();
  const refresh = () => queryClient.invalidateQueries({ queryKey: LIBRARY_KEY });
  const trash = useMutation({
    mutationFn: (t: Target) => api.trash(t),
    onSuccess: (result) => {
      setNotice({ kind: "trashed", ids: result.images.map((image) => image.id) });
      clearSelection();
      void refresh();
    },
  });
  const undo = useMutation({
    mutationFn: (ids: number[]) => api.restore(ids),
    onSuccess: () => {
      setNotice(null);
      void refresh();
    },
  });
  const addTag = useMutation({
    mutationFn: ({ t, name }: { t: Target; name: string }) => api.addTagTo(t, name),
    onSuccess: (result, { name }) => {
      setNotice({
        kind: "done",
        text:
          result.changed === 0
            ? `Every selected Image already carried the Tag “${name}”.`
            : `Added the Tag “${name}” to ${plural(result.changed, "Image", "Images")}.`,
      });
      clearSelection();
      void refresh();
    },
  });
  const removeTag = useMutation({
    mutationFn: ({ t, name }: { t: Target; name: string }) => api.removeTagFrom(t, name),
    onSuccess: (result, { name }) => {
      setNotice({
        kind: "done",
        text:
          result.changed === 0
            ? `None of the selected Images carried the Tag “${name}”.`
            : `Removed the Tag “${name}” from ${plural(result.changed, "Image", "Images")}.`,
      });
      clearSelection();
      void refresh();
    },
  });
  const open = (next: "delete" | "add" | "remove") => {
    trash.reset();
    addTag.reset();
    removeTag.reset();
    setPanel(next);
  };

  const allTags = (tagList?.tags ?? []).map((t) => t.name);
  // Tags that can be taken off the selection: those its Images on this page
  // carry, or, for everything that matches, any Tag in use.
  const removable = allMatching
    ? allTags
    : [...new Set(selectedImages.flatMap((image) => image.tags))].sort((a, b) =>
        a.toLowerCase().localeCompare(b.toLowerCase()),
      );
  const scope = describeFilter(filter);

  return (
    <section>
      <header className="library-header">
        <h1>Library</h1>
        {stats && (
          <p className="muted library-stats" aria-label="Library totals">
            {stats.image_count} {stats.image_count === 1 ? "Image" : "Images"} ·{" "}
            <span title={`${stats.disk_usage.toLocaleString()} bytes on disk (Trash included)`}>
              {formatSize(stats.disk_usage)}
            </span>
          </p>
        )}
        <input
          className="search"
          type="search"
          placeholder="Search by Path or filename"
          aria-label="Search by Path or original filename"
          value={typed}
          onChange={(e) => setTyped(e.target.value)}
        />
      </header>

      {tagList && <TagChips list={tagList} tag={tag} untagged={untagged} onPick={pickTag} />}

      {tag !== null && data && (
        <TagHeader
          key={tag}
          tag={tagList?.tags.find((t) => sameTag(t.name, tag))?.name ?? tag}
          count={tagList?.tags.find((t) => sameTag(t.name, tag))?.count ?? 0}
          existing={allTags}
          onRenamed={(name, text) => {
            setNotice({ kind: "done", text });
            setParams(toParams({ search, tag: name, untagged: false }, 1), { replace: true });
          }}
        />
      )}

      {notice?.kind === "trashed" && (
        <p className="notice small library-notice" role="status">
          Moved {plural(notice.ids.length, "Image", "Images")} to the <Link to="/trash">Trash</Link>.{" "}
          <button
            type="button"
            className="button-small"
            disabled={undo.isPending}
            onClick={() => undo.mutate(notice.ids)}
          >
            {undo.isPending ? "Restoring…" : "Undo"}
          </button>
          {undo.isError && <span className="error"> {undo.error.message}</span>}
        </p>
      )}
      {notice?.kind === "done" && (
        <p className="notice small library-notice" role="status">
          {notice.text}
        </p>
      )}

      {data && images.length > 0 && (
        <div className="selection-bar">
          <span className="muted small">
            {allMatching
              ? `All ${plural(selectedCount, "Image", "Images")} ${scope} selected`
              : selectedCount > 0
                ? `${selectedCount} selected`
                : "Select Images to copy links of, tag or delete several at once"}
          </span>
          <button
            type="button"
            className="button-small button-quiet"
            onClick={() => {
              setAllMatching(false);
              setSelected(new Set(images.map((image) => image.id)));
            }}
            disabled={!allMatching && selected.size === images.length}
          >
            Select page
          </button>
          {/* Only with a filter: there is no one-click way to select the whole Library. */}
          {filtered && data.total > images.length && !allMatching && (
            <button
              type="button"
              className="button-small button-quiet"
              onClick={() => {
                setSelected(new Set());
                setAllMatching(true);
              }}
            >
              Select all {data.total} matching
            </button>
          )}
          {selectedCount > 0 && (
            <>
              <button type="button" className="button-small button-quiet" onClick={clearSelection}>
                Clear
              </button>
              {/* Primary Path links of the selection, in the order shown (newest first). */}
              {!allMatching && (
                <CopyAllButtons
                  label="Copy links:"
                  items={selectedImages.map((image) => ({
                    url: image.url,
                    filename: image.original_filename,
                  }))}
                />
              )}
              <button
                type="button"
                className="button-small"
                disabled={panel === "add"}
                onClick={() => open("add")}
              >
                Add Tag
              </button>
              <button
                type="button"
                className="button-small"
                disabled={panel === "remove" || removable.length === 0}
                title={removable.length === 0 ? "The selected Images carry no Tags." : undefined}
                onClick={() => open("remove")}
              >
                Remove Tag
              </button>
              <button
                type="button"
                className="button-small button-danger"
                disabled={panel === "delete"}
                onClick={() => open("delete")}
              >
                Delete
              </button>
            </>
          )}
        </div>
      )}

      {panel === "add" && selectedCount > 0 && (
        <div className="confirm confirm-neutral" aria-label="Add Tag">
          <p className="small">
            Add a Tag to {allMatching ? `all ${plural(selectedCount, "Image", "Images")} ${scope}` : `the ${plural(selectedCount, "selected Image", "selected Images")}`}:
          </p>
          <TagInput
            suggestions={allTags}
            onAdd={(name) => addTag.mutateAsync({ t: target, name })}
            pending={addTag.isPending}
            error={addTag.error}
            onEdit={() => {
              if (addTag.isError) addTag.reset();
            }}
            autoFocus
          />
          <div>
            <button type="button" className="button-small button-quiet" onClick={() => setPanel(null)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {panel === "remove" && selectedCount > 0 && (
        <div className="confirm confirm-neutral" aria-label="Remove Tag">
          <p className="small">
            Remove which Tag from {allMatching ? `all ${plural(selectedCount, "Image", "Images")} ${scope}` : `the ${plural(selectedCount, "selected Image", "selected Images")}`}? The Images stay.
          </p>
          <div className="tag-choices">
            {removable.map((name) => (
              <button
                key={name}
                type="button"
                className="button-small"
                disabled={removeTag.isPending}
                onClick={() => removeTag.mutate({ t: target, name })}
              >
                {name}
              </button>
            ))}
          </div>
          {removeTag.isError && (
            <p className="error small" role="alert">
              Could not remove the Tag: {removeTag.error.message}
            </p>
          )}
          <div>
            <button type="button" className="button-small button-quiet" onClick={() => setPanel(null)}>
              Cancel
            </button>
          </div>
        </div>
      )}
      {panel === "delete" && selectedCount > 0 && !allMatching && (
        <DeleteConfirm
          images={selectedImages}
          pending={trash.isPending}
          error={trash.error}
          onConfirm={() => trash.mutate(target)}
          onCancel={() => setPanel(null)}
        />
      )}
      {panel === "delete" && selectedCount > 0 && allMatching && (
        <div className="confirm" role="alertdialog" aria-label="Delete all matching">
          <p className="small">
            Move <strong>all {plural(selectedCount, "Image", "Images")} {scope}</strong> to the Trash?{" "}
            <strong>Every Path of {selectedCount === 1 ? "it" : "theirs"} will stop working</strong>.{" "}
            {selectedCount === 1 ? "It stays" : "They stay"} in the Trash for 30 days and can be
            Restored with every Path and Tag until then.
          </p>
          <div className="confirm-sample" aria-hidden="true">
            {images.slice(0, SAMPLE_SIZE).map((image) => (
              <img key={image.id} src={previewSrc(image.url)} alt="" loading="lazy" />
            ))}
            {selectedCount > SAMPLE_SIZE && (
              <span className="muted small">and {selectedCount - Math.min(SAMPLE_SIZE, images.length)} more</span>
            )}
          </div>
          {trash.isError && (
            <p className="error small" role="alert">
              {trash.error.message}
            </p>
          )}
          <div className="copy-buttons">
            <button
              type="button"
              className="button-small button-danger-solid"
              disabled={trash.isPending}
              autoFocus
              onClick={() => trash.mutate(target)}
            >
              {trash.isPending ? "Deleting…" : `Delete all ${plural(selectedCount, "Image", "Images")}`}
            </button>
            <button
              type="button"
              className="button-small button-quiet"
              disabled={trash.isPending}
              onClick={() => setPanel(null)}
            >
              Cancel
            </button>
          </div>
        </div>
      )}

      {query.isError && (
        <p className="error" role="alert">
          Could not load the Library: {query.error.message}
        </p>
      )}
      {query.isPending && <p className="muted">Loading…</p>}

      {data && images.length === 0 && (
        <div className="empty">
          {data.total > 0 ? (
            <p>
              There is no page {page}.{" "}
              <button type="button" className="button-small" onClick={() => goTo(1)}>
                Go to the first page
              </button>
            </p>
          ) : tag !== null || untagged ? (
            <>
              <p>No Images {scope}.</p>
              <p className="muted">
                <button type="button" className="button-small" onClick={() => setParams({})}>
                  Show the whole Library
                </button>
              </p>
            </>
          ) : search ? (
            <p>No Image has a Path or filename containing “{search}”.</p>
          ) : (
            <>
              <p>No Images yet.</p>
              <p className="muted">
                <Link to="/">Upload</Link> some to see them here.
              </p>
            </>
          )}
        </div>
      )}

      {data && images.length > 0 && (
        <>
          {filtered && (
            <p className="muted small">
              {plural(data.total, "Image", "Images")} {scope}
            </p>
          )}
          <ul className={`grid${query.isPlaceholderData ? " grid-stale" : ""}`}>
            {images.map((image) => (
              <Tile
                key={image.id}
                image={image}
                selected={isSelected(image.id)}
                onToggle={() => toggle(image.id)}
                librarySearch={location.search}
              />
            ))}
          </ul>
          {data.pages > 1 && (
            <nav className="pager" aria-label="Pages">
              <button type="button" onClick={() => goTo(page - 1)} disabled={page <= 1}>
                Newer
              </button>
              <span className="muted small">
                Page {page} of {data.pages}
              </span>
              <button type="button" onClick={() => goTo(page + 1)} disabled={page >= data.pages}>
                Older
              </button>
            </nav>
          )}
        </>
      )}
    </section>
  );
}

function Tile({
  image,
  selected,
  onToggle,
  librarySearch,
}: {
  image: Image;
  selected: boolean;
  onToggle: () => void;
  librarySearch: string;
}) {
  return (
    <li className={`tile-item${selected ? " tile-selected" : ""}`}>
      <label className="tile-check" title="Select">
        <input type="checkbox" checked={selected} onChange={onToggle} aria-label={`Select /${image.path}`} />
      </label>
      <Link to={`/library/${image.id}`} state={{ librarySearch }} className="tile" title={image.original_filename}>
        <img className="tile-image" src={previewSrc(image.url)} alt="" loading="lazy" />
        <span className="tile-path">/{image.path}</span>
        {image.tags.length > 0 && (
          <span className="tile-tags" aria-label="Tags">
            {image.tags.map((name) => (
              <span key={name} className="tag">
                {name}
              </span>
            ))}
          </span>
        )}
        <span className="tile-meta muted small">
          <time title={formatDateTime(image.uploaded_at)}>{formatDate(image.uploaded_at)}</time>
          {" · "}
          {formatSize(image.size)}
        </span>
      </Link>
    </li>
  );
}

/**
 * The Tags in use, most-used first, then "Untagged". Clicking one filters the
 * Library to it; clicking the active one clears the filter. More than two
 * rows collapse behind "Show all".
 */
function TagChips({
  list,
  tag,
  untagged,
  onPick,
}: {
  list: TagList;
  tag: string | null;
  untagged: boolean;
  onPick: (next: { tag: string | null; untagged: boolean }) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [overflows, setOverflows] = useState(false);
  const row = useRef<HTMLUListElement>(null);
  useLayoutEffect(() => {
    const el = row.current;
    if (!el) return;
    const check = () => setOverflows(el.scrollHeight > CHIPS_COLLAPSED_PX + 2);
    check();
    const observer = new ResizeObserver(check);
    observer.observe(el);
    return () => observer.disconnect();
  }, [list]);

  // A Tag being filtered by that no Image in the Library carries (any more)
  // still gets a chip, so the filter can be seen and cleared.
  const chips = [...list.tags];
  if (tag !== null && !chips.some((t) => sameTag(t.name, tag))) chips.unshift({ name: tag, count: 0 });
  if (chips.length === 0) return null;

  return (
    <nav className="tag-chips" aria-label="Filter by Tag">
      <ul ref={row} style={expanded ? undefined : { maxHeight: CHIPS_COLLAPSED_PX }}>
        {chips.map((t) => {
          const active = tag !== null && sameTag(t.name, tag);
          return (
            <li key={t.name}>
              <button
                type="button"
                className={`chip${active ? " chip-active" : ""}`}
                aria-pressed={active}
                onClick={() => onPick({ tag: t.name, untagged: false })}
              >
                {t.name} <span className="chip-count">{t.count}</span>
              </button>
            </li>
          );
        })}
        {(list.untagged_count > 0 || untagged) && (
          <li>
            <button
              type="button"
              className={`chip chip-untagged${untagged ? " chip-active" : ""}`}
              aria-pressed={untagged}
              onClick={() => onPick({ tag: null, untagged: true })}
            >
              Untagged <span className="chip-count">{list.untagged_count}</span>
            </button>
          </li>
        )}
      </ul>
      {(overflows || expanded) && (
        <button type="button" className="button-small button-quiet" onClick={() => setExpanded(!expanded)}>
          {expanded ? "Show fewer" : "Show all"}
        </button>
      )}
    </nav>
  );
}

/**
 * The Tag the Library is filtered by, with Rename. Renaming it to the name of
 * another Tag is a Merge, which is asked about first: it can't be undone.
 */
function TagHeader({
  tag,
  count,
  onRenamed,
  existing,
}: {
  tag: string;
  count: number;
  onRenamed: (name: string, notice: string) => void;
  /** Names of the Tags in use, to show an existing one in its own casing. */
  existing: string[];
}) {
  const [editing, setEditing] = useState(false);
  const [value, setValue] = useState(tag);
  // Set when the new name is another Tag: how many Images that one has.
  const [merging, setMerging] = useState<number | null>(null);
  const queryClient = useQueryClient();
  const name = cleanTag(value);
  const rename = useMutation({
    mutationFn: (merge: boolean) => api.renameTag(tag, name, merge),
    onSuccess: (result) => {
      void queryClient.invalidateQueries({ queryKey: LIBRARY_KEY });
      // Default Tags of API Tokens follow a Rename.
      void queryClient.invalidateQueries({ queryKey: TOKENS_KEY });
      onRenamed(
        result.name,
        result.merged
          ? `Merged “${tag}” into “${result.name}”, now on ${plural(result.count, "Image", "Images")}.`
          : `Renamed the Tag “${tag}” to “${result.name}”.`,
      );
    },
    onError: (error) => {
      if (error instanceof ApiError && error.code === "tag_exists") setMerging(error.count ?? 0);
    },
  });
  const close = () => {
    setEditing(false);
    setMerging(null);
    setValue(tag);
    rename.reset();
  };
  const invalid = name.includes(",") || [...name].length > MAX_TAG_LEN;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name || invalid || name === tag) return;
    rename.mutate(false);
  };
  const failed = rename.isError && merging === null;

  return (
    <div className="tag-header">
      <p>
        {plural(count, "Image", "Images")} tagged <span className="tag">{tag}</span>
        {!editing && (
          <button type="button" className="button-small" onClick={() => setEditing(true)}>
            Rename
          </button>
        )}
      </p>
      {editing && merging === null && (
        <form className="tag-input" onSubmit={submit} onKeyDown={(e) => e.key === "Escape" && close()}>
          <div className="add-path-row">
            <input
              className="tag-input-field"
              value={value}
              autoFocus
              onChange={(e) => {
                setValue(e.target.value);
                rename.reset();
              }}
              aria-label={`New name for the Tag ${tag}`}
              aria-invalid={invalid || failed}
              autoCapitalize="off"
              autoComplete="off"
            />
            <button
              type="submit"
              className="button-small button-primary"
              disabled={rename.isPending || !name || invalid || name === tag}
            >
              {rename.isPending ? "Renaming…" : "Rename"}
            </button>
            <button type="button" className="button-small button-quiet" onClick={close}>
              Cancel
            </button>
          </div>
          {failed ? (
            <p className="error small" role="alert">
              {tagError(rename.error).replace("Could not add the Tag", "Could not rename the Tag")}
            </p>
          ) : (
            <p className="muted small">
              The new name applies to every Image carrying this Tag, also in the Trash, and to API
              Tokens' Default Tags. Renaming it to another Tag's name merges the two.
            </p>
          )}
        </form>
      )}
      {editing && merging !== null && (
        <div className="confirm" role="alertdialog" aria-label="Merge Tags">
          <p className="small">
            The Tag <strong>{existing.find((t) => sameTag(t, name)) ?? name}</strong> already exists on {plural(merging, "Image", "Images")}.
            Merge <strong>{tag}</strong> into it? Every Image carrying either will carry that one
            Tag, and <strong>{tag}</strong> will be gone. <strong>This cannot be undone</strong>:
            afterwards nothing tells which Images came from which Tag.
          </p>
          {rename.isError && !(rename.error instanceof ApiError && rename.error.code === "tag_exists") && (
            <p className="error small" role="alert">
              {rename.error.message}
            </p>
          )}
          <div className="copy-buttons">
            <button
              type="button"
              className="button-small button-danger-solid"
              disabled={rename.isPending}
              autoFocus
              onClick={() => rename.mutate(true)}
            >
              {rename.isPending ? "Merging…" : "Merge Tags"}
            </button>
            <button type="button" className="button-small button-quiet" disabled={rename.isPending} onClick={close}>
              Cancel
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

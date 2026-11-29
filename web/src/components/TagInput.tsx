import { type FormEvent, useId, useState } from "react";
import { ApiError, MAX_TAG_LEN, MAX_TAGS_PER_IMAGE } from "../api";

/** What the Owner typed, as the server will clean it: trimmed, one space between words. */
export function cleanTag(input: string): string {
  return input.trim().split(/\s+/).join(" ");
}

/** A Tag error from the server as a sentence. */
export function tagError(error: Error): string {
  if (error instanceof ApiError) {
    switch (error.code) {
      case "invalid_tag":
      case "too_many_tags":
      case "image_in_trash":
        return error.message.charAt(0).toUpperCase() + error.message.slice(1) + ".";
    }
  }
  return `Could not add the Tag: ${error.message}`;
}

/**
 * A field to type one Tag into, with the Tags already in use offered as
 * suggestions. Picking a suggestion in another casing gets the existing Tag.
 */
export function TagInput({
  suggestions,
  onAdd,
  pending,
  error,
  onEdit,
  tooLongIsError = false,
  placeholder = "Add a Tag",
  submitLabel = "Add",
  autoFocus = false,
}: {
  /** Names of existing Tags to suggest. */
  suggestions: string[];
  /** Called with the cleaned-up name; resolves once the Tag is added. */
  onAdd: (tag: string) => Promise<unknown>;
  pending: boolean;
  error: Error | null;
  /** Called when the text changes, e.g. to clear the error. */
  onEdit?: () => void;
  /** Refuse a name over the length limit here; set when no server will check it soon. */
  tooLongIsError?: boolean;
  /** The field's placeholder and the button's label. */
  placeholder?: string;
  submitLabel?: string;
  autoFocus?: boolean;
}) {
  const [value, setValue] = useState("");
  const listId = useId();
  const helpId = useId();
  const tag = cleanTag(value);
  const hasComma = tag.includes(",");
  const tooLong = tooLongIsError && [...tag].length > MAX_TAG_LEN;
  const invalid = hasComma || tooLong;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!tag || invalid || pending) return;
    onAdd(tag).then(
      () => setValue(""),
      () => {}, // shown through `error`
    );
  };

  return (
    <form className="tag-input" onSubmit={submit}>
      <div className="add-path-row">
        <input
          className="tag-input-field"
          value={value}
          onChange={(e) => {
            setValue(e.target.value);
            onEdit?.();
          }}
          list={listId}
          maxLength={MAX_TAG_LEN * 2}
          placeholder={placeholder}
          autoFocus={autoFocus}
          aria-label="New Tag"
          aria-invalid={invalid || error != null}
          aria-describedby={helpId}
          autoCapitalize="off"
          autoComplete="off"
        />
        <datalist id={listId}>
          {suggestions.map((name) => (
            <option key={name} value={name} />
          ))}
        </datalist>
        <button type="submit" className="button-small" disabled={pending || !tag || invalid}>
          {pending ? "Working…" : submitLabel}
        </button>
      </div>
      {invalid ? (
        <p className="error small" id={helpId}>
          {hasComma
            ? "A Tag name can't contain a comma."
            : `A Tag name can be at most ${MAX_TAG_LEN} characters.`}
        </p>
      ) : (
        error && (
          <p className="error small" role="alert" id={helpId}>
            {tagError(error)}
          </p>
        )
      )}
    </form>
  );
}

/** Whether two Tag names are the same Tag (letter case does not matter). */
export function sameTag(a: string, b: string): boolean {
  return a.toLowerCase() === b.toLowerCase();
}

/**
 * A list of Tags the Owner is putting together (for uploads, or an API
 * Token's Default Tags): chips with remove buttons and a field to add one.
 * Nothing is sent anywhere; the list is handed back through `onChange`.
 */
export function TagListEditor({
  tags,
  onChange,
  suggestions,
  emptyText,
}: {
  tags: readonly string[];
  onChange: (tags: string[]) => void;
  /** Names of existing Tags to suggest. */
  suggestions: string[];
  /** Shown when the list is empty. */
  emptyText?: string;
}) {
  const full = tags.length >= MAX_TAGS_PER_IMAGE;
  const add = (typed: string) => {
    if (!tags.some((t) => sameTag(t, typed))) {
      // An existing Tag keeps its casing, as it will on the server.
      const existing = suggestions.find((s) => sameTag(s, typed));
      onChange([...tags, existing ?? typed]);
    }
    return Promise.resolve();
  };
  return (
    <div className="tag-list-editor">
      {tags.length > 0 ? (
        <ul className="tags">
          {tags.map((tag) => (
            <li key={tag} className="tag">
              <span>{tag}</span>
              <button
                type="button"
                className="tag-remove"
                aria-label={`Remove Tag ${tag}`}
                onClick={() => onChange(tags.filter((t) => t !== tag))}
              >
                ×
              </button>
            </li>
          ))}
        </ul>
      ) : (
        emptyText && <p className="muted small">{emptyText}</p>
      )}
      {full ? (
        <p className="muted small">At most {MAX_TAGS_PER_IMAGE} Tags.</p>
      ) : (
        <TagInput
          suggestions={suggestions.filter((s) => !tags.some((t) => sameTag(t, s)))}
          onAdd={add}
          pending={false}
          error={null}
          tooLongIsError
        />
      )}
    </div>
  );
}

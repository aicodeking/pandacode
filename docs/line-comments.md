# Line comments

Review comments on a line or range of lines in a Changes view diff or a turn's saved diff, handed to
the thread's agent in one composer message. Frontend only, kept like composer drafts: no native
storage, resolved state or agent tool. Upstream issue: aicodeking/pandacode#360.

## What the user sees

- Click a line number (a **+** on hover and focus) to comment; drag, or Shift-click another, for a
  range. Ranges stay in the hunk they start in; one between a deleted line and an added or context
  line, or between two deleted lines across others, covers the new-side lines. Comments are offered
  only in the Unified layout: a saved diff's Split shows it without them, its Add button disabled, and
  says "Comments are hidden in Split. Switch to Unified to add or review them."
- Keyboard: the line numbers are one Tab stop. Up, Down, Home and End move, Shift extends a range,
  Enter or Space opens a comment, Escape drops the range.
- The comment is its text, in a field below its last line; its line numbers are tinted. No Save or
  Edit buttons: leaving a field (clicking away, Cmd/Ctrl+Enter or Escape, which return focus to the
  line number) saves it, emptied it is deleted (an empty new one discarded), and × deletes or
  discards: it is the only way to throw typed text away.
- Text being typed survives the diff being refetched (with focus and caret), a reload and a quit.
- **Outdated**: a saved comment whose lines are not found, or not shown, carries a badge naming its
  lines ("Outdated · lines 4–6"; its card's description says why), is drawn above the first hunk
  and is not tinted. It opens again when its text comes back. A new comment whose last line is no
  longer shown is drawn above the first hunk too.
- **Add N to message** (a speech bubble; "Add N" in a narrow Changes header, which then drops its
  counts) adds the comments to their thread's composer after the draft, without sending, and clears
  them; with no composer of that thread shown nothing is cleared. The Changes view adds the
  comments on the unstaged diffs it lists (or, in Branch vs base, that compare's). A saved diff's dialog adds its own (every run of a merged
  card) and stays open; a status beside the button says what happened (and when a comment is added
  or deleted: the dialog's only live region).
- A saved diff takes comments only for a turn of the thread on screen. A New task (a draft
  session) takes none until its first message is sent.

## Anchoring

A comment remembers its lines' text (at most 12 lines) and up to three lines of context each side.
Each time a Changes diff draws, every copy of that text is scored by how many of those context lines
are found, in order, within three lines of where they were (blank lines do not count), so a line
added next to it keeps the rest agreeing; the best wins, the nearest on a tie. Away from the
comment's old position a copy needs at least one agreeing context line, even the only copy, and
the nearest non-blank context line on one side within a line of where it was: otherwise the
comment is Outdated. Saved diffs are fixed snapshots.

## Scopes

Each comment carries the diff it was made on, its `change` key; a diff draws and relocates only the
comments of its own key, so switching views never duplicates, loses or marks one Outdated.

- **All changes, Unstaged**: no key, the working tree's diff. **Staged** takes none.
- **Branch vs base** (`base...HEAD`): key `compare:<base>`, relocated like the working tree's when the diff
  is refetched (after new commits) and Outdated when its code is gone. Its lines are the new side
  of a committed diff. The message says "(compared with <base>)". Add covers that compare's comments
  on the files it lists. Another base is another set.
- **One commit** of Branch vs base (against its first parent): an immutable diff, kept like a saved
  turn diff: key `commit:<hash>`, never relocated, the message says "(in commit <short hash>)".
- Deleted lines in any of them still say "deleted lines".

## Storage and limits

- One local storage key per thread, `pandacode.lineComments:<thread id>` →
  `{"t":savedAt,"comments":[…]}`, rewritten at every change; text still in fields is written with
  composer drafts when the page goes. A failed write keeps the previous value.
- They go when added to the message or deleted, with their thread (also one deleted while the app
  was closed), or when they expire as drafts do. **Keep unsent drafts** off writes nothing; **Clear saved drafts** keeps only the thread on
  screen's, in memory.
- Comment text is capped at 4000 characters. Unstaged diffs and Branch vs base take comments (see Scopes), never Staged. In a
  scope, comments of the others stay stored: not drawn, not counted, not added.

## Prompt

```
1. src/a.ts, lines 4–6 (in the saved diff of the turn from Nov 28, 14:32; deleted lines; no longer in the diff as written)
   the comment text
   Written on:
      return items.filter(Boolean);

End your reply with a numbered list: one short item responding to each comment, in the same order.
```

Notes appear only when they apply (the first is "compared with <base>" or "in commit <hash>" in Branch vs base); the last means not found among the lines the diff shows, not
that the file changed.

## Out of scope

Keeping comments after adding them to the message or resolving them; comments in Split; GitHub pull
request reviews; carrying them over a fork or merge; the Files view, the PR tab and the single-file
inspector diff; dictation in fields.

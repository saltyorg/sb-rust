# git ls-tree -l and a damaged object

Verified 2026-12-20 for the `repo` module's `file_at` (ops spec, "Repo
spec (2026-11-18, `announcements preview`)").

**Software:** git 2.34.1 (Ubuntu 22.04), git 2.43.0 (Ubuntu 24.04) and
git 2.53.0 (Ubuntu 26.04), each in the `ubuntu:<release>` image, amd64.

**Method:** a throwaway container per release. Inside it, a new
repository with one committed file, whose blob is then removed, emptied,
overwritten, changed in one byte, or packed with the pack damaged. Then
`git ls-tree -l HEAD -- <file>` and `git cat-file blob HEAD:<file>`.

## What git does

The same on all three releases:

- **A loose blob that is missing or damaged:** `git ls-tree -l` prints
  `BAD` where the size goes and exits 0; its manual page doesn't name
  that value. `git cat-file blob` exits 128 and says what is wrong.
- **A damaged pack:** both exit 128 with git's error.

So a size that doesn't parse is never taken for "no file": `file_at` runs
`cat-file` all the same, and its error is the one shown.

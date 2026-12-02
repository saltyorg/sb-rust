# sb's decided outputs

Each pair here takes the place of the captured case of the same name in
`../expected/`, where sb deliberately differs from boxes 2.3.2. They are
written from the boxes spec, not from sb's output.

- `rule-errors-*`, and the `replacements-*` that fail but the two
  below: a replace rule that doesn't compile or fails to substitute
  ends with exit 1 and `boxes: <file>: line <n>: ` and the reason,
  where boxes prints PCRE2's own text without its name (boxes spec,
  "Errors and exit codes"; Known limits). The line is the rule's;
  the reason for a pattern is fancy-regex's, for a replacement the name
  of PCRE2's error.
- `parent-dir`: a config file is read only when it's a regular file;
  anything else is as unreadable (boxes spec, "Limits"), so a directory
  named as a parent is a parent that isn't there: a note, and the design
  is drawn. boxes opens the directory and stops in its scanner (`input in
  flex scanner failed`, exit 2).
- `text-control`, `illegal-shape`, `illegal-tag`, `replacements-ctrl`,
  `replacements-octal`: a control character boxes refuses (U+0001 in the
  text or a replacement's result, U+0008 in a replacement's result,
  U+0085 in a shape line or a tag of the design asked for) is reported
  as boxes reports it, and sb ends with exit 1 there; boxes 2.3.2
  crashes after the message (SIGSEGV, exit 139).

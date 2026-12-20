//! YAML as Ansible reads it, before saphyr-parser reads it (hardening plan
//! decisions 3 and 28; findings config-H1 and config-L1).
//!
//! Ansible's loader parses with libyaml (docs/platform-notes/
//! yaml-acceptance.md). saphyr-parser, sb's parser, refuses some layouts
//! libyaml accepts, and accepts some tab layouts libyaml refuses. This pass
//! closes both gaps on the text, before saphyr-parser sees it:
//!
//! - a continuation line inside a flow collection or a quoted scalar is
//!   padded with spaces past the column where that collection or scalar
//!   opened (saphyr wants it deeper than the block indentation; libyaml
//!   doesn't look). A continuation line's leading white space is no part
//!   of the value in either parser (YAML 1.2, 7.3 and 7.4:
//!   <https://yaml.org/spec/1.2.2/#73-flow-scalar-styles>), so the value
//!   is unchanged;
//! - a tab right after a simple key's `:` becomes a space (libyaml takes
//!   it as separation; saphyr refuses it before a letter or `-`);
//! - a tab where libyaml refuses one is refused: in a line's indentation in
//!   block context, after a `-`, `?` or explicit `:` indicator, in a block
//!   scalar's indentation, and in a plain scalar's continuation left of
//!   its indentation. The rules follow libyaml 0.2.5's scanner
//!   (`yaml_parser_scan_to_next_token`, `yaml_parser_scan_plain_scalar`,
//!   `yaml_parser_scan_block_scalar_breaks` in `src/scanner.c`:
//!   <https://github.com/yaml/libyaml/blob/0.2.5/src/scanner.c>), checked
//!   against `PyYAML` 6.0.3's bundled libyaml 0.2.5 on the YAML corpus
//!   (`crates/config/tests/yaml-corpus`);
//! - what libyaml refuses and saphyr reads is refused (decision 38;
//!   docs/platform-notes/yaml-acceptance.md): a `:` with no key before it
//!   on its line (`yaml_parser_fetch_value` saves no key there, and the
//!   parser then finds none; an explicit key's `?` takes one such `:`),
//!   an anchor defined twice or whose name libyaml ends where saphyr
//!   doesn't, a flow plain scalar's `:` before a flow indicator, `|` or
//!   `>` starting a flow value, a `?` in a flow collection with no space
//!   after it, a tag not followed by a space, a `%YAML` directive other
//!   than 1.1 or 1.2 and any directive but `%YAML` and `%TAG`, a top-level
//!   block scalar's content at column 0, an end marker before any
//!   document, and a tab in a line's white space after the document's
//!   `...`.
//!
//! To do that the pass tracks what the scanner tracks: quotes, comments,
//! flow depth, block scalars (whose contents it leaves alone) and the
//! block indentation. It reads the first document only; the rest of the
//! file is copied as it is.
//!
//! Then the whole stream, as saphyr-parser reads the prepared text, must
//! be what Ansible's loader takes (hardening plan decision 38): one
//! document (`get_single_node`, which refuses another one, and libyaml's
//! parser, which refuses content after a document's end), scalar mapping
//! keys, only the tags its constructor knows where it constructs them
//! (decision 41: not a merge key's value's or an `!!omap` item's own
//! tag, which it never constructs), only nodes its
//! constructor builds (`construct`: no `=` or `<<` value, which YAML 1.1
//! resolves to tags with no constructor; no node its tag, written or
//! YAML 1.1's implicit one, can't build, such as `!!int abc`, an
//! impossible date or `!vault 5`; a merge key's value a mapping or a list
//! of them; an `!!omap` item a mapping of one key), and nesting
//! no deeper than [`MAX_DEPTH`]; before that the text
//! must hold no character libyaml's reader refuses, no NEL, LS or PS
//! (line breaks to libyaml, text to saphyr), and no byte order mark past
//! its first character. The pass limits depth only,
//! never length: the Saltbox inventory is as long as its owner makes it,
//! and cli-core reads it whole (`read_inventory`, decision 41).
//! Its events go to a reader during this parse of the text as written
//! ([`prepare_into`]), or, where that parse can't be the document's,
//! through [`Prepared::load`], which gives a block scalar at the end of a
//! file without a final line break libyaml's value.
//! A tree deeper than [`SHALLOW`] is loaded, walked and dropped on a
//! thread with a stack for [`MAX_DEPTH`] ([`with_stack`]): saphyr-parser's
//! `Parser::load`, the tree's clone (an alias) and drop, and sb's walks
//! recurse once per level.
//!
//! Why not a libyaml port (`libyaml-safer`, `unsafe-libyaml-norway`): the
//! maintainer chose this pass (decision 28) over Task 42's measured
//! options, which are in the platform note: a second parser beside
//! saphyr's loader adds 61 to 78 KB to the binary, the safe port panics
//! on inputs a differential fuzz found, and the other is `unsafe`
//! throughout. Why not granit-parser 2.0.0, already linked as
//! serde-saphyr's parser: Task 43's library review measured it at 55 of
//! the corpus's 59 layouts (it refuses the column-0 quoted continuation
//! and accepts the three tab layouts libyaml refuses), and its events
//! aren't saphyr's, so it would need an adapter to saphyr's loader as
//! well as this pass's tab checks. This pass covers the corpus with no
//! new dependency.
//!
//! The rewritten text is used only when saphyr refuses the file as
//! written: a file it reads already is read as it is (the tab checks still
//! apply), so a gap in this pass's tracking can't change a value saphyr
//! would have read. Padding is capped at [`PAD_BUDGET`], so a crafted
//! file can't grow without bound. Positions saphyr reports on the padded
//! text go back to the original file through [`Prepared::original`].

use saphyr_parser::{
    Event, Marker, Parser, ScalarStyle, ScanError, Span, SpannedEventReceiver, StrInput, Tag,
};

use super::MAX_FILE_BYTES;

mod construct;
mod constructor;

use constructor::{Constructor, Open};

pub use construct::{Implicit, yaml11_implicit};

/// `tag` as libyaml resolves it, its handle and suffix together
/// (`tag:yaml.org,2002:int`, `!unsafe`, a lone `!`): saphyr-parser has
/// already replaced the handle by its `%TAG` prefix. Why not its `Display`:
/// it puts a `!` between a handle other than `!` and the suffix
/// (`tag:yaml.org,2002:!int`); nor `Tag::is_yaml_core_schema`, which
/// checks the handle alone and so misses a verbatim
/// `!<tag:yaml.org,2002:int>`, whose handle is empty
/// (<https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/struct.Tag.html>).
#[must_use]
pub fn tag_text(tag: &Tag) -> String {
    format!("{}{}", tag.handle, tag.suffix)
}

/// How deep collections may nest, an alias counted as the collections it
/// copies (saphyr's loader clones them; sb's walks recurse into them).
/// Ansible's loader (`PyYAML` 6.0.3 with libyaml 0.2.5) has no limit of
/// its own: its composer recurses in C until the interpreter's 8 MiB
/// stack overflows and the process dies, past about 23,800 nested
/// mappings or 26,170 nested sequences (measured, with the method, in
/// docs/platform-notes/yaml-acceptance.md). sb reads up to a depth that
/// loader always took in the measurement, and refuses deeper.
pub const MAX_DEPTH: usize = 23_000;

/// Up to this depth a tree is handled on the caller's stack: sb's walks
/// held it on a test thread's 2 MiB before the deep stack came.
pub const SHALLOW: usize = 256;

/// The stack [`with_stack`] gives a deep tree: at about 23,800 levels,
/// validate-config's parse and tree took between 16 and 24 MiB in a
/// release build and between 64 and 128 MiB in a debug one (the tests'),
/// so each gets about three times the most measured. UNVERIFIED: that
/// Linux commits a thread's stack pages only as they are touched (demand
/// paging; the `pthread_attr_setstacksize(3)` page doesn't say), checked
/// against the deep tests' peak RSS (under 110 MB in a debug build); a
/// host with strict overcommit charges the whole reservation.
const DEEP_STACK: usize = if cfg!(debug_assertions) {
    384 << 20
} else {
    64 << 20
};

/// The most spaces the pass inserts in one file: the padding a file needs
/// is about its opening columns times its continuation lines, which a
/// crafted file can make quadratic. Past it, lines stay as they are and
/// saphyr decides.
pub const PAD_BUDGET: usize = MAX_FILE_BYTES;

/// The text saphyr-parser reads, and how to map its positions back.
pub struct Prepared {
    text: String,
    /// The spaces inserted at the start of each line (0-based line index).
    pads: Vec<usize>,
    /// The spaces inserted before each line, in all the lines above it.
    before: Vec<usize>,
    /// All the spaces inserted.
    total: usize,
    /// The characters taken out of the lines above each line (comment
    /// lines emptied after a top-level block scalar: `top_scalar_ends`),
    /// then the whole count; empty when none were.
    removed: Vec<usize>,
    /// How deep its collections nest, aliases counted as what they copy.
    depth: usize,
    /// Where the first alias inside its own anchor is, as a value (1-based
    /// line and column in the text as written).
    self_alias: Option<(usize, usize)>,
    /// Its length in characters, as saphyr-parser's markers count them.
    chars: usize,
    /// Whether it ends, with no final line break, in a block scalar to
    /// which saphyr-parser adds one (`added_break`).
    eof_break: bool,
    /// libyaml's value of a top-level block scalar that a comment at
    /// column 0 ended before any content (`top_scalar_ends`).
    top_scalar: Option<String>,
}

/// The config text is the user's, secrets included: its debug form shows
/// sizes only.
impl std::fmt::Debug for Prepared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Prepared")
            .field("bytes", &self.text.len())
            .field("padding", &self.total)
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

/// What Ansible's loader refuses (a tab where libyaml refuses one, a
/// second document, nesting too deep, saphyr-parser's own syntax errors,
/// a node its constructor refuses), at a 1-based line and column of the
/// original text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message} at line {line}, column {column}")]
pub struct Refusal {
    pub line: usize,
    pub column: usize,
    pub message: String,
    pub kind: Refused,
}

/// Why Ansible's loader refuses a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Not YAML it reads: its parser's or composer's error, or a tag
    /// (written, or YAML 1.1's for a `=` or `<<` value) its constructor
    /// doesn't know.
    Syntax,
    /// A node its constructor refuses: a value its tag, written or YAML
    /// 1.1's implicit one, can't build (`!!int abc`, `2027-02-30`,
    /// `!vault 5`), the wrong kind of node for its tag (a sequence tagged
    /// `!!str`), a merge key's value that isn't a mapping or a list of
    /// them, or an `!!omap` or `!!pairs` item that isn't a mapping of one
    /// key.
    TagMismatch,
}

const TAB_INDENT: &str = "a tab in the indentation (YAML indents with spaces)";
const TAB_AFTER_INDICATOR: &str = "a tab after an indicator here (use a space)";
const TAB_BLOCK_SCALAR: &str = "a tab in a block scalar's indentation (YAML indents with spaces)";
const ANCHOR_NAME: &str =
    "an anchor or alias name is letters, digits, `_` and `-`, ending at a space";
const FLOW_BLOCK_INDICATOR: &str =
    "a `|` or `>` can't start a value in a flow collection (quote the value)";
const FLOW_PLAIN_COLON: &str =
    "a `:` right before `,`, `?` or a bracket in a flow collection's plain value (quote the value)";
const TOP_BLOCK_SCALAR: &str =
    "a top-level block scalar's content must be indented (Ansible's parser ends it here)";
const AFTER_TOP_SCALAR: &str = "content after the top-level block scalar that the \
    comment above ended (Ansible's parser reads one node per document)";
const FLOW_QUESTION: &str =
    "a `?` in a flow collection must be followed by a space (quote a value that starts with `?`)";
const TAG_END: &str = "a tag must be followed by a space";
const YAML_VERSION: &str =
    "a %YAML directive for a version Ansible's parser doesn't read (1.1 or 1.2)";
const UNKNOWN_DIRECTIVE: &str = "an unknown directive (Ansible's parser reads %YAML and %TAG)";
const COLLECTION_KEY: &str = "a mapping key must be a scalar, not a collection";
const NO_KEY: &str = "a `:` with no key before it (a key must be on the `:`'s line)";
const LONE_END: &str = "a document end marker (`...`) with no document before it";
const SECOND_DOCUMENT: &str = "a second document (Ansible reads one document per file)";
const AFTER_END: &str = "content after the document's end marker (`...`)";
const NO_CONSTRUCTOR: &str = "a tag Ansible's YAML loader has no constructor for \
     (it takes the YAML types' tags, !unsafe and !vault)";

/// The tags Ansible's loader constructs, as resolved (`!!` is the core
/// prefix): `PyYAML` 6.0.3's `SafeConstructor` and ansible-core 2.22.0's
/// `AnsibleInstrumentedConstructor` and `AnsibleConstructor`
/// (`ansible/_internal/_yaml/_constructor.py`, their
/// `_register_constructors`), checked with its `AnsibleLoader` on libyaml
/// 0.2.5 (docs/platform-notes/yaml-acceptance.md). Any other tag is
/// `construct_undefined`'s error, and a non-specific `!` is resolved as
/// if untagged.
const CONSTRUCTED: [&str; 17] = [
    "tag:yaml.org,2002:binary",
    "tag:yaml.org,2002:bool",
    "tag:yaml.org,2002:float",
    "tag:yaml.org,2002:int",
    "tag:yaml.org,2002:map",
    "tag:yaml.org,2002:null",
    "tag:yaml.org,2002:omap",
    "tag:yaml.org,2002:pairs",
    "tag:yaml.org,2002:python/dict",
    "tag:yaml.org,2002:python/unicode",
    "tag:yaml.org,2002:seq",
    "tag:yaml.org,2002:set",
    "tag:yaml.org,2002:str",
    "tag:yaml.org,2002:timestamp",
    "!unsafe",
    "!vault",
    "!vault-encrypted",
];

/// Whether Ansible's loader constructs a node tagged `tag`: saphyr-parser
/// resolves a tag as libyaml does (its handle replaced by the `%TAG`
/// prefix or the default one, escapes decoded), so the handle and suffix
/// together are libyaml's tag. Why not serde-saphyr 2.0.0's
/// `Options::reject_unsupported_tags`: its set is fixed, without
/// `!unsafe`, `!vault`, `!!omap`, `!!pairs` or `!!set`, and it reads with
/// granit-parser, not the stream this pass checks.
fn constructed_text(full: &str) -> bool {
    full == "!" || CONSTRUCTED.contains(&full)
}

impl Prepared {
    /// The mapping of a text read as written: every position maps to
    /// itself, and each scalar is as saphyr-parser gives it. It holds no
    /// text. For a receiver of [`prepare_into`], which sees the events
    /// before there is a prepared text.
    #[must_use]
    pub const fn identity() -> Self {
        Prepared {
            text: String::new(),
            pads: Vec::new(),
            before: Vec::new(),
            total: 0,
            removed: Vec::new(),
            depth: 0,
            self_alias: None,
            chars: 0,
            eof_break: false,
            top_scalar: None,
        }
    }

    /// The text for saphyr-parser.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Where the first alias inside its own anchor is, as a value: 1-based
    /// line and column in the text as written. Ansible's loader builds a
    /// structure that holds itself there, which saphyr's can't (it reads a
    /// bad value); a reader decides whether to refuse it.
    #[must_use]
    pub fn self_alias(&self) -> Option<(usize, usize)> {
        self.self_alias
    }

    /// How deep its collections nest, an alias counted as the collections
    /// it copies: at most [`MAX_DEPTH`]. Past [`SHALLOW`], what is built
    /// from it is handled through [`with_stack`].
    #[must_use]
    pub fn depth(&self) -> usize {
        self.depth
    }

    /// `marker`, a position in [`Prepared::text`], in the original text: a
    /// padded line's columns move left by its padding (a column inside
    /// the padding is the line's start), and the character index by all
    /// the padding before it, less what emptied lines above it lost.
    #[must_use]
    pub fn original(&self, marker: &Marker) -> Marker {
        let line = marker.line().saturating_sub(1);
        let pad = self.pads.get(line).copied().unwrap_or(0);
        let before = self.before.get(line).copied().unwrap_or(self.total);
        // One entry per line and the total after them, so every line the
        // parser names is in it.
        let removed = self.removed.get(line).copied().unwrap_or(0);
        let in_line = pad.min(marker.col());
        Marker::new(
            marker
                .index()
                .saturating_add(removed)
                .saturating_sub(before + in_line),
            marker.line(),
            marker.col() - in_line,
        )
    }

    /// The first document's events into `receiver`, as saphyr-parser's
    /// `Parser::load` gives them with `multi` off
    /// (<https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/struct.Parser.html#method.load>;
    /// [`prepare`] has refused a second document), each scalar's text as
    /// libyaml reads it (`Prepared::libyaml`). Spans are this text's:
    /// [`Prepared::original`] moves them into the file.
    ///
    /// # Errors
    ///
    /// saphyr-parser's syntax error, which [`prepare`] has already seen.
    pub fn load<'input, R: SpannedEventReceiver<'input>>(
        &'input self,
        receiver: &mut R,
    ) -> Result<(), ScanError> {
        Parser::new_from_str(&self.text).load(
            &mut Libyaml {
                prepared: self,
                receiver,
            },
            false,
        )
    }

    /// The first document's events as saphyr-parser gives them, for a
    /// receiver that looks at each before handing it on through
    /// [`Prepared::libyaml`] (config's duplicate-key check and its loader
    /// in one pass).
    ///
    /// # Errors
    ///
    /// As [`Prepared::load`].
    pub fn load_raw<'input, R: SpannedEventReceiver<'input>>(
        &'input self,
        receiver: &mut R,
    ) -> Result<(), ScanError> {
        Parser::new_from_str(&self.text).load(receiver, false)
    }

    /// `event`, at `span` in this text, with a scalar's text as libyaml
    /// reads it. One case differs: a block scalar at the end of a text
    /// with no final line break. libyaml 0.2.5 and sb-go's yaml.v3
    /// (go.yaml.in/yaml/v3 v3.0.5, `yaml_parser_scan_block_scalar` in
    /// `scannerc.go`: "Chomp the tail" adds only the line break it read,
    /// <https://github.com/yaml/go-yaml/blob/v3.0.5/scannerc.go>) keep no
    /// line break there; saphyr-parser 0.4.1's `scan_block_scalar` ends a
    /// last content line with one, keeps one more for a `|+` scalar whose
    /// last line is blank at the content's indentation, and its own case
    /// for a scalar with no content line adds one to a `|+` scalar whose
    /// only line is blank. The pass decides from the text whether it did
    /// ([`added_break`]); the scalar is then the one whose span reaches
    /// the text's end, and that break goes. Why not saphyr's own: neither
    /// it, 0.3.4, 0.4.1, nor granit-parser 2.0.0 has an option for it.
    /// Checked against libyaml through `PyYAML` 6.0.3 and against yaml.v3
    /// 3.0.5 (the platform note).
    #[must_use]
    pub fn libyaml<'input>(&self, event: Event<'input>, span: &Span) -> Event<'input> {
        // The top-level scalar a comment ended, the document's only scalar
        // (no collection holds it): libyaml's value, where saphyr reads on
        // over the emptied comment lines. Not found by its span: saphyr
        // starts it where it ends when `...` follows.
        if let Some(value) = &self.top_scalar
            && let Event::Scalar(
                _,
                style @ (ScalarStyle::Literal | ScalarStyle::Folded),
                anchor,
                tag,
            ) = event
        {
            return Event::Scalar(value.clone().into(), style, anchor, tag);
        }
        match event {
            Event::Scalar(
                text,
                style @ (ScalarStyle::Literal | ScalarStyle::Folded),
                anchor,
                tag,
            ) if self.eof_break && span.end.index() == self.chars && text.ends_with('\n') => {
                let mut text = text.into_owned();
                text.pop();
                Event::Scalar(text.into(), style, anchor, tag)
            }
            event => event,
        }
    }
}

/// A receiver that hands each event on as [`Prepared::libyaml`] reads it.
struct Libyaml<'a, R> {
    prepared: &'a Prepared,
    receiver: &'a mut R,
}

impl<'input, R: SpannedEventReceiver<'input>> SpannedEventReceiver<'input> for Libyaml<'_, R> {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let event = self.prepared.libyaml(event, &span);
        self.receiver.on_event(event, span);
    }
}

/// What the scanner is in when a line ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Within {
    /// Block or flow context, between tokens.
    Tokens,
    /// A plain scalar that may go on on the next line, whose continuation
    /// can't hold a tab left of `indent` (libyaml's plain indentation:
    /// the block indentation plus one).
    Plain { indent: usize },
    /// A quoted scalar that goes on on the next line.
    Quoted { double: bool },
    /// A block scalar's content, under a block collection indented
    /// `parent` (none at the top), its content indentation known once a
    /// line sets it (or its header's indentation indicator); whether a
    /// content line has come; its header's chomping indicator and line
    /// number.
    BlockScalar {
        parent: Option<usize>,
        indent: Option<usize>,
        seen: bool,
        chomp: Chomp,
        header: usize,
    },
}

/// A block scalar's chomping indicator: none (clip), `+` or `-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chomp {
    Clip,
    Keep,
    Strip,
}

/// The scanner's state across lines.
struct Scan {
    within: Within,
    /// Block indentation columns, innermost last (libyaml's `indents`;
    /// empty is its -1).
    indents: Vec<usize>,
    /// Open flow collections.
    flow: usize,
    /// The column where the outermost construct still open at the line's
    /// end (a flow collection or a quoted scalar) started.
    open: usize,
    /// Whether a simple key may start here (libyaml's
    /// `simple_key_allowed`): where it may, in block context, a tab can't
    /// separate tokens.
    key_allowed: bool,
    /// Where a possible simple key on this line starts.
    key: Option<usize>,
    /// The possible keys of the flow levels around this one, each with
    /// its level's pending `?`.
    outer: Vec<(Option<usize>, bool)>,
    /// The columns of the `?`s in block context whose `:` hasn't come,
    /// innermost last.
    questions: Vec<usize>,
    /// A `?` in this flow level whose `:` hasn't come.
    flow_question: bool,
    /// A document has started (`---`) or has content.
    started: bool,
    /// Each anchor defined so far, where (1-based line and column).
    anchors: std::collections::HashMap<String, (usize, usize)>,
    /// A top-level block scalar ended at a comment (`top_scalar_ends`):
    /// its value. Only comments, blank lines and an end marker may follow
    /// in the document.
    top_scalar: Option<String>,
}

impl Scan {
    /// The block indentation: none at the top (libyaml's -1).
    fn indent(&self) -> Option<usize> {
        self.indents.last().copied()
    }

    /// The column a plain scalar's continuation can't hold a tab left of
    /// (libyaml's `parser->indent + 1`).
    fn plain_indent(&self) -> usize {
        self.indent().map_or(0, |col| col + 1)
    }

    /// A block collection starting at `col` (libyaml's `roll_indent`).
    fn roll(&mut self, col: usize) {
        if self.flow == 0 && self.indents.last().is_none_or(|&top| top < col) {
            self.indents.push(col);
        }
    }

    /// A node starts at `col`: a possible simple key, if one may start
    /// here and none has on this line (libyaml's `save_simple_key`); no
    /// other may follow it.
    fn node(&mut self, col: usize) {
        if self.key_allowed && self.key.is_none() {
            self.key = Some(col);
        }
        self.key_allowed = false;
    }

    /// The `?`s right of `col` are answered or abandoned: a token at `col`
    /// is outside their entries.
    fn close_questions(&mut self, col: usize) {
        while self.questions.last().is_some_and(|&top| top >= col) {
            self.questions.pop();
        }
    }

    /// A token at `col`, in block context, closes the deeper block
    /// collections (`unroll_indent`).
    fn unroll(&mut self, col: usize) {
        while self.indents.last().is_some_and(|&top| top > col) {
            self.indents.pop();
        }
    }
}

fn blank(c: Option<&char>) -> bool {
    matches!(c, None | Some(' ' | '\t'))
}

fn flow_indicator(c: char) -> bool {
    matches!(c, ',' | '[' | ']' | '{' | '}')
}

/// A `---` or `...` at column 0, followed by white space or the end.
fn document_marker(line: &[char]) -> Option<char> {
    match line {
        [a, b, c, rest @ ..] if a == b && b == c && matches!(a, '-' | '.') => {
            blank(rest.first()).then_some(*a)
        }
        _ => None,
    }
}

/// A receiver the first parser pass feeds, until a collection nests past
/// [`SHALLOW`]. Why `dyn`: the pass is about 170 instructions a byte and
/// is compiled once this way, not once for each reader.
type Feed<'r, 'input> = Option<&'r mut (dyn SpannedEventReceiver<'input> + 'r)>;

/// `text` prepared for saphyr-parser, or the first thing Ansible's loader
/// refuses in it: as it is when saphyr reads its first document already,
/// else padded and with tabs after a key's colon made spaces.
///
/// # Errors
///
/// A [`Refusal`] naming its line and column: a NEL, LS or PS, a tab or a
/// `:` libyaml refuses, a document end marker with no document, a
/// second document or content after the first one's end, nesting
/// deeper than [`MAX_DEPTH`], saphyr-parser's own syntax error, or a tag
/// Ansible's loader has no constructor for.
pub fn prepare(text: &str) -> Result<Prepared, Refusal> {
    first_pass(text, None).map(|(prepared, _)| prepared)
}

/// [`prepare`] that also feeds `receiver` the events of the parser pass it
/// makes over `text` as written, and hands it back when those are the
/// document's events as [`Prepared::load_raw`] would give them, and the
/// stream's end after them: one parse in place of two. Positions are the file's, and [`Prepared::identity`]
/// maps them. No receiver comes back, and the caller loads the
/// [`Prepared`] through [`with_stack`], for a text that was rewritten, one
/// ending in a block scalar whose last line break goes
/// ([`Prepared::libyaml`]), and one nested deeper than [`SHALLOW`], an
/// alias's copy counted.
///
/// # Errors
///
/// As [`prepare`], whatever `receiver` has seen by then.
pub fn prepare_into<'input, R: SpannedEventReceiver<'input>>(
    text: &'input str,
    mut receiver: R,
) -> Result<(Prepared, Option<R>), Refusal> {
    let (prepared, whole) = first_pass(text, Some(&mut receiver))?;
    Ok((prepared, whole.then_some(receiver)))
}

/// [`prepare_into`]'s pass, and whether `receiver` saw the document whole,
/// as it is to be read.
fn first_pass<'input>(
    text: &'input str,
    mut receiver: Feed<'_, 'input>,
) -> Result<(Prepared, bool), Refusal> {
    characters(text)?;
    // Positions in the text as written, which map to themselves (only
    // the mapping is read, never its text).
    let as_is = Prepared::identity();
    // One parser pass over the text as written: whether its first
    // document reads, and its whole stream, used when that text is.
    let (parses, streamed) = read_as_written(text, &as_is, &mut receiver);
    // The scan runs either way (it refuses what libyaml refuses); its
    // rewritten text is built only when saphyr can't read the original.
    let mut rewritten = rewrite(text, !parses)?;
    // A top-level block scalar ended at a comment: saphyr reads the
    // comment as content, so its text is the rewritten one either way.
    let blanked = rewritten.top_scalar.is_some();
    if parses && blanked {
        rewritten = rewrite(text, true)?;
    }
    let mut prepared = if parses && !blanked {
        let streamed = streamed.map_err(|stop| stop.refusal(&as_is))?;
        if rewritten.eof_break {
            receiver = None;
        }
        Prepared {
            text: text.to_string(),
            eof_break: rewritten.eof_break,
            depth: streamed.depth,
            self_alias: streamed.self_alias,
            ..as_is
        }
    } else {
        receiver = None;
        let streamed = stream(&rewritten)?;
        rewritten.depth = streamed.depth;
        rewritten.self_alias = streamed.self_alias;
        rewritten
    };
    if prepared.eof_break {
        prepared.chars = prepared.text.chars().count();
    }
    Ok((prepared, receiver.is_some()))
}

/// `f`, run where a tree `depth` levels deep can be built, walked and
/// dropped: on the caller's stack up to [`SHALLOW`], else on a thread with
/// a stack for [`MAX_DEPTH`] (`Builder::stack_size` and `spawn_scoped`:
/// <https://doc.rust-lang.org/std/thread/struct.Builder.html#method.spawn_scoped>).
/// A panic in `f` goes on in the caller.
///
/// # Errors
///
/// The thread couldn't be started (the system's thread or memory limits).
pub fn with_stack<T: Send>(depth: usize, f: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    if depth <= SHALLOW {
        return Ok(f());
    }
    std::thread::scope(|scope| {
        // The caller's span goes along (`crate::spawn`).
        let builder = std::thread::Builder::new()
            .name("sb-yaml".to_string())
            .stack_size(DEEP_STACK);
        let handle = crate::spawn::scoped_thread(builder, scope, f)?;
        Ok(handle
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

/// The first character in `text` that libyaml's reader refuses or reads
/// as saphyr doesn't. Its reader refuses control characters but tab and
/// the line breaks, and U+FFFE and U+FFFF ("control characters are not
/// allowed", `yaml_parser_update_buffer` in `reader.c`). NEL, LS and PS
/// are line breaks to libyaml (`IS_BREAK` in `yaml_private.h`:
/// <https://github.com/yaml/libyaml/blob/0.2.5/src/yaml_private.h>) and
/// text to saphyr: wherever one sits, a value or the structure around it
/// reads differently. A byte order mark (U+FEFF) is refused past the
/// stream's first character (decision 38): libyaml's reader drops only
/// that one (`yaml_parser_determine_encoding`), its scanner skips one at
/// a line's start but counts it as a column (`yaml_parser_scan_to_next_token`
/// in `scanner.c`), and elsewhere it is text. The pre-pass dropped only
/// the first and saphyr reads the others its own way, so some files
/// libyaml refuses read (the corpus's `bom-*` cases); one rule refuses
/// them all, the few libyaml reads as saphyr does too. Escaped in a double-quoted scalar each is
/// text to both. The message names the code point, never the text around
/// it; the stream's own mark is no column.
fn characters(text: &str) -> Result<(), Refusal> {
    let mark = text
        .strip_prefix('\u{feff}')
        .map_or(0, |_| '\u{feff}'.len_utf8());
    let Some(at) = refused_at(&text.as_bytes()[mark..]).map(|at| at + mark) else {
        return Ok(());
    };
    let before = &text[..at];
    let mut line = 1;
    let mut start = mark;
    for (i, c) in before.char_indices() {
        // `\r\n` is one break: its `\n` starts the line again.
        if c == '\n' || (c == '\r' && !before[i + 1..].starts_with('\n')) {
            line += 1;
            start = i + 1;
        } else if c == '\r' {
            start = i + 1;
        }
    }
    let found = text[at..].chars().next().unwrap_or_default();
    let code = u32::from(found);
    let name = match found {
        '\u{85}' => "NEL",
        '\u{2028}' => "LS",
        '\u{2029}' => "PS",
        _ => "",
    };
    let message = if found == '\u{feff}' {
        "U+FEFF, a byte order mark, is allowed only as the file's first character \
         (remove it, or in a double-quoted string write it as \\ufeff)"
            .to_string()
    } else if name.is_empty() {
        format!(
            "U+{code:04X}, a control character Ansible's YAML parser refuses \
             (in a double-quoted string, write it as \\u{code:04x})"
        )
    } else {
        format!(
            "U+{code:04X} ({name}) is a line break to Ansible's YAML parser and not to sb's \
             (in a double-quoted string, write it as \\u{code:04x})"
        )
    };
    Err(Refusal {
        line,
        column: before[start..].chars().count() + 1,
        message,
        kind: Refused::Syntax,
    })
}

/// Where the first character [`characters`] refuses starts in `bytes`,
/// valid UTF-8: a control character but tab and the line breaks (U+0000
/// to U+0008, U+000B, U+000C, U+000E to U+001F, U+007F to U+009F), LS,
/// PS, U+FEFF, U+FFFE or U+FFFF. Read by their UTF-8 bytes, where a
/// lead byte can only start a character: about 13 instructions a byte
/// fewer than `str::find` over decoded characters (the performance pass,
/// 2026-11-20), the same answer (a test compares them).
fn refused_at(bytes: &[u8]) -> Option<usize> {
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);
    bytes.iter().enumerate().position(|(i, &b)| match b {
        b'\t' | b'\n' | b'\r' => false,
        0..=0x1f | 0x7f => true,
        // U+0080 to U+009F.
        0xc2 => (0x80..=0x9f).contains(&at(i + 1)),
        // U+2028, U+2029.
        0xe2 => at(i + 1) == 0x80 && matches!(at(i + 2), 0xa8 | 0xa9),
        // U+FEFF; U+FFFE, U+FFFF.
        0xef => matches!((at(i + 1), at(i + 2)), (0xbb, 0xbf) | (0xbf, 0xbe | 0xbf)),
        _ => false,
    })
}

/// The prepared text's whole stream, as saphyr-parser reads it: its
/// depth (an alias counted as the height of its anchor's collection, which
/// the loader copies) and its first alias inside its own anchor, or what
/// Ansible's loader refuses: a second document, a collection as a
/// mapping key, nesting past [`MAX_DEPTH`], a syntax error, or a tag its
/// constructor doesn't know ([`CONSTRUCTED`];
/// the first in the file, where `PyYAML` names the first it constructs,
/// which for two in different collections may be another).
///
/// Why not saphyr's own limits: saphyr-parser 0.3.3 has no depth or document option (only its `u8` flow level), and
/// `YamlLoader::alias_limit` counts nodes, not depth; serde-saphyr's
/// `check_yaml_budget` scans with another parser (granit-parser), counts
/// no alias heights and knows nothing of the pre-pass's positions.
fn stream(prepared: &Prepared) -> Result<Streamed, Refusal> {
    let mut parser = Parser::new_from_str(prepared.text());
    stream_of(prepared, &mut parser, &mut First::default(), &mut None)
        .map_err(|stop| stop.refusal(prepared))
}

/// The anchors [`stream_of`] has met, by saphyr-parser's id (one for each
/// anchor definition, from 1; 0 is none).
#[derive(Default)]
struct Anchors {
    /// Each ended anchor's height: 0 for a scalar's, which isn't listed.
    heights: std::collections::HashMap<usize, usize>,
    /// The anchors of the collections still open, so that an alias
    /// needn't scan them.
    open: std::collections::HashSet<usize>,
}

impl Anchors {
    /// A collection anchored `anchor` starts.
    fn opened(&mut self, anchor: usize) {
        if anchor != 0 {
            self.open.insert(anchor);
        }
    }

    /// A collection anchored `anchor` ends, `height` tall.
    fn ended(&mut self, anchor: usize, height: usize) {
        if anchor != 0 {
            self.open.remove(&anchor);
            self.heights.insert(anchor, height);
        }
    }

    /// An alias to `anchor`: its anchor's height, and whether its
    /// collection is still open.
    fn of(&self, anchor: usize) -> (usize, bool) {
        let height = self.heights.get(&anchor).copied().unwrap_or(0);
        (height, self.open.contains(&anchor))
    }
}

/// What [`stream_of`] found in a stream it doesn't refuse.
#[derive(Debug, PartialEq, Eq)]
struct Streamed {
    /// How deep its collections nest, aliases counted as what they copy.
    depth: usize,
    /// The first alias inside its own anchor, as a value
    /// ([`Prepared::self_alias`]).
    self_alias: Option<(usize, usize)>,
}

/// A refusal at `marker`, a position in `prepared`'s text.
fn refusal_at(prepared: &Prepared, marker: &Marker, message: &str) -> Refusal {
    let marker = prepared.original(marker);
    Refusal {
        line: marker.line(),
        column: marker.col() + 1,
        message: message.to_string(),
        kind: Refused::Syntax,
    }
}

/// Where [`stream_of`] stopped: saphyr's syntax error, its refusal made
/// only when it is used ([`Stop::refusal`]), or a refusal of the walk's.
enum Stop {
    Syntax(ScanError),
    Refused(Refusal),
}

impl Stop {
    fn refusal(self, prepared: &Prepared) -> Refusal {
        match self {
            Stop::Syntax(err) => refusal_at(prepared, err.marker(), err.info()),
            Stop::Refused(refusal) => refusal,
        }
    }
}

/// Whether the first document (or the stream) has ended, and whether an
/// error came before that, as [`stream_of`] reads the events.
#[derive(Default)]
struct First {
    ended: bool,
    failed: bool,
}

/// Push a newly opened mapping or sequence onto `open`, checking key and
/// depth limits and dropping `receiver` once deeper than [`SHALLOW`].
fn open_collection(
    prepared: &Prepared,
    open: &mut Vec<Open>,
    anchors: &mut Anchors,
    start: constructor::Start,
    as_key: bool,
    (anchor, mapping, at): (usize, bool, Marker),
    receiver: &mut Feed<'_, '_>,
) -> Result<(), Stop> {
    if as_key {
        return Err(Stop::Refused(refusal_at(prepared, &at, COLLECTION_KEY)));
    }
    anchors.opened(anchor);
    open.push(Open {
        anchor,
        tallest: 0,
        key_next: mapping.then_some(true),
        start: at,
        keys: 0,
        item_of: start.item_of.filter(|_| mapping),
        merge_value: false,
        items: start.items,
        of_mappings: true,
    });
    if open.len() > MAX_DEPTH {
        return Err(Stop::Refused(refusal_at(prepared, &at, &too_deep())));
    }
    if open.len() > SHALLOW {
        // What it built is still shallow; the rest is for `with_stack`.
        *receiver = None;
    }
    Ok(())
}

/// [`stream`] over `parser`'s events on `prepared`'s text (or on a text
/// whose positions `prepared` maps as they are), noting in `first` how
/// far the first document read.
fn stream_of<'input>(
    prepared: &Prepared,
    parser: &mut Parser<'input, StrInput<'input>>,
    first: &mut First,
    receiver: &mut Feed<'_, 'input>,
) -> Result<Streamed, Stop> {
    let at = |marker: &Marker, message: &str| Stop::Refused(refusal_at(prepared, marker, message));
    let mut open: Vec<Open> = Vec::new();
    let mut anchors = Anchors::default();
    let mut constructor = Constructor::default();
    let mut documents = 0;
    let mut deepest = 0;
    let mut self_alias = None;
    let mut top_scalars = 0;
    for event in parser {
        let (event, span) = match event {
            Ok(event) => event,
            Err(err) => {
                first.failed = !first.ended;
                return Err(Stop::Syntax(err));
            }
        };
        if prepared.top_scalar.is_some()
            && documents == 1
            && !only_top_scalar(&event, &mut top_scalars)
        {
            return Err(at(&span.start, AFTER_TOP_SCALAR));
        }
        let as_key = open
            .last()
            .is_some_and(|parent| parent.key_next == Some(true));
        let start = constructor.starts(&event, span.start, &mut open, as_key);
        let height = match &event {
            Event::DocumentStart(explicit) => {
                documents += 1;
                if documents > 1 {
                    let msg = if *explicit {
                        SECOND_DOCUMENT
                    } else {
                        AFTER_END
                    };
                    return Err(at(&span.start, msg));
                }
                None
            }
            Event::MappingStart(anchor, _) | Event::SequenceStart(anchor, _) => {
                let mapping = matches!(event, Event::MappingStart(..));
                open_collection(
                    prepared,
                    &mut open,
                    &mut anchors,
                    start,
                    as_key,
                    (*anchor, mapping, span.start),
                    receiver,
                )?;
                deepest = deepest.max(open.len());
                None
            }
            Event::MappingEnd | Event::SequenceEnd => open.pop().map(|ended| {
                constructor.ends(&ended);
                anchors.ended(ended.anchor, ended.tallest + 1);
                ended.tallest + 1
            }),
            Event::Alias(anchor) => {
                let (height, open_now) = anchors.of(*anchor);
                let inside = alias(prepared, open.len(), open_now, height, as_key, &span.start)?;
                self_alias = self_alias.or(inside);
                deepest = deepest.max(open.len() + height);
                if open.len() + height > SHALLOW {
                    *receiver = None;
                }
                Some(height)
            }
            Event::Scalar(..) => Some(0),
            Event::DocumentEnd | Event::StreamEnd => {
                first.ended = true;
                None
            }
            _ => None,
        };
        if let Some(recv) = receiver.as_mut() {
            recv.on_event(event, span);
        }
        if let (Some(height), Some(parent)) = (height, open.last_mut()) {
            parent.tallest = parent.tallest.max(height);
            parent.key_next = parent.key_next.map(|key| !key);
            parent.merge_value &= parent.key_next == Some(false);
        }
    }
    constructor.refused.map_or(
        Ok(Streamed {
            depth: deepest,
            self_alias,
        }),
        |(marker, message, kind)| {
            Err(Stop::Refused(Refusal {
                kind,
                ..refusal_at(prepared, &marker, &message)
            }))
        },
    )
}

/// An alias at `start`, `depth` collections deep, to an anchor whose
/// collection is `height` tall once ended, or still open (`inside`):
/// refused as a mapping key when it names a collection (one still open
/// included) or past [`MAX_DEPTH`]; else where it is (1-based, in the
/// text as written) when it is inside its own anchor.
fn alias(
    prepared: &Prepared,
    depth: usize,
    inside: bool,
    height: usize,
    as_key: bool,
    start: &Marker,
) -> Result<Option<(usize, usize)>, Stop> {
    let at = |message: &str| Stop::Refused(refusal_at(prepared, start, message));
    if as_key && (height > 0 || inside) {
        return Err(at(COLLECTION_KEY));
    }
    if depth + height > MAX_DEPTH {
        return Err(at(&too_deep()));
    }
    Ok(inside.then(|| {
        let marker = prepared.original(start);
        (marker.line(), marker.col() + 1)
    }))
}

/// Whether `event`, in a first document whose top-level scalar a comment
/// ended, is that one scalar with only blank lines (`top_scalars` counts
/// the block scalars so far), or no node.
fn only_top_scalar(event: &Event<'_>, top_scalars: &mut usize) -> bool {
    match event {
        Event::Scalar(text, ScalarStyle::Literal | ScalarStyle::Folded, ..) => {
            *top_scalars += 1;
            *top_scalars == 1 && text.chars().all(|c| c == '\n' || c == ' ')
        }
        Event::MappingStart(..)
        | Event::SequenceStart(..)
        | Event::Scalar(..)
        | Event::Alias(_) => false,
        _ => true,
    }
}

fn too_deep() -> String {
    format!("nested deeper than {MAX_DEPTH} levels")
}

/// `text` as written, in one parser pass: whether saphyr-parser reads its
/// first document without an error (as `Parser::load` with `multi` off
/// would:
/// <https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/struct.Parser.html#method.load>),
/// and its [`stream`], `as_is` mapping its positions as they are. A
/// refusal inside the first document ended the stream early: the rest of
/// that document is read for the first answer, as far as a pass of its
/// own would have read it, so no file is read further than by the two
/// passes this replaces, but for what follows a first document's end
/// when the rewritten text is used after all (a blanked top-level
/// scalar; the next document's start at most). The performance pass,
/// 2026-11-20: one parser pass is about 170 instructions per byte.
fn read_as_written<'input>(
    text: &'input str,
    as_is: &Prepared,
    receiver: &mut Feed<'_, 'input>,
) -> (bool, Result<Streamed, Stop>) {
    let mut parser = Parser::new_from_str(text);
    let mut first = First::default();
    let streamed = stream_of(as_is, &mut parser, &mut first, receiver);
    while !(first.ended || first.failed) {
        match parser.next() {
            None => break,
            Some(Ok((Event::DocumentEnd | Event::StreamEnd, _))) => first.ended = true,
            Some(Err(_)) => first.failed = true,
            Some(Ok(_)) => {}
        }
    }
    (!first.failed, streamed)
}

/// The pass itself: `text` padded and with tabs after a key's colon made
/// spaces, or the first tab libyaml refuses. Without `build`, only the
/// scan runs: the text and its padding are left empty, and only its
/// refusals and `eof_break` count.
fn rewrite(text: &str, build: bool) -> Result<Prepared, Refusal> {
    let mut scan = Scan {
        within: Within::Tokens,
        indents: Vec::new(),
        flow: 0,
        open: 0,
        key_allowed: true,
        key: None,
        outer: Vec::new(),
        questions: Vec::new(),
        flow_question: false,
        started: false,
        anchors: std::collections::HashMap::new(),
        top_scalar: None,
    };
    let mut out = String::with_capacity(if build { text.len() } else { 0 });
    let mut pads = Vec::new();
    let mut before = Vec::new();
    let mut total = 0;
    let mut removed = Vec::new();
    let mut gone = 0;
    let mut done = false;
    // The first document ended at a `...` line.
    let mut after_end = false;
    let mut eof_break = false;
    let mut chars = Vec::new();
    for (index, (line, end)) in lines(text).enumerate() {
        if build {
            before.push(total);
            removed.push(gone);
        }
        chars.clear();
        chars.extend(line.chars());
        // A byte order mark starts the stream, not a column (libyaml's
        // reader drops it).
        let bom = index == 0 && chars.first() == Some(&'\u{feff}');
        if bom {
            chars.remove(0);
        }
        let mut pad = 0;
        let mut emptied = false;
        if !done {
            match scan_line(&mut scan, &mut chars, index + 1)? {
                Line::Pad(n) => pad = n,
                Line::Blank => {
                    gone += chars.len();
                    chars.clear();
                    emptied = true;
                }
                Line::Done => {
                    done = true;
                    after_end = document_marker(&chars) == Some('.');
                }
            }
        } else if document_marker(&chars) == Some('-') {
            // A second document: refused whole, after this pass.
            after_end = false;
        } else if after_end {
            // Between documents a line's white space is block context's:
            // libyaml takes no tab in it.
            let first = chars.iter().position(|&c| c != ' ' && c != '\t');
            if let Some(tab) = chars[..first.unwrap_or(chars.len())]
                .iter()
                .position(|&c| c == '\t')
            {
                return Err(refuse(index + 1, tab, TAB_INDENT));
            }
        }
        if total + pad > PAD_BUDGET {
            pad = 0;
        }
        total += pad;
        // Only the last line has no break.
        eof_break = !done && end.is_empty() && added_break(&scan, &chars, index + 1);
        if build {
            pads.push(pad);
            if bom {
                out.push('\u{feff}');
            }
            // A lone `\r` before an emptied line ending in `\n` would make
            // one break of two: it becomes a `\n`, the count unchanged.
            if emptied && end.starts_with('\n') && out.ends_with('\r') {
                out.pop();
                out.push('\n');
            }
            out.extend(std::iter::repeat_n(' ', pad));
            out.extend(chars.iter().copied());
            out.push_str(end);
        }
    }
    // Past the last line, all that was taken out; nothing taken out, no
    // list to keep.
    if gone == 0 {
        removed = Vec::new();
    } else {
        removed.push(gone);
    }
    Ok(Prepared {
        text: out,
        pads,
        before,
        total,
        removed,
        depth: 0,
        self_alias: None,
        chars: 0,
        eof_break,
        top_scalar: scan.top_scalar,
    })
}

/// `text`'s lines, each with its line break (YAML's: `\r\n`, `\r` or
/// `\n`; none at the end), one at a time. Why not std's `str::lines`: it
/// drops the break and doesn't break at a lone `\r`, which saphyr counts
/// as a line.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let (line, end) = match rest.find(['\n', '\r']) {
            Some(at) => {
                let width = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
                (&rest[..at], &rest[at..at + width])
            }
            None => (rest, ""),
        };
        rest = &rest[line.len() + end.len()..];
        Some((line, end))
    })
}

/// What became of a line.
enum Line {
    /// Padded with this many spaces (0: as it was; block scalar content
    /// always is).
    Pad(usize),
    /// The first document has ended here: this line and the rest are
    /// copied as they are.
    Done,
    /// Emptied, its line break kept: a comment after a top-level block
    /// scalar that libyaml has ended and saphyr would read on
    /// (`top_scalar_ends`).
    Blank,
}

fn refuse(line: usize, col: usize, message: &str) -> Refusal {
    Refusal {
        line,
        column: col + 1,
        message: message.to_string(),
        kind: Refused::Syntax,
    }
}

/// Scans `chars`, line `number`, turning a tab after a colon into a space;
/// says how much to pad it.
fn scan_line(scan: &mut Scan, chars: &mut [char], number: usize) -> Result<Line, Refusal> {
    let first = chars
        .iter()
        .position(|&c| c != ' ' && c != '\t')
        .unwrap_or(chars.len());
    let content = first < chars.len();
    scan.key = None;
    // A possible key lasts one line, in every flow level (libyaml's
    // `yaml_parser_stale_simple_keys`).
    for (key, _) in &mut scan.outer {
        *key = None;
    }
    if scan.top_scalar.is_some() {
        return after_top_scalar(chars, first, number);
    }
    if let Within::BlockScalar { parent, indent, .. } = scan.within
        && block_scalar_line(scan, chars, parent, indent, number)?
    {
        // The comment that ended a top-level scalar goes too.
        return Ok(if scan.top_scalar.is_some() {
            Line::Blank
        } else {
            Line::Pad(0)
        });
    }
    if document_marker(chars).is_some() && (scan.flow > 0 || scan.within != Within::Tokens) {
        // A marker ends a plain scalar's document; inside a quoted scalar
        // or flow collection both parsers refuse it.
        return Ok(Line::Done);
    }
    let mut pad = 0;
    let continuing = scan.flow > 0 || matches!(scan.within, Within::Quoted { .. });
    if let Within::Plain { indent } = scan.within {
        if let Some(tab) = chars[..first].iter().position(|&c| c == '\t')
            && tab < indent
        {
            return Err(refuse(number, tab, TAB_INDENT));
        }
        if content && (chars[first] == '#' || (scan.flow == 0 && first < indent)) {
            scan.within = Within::Tokens;
            scan.key_allowed = true;
        }
    } else if scan.flow == 0 && scan.within == Within::Tokens {
        if let Some(tab) = chars[..first].iter().position(|&c| c == '\t') {
            return Err(refuse(number, tab, TAB_INDENT));
        }
        scan.key_allowed = true;
    }
    if continuing {
        // A continuation line's leading white space is separation, no part
        // of the value (YAML 1.2, 7.3), and saphyr refuses tabs in it.
        chars[..first].fill(' ');
    }
    if continuing && content {
        // A directive line in a flow collection is refused by both; a
        // quoted scalar can hold one.
        let directive = first == 0 && chars[0] == '%' && scan.within == Within::Tokens;
        if !directive && first <= scan.open {
            pad = scan.open + 1 - first;
        }
    }
    let mut at = first;
    if let Within::Quoted { double } = scan.within {
        match quoted_end(chars, at, double) {
            Some(end) => {
                scan.within = Within::Tokens;
                scan.key_allowed = false;
                at = end;
            }
            None => return Ok(Line::Pad(pad)),
        }
    } else if let Within::Plain { .. } = scan.within {
        // The plain scalar goes on: the rest of it is on this line.
        let end = plain_end(scan, chars, at);
        flow_plain_colon(scan, chars, at, end, number)?;
        at = end;
        if at >= chars.len() {
            return Ok(Line::Pad(pad));
        }
        scan.within = Within::Tokens;
    } else if content && scan.flow == 0 {
        if first == 0 {
            if chars[0] == '%' && !scan.started {
                directive(chars, number)?;
                return Ok(Line::Pad(0));
            }
            match document_marker(chars) {
                Some('-') if !scan.started => {
                    scan.started = true;
                    scan.indents.clear();
                    scan.key_allowed = false;
                    at = 3;
                }
                // libyaml's parser wants a node before an end marker.
                Some('.') if !scan.started => return Err(refuse(number, 0, LONE_END)),
                Some(_) => return Ok(Line::Done),
                None => {}
            }
        }
        // A comment is no token: it closes no collection.
        if chars.get(at) != Some(&'#') {
            scan.unroll(at);
        }
    }
    tokens(scan, chars, at, number)?;
    Ok(Line::Pad(pad))
}

/// A line, `number`, after the top-level scalar a comment ended
/// (`top_scalar_ends`), as libyaml reads it: a comment or blank line is
/// emptied (saphyr would read it as the scalar's content), `...` ends the
/// document, `---` starts a second one, and anything else is a second
/// node. A tab in its leading white space is refused there: libyaml is
/// back in block context. `first` is its first character that isn't
/// white space.
fn after_top_scalar(chars: &[char], first: usize, number: usize) -> Result<Line, Refusal> {
    if let Some(tab) = chars[..first].iter().position(|&c| c == '\t') {
        return Err(refuse(number, tab, TAB_INDENT));
    }
    match document_marker(chars) {
        Some('-') => Err(refuse(number, 0, SECOND_DOCUMENT)),
        Some(_) => Ok(Line::Done),
        None if chars.get(first).is_some_and(|&c| c != '#') => {
            Err(refuse(number, first, AFTER_TOP_SCALAR))
        }
        None => Ok(Line::Blank),
    }
}

/// A line under a block scalar's header, on line `number`: whether it is
/// the scalar's content (copied as it is). A line left of the content
/// ends the scalar and starts tokens in block context.
fn block_scalar_line(
    scan: &mut Scan,
    chars: &[char],
    parent: Option<usize>,
    indent: Option<usize>,
    number: usize,
) -> Result<bool, Refusal> {
    let spaces = chars.iter().take_while(|&&c| c == ' ').count();
    let content = chars.iter().any(|&c| c != ' ' && c != '\t');
    let tab = chars.get(spaces) == Some(&'\t');
    // The least content indentation: one past the parent's. At the top,
    // column 0 is content to saphyr; libyaml says 1, and ends the scalar
    // there, so content at column 0 is refused.
    let least = parent.map_or(0, |col| col + 1);
    match indent {
        Some(n) if spaces >= n => {
            // A line past the indentation is content, spaces or not
            // (saphyr's and libyaml's content loop starts at the column).
            if chars.len() > n
                && let Within::BlockScalar { seen, .. } = &mut scan.within
            {
                *seen = true;
            }
            return Ok(true);
        }
        _ if tab => return Err(refuse(number, spaces, TAB_BLOCK_SCALAR)),
        _ if !content => return Ok(true),
        // A `---` there starts a second document in libyaml, where saphyr
        // reads it as the scalar's content.
        None if parent.is_none() && document_marker(chars) == Some('-') => {
            return Err(refuse(number, 0, SECOND_DOCUMENT));
        }
        None if parent.is_none() && spaces == 0 && chars[0] == '#' => {
            top_scalar_ends(scan, number);
            return Ok(true);
        }
        None if parent.is_none()
            && spaces == 0
            && chars[0] != '#'
            && document_marker(chars).is_none() =>
        {
            return Err(refuse(number, 0, TOP_BLOCK_SCALAR));
        }
        // An end marker ends the scalar (saphyr ends it there too): what
        // follows is between documents.
        None if parent.is_none() && document_marker(chars) == Some('.') => {
            scan.within = Within::Tokens;
        }
        None if spaces >= least => {
            if let Within::BlockScalar { indent, seen, .. } = &mut scan.within {
                *indent = Some(spaces);
                *seen = true;
            }
            return Ok(true);
        }
        _ => scan.within = Within::Tokens,
    }
    scan.key_allowed = true;
    Ok(false)
}

/// A comment at column 0 under a top-level block scalar with no content
/// yet, on line `number`: libyaml's least indentation at the top is 1, so
/// the comment ends the scalar there, which then holds the blank lines
/// above it, kept only by `+` (libyaml 0.2.5, `yaml_parser_scan_block_scalar`
/// in `src/scanner.c`; checked through `PyYAML` 6.0.3 on the corpus).
/// saphyr's least indentation there is 0, so the comment would be content.
fn top_scalar_ends(scan: &mut Scan, number: usize) {
    if let Within::BlockScalar { chomp, header, .. } = scan.within {
        let breaks = number - header - 1;
        let value = if chomp == Chomp::Keep {
            "\n".repeat(breaks)
        } else {
            String::new()
        };
        scan.top_scalar = Some(value);
    }
    scan.within = Within::Tokens;
}

/// Where the quoted scalar that `chars[at..]` continues ends (after its
/// closing quote), or `None` when it goes on past the line.
fn quoted_end(chars: &[char], at: usize, double: bool) -> Option<usize> {
    let quote = if double { '"' } else { '\'' };
    let mut rest = chars.iter().enumerate().skip(at);
    while let Some((i, &c)) = rest.next() {
        if double && c == '\\' {
            // An escape: the next character is the escaped one.
            rest.next();
        } else if c == quote {
            if double || chars.get(i + 1) != Some(&'\'') {
                return Some(i + 1);
            }
            // `''` is a quote in a single-quoted scalar.
            rest.next();
        }
    }
    None
}

/// Where the plain scalar at `chars[at]` ends: before a `:` indicator,
/// before white space and a comment, at a flow indicator in a flow
/// collection, or at the line's end (its trailing white space included).
fn plain_end(scan: &Scan, chars: &[char], at: usize) -> usize {
    let flow = scan.flow > 0;
    let ends = |&(i, &c): &(usize, &char)| {
        let next = chars.get(i + 1);
        let after_blank = i.checked_sub(1).is_some_and(|p| blank(chars.get(p)));
        (c == ':' && (blank(next) || (flow && next.is_some_and(|&n| flow_indicator(n)))))
            || (flow && flow_indicator(c))
            || (c == '#' && after_blank)
    };
    chars
        .iter()
        .enumerate()
        .skip(at)
        .find(ends)
        .map_or(chars.len(), |(i, _)| i)
}

/// In a flow collection, a plain scalar from `chars[from]` to `end` (and
/// the `:` that may end it) holding a `:` right before `,`, `?`, `[`, `]`,
/// `{` or `}`: libyaml refuses it ("found unexpected ':'" in
/// `yaml_parser_scan_plain_scalar`), saphyr reads a key and its value.
fn flow_plain_colon(
    scan: &Scan,
    chars: &[char],
    from: usize,
    end: usize,
    number: usize,
) -> Result<(), Refusal> {
    if scan.flow == 0 {
        return Ok(());
    }
    let last = end.min(chars.len().saturating_sub(1));
    match (from..=last).find(|&i| {
        chars.get(i) == Some(&':')
            && matches!(chars.get(i + 1), Some(',' | '?' | '[' | ']' | '{' | '}'))
    }) {
        Some(i) => Err(refuse(number, i, FLOW_PLAIN_COLON)),
        None => Ok(()),
    }
}

/// Scans the tokens of `chars` from `at` to the line's end.
fn tokens(
    scan: &mut Scan,
    chars: &mut [char],
    mut at: usize,
    number: usize,
) -> Result<(), Refusal> {
    loop {
        let white = &chars[at..];
        let word = white
            .iter()
            .position(|&c| c != ' ' && c != '\t')
            .unwrap_or(white.len());
        if scan.flow == 0
            && scan.key_allowed
            && let Some(tab) = white[..word].iter().position(|&c| c == '\t')
        {
            return Err(refuse(number, at + tab, TAB_AFTER_INDICATOR));
        }
        at += word;
        // Each token moves on; anything else ends the line's scan.
        match token(scan, chars, at, number)? {
            Some(next) if next > at => at = next,
            _ => return Ok(()),
        }
    }
}

/// Scans the token at `chars[at]`, on line `number`: where the next one may
/// start, or `None` when the line holds no more (a comment, a scalar going
/// on past it, the end).
fn token(
    scan: &mut Scan,
    chars: &mut [char],
    at: usize,
    number: usize,
) -> Result<Option<usize>, Refusal> {
    let Some(&c) = chars.get(at) else {
        return Ok(None);
    };
    let next = chars.get(at + 1).copied();
    let indicator = blank(next.as_ref());
    let flow = scan.flow > 0;
    if c == '#' {
        return Ok(None);
    }
    scan.started = true;
    match c {
        '[' | '{' => {
            scan.node(at);
            if !flow {
                scan.open = at;
            }
            // Each flow level has its own possible key (libyaml's
            // `simple_keys` stack): the collection may be the outer key.
            scan.outer.push((scan.key.take(), scan.flow_question));
            scan.flow_question = false;
            scan.flow += 1;
            scan.key_allowed = true;
        }
        ']' | '}' => {
            scan.flow = scan.flow.saturating_sub(1);
            let (key, question) = scan.outer.pop().unwrap_or_default();
            scan.key = key;
            scan.flow_question = question;
            scan.key_allowed = false;
        }
        ',' if flow => {
            // An entry's end: no key or `?` reaches past it.
            scan.key_allowed = true;
            scan.key = None;
            scan.flow_question = false;
        }
        '-' | '?' if indicator && !flow => {
            scan.roll(at);
            scan.key_allowed = true;
            scan.key = None;
            // A `-` left of a `?`'s column starts another entry; a `?` at
            // or left of one starts another key.
            scan.close_questions(at + usize::from(c == '-'));
            if c == '?' {
                scan.questions.push(at);
            }
        }
        '?' if indicator => {
            scan.key = None;
            scan.flow_question = true;
        }
        // libyaml takes `?` for a key in a flow collection whatever
        // follows it, saphyr for a plain scalar's start.
        '?' if flow => return Err(refuse(number, at, FLOW_QUESTION)),
        // In a flow collection a `:` starting a token is always one
        // (after a quoted key: `{"k":"v"}`); a plain scalar's own `:`
        // never starts one.
        ':' if indicator || flow => colon(scan, chars, at, number)?,
        '|' | '>' if !flow => {
            block_scalar(scan, chars, at, number);
            return Ok(None);
        }
        // In a flow collection libyaml starts no block scalar and no plain
        // scalar at `|` or `>`; saphyr reads a plain one.
        '|' | '>' => return Err(refuse(number, at, FLOW_BLOCK_INDICATOR)),
        '\'' | '"' => {
            scan.node(at);
            if let Some(end) = quoted_end(chars, at + 1, c == '"') {
                return Ok(Some(end));
            }
            if !flow {
                scan.open = at;
            }
            scan.within = Within::Quoted { double: c == '"' };
            return Ok(None);
        }
        '&' | '*' => return anchor(scan, chars, at, number).map(Some),
        '!' => return tag(scan, chars, at, number).map(Some),
        _ => {
            scan.node(at);
            let end = plain_end(scan, chars, at + 1);
            flow_plain_colon(scan, chars, at, end, number)?;
            if end < chars.len() {
                return Ok(Some(end));
            }
            scan.within = Within::Plain {
                indent: scan.plain_indent(),
            };
            return Ok(None);
        }
    }
    Ok(Some(at + 1))
}

/// A `:` value indicator at `chars[at]`, on line `number`: it closes a
/// simple key, or answers an explicit one; with neither it is refused.
fn colon(scan: &mut Scan, chars: &mut [char], at: usize, number: usize) -> Result<(), Refusal> {
    let flow = scan.flow > 0;
    let next = chars.get(at + 1).copied();
    let simple = scan.key.take();
    if let Some(key) = simple {
        scan.roll(key);
        scan.key_allowed = false;
        // A key at or left of a `?`'s column ends its entry.
        if !flow {
            scan.close_questions(key);
        }
    } else {
        // No key on this line: only an explicit key's `:` (its
        // `?` at this column in block context, or in this flow
        // level), as libyaml's parser takes it. Where no key may
        // start in block context, saphyr refuses it already.
        let explicit = if flow {
            std::mem::take(&mut scan.flow_question)
        } else if scan.key_allowed {
            scan.close_questions(at + 1);
            scan.questions.pop() == Some(at)
        } else {
            true
        };
        if !explicit {
            return Err(refuse(number, at, NO_KEY));
        }
        scan.key_allowed = !flow;
    }
    // After a simple key, or anywhere in a flow collection, libyaml
    // takes a tab as separation; after an explicit `:` in block
    // context it refuses one, which the caller checks.
    if next == Some('\t') && (simple.is_some() || flow) {
        chars[at + 1] = ' ';
    }
    Ok(())
}

/// An anchor (`&`) or alias (`*`) at `chars[at]`, on line `number`: where
/// its name ends.
fn anchor(scan: &mut Scan, chars: &[char], at: usize, number: usize) -> Result<usize, Refusal> {
    let c = chars[at];
    // An anchor's or alias's name: letters, digits, `_` and `-`,
    // then white space or an indicator libyaml allows there
    // (`yaml_parser_scan_anchor`), where saphyr takes more.
    scan.node(at);
    let name: String = chars[at + 1..]
        .iter()
        .take_while(|&&c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        .collect();
    let end = at + 1 + name.len();
    // libyaml also ends a name at `?`, `:`, `%`, `@` and a
    // backtick, which saphyr takes into it: refused, as the two
    // would read different names.
    let ends = |c: &char| matches!(c, ',' | ']' | '}');
    if name.is_empty() || !(blank(chars.get(end)) || chars.get(end).is_some_and(ends)) {
        return Err(refuse(number, end, ANCHOR_NAME));
    }
    if c == '&' {
        // The composer refuses a name defined twice (`PyYAML`'s
        // `compose_node`: "found duplicate anchor").
        if let Some(&(line, column)) = scan.anchors.get(&name) {
            return Err(Refusal {
                line: number,
                column: at + 1,
                // Not its name, which may be a value written twice
                // (`pass: &secret`): positions only.
                message: format!("an anchor defined again (first at line {line}, column {column})"),
                kind: Refused::Syntax,
            });
        }
        scan.anchors.insert(name, (number, at + 1));
    }
    Ok(end)
}

/// A tag at `chars[at]`, on line `number`: where it ends. libyaml reads a
/// handle and suffix of URI characters (`,`, `[` and `]` among them only
/// in block context), or `!<…>`, and wants white space after it, or `,` in
/// a flow collection (`yaml_parser_scan_tag`, `yaml_parser_scan_tag_uri`).
fn tag(scan: &mut Scan, chars: &[char], at: usize, number: usize) -> Result<usize, Refusal> {
    scan.node(at);
    let flow = scan.flow > 0;
    let end = if chars.get(at + 1) == Some(&'<') {
        chars[at..]
            .iter()
            .position(|&c| c == '>')
            .map_or(chars.len(), |close| at + close + 1)
    } else {
        let uri = |c: &char| {
            c.is_ascii_alphanumeric()
                || ";/?:@&=+$.%!~*'()-_".contains(*c)
                || (!flow && matches!(c, ',' | '[' | ']'))
        };
        at + 1 + chars[at + 1..].iter().take_while(|c| uri(c)).count()
    };
    if blank(chars.get(end)) || (flow && chars.get(end) == Some(&',')) {
        Ok(end)
    } else {
        Err(refuse(number, end, TAG_END))
    }
}

/// A directive line before the document: `%YAML` 1.1 or 1.2, or `%TAG`,
/// as libyaml reads them (`yaml_parser_scan_directive`, and its parser's
/// version check).
fn directive(chars: &[char], number: usize) -> Result<(), Refusal> {
    let line: String = chars.iter().collect();
    let mut words = line[1..].split([' ', '\t']).filter(|w| !w.is_empty());
    match words.next() {
        Some("TAG") => Ok(()),
        Some("YAML") if matches!(words.next(), Some("1.1" | "1.2")) => Ok(()),
        Some("YAML") => Err(refuse(number, 0, YAML_VERSION)),
        _ => Err(refuse(number, 0, UNKNOWN_DIRECTIVE)),
    }
}

/// A block scalar's header at `chars[at]`, on line `header`: its content
/// starts on the next line, indented by its indentation indicator past the
/// block indentation, or as its first non-empty line sets.
fn block_scalar(scan: &mut Scan, chars: &[char], at: usize, header: usize) {
    let parent = scan.indent();
    let indicators = || {
        chars[at + 1..]
            .iter()
            .take_while(|&&c| c != ' ' && c != '\t')
    };
    let explicit = indicators()
        .find_map(|c| c.to_digit(10))
        .filter(|&n| n > 0)
        .and_then(|n| usize::try_from(n).ok());
    let indent = explicit.map(|n| parent.map_or(n, |p| p + n));
    let chomp = match indicators().find(|&&c| c == '+' || c == '-') {
        Some('+') => Chomp::Keep,
        Some(_) => Chomp::Strip,
        None => Chomp::Clip,
    };
    scan.within = Within::BlockScalar {
        parent,
        indent,
        seen: false,
        chomp,
        header,
    };
    scan.key_allowed = true;
}

/// Whether saphyr-parser 0.4.1 gives the block scalar that `scan` is in at
/// the end of a text whose last line, `last` (line `number`), has no line
/// break, one more line break than libyaml. Unless the scalar strips its
/// breaks ("Chomp the tail"), its `scan_block_scalar` ends a content line
/// cut by the end of the text as a line break would (a last line past the
/// content's indentation), takes a last line blank at the indentation for
/// an empty line, which only `|+` keeps, and gives a `|+` scalar with no
/// content line `"\n"` when its one line after the header is blank (its
/// early return for a scalar that ends before content). saphyr-parser
/// 0.3.3 added a break for the blank last line whatever the chomping;
/// 0.4.1 changed that (its `CHANGELOG.md`, saphyr-rs/saphyr#161).
fn added_break(scan: &Scan, last: &[char], number: usize) -> bool {
    let Within::BlockScalar {
        indent,
        seen,
        chomp,
        header,
        ..
    } = scan.within
    else {
        return false;
    };
    match indent {
        _ if chomp == Chomp::Strip => false,
        Some(indent) if seen && last.len() > indent => true,
        Some(indent) if seen => chomp == Chomp::Keep && indent > 0 && last.len() == indent,
        _ => chomp == Chomp::Keep && number == header + 1 && !last.is_empty(),
    }
}

#[cfg(test)]
mod tests;

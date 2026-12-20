//! A config file parsed for validation (config spec, "Parsing" and
//! "Duplicate keys"): the first YAML document, with every node's position
//! (saphyr's `MarkedYamlOwned`) and its scalars' source text kept for
//! yaml.v3-style resolution; the same pass over saphyr-parser's events
//! reports every duplicate key. The text goes through cli-core's YAML
//! pre-pass first, so sb accepts what Ansible's libyaml accepts (decision
//! 28), and every position points into the file as written.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::rc::Rc;

use saphyr::{MarkedYamlOwned, YamlDataOwned, YamlLoader};
use saphyr_parser::{Event, Marker, Parser, ScanError, Span, SpannedEventReceiver};
use sb_cli_core::config::yaml::{self, Prepared};

use crate::issue::{Issue, Kind};
use crate::scalar::{Value, resolve};

/// A 1-based (line, column) in the original text from saphyr's marker
/// on the prepared text (its columns start at 0).
fn position(prepared: &Prepared, marker: &Marker) -> (usize, usize) {
    let marker = prepared.original(marker);
    (marker.line(), marker.col() + 1)
}

/// `text`, the config file shown as `file`, as its root mapping, or its
/// issues: what Ansible's loader refuses (cli-core's pre-pass: a syntax
/// error, a tab or `:` libyaml refuses, a second document, nesting past
/// `yaml::MAX_DEPTH`), the duplicate keys, or a root that isn't a mapping.
/// An empty file (or a null root) is an empty mapping. Positions, the
/// returned nodes' included, are the file's. [`read`], loaded on the
/// caller's stack: a tree deeper than `yaml::SHALLOW` levels is loaded,
/// walked and dropped within `yaml::with_stack`, as validate-config does.
///
/// # Errors
///
/// The issues above, sorted by position.
pub fn parse(file: &str, text: &str) -> Result<MarkedYamlOwned, Vec<Issue>> {
    let Parse { prepared, loaded } = read(file, text)?;
    loaded.unwrap_or_else(|| load(file, &prepared))
}

/// A text read: through cli-core's pre-pass and, where that pass's one
/// parse could feed the loader, loaded.
pub(crate) struct Parse {
    pub(crate) prepared: Prepared,
    /// [`load`]'s answer. None when the text needs a parse of its own for
    /// it (`yaml::prepare_into`): it was rewritten, ends in a block scalar
    /// libyaml reads shorter, or nests past `yaml::SHALLOW`.
    pub(crate) loaded: Option<Result<MarkedYamlOwned, Vec<Issue>>>,
}

impl Parse {
    /// `f` on [`load`]'s answer for the file shown as `file`, where its
    /// tree can be loaded, walked and dropped (`yaml::with_stack`).
    ///
    /// # Errors
    ///
    /// A deep tree's thread couldn't be started.
    pub(crate) fn with_root<T: Send>(
        self,
        file: &str,
        f: impl FnOnce(Result<MarkedYamlOwned, Vec<Issue>>) -> T + Send,
    ) -> std::io::Result<T> {
        let Self { prepared, loaded } = self;
        yaml::with_stack(prepared.depth(), || {
            f(loaded.unwrap_or_else(|| load(file, &prepared)))
        })
    }
}

/// `text`, the config file shown as `file`, as [`prepare`] then [`load`]
/// read it, in one parse where one is enough ([`Parse`]).
///
/// # Errors
///
/// As [`prepare`]: what the pre-pass refuses comes before the load's
/// issues, which are in [`Parse::loaded`].
pub(crate) fn read(file: &str, text: &str) -> Result<Parse, Vec<Issue>> {
    read_observing(file, text, |_| {})
}

/// [`read`], also letting `observe` see each event, as [`load_observing`]
/// does. When nothing was loaded, `observe` has seen an unfinished pass:
/// the caller starts over with [`load_observing`].
///
/// # Errors
///
/// As [`read`].
pub(crate) fn read_observing(
    file: &str,
    text: &str,
    observe: impl FnMut(&Event<'_>),
) -> Result<Parse, Vec<Issue>> {
    let as_written = Prepared::identity();
    let mut loader = loader();
    let both = Both {
        keys: Keys::new(file),
        observe,
        original: Original {
            prepared: &as_written,
            loader: &mut loader,
        },
    };
    let (prepared, both) =
        yaml::prepare_into(text, both).map_err(|refusal| refused(file, refusal))?;
    let found = both.map(|both| both.keys.finish());
    Ok(Parse {
        prepared,
        loaded: found.map(|found| {
            if found.is_empty() {
                loaded(file, loader)
            } else {
                Err(found)
            }
        }),
    })
}

/// `text`, the config file shown as `file`, through cli-core's pre-pass:
/// ready for [`load`], its depth known.
///
/// # Errors
///
/// What Ansible's loader refuses, as the one issue.
pub fn prepare(file: &str, text: &str) -> Result<Prepared, Vec<Issue>> {
    yaml::prepare(text).map_err(|refusal| refused(file, refusal))
}

/// What the pre-pass refuses in `file`, as its one issue.
fn refused(file: &str, refusal: yaml::Refusal) -> Vec<Issue> {
    let (message, kind) = match refusal.kind {
        yaml::Refused::Syntax => (format!("syntax error: {}", refusal.message), Kind::Syntax),
        yaml::Refused::TagMismatch => (refusal.message, Kind::TagMismatch),
    };
    vec![issue(file, (refusal.line, refusal.column), message, kind)]
}

/// The prepared file shown as `file` as its root mapping, or its issues:
/// the duplicate keys, the loader's errors, or a root that isn't a
/// mapping (as [`parse`]).
///
/// # Errors
///
/// The issues above, sorted by position.
pub fn load(file: &str, prepared: &Prepared) -> Result<MarkedYamlOwned, Vec<Issue>> {
    load_observing(file, prepared, |_| {})
}

/// [`load`], also letting `observe` see each raw saphyr-parser event of
/// the first document (before libyaml scalar re-interpretation) in the
/// same pass: avoids another full YAML parse when a caller also inspects
/// raw events (role metadata, which refuses anchors, aliases and tags).
///
/// # Errors
///
/// As [`load`].
pub(crate) fn load_observing(
    file: &str,
    prepared: &Prepared,
    observe: impl FnMut(&Event<'_>),
) -> Result<MarkedYamlOwned, Vec<Issue>> {
    let mut loader = loader();
    // One parser pass for all three (separate passes cost validate-config
    // 7% more, performance round 5). Each event of the first document (the
    // pre-pass has refused a second) goes to `observe` and the
    // duplicate-key check as saphyr-parser gives it, then to the loader
    // with its scalar as libyaml reads it and its span moved back into the
    // file as written. The loader's tree is dropped when a key repeats.
    let mut both = Both {
        keys: Keys::new(file),
        observe,
        original: Original {
            prepared,
            loader: &mut loader,
        },
    };
    prepared
        .load_raw(&mut both)
        .map_err(|err| syntax(file, prepared, &err))?;
    let found = both.keys.finish();
    if !found.is_empty() {
        return Err(found);
    }
    loaded(file, loader)
}

/// saphyr's loader as [`load`] uses it: scalars kept as their source text
/// (`early_parse` off), and duplicates left to [`Keys`], as yaml.v3
/// compares keys (the loader would also compare an alias key with the
/// text it stands for).
fn loader<'input>() -> YamlLoader<'input, MarkedYamlOwned> {
    let mut loader = YamlLoader::<MarkedYamlOwned>::default();
    loader.early_parse(false);
    loader.allow_duplicate_keys(true);
    loader
}

/// The verdict on a text `loader` has loaded, its duplicate keys checked:
/// the loader's own errors, else the root mapping, or the issue of a root
/// that isn't one.
fn loaded(
    file: &str,
    loader: YamlLoader<'_, MarkedYamlOwned>,
) -> Result<MarkedYamlOwned, Vec<Issue>> {
    // Errors the loader keeps to itself (an alias expansion past its
    // budget, say), as saphyr's own `load_from_parser` checks. Their
    // positions come from the moved spans: the file's already.
    if let Some(err) = loader.error() {
        return Err(vec![issue(
            file,
            (err.marker().line(), err.marker().col() + 1),
            format!("syntax error: {}", err.info()),
            Kind::Syntax,
        )]);
    }
    let Some(root) = loader.into_documents().into_iter().next() else {
        return Ok(empty());
    };
    match kind_name(&root.data) {
        None => Ok(root),
        Some("null") => Ok(empty()),
        Some(found) => Err(vec![not_a_mapping(
            file,
            (root.span.start.line(), root.span.start.col() + 1),
            found,
        )]),
    }
}

/// An issue of `kind` in `file` at a 1-based (line, column), for no key
/// path.
fn issue(file: &str, (line, column): (usize, usize), message: String, kind: Kind) -> Issue {
    Issue {
        file: file.to_string(),
        line,
        column,
        path: String::new(),
        message,
        kind,
    }
}

/// saphyr-parser's syntax error as `file`'s one issue.
fn syntax(file: &str, prepared: &Prepared, err: &ScanError) -> Vec<Issue> {
    vec![issue(
        file,
        position(prepared, err.marker()),
        format!("syntax error: {}", err.info()),
        Kind::Syntax,
    )]
}

/// The issue of a root that is `found`, not a mapping.
fn not_a_mapping(file: &str, at: (usize, usize), found: &str) -> Issue {
    issue(
        file,
        at,
        format!("the file must be a mapping of keys, not {found}"),
        Kind::NotAMapping,
    )
}

/// A scalar key of a file's root mapping, and where it is (1-based, in
/// the file as written).
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct TopKey {
    pub(crate) name: String,
    pub(crate) line: usize,
    pub(crate) column: usize,
}

/// A file [`check`] has no issue with: its pre-passed text, and its root
/// mapping's scalar keys in order (a key that is an alias isn't one).
pub(crate) struct Keyed {
    pub(crate) prepared: Prepared,
    pub(crate) keys: Vec<TopKey>,
}

/// `text`, the file shown as `file`, read for a file whose tree nobody
/// reads (one with no schema: the inventory): [`read`]'s verdict without
/// the tree. The duplicate keys, the root's kind and its keys come from
/// the pre-pass's own parse, or from one more where that can't give them
/// ([`Parse::loaded`]). The loader's tree decides only two cases, so a
/// text with either is loaded too: an alias (the loader's expansion
/// budget; duplicate keys are this check's) and a root collection with a
/// tag outside YAML's core schema (`!unsafe`, `!vault`, `!`: the loader
/// keeps the tag on it, and [`kind_name`] then calls it a scalar).
///
/// # Errors
///
/// The outer: a deep file's thread couldn't be started. The inner: as
/// [`parse`].
pub(crate) fn check(file: &str, text: &str) -> std::io::Result<Result<Keyed, Vec<Issue>>> {
    let as_written = Prepared::identity();
    let (prepared, only) = match yaml::prepare_into(text, KeysOnly::new(file, &as_written)) {
        Ok(read) => read,
        Err(refusal) => return Ok(Err(refused(file, refusal))),
    };
    let keys = match only {
        Some(only) => only.verdict(file, &prepared),
        None => yaml::with_stack(prepared.depth(), || {
            let mut only = KeysOnly::new(file, &prepared);
            for event in Parser::new_from_str(prepared.text()) {
                let (event, span) = event.map_err(|err| syntax(file, &prepared, &err))?;
                only.on_event(event, span);
            }
            only.verdict(file, &prepared)
        })?,
    };
    Ok(keys.map(|keys| Keyed { prepared, keys }))
}

/// [`check`]'s receiver: the duplicate-key check, whether the verdict
/// needs the loader's tree ([`check`]), and what the root is when it
/// isn't a mapping or null, with where.
struct KeysOnly<'a> {
    prepared: &'a Prepared,
    keys: Keys<'a>,
    root: Option<(&'static str, (usize, usize))>,
    needs_tree: bool,
}

impl<'a> KeysOnly<'a> {
    fn new(file: &'a str, prepared: &'a Prepared) -> Self {
        Self {
            prepared,
            keys: Keys::new(file),
            root: None,
            needs_tree: false,
        }
    }

    /// The whole document seen, `prepared` its text: the top-level keys,
    /// or the issues, the duplicate keys first.
    fn verdict(mut self, file: &str, prepared: &Prepared) -> Result<Vec<TopKey>, Vec<Issue>> {
        let top = std::mem::take(&mut self.keys.top);
        let found = self.keys.finish();
        if !found.is_empty() {
            return Err(found);
        }
        if self.needs_tree {
            // The loader alone: the keys are checked already.
            let mut loader = loader();
            prepared
                .load(&mut Original {
                    prepared,
                    loader: &mut loader,
                })
                .map_err(|err| syntax(file, prepared, &err))?;
            loaded(file, loader)?;
        } else if let Some((found, at)) = self.root {
            return Err(vec![not_a_mapping(file, at, found)]);
        }
        Ok(top
            .into_iter()
            .map(|(name, (line, column))| TopKey {
                name: name.to_string(),
                line,
                column,
            })
            .collect())
    }
}

impl<'input> SpannedEventReceiver<'input> for KeysOnly<'_> {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let top = self.keys.frames.is_empty();
        self.keys.event(self.prepared, &event, &span);
        // Below the root only an alias matters: libyaml's reading of a
        // scalar is for the root's kind, and costs its look at every
        // event otherwise.
        if !top {
            self.needs_tree |= matches!(event, Event::Alias(_));
            return;
        }
        let at = || {
            let start = self.prepared.original(&span.start);
            (start.line(), start.col() + 1)
        };
        match self.prepared.libyaml(event, &span) {
            Event::Alias(_) => self.needs_tree = true,
            Event::MappingStart(_, Some(tag)) | Event::SequenceStart(_, Some(tag))
                if !tag.is_yaml_core_schema() =>
            {
                self.needs_tree = true;
            }
            Event::SequenceStart(..) => self.root = Some(("a sequence", at())),
            Event::Scalar(text, style, _, tag)
                if resolve(&text, style, tag.as_deref()) != Ok(Value::Null) =>
            {
                self.root = Some(("a scalar", at()));
            }
            _ => {}
        }
    }
}

/// What a root that isn't a mapping is, for its issue (`null` for a null
/// one, which counts as empty); `None` for a mapping.
fn kind_name(data: &YamlDataOwned<MarkedYamlOwned>) -> Option<&'static str> {
    match data {
        YamlDataOwned::Mapping(_) => None,
        YamlDataOwned::Representation(text, style, tag)
            if resolve(text, *style, tag.as_ref()) == Ok(Value::Null) =>
        {
            Some("null")
        }
        YamlDataOwned::Sequence(_) => Some("a sequence"),
        _ => Some("a scalar"),
    }
}

/// The duplicate-key check and the loader, fed from one pass: the check
/// sees each event as saphyr-parser gives it, the loader its scalar as
/// libyaml reads it and its span in the file as written (saphyr's
/// `YamlLoader` implements `SpannedEventReceiver`:
/// <https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/trait.SpannedEventReceiver.html>).
struct Both<'a, 'input, F> {
    keys: Keys<'a>,
    observe: F,
    original: Original<'a, 'input>,
}

impl<'input, F: FnMut(&Event<'_>)> SpannedEventReceiver<'input> for Both<'_, 'input, F> {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let prepared = self.original.prepared;
        (self.observe)(&event);
        self.keys.event(prepared, &event, &span);
        self.original.on_event(prepared.libyaml(event, &span), span);
    }
}

/// The loader, fed spans in the file as written: every node's span comes
/// from its events' spans (saphyr's `YamlLoader` implements
/// `SpannedEventReceiver`:
/// <https://docs.rs/saphyr-parser/0.3.3/saphyr_parser/trait.SpannedEventReceiver.html>).
struct Original<'a, 'input> {
    prepared: &'a Prepared,
    loader: &'a mut YamlLoader<'input, MarkedYamlOwned>,
}

impl<'input> SpannedEventReceiver<'input> for Original<'_, 'input> {
    fn on_event(&mut self, event: Event<'input>, span: Span) {
        let span = Span::new(
            self.prepared.original(&span.start),
            self.prepared.original(&span.end),
        );
        self.loader.on_event(event, span);
    }
}

/// An empty mapping, at the file's start (line 1, column 0 as saphyr
/// counts).
fn empty() -> MarkedYamlOwned {
    let start = Marker::new(0, 1, 0);
    MarkedYamlOwned {
        span: Span::new(start, start),
        data: YamlDataOwned::Mapping(saphyr::AnnotatedMappingOwned::new()),
    }
}

struct Frame {
    /// What it adds to its parent's key path (`a`, `.b`, `[0]`; nothing
    /// for the root): the whole path is joined only for an issue, so a
    /// deep file costs its depth, not its depth squared.
    segment: String,
    /// Where the collection starts (for a collection used as a key).
    start: (usize, usize),
    kind: FrameKind,
}

/// A mapping key's label for child path segments and duplicate-key issues:
/// shares one `Rc<str>` with [`KeyId::Text`] for scalar keys, and allocates
/// nothing for collection or alias keys.
enum Label {
    Owned(Rc<str>),
    Static(&'static str),
}

impl Label {
    fn as_str(&self) -> &str {
        match self {
            Self::Owned(text) => text,
            Self::Static(text) => text,
        }
    }
}

enum FrameKind {
    Mapping {
        /// Each key seen, with where it first was.
        seen: HashMap<KeyId, (usize, usize)>,
        /// The key whose value comes next; `None` when a key comes next.
        key: Option<Label>,
    },
    Sequence {
        index: usize,
    },
}

/// What yaml.v3 compares keys by (decode.go: their kind and text):
/// scalars by text whatever the quoting, aliases by anchor, collections by
/// kind alone (their text is empty).
#[derive(PartialEq, Eq, Hash)]
enum KeyId {
    Text(Rc<str>),
    /// saphyr-parser's anchor id; yaml.v3 compares the anchor's name, which
    /// differs only for two `*x` keys after `&x` is defined twice.
    Alias(usize),
    Mapping,
    Sequence,
}

/// The key path segment of a collection starting now under `frames`'
/// innermost one: its key in a mapping, `<key>` when it is a mapping's key
/// itself, or `[n]` in a sequence.
fn child_segment(frames: &[Frame]) -> String {
    // Only the root's own path is empty.
    let top = frames.len() == 1;
    match frames.last().map(|frame| &frame.kind) {
        None => String::new(),
        Some(FrameKind::Mapping { key: Some(key), .. }) => key_segment(top, key.as_str()),
        Some(FrameKind::Mapping { key: None, .. }) => key_segment(top, "<key>"),
        Some(FrameKind::Sequence { index }) => format!("[{index}]"),
    }
}

/// `key`'s segment under a path, empty when `top`; an empty key shows as
/// `""`.
fn key_segment(top: bool, key: &str) -> String {
    let key = if key.is_empty() { "\"\"" } else { key };
    if top {
        key.to_string()
    } else {
        format!(".{key}")
    }
}

/// Every duplicate key in a text's first document, from saphyr-parser's
/// events as they come, each with its key path and the first position of
/// the same key (`KeyId`) in the same mapping. The pre-pass has limited
/// the nesting, so the frames are at most `yaml::MAX_DEPTH`.
struct Keys<'a> {
    file: &'a str,
    issues: Vec<Issue>,
    frames: Vec<Frame>,
    /// The root mapping's scalar keys, each with its position.
    top: Vec<(Rc<str>, (usize, usize))>,
}

impl<'a> Keys<'a> {
    fn new(file: &'a str) -> Self {
        Self {
            file,
            issues: Vec::new(),
            frames: Vec::new(),
            top: Vec::new(),
        }
    }

    /// The issues, sorted by position.
    fn finish(mut self) -> Vec<Issue> {
        self.issues.sort();
        self.issues
    }

    fn event(&mut self, prepared: &Prepared, event: &Event<'_>, span: &Span) {
        match event {
            Event::MappingStart(..) | Event::SequenceStart(..) => {
                let kind = if matches!(event, Event::MappingStart(..)) {
                    FrameKind::Mapping {
                        seen: HashMap::new(),
                        key: None,
                    }
                } else {
                    FrameKind::Sequence { index: 0 }
                };
                self.frames.push(Frame {
                    segment: child_segment(&self.frames),
                    start: position(prepared, &span.start),
                    kind,
                });
            }
            Event::MappingEnd | Event::SequenceEnd => {
                if let Some(frame) = self.frames.pop()
                    && !self.end_non_key()
                {
                    let id = match frame.kind {
                        FrameKind::Mapping { .. } => KeyId::Mapping,
                        FrameKind::Sequence { .. } => KeyId::Sequence,
                    };
                    self.record_key(id, Label::Static("<key>"), frame.start);
                }
            }
            Event::Scalar(value, ..) => {
                if !self.end_non_key() {
                    let text: Rc<str> = Rc::from(value.as_ref());
                    let here = position(prepared, &span.start);
                    self.record_key(KeyId::Text(Rc::clone(&text)), Label::Owned(text), here);
                }
            }
            Event::Alias(anchor) if !self.end_non_key() => {
                let here = position(prepared, &span.start);
                self.record_key(KeyId::Alias(*anchor), Label::Static("<alias>"), here);
            }
            _ => {}
        }
    }

    /// Finishes a node that isn't a mapping key (the document root, a
    /// mapping's value, or a sequence item) without allocating key storage;
    /// returns `false` when the innermost frame expects a mapping key.
    fn end_non_key(&mut self) -> bool {
        let Some(frame) = self.frames.last_mut() else {
            return true;
        };
        match &mut frame.kind {
            FrameKind::Mapping {
                key: next @ Some(_),
                ..
            } => {
                *next = None;
                true
            }
            FrameKind::Sequence { index } => {
                *index += 1;
                true
            }
            FrameKind::Mapping { key: None, .. } => false,
        }
    }

    /// Records a mapping key in the innermost frame (caller checked it
    /// expects a key via [`Self::end_non_key`]) and pushes a duplicate-key
    /// issue when `id` was already seen in that mapping.
    fn record_key(&mut self, id: KeyId, label: Label, here: (usize, usize)) {
        let Some((frame, outer)) = self.frames.split_last_mut() else {
            return;
        };
        let FrameKind::Mapping { seen, key: next } = &mut frame.kind else {
            return;
        };
        // The first position only: listing every earlier one made the
        // report of a key repeated N times grow as N² (config spec,
        // "Duplicate keys").
        match seen.entry(id) {
            Entry::Occupied(first) => {
                let (line, column) = *first.get();
                let mut path: String = outer.iter().map(|f| f.segment.as_str()).collect();
                path.push_str(&frame.segment);
                path.push_str(&key_segment(outer.is_empty(), label.as_str()));
                self.issues.push(Issue {
                    file: self.file.to_string(),
                    line: here.0,
                    column: here.1,
                    path,
                    message: format!("duplicate key (also at line {line}, column {column})"),
                    kind: Kind::DuplicateKey,
                });
            }
            Entry::Vacant(slot) => {
                slot.insert(here);
            }
        }
        if outer.is_empty()
            && let Label::Owned(text) = &label
        {
            self.top.push((Rc::clone(text), here));
        }
        *next = Some(label);
    }
}

#[cfg(test)]
mod tests;

//! What Ansible's constructor would refuse in a stream, node by node, as
//! [`stream_of`](super::stream_of) reads saphyr-parser's events: each
//! node's own tag and text ([`own_tag`], with [`construct`]'s rules), what
//! its place wants of it (a merge key's value, an `!!omap` item:
//! [`Wants`]), and the open collections that place is read from
//! ([`Open`]).

use saphyr_parser::{Event, Marker, ScalarStyle};

use super::{NO_CONSTRUCTOR, Refused, construct, constructed_text, tag_text};

/// What a node's own tag and text make Ansible's constructor do, for
/// the node `event` starts under `parent` (`as_key` when it is a
/// mapping's key): refuse a tag it has no constructor for
/// ([`constructed_text`]); a scalar as [`construct::scalar`] reads it (YAML
/// 1.1's implicit types for an untagged plain scalar and one tagged `!`,
/// `!unsafe` or `!vault`, a core-schema tag's constructor on its text),
/// where a `<<` key of a mapping `construct_mapping` builds is a merge
/// key; or a collection its tag can't take ([`construct::collection`]).
/// Nothing, when `built` is false: a merge key's value, an item of its
/// list and an `!!omap` or `!!pairs` item, whose own tag
/// `flatten_mapping` and `construct_yaml_omap` never construct, nor look
/// a constructor up for (ansible-core 2.22.0: `<<: !!str {}` and
/// `<<: !custom {a: 1}` load; the scalar there is refused by its place
/// first). The message never quotes a value, which may be a secret.
fn own_tag(
    event: &Event<'_>,
    parent: Option<&Open>,
    as_key: bool,
    built: bool,
) -> Result<construct::Scalar, (String, Refused)> {
    let (tag, kind) = match event {
        Event::Scalar(_, _, _, tag) => (tag, construct::Kind::Scalar),
        Event::MappingStart(_, tag) => (tag, construct::Kind::Mapping),
        Event::SequenceStart(_, tag) => (tag, construct::Kind::Sequence),
        _ => return Ok(construct::Scalar::Taken),
    };
    if !built {
        return Ok(construct::Scalar::Taken);
    }
    let Some(tag) = tag.as_deref() else {
        let Event::Scalar(text, style, ..) = event else {
            return Ok(construct::Scalar::Taken);
        };
        let flattened_key = as_key && parent.is_some_and(Open::flattened);
        return match construct::scalar(None, *style == ScalarStyle::Plain, text, flattened_key) {
            construct::Scalar::Refused(problem, kind) => Err((problem, kind)),
            taken => Ok(taken),
        };
    };
    let full = tag_text(tag);
    if !constructed_text(&full) {
        return Err((NO_CONSTRUCTOR.to_string(), Refused::Syntax));
    }
    let Event::Scalar(text, style, ..) = event else {
        return construct::collection(&full, kind)
            .map_or(Ok(construct::Scalar::Taken), |problem| {
                Err((problem, Refused::TagMismatch))
            });
    };
    let flattened_key = as_key && parent.is_some_and(Open::flattened);
    match construct::scalar(
        Some(&full),
        *style == ScalarStyle::Plain,
        text,
        flattened_key,
    ) {
        construct::Scalar::Refused(problem, kind) => Err((problem, kind)),
        taken => Ok(taken),
    }
}

/// What a node must be where it is, as Ansible's constructor reads it:
/// a merge key's value a mapping or a list of mappings
/// (`flatten_mapping`), each item of that list a mapping, and each item
/// of an `!!omap` or `!!pairs` a mapping of one key
/// (`construct_yaml_omap`, `construct_yaml_pairs`), an alias as its
/// anchor's node ([`Shape`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Wants {
    Anything,
    MergeValue,
    MergeItem,
    OneKey(&'static str),
}

/// What an anchored node is, for an alias to it where [`Wants`] asks.
#[derive(Clone, Copy)]
enum Shape {
    Scalar,
    Mapping { keys: usize },
    Sequence { of_mappings: bool },
}

/// Why `event`, starting a node, isn't what `wants` asks of it, if it
/// isn't (an alias by its anchor's `shapes`; an unknown anchor passes:
/// saphyr refuses it).
fn unwanted(
    wants: Wants,
    event: &Event<'_>,
    shapes: &std::collections::HashMap<usize, Shape>,
) -> Option<String> {
    if wants == Wants::Anything {
        return None;
    }
    let found = match event {
        Event::Alias(anchor) => shapes.get(anchor).copied()?,
        Event::MappingStart(..) => Shape::Mapping { keys: 1 },
        Event::SequenceStart(..) => Shape::Sequence { of_mappings: true },
        _ => Shape::Scalar,
    };
    let fresh = !matches!(event, Event::Alias(_));
    let name = match found {
        Shape::Scalar => "a scalar".to_string(),
        Shape::Mapping { keys } => format!("a mapping of {keys} keys"),
        Shape::Sequence { of_mappings: true } => "a list of mappings".to_string(),
        Shape::Sequence { .. } => "a list of other nodes".to_string(),
    };
    match (wants, found) {
        (Wants::Anything, _)
        | (Wants::MergeValue, Shape::Mapping { .. } | Shape::Sequence { of_mappings: true })
        | (Wants::MergeItem, Shape::Mapping { .. }) => None,
        // A mapping's keys are counted at its end.
        (Wants::OneKey(_), Shape::Mapping { keys }) if fresh || keys == 1 => None,
        (Wants::MergeValue, _) => Some(format!(
            "a merge key (`<<`) takes a mapping or a list of mappings, not {name} (Ansible's \
             YAML loader refuses it)"
        )),
        (Wants::MergeItem, _) => Some(
            "a merge key's (`<<`) list holds only mappings (Ansible's YAML loader refuses it)"
                .to_string(),
        ),
        (Wants::OneKey(tag), _) => Some(format!(
            "an item of `{tag}` is a mapping of one key, not {name} (Ansible's YAML loader \
             refuses it)"
        )),
    }
}

/// What Ansible's constructor would refuse in a stream, as [`stream_of`](super::stream_of)
/// reads its events: the first refusal, and each anchor's [`Shape`] for
/// an alias to it.
#[derive(Default)]
pub(super) struct Constructor {
    shapes: std::collections::HashMap<usize, Shape>,
    pub(super) refused: Option<(Marker, String, Refused)>,
}

/// What a node that starts needs of what it holds.
#[derive(Clone, Copy)]
pub(super) struct Start {
    /// A sequence's: what each item must be.
    pub(super) items: Wants,
    /// An `!!omap` or `!!pairs` item's: that tag.
    pub(super) item_of: Option<&'static str>,
}

impl Constructor {
    /// Note `found`, at `at`, unless a refusal came before it.
    fn refuse(&mut self, at: Marker, found: Option<(String, Refused)>) {
        if self.refused.is_none()
            && let Some((message, kind)) = found
        {
            self.refused = Some((at, message, kind));
        }
    }

    /// A node starts with `event` at `at` in `open`'s innermost
    /// collection (`as_key` for a mapping's key): check it as its parent
    /// [`Wants`] it and as its own tag reads it ([`own_tag`]), count it in
    /// its parent, and say what its own items must be.
    pub(super) fn starts(
        &mut self,
        event: &Event<'_>,
        at: Marker,
        open: &mut [Open],
        as_key: bool,
    ) -> Start {
        let mut start = Start {
            items: Wants::Anything,
            item_of: None,
        };
        if !matches!(
            event,
            Event::Scalar(..)
                | Event::Alias(_)
                | Event::MappingStart(..)
                | Event::SequenceStart(..)
        ) {
            return start;
        }
        let wants = open
            .last()
            .map_or(Wants::Anything, |parent| parent.wants(as_key));
        let problem = unwanted(wants, event, &self.shapes);
        self.refuse(at, problem.map(|problem| (problem, Refused::TagMismatch)));
        if let Wants::OneKey(tag) = wants {
            start.item_of = Some(tag);
        }
        if let Some(parent) = open.last_mut() {
            parent.keys += usize::from(as_key);
            if parent.key_next.is_none() {
                let mapping = matches!(event, Event::MappingStart(..))
                    || matches!(event, Event::Alias(anchor)
                        if matches!(self.shapes.get(anchor), Some(Shape::Mapping { .. })));
                parent.of_mappings &= mapping;
            }
        }
        // An anchored one is skipped too, though an alias to it elsewhere
        // constructs its tag: sb then reads what Ansible's loader refuses,
        // the harmless way (a kept difference).
        let built = wants == Wants::Anything;
        match own_tag(event, open.last(), as_key, built) {
            Ok(construct::Scalar::MergeKey) => {
                if let Some(parent) = open.last_mut() {
                    parent.merge_value = true;
                }
            }
            Ok(_) => {}
            Err(problem) => self.refuse(at, Some(problem)),
        }
        match event {
            Event::SequenceStart(_, tag) => {
                let full = tag.as_deref().map(tag_text);
                start.items = match (wants, full.as_deref()) {
                    (Wants::MergeValue, _) => Wants::MergeItem,
                    (_, Some(full)) => match full.strip_prefix(construct::CORE) {
                        Some("omap") => Wants::OneKey("!!omap"),
                        Some("pairs") => Wants::OneKey("!!pairs"),
                        _ => Wants::Anything,
                    },
                    _ => Wants::Anything,
                };
            }
            Event::Scalar(_, _, anchor, _) if *anchor != 0 => {
                self.shapes.insert(*anchor, Shape::Scalar);
            }
            _ => {}
        }
        start
    }

    /// `ended` has ended: an `!!omap` or `!!pairs` item has one key, and
    /// an anchored collection's [`Shape`] is noted.
    pub(super) fn ends(&mut self, ended: &Open) {
        if let Some(tag) = ended.item_of
            && ended.keys != 1
        {
            let problem = format!(
                "an item of `{tag}` is a mapping of one key, not {} keys (Ansible's YAML loader \
                 refuses it)",
                ended.keys
            );
            self.refuse(ended.start, Some((problem, Refused::TagMismatch)));
        }
        if ended.anchor != 0 {
            let shape = if ended.key_next.is_some() {
                Shape::Mapping { keys: ended.keys }
            } else {
                Shape::Sequence {
                    of_mappings: ended.of_mappings,
                }
            };
            self.shapes.insert(ended.anchor, shape);
        }
    }
}

/// An open collection in [`stream`](super::stream).
pub(super) struct Open {
    /// Its anchor (0: none).
    pub(super) anchor: usize,
    /// The tallest node in it so far.
    pub(super) tallest: usize,
    /// A mapping's: whether a key comes next. `None` for a sequence.
    pub(super) key_next: Option<bool>,
    /// Where it starts.
    pub(super) start: Marker,
    /// A mapping's keys so far.
    pub(super) keys: usize,
    /// A mapping that is an `!!omap` or `!!pairs` item: that tag; it has
    /// one key.
    pub(super) item_of: Option<&'static str>,
    /// A mapping's: the value that comes next is a merge key's.
    pub(super) merge_value: bool,
    /// A sequence's: what each item must be.
    pub(super) items: Wants,
    /// A sequence's: whether every item so far is a mapping.
    pub(super) of_mappings: bool,
}

impl Open {
    /// A mapping `construct_mapping` builds, whose `flatten_mapping`
    /// reads a `<<` key as a merge key and a `=` key as text (not an
    /// `!!omap` or `!!pairs` item).
    fn flattened(&self) -> bool {
        self.key_next.is_some() && self.item_of.is_none()
    }

    /// What the node starting in it must be (`as_key` for a mapping's
    /// key).
    fn wants(&self, as_key: bool) -> Wants {
        match self.key_next {
            Some(_) if self.merge_value && !as_key => Wants::MergeValue,
            Some(_) => Wants::Anything,
            None => self.items,
        }
    }
}

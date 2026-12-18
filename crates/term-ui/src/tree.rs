//! The runner's tree (term-ui spec, "Task runner"; proto-runner's reviewed
//! look): steps in tree order (each parent's children in start order, each
//! subtree whole), each a branch with its label and time, the
//! times ending in one column, notices and output lines hanging under it.
//! Pure: it turns state into lines, and the runner decides where they go
//! (printed for good, or the live area).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use sb_cli_core::theme::{Role, Theme};

use crate::runner::Labels;
use crate::style::paint;
use crate::text::wrap_line;

/// The column times end in at least: proto-runner's reviewed layout, 64,
/// and two more since times show tenths (decision 13), so `59.9s` leaves a
/// label the room `59s` did; further right when a line needs it, never
/// past the screen.
const COLUMN: usize = 66;
/// The least space between a label and its time, so an ending's reason
/// (`interrupted · 12.0s`) never reads as part of the label (the
/// maintainer, 2026-11-04, trying decision 11's first version); fewer
/// on a screen too narrow for three. Plain end lines use it too, always
/// in full (`runner::end_line`).
pub(crate) const GAP: usize = 3;
/// Output lines shown under a running or interrupted step: sb-go's 8
/// (`liveTaskOutputLines`).
pub(crate) const TAIL: usize = 8;
/// Output lines a failed step shows: its last 10 (the spec's failure block),
/// so each step keeps that many.
const KEPT: usize = 10;
/// The braille spinner (decision 7).
pub(crate) const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// termtree's glyphs with a rounded last branch, the reviewed tree.
/// termtree draws only a finished tree in one go, so the runner borrows
/// its glyph set and draws branches line by line
/// (<https://docs.rs/termtree/1.0.0/termtree/struct.GlyphPalette.html>).
const GLYPHS: termtree::GlyphPalette = termtree::GlyphPalette {
    last_item: "╰",
    ..termtree::GlyphPalette::new()
};

/// How a step ended, or that it hasn't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Running,
    Done,
    Failed,
    Interrupted,
    Stopped,
    SubStepFailed,
}

struct Notice {
    warn: bool,
    text: String,
}

struct Node {
    parent: Option<usize>,
    depth: usize,
    /// Latest non-gone direct child id, maintained incrementally for O(1)
    /// [`Tree::last`] checks.
    last_child: Option<usize>,
    /// Count of [`Status::Running`] nodes in this node's subtree (self
    /// included), maintained incrementally for O(1) [`Tree::settled`].
    running_in_subtree: usize,
    labels: Labels,
    status: Status,
    started: Instant,
    elapsed: Option<Duration>,
    tail: VecDeque<String>,
    notices: Vec<Notice>,
    /// A failed step's error, line by line, as it may be shown.
    error: Vec<String>,
    /// Why a failed step failed, short, before its time (a failed
    /// child's `exit 3`).
    reason: Option<String>,
    /// At the end of a run where every step succeeded: a transient step,
    /// or a step under one, out of the tree (`Labels::transient`).
    gone: bool,
}

/// What drawing needs besides the tree: the theme, whether colour is on,
/// the screen's size, the spinner frame and the time now.
pub(crate) struct Draw<'a> {
    pub theme: &'a Theme,
    pub colour: bool,
    pub width: usize,
    pub rows: usize,
    pub frame: usize,
    pub now: Instant,
}

impl Draw<'_> {
    fn paint(&self, role: Role, text: &str) -> String {
        paint(self.theme, role, self.colour, text)
    }
}

/// The steps under the run's title (the runner prints the title itself).
#[derive(Default)]
pub(crate) struct Tree {
    /// Steps by id, in start order.
    nodes: Vec<Node>,
    /// Step ids in tree order, the order they are drawn in: a step goes
    /// after its parent's last descendant, so a step started late inside
    /// a nested sibling still sits in its subtree. Kept here because
    /// termtree only draws a finished tree (see `GLYPHS`).
    order: Vec<usize>,
    /// Steps before this position in `order` are printed for good. Only a
    /// running step gains children and a running step isn't printed, so
    /// a new step always lands after them.
    printed: usize,
    ended: bool,
    /// A transient step has started: nothing more is printed until the
    /// run ends (`Labels::transient`).
    holding: bool,
    /// A step ended other than done: at the end, the whole tree stays.
    failed: bool,
    /// Where the run's log is (`RunLog::pointer`), for a failure's block.
    pointer: Option<String>,
    /// The furthest right the times have ended: later lines, printed or
    /// live, never end left of it.
    column: usize,
    /// Latest non-gone top-level node id, maintained incrementally for O(1)
    /// [`Tree::last`] checks.
    last_live_top: Option<usize>,
    /// Total [`Status::Running`] steps in the tree.
    running_count: usize,
}

/// A run of collapsed steps in the live tree: its first step, how many
/// steps it holds and how many of them failed.
struct Run {
    head: usize,
    steps: usize,
    failed: usize,
}

/// A step line's pieces before its time column is known.
struct Parts {
    lead: String,
    role: Role,
    left: String,
    right: String,
    right_role: Role,
}

/// A failed step's time column: its reason first, if it has one (`exit 3
/// · 2.0s`), for the live tree and plain end lines alike.
pub(crate) fn failed_time(reason: Option<&str>, elapsed: Duration) -> String {
    match reason {
        Some(reason) => format!("{reason} · {}", time(elapsed)),
        None => time(elapsed),
    }
}

/// A step's time, live and finished (decision 13): under a minute in
/// tenths of a second (`0.3s`, `59.9s`), cut rather than rounded so a time
/// under a minute never reads `60.0s`; from a minute on, sb-go's
/// `FormatDuration` (`1m 2s`, `1h 3m`, `1d 2h`: whole units, a zero minor
/// unit left out). Why not sb-host's `format_duration`, which is that
/// form: term-ui doesn't depend on sb-host (the capability map), and the
/// tenths are term-ui's own. Why not indicatif's `HumanDuration`
/// (<https://docs.rs/indicatif/0.18.6/indicatif/struct.HumanDuration.html>):
/// one unit, rounded, no tenths; jiff's friendly `SpanPrinter`
/// (<https://docs.rs/jiff/1.1.1/jiff/fmt/friendly/struct.SpanPrinter.html>):
/// every unit up to hours (`1h 3m 5s`), and not a term-ui dependency;
/// std's `{:.1?}`: it rounds (`60.0s`) and has no minutes.
pub(crate) fn time(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    let (minute, hour, day) = (60, 60 * 60, 24 * 60 * 60);
    if secs < minute {
        return format!("{secs}.{}s", elapsed.subsec_millis() / 100);
    }
    let (major, minor, units) = if secs < hour {
        (secs / minute, secs % minute, ("m", "s"))
    } else if secs < day {
        (secs / hour, secs / minute % 60, ("h", "m"))
    } else {
        (secs / day, secs / hour % 24, ("d", "h"))
    };
    if minor > 0 {
        format!("{major}{} {minor}{}", units.0, units.1)
    } else {
        format!("{major}{}", units.0)
    }
}

/// Decimal digit count of `n` (at least 1).
fn digits(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |p| p as usize + 1)
}

/// Display width of [`time(elapsed)`] without allocating a string.
fn time_width(elapsed: Duration) -> usize {
    let secs = elapsed.as_secs();
    let (minute, hour, day) = (60, 60 * 60, 24 * 60 * 60);
    if secs < minute {
        // "{secs}.{tenths}s"
        return digits(secs) + 3;
    }
    let (major, minor) = if secs < hour {
        (secs / minute, secs % minute)
    } else if secs < day {
        (secs / hour, secs / minute % 60)
    } else {
        (secs / day, secs / hour % 24)
    };
    if minor > 0 {
        // "{major}{u} {minor}{u}"
        digits(major) + 1 + 1 + digits(minor) + 1
    } else {
        // "{major}{u}"
        digits(major) + 1
    }
}

impl Tree {
    /// Start a step under `parent` (none: at the top).
    pub fn add(&mut self, parent: Option<usize>, labels: Labels, now: Instant) -> usize {
        let id = self.nodes.len();
        let depth = parent.map_or(0, |p| self.nodes[p].depth + 1);
        let at = match parent {
            Some(p) => {
                let parent_depth = self.nodes[p].depth;
                self.order
                    .iter()
                    .position(|&n| n == p)
                    .map_or(self.order.len(), |pos| {
                        pos + 1
                            + self.order[pos + 1..]
                                .iter()
                                .take_while(|&&n| self.nodes[n].depth > parent_depth)
                                .count()
                    })
            }
            None => self.order.len(),
        };
        self.order.insert(at, id);
        self.holding |= labels.transient;
        match parent {
            Some(p) => self.nodes[p].last_child = Some(id),
            None => self.last_live_top = Some(id),
        }
        let mut ancestor = parent;
        while let Some(p) = ancestor {
            self.nodes[p].running_in_subtree += 1;
            ancestor = self.nodes[p].parent;
        }
        self.running_count += 1;
        self.nodes.push(Node {
            parent,
            depth,
            last_child: None,
            running_in_subtree: 1,
            labels,
            status: Status::Running,
            started: now,
            elapsed: None,
            tail: VecDeque::new(),
            notices: Vec::new(),
            error: Vec::new(),
            reason: None,
            gone: false,
        });
        id
    }

    /// Whether any step in the tree is still running.
    pub fn has_running(&self) -> bool {
        self.running_count > 0
    }

    /// The newest top-level step, if a step has started.
    pub fn last_top(&self) -> Option<usize> {
        self.nodes.iter().rposition(|n| n.parent.is_none())
    }

    /// Step `id`'s running label, naming it in the run log.
    pub fn running_label(&self, id: usize) -> &str {
        &self.nodes[id].labels.running
    }

    pub fn notice(&mut self, id: usize, warn: bool, text: impl Into<String>) {
        self.nodes[id].notices.push(Notice {
            warn,
            text: text.into(),
        });
    }

    /// One output line; only the newest [`KEPT`] are kept.
    pub fn output(&mut self, id: usize, line: impl Into<String>) {
        let tail = &mut self.nodes[id].tail;
        tail.push_back(line.into());
        if tail.len() > KEPT {
            tail.pop_front();
        }
    }

    /// Where the run's log is, shown under a failed step.
    pub fn set_pointer(&mut self, pointer: Option<String>) {
        self.pointer = pointer;
    }

    /// Where the run's log is, if it is logged.
    pub fn pointer(&self) -> Option<&str> {
        self.pointer.as_deref()
    }

    /// A failed step's error, line by line, shown under it.
    pub fn set_error(&mut self, id: usize, lines: Vec<String>) {
        self.nodes[id].error = lines;
    }

    /// A failed step's short reason, shown before its time.
    pub fn set_reason(&mut self, id: usize, reason: Option<String>) {
        self.nodes[id].reason = reason;
    }

    /// Every step's status, in start order (for tests).
    #[cfg(test)]
    pub fn statuses(&self) -> Vec<Status> {
        self.nodes.iter().map(|n| n.status).collect()
    }

    /// Whether step `id` is still running.
    pub fn is_running(&self, id: usize) -> bool {
        self.nodes[id].status == Status::Running
    }

    /// End step `id`, once: a later ending is ignored.
    pub fn finish(&mut self, id: usize, status: Status, now: Instant) {
        debug_assert_ne!(status, Status::Running, "finish requires a terminal status");
        if self.nodes[id].status != Status::Running {
            return;
        }
        {
            let node = &mut self.nodes[id];
            node.status = status;
            node.elapsed = Some(now.duration_since(node.started));
        }
        self.failed |= status != Status::Done;
        self.running_count -= 1;
        let mut at = Some(id);
        while let Some(n) = at {
            self.nodes[n].running_in_subtree -= 1;
            at = self.nodes[n].parent;
        }
    }

    /// Whether step `id` or a step above it is transient: a run whose
    /// steps all succeed leaves none of its lines (`Labels::transient`).
    pub fn held(&self, id: usize) -> bool {
        let mut at = Some(id);
        while let Some(n) = at {
            if self.nodes[n].labels.transient {
                return true;
            }
            at = self.nodes[n].parent;
        }
        false
    }

    /// Whether a transient step has started: from then on, lines wait for
    /// the run's end (`Labels::transient`).
    pub fn holding(&self) -> bool {
        self.holding
    }

    /// Whether a step ended other than done (failed, interrupted, stopped).
    pub fn failed(&self) -> bool {
        self.failed
    }

    /// Whether no step has started.
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The run is over: the last top-level step's place is known. When
    /// every step succeeded, the transient ones leave the tree with their
    /// subtrees; when one didn't, the whole tree stays.
    pub fn end(&mut self) {
        self.ended = true;
        if self.failed {
            return;
        }
        for id in 0..self.nodes.len() {
            if self.held(id) {
                self.nodes[id].gone = true;
            }
        }
        let nodes = &self.nodes;
        self.order.retain(|&n| !nodes[n].gone);
        self.last_live_top = None;
        for node in &mut self.nodes {
            node.last_child = None;
        }
        for id in 0..self.nodes.len() {
            if self.nodes[id].gone {
                continue;
            }
            match self.nodes[id].parent {
                Some(p) => self.nodes[p].last_child = Some(id),
                None => self.last_live_top = Some(id),
            }
        }
    }

    /// Whether `id` is its parent's last child, once known: a later sibling
    /// says no (one gone at the run's end doesn't count); a finished
    /// parent (or the run's end, at the top) says yes. While a run holds
    /// its steps, nothing is printed, so a transient sibling that may yet
    /// go only shapes the live area.
    fn last(&self, id: usize) -> Option<bool> {
        let parent = self.nodes[id].parent;
        let last_sibling = match parent {
            Some(p) => self.nodes[p].last_child,
            None => self.last_live_top,
        };
        if last_sibling != Some(id) {
            return Some(false);
        }
        let parent_done = match parent {
            Some(p) => self.nodes[p].status != Status::Running,
            None => self.ended,
        };
        parent_done.then_some(true)
    }

    /// The columns in front of `id`'s branch: "│   " under an ancestor
    /// that isn't last, spaces under one that is.
    fn indent(&self, id: usize) -> String {
        let mut columns = Vec::new();
        let mut at = self.nodes[id].parent;
        while let Some(p) = at {
            columns.push(self.skip(p));
            at = self.nodes[p].parent;
        }
        columns.reverse();
        columns.concat()
    }

    /// What continues `id`'s branch below its own line.
    fn skip(&self, id: usize) -> String {
        let skip = match self.last(id) {
            Some(true) => GLYPHS.last_skip,
            _ => GLYPHS.middle_skip,
        };
        format!("{skip}{}", GLYPHS.skip_indent)
    }

    /// Step `id`'s line before its time column is known: the branch, the
    /// label for its status, and its time (with the ending's reason).
    fn parts(&self, id: usize, d: &Draw) -> Parts {
        let node = &self.nodes[id];
        let item = match self.last(id) {
            Some(true) => GLYPHS.last_item,
            _ => GLYPHS.middle_item,
        };
        let lead = format!("{}{item}{}", self.indent(id), GLYPHS.item_indent);
        let elapsed = node
            .elapsed
            .unwrap_or_else(|| d.now.duration_since(node.started));
        let shown = time(elapsed);
        let running = &node.labels.running;
        let (role, left, right) = match node.status {
            Status::Running => (
                Role::Accent,
                format!("{} {running}", SPINNER[d.frame % SPINNER.len()]),
                shown,
            ),
            Status::Done => (Role::Ok, format!("✓ {}", node.labels.done), shown),
            Status::Failed => (
                Role::Problem,
                format!("✗ {}", node.labels.failure.as_deref().unwrap_or(running)),
                failed_time(node.reason.as_deref(), elapsed),
            ),
            Status::Interrupted => (
                Role::Warn,
                format!("✗ {running}"),
                format!("interrupted · {shown}"),
            ),
            Status::Stopped => (
                Role::Warn,
                format!("✗ {running}"),
                format!("stopped · {shown}"),
            ),
            Status::SubStepFailed => (
                Role::Warn,
                format!("✗ {running}"),
                format!("sub-step failed · {shown}"),
            ),
        };
        let right_role = match node.status {
            Status::Running | Status::Done => Role::Muted,
            _ => role,
        };
        Parts {
            lead,
            role,
            left,
            right,
            right_role,
        }
    }

    /// Step `id`'s line, its time ending in `column`; a label too long
    /// for it is cut with `…` to leave `GAP` spaces before the time.
    fn line(&self, id: usize, d: &Draw, column: usize) -> String {
        let Parts {
            lead,
            role,
            left,
            right,
            right_role,
        } = self.parts(id, d);
        // A screen too narrow for the whole gap gets fewer spaces.
        let spare = column.saturating_sub(width(&lead) + width(&right));
        let gap = GAP.min(spare).max(1);
        let room = spare.saturating_sub(gap);
        let left = cut(&left, room);
        let painted = d.paint(role, &left);
        let left = console::pad_str(&painted, room, console::Alignment::Left, None);
        let line = format!(
            "{}{left}{}{}",
            d.paint(Role::Faint, &lead),
            " ".repeat(gap),
            d.paint(right_role, &right)
        );
        // A screen too narrow even for the branch and the time: the whole
        // line is cut to it, so a live line never wraps (console keeps
        // escape codes whole; see `cut`).
        if width(&line) > column {
            console::truncate_str(&line, column, "…").into_owned()
        } else {
            line
        }
    }

    /// Natural display width of step `id`'s line (`lead + left + GAP + right`)
    /// without allocating its formatted strings.
    fn step_width(&self, id: usize, d: &Draw) -> usize {
        let node = &self.nodes[id];
        // Each ancestor skip ("│   " / "    ") and the step's own branch
        // ("├── " / "╰── ") is 4 columns wide.
        let lead = (node.depth + 1) * 4;
        let label = match node.status {
            Status::Done => node.labels.done.as_str(),
            Status::Failed => node
                .labels
                .failure
                .as_deref()
                .unwrap_or(&node.labels.running),
            Status::Running | Status::Interrupted | Status::Stopped | Status::SubStepFailed => {
                node.labels.running.as_str()
            }
        };
        // Status glyph (1 col) + space (1 col) + label.
        let left = 2 + width(label);
        let elapsed = node
            .elapsed
            .unwrap_or_else(|| d.now.duration_since(node.started));
        let shown = time_width(elapsed);
        let right = match node.status {
            Status::Running | Status::Done => shown,
            // "{reason} · {shown}": " · " is 3 display columns.
            Status::Failed => node
                .reason
                .as_deref()
                .map_or(shown, |reason| width(reason) + 3 + shown),
            // "interrupted · " (14 cols), "stopped · " (10 cols),
            // "sub-step failed · " (18 cols), matching `parts`.
            Status::Interrupted => 14 + shown,
            Status::Stopped => 10 + shown,
            Status::SubStepFailed => 18 + shown,
        };
        lead + left + GAP + right
    }

    /// Where the times of the steps not yet printed end: one column, past
    /// every one's whole line, so no label is cut while the screen has
    /// room (decision 11); at least `COLUMN`, never left of where times
    /// have ended before (so the live area doesn't jump left when a label
    /// shrinks), never past the screen. Why not tabled or indicatif:
    /// tabled lays out a whole table at once and indicatif's template
    /// widths are fixed, so neither keeps one column that only moves
    /// right across printed and live lines.
    fn column(&self, d: &Draw) -> usize {
        let needed = self.order[self.printed..]
            .iter()
            .map(|&id| self.step_width(id, d))
            .max()
            .unwrap_or(0);
        needed.max(self.column).max(COLUMN).min(d.width)
    }

    /// Lines under `id`: its notices (bullets: `›` info, orange `!`
    /// warning), then its newest output lines while it runs, or kept after
    /// a failure or an interruption.
    fn under(&self, id: usize, d: &Draw, live: bool, tail_shown: usize) -> Vec<String> {
        let node = &self.nodes[id];
        let lead_text = format!("{}{}", self.indent(id), self.skip(id));
        let lead = d.paint(Role::Faint, &lead_text);
        // Live, a step shows its newest notices under a count of the
        // earlier ones, so many warnings can't outgrow the screen; the
        // finished tree prints them all.
        let cap = (d.rows / 4).clamp(1, TAIL);
        let hidden = if live {
            node.notices.len().saturating_sub(cap)
        } else {
            0
        };
        let room = d.width.saturating_sub(width(&lead_text));
        // Notices, the failure block and kept output lines: cut to the
        // screen while live (the live area draws one row per line), and
        // in the finished tree whole, wrapped inside the tree: each
        // continuation row starts with the guide lines and indent of the
        // line it continues, so nothing is lost and no row reaches the
        // terminal's own wrap (ui-L4, plan decision 35). Below two
        // columns of room (a wide character needs two) it is cut.
        // termtree's `with_multiline` does this only for the items of a
        // whole tree it draws itself (see `GLYPHS`).
        let fit = |text: &str, room: usize| {
            if live || room < 2 {
                vec![cut(text, room)]
            } else {
                wrap_line(text, room, true)
            }
        };
        let mut lines: Vec<String> = Vec::new();
        if hidden > 0 {
            let count = format!("… {hidden} earlier");
            lines.push(format!("{lead}{}", d.paint(Role::Muted, &count)));
        }
        for notice in node.notices.iter().skip(hidden) {
            // A notice's continuation rows start under its text, past the
            // mark.
            for (i, text) in fit(&notice.text, room.saturating_sub(2)).iter().enumerate() {
                let row = match (i, notice.warn) {
                    (0, true) => format!("{} {text}", d.paint(Role::Warn, "!")),
                    (_, true) => format!("  {text}"),
                    (0, false) => d.paint(Role::Muted, &format!("› {text}")),
                    (_, false) => d.paint(Role::Muted, &format!("  {text}")),
                };
                lines.push(format!("{lead}{row}"));
            }
        }
        // The failure block: the error, every line, under the step.
        if node.status == Status::Failed {
            for line in &node.error {
                lines.extend(
                    fit(line, room)
                        .iter()
                        .map(|text| format!("{lead}{}", d.paint(Role::Problem, text))),
                );
            }
        }
        let shown = match node.status {
            Status::Running => tail_shown,
            Status::Failed => KEPT,
            Status::Interrupted => TAIL,
            _ => 0,
        };
        let skip = node.tail.len().saturating_sub(shown);
        for line in node.tail.iter().skip(skip) {
            lines.extend(
                fit(line, room)
                    .iter()
                    .map(|text| format!("{lead}{}", d.paint(Role::Muted, text))),
            );
        }
        // Then where the full output is, when the run is logged, under
        // cli-core's error-block label; its
        // continuation rows start under its text, past the branch.
        if let (Status::Failed, Some(pointer)) = (node.status, &self.pointer) {
            let branch = format!("{}{}", GLYPHS.last_item, GLYPHS.item_indent);
            let under = " ".repeat(width(&branch));
            let texts = fit(&format!("details: {pointer}"), room.saturating_sub(4));
            for (i, text) in texts.iter().enumerate() {
                let branch = if i == 0 { &branch } else { &under };
                lines.push(format!(
                    "{lead}{}{}",
                    d.paint(Role::Faint, branch),
                    d.paint(Role::Muted, text)
                ));
            }
        }
        lines
    }

    /// Output lines shown per running step: up to 8, all running steps'
    /// tails together within half the screen's height (decision 7).
    fn tail_shown(&self, rows: usize) -> usize {
        let running = self
            .nodes
            .iter()
            .filter(|n| n.status == Status::Running && !n.tail.is_empty())
            .count()
            .max(1);
        (rows / 2 / running).clamp(1, TAIL)
    }

    /// How many lines step `id` takes in the live tree (its own line plus
    /// what hangs under it), without allocating any strings.
    fn live_line_count(&self, id: usize, notice_cap: usize, tail_shown: usize) -> usize {
        let node = &self.nodes[id];
        let hidden = node.notices.len().saturating_sub(notice_cap);
        let notices = usize::from(hidden > 0) + (node.notices.len() - hidden);
        let error = if node.status == Status::Failed {
            node.error.len()
        } else {
            0
        };
        let shown = match node.status {
            Status::Running => tail_shown,
            Status::Failed => KEPT,
            Status::Interrupted => TAIL,
            _ => 0,
        };
        let tail = node.tail.len().min(shown);
        let pointer = usize::from(node.status == Status::Failed && self.pointer.is_some());
        1 + notices + error + tail + pointer
    }

    /// Whether `id` and everything under it have ended.
    fn settled(&self, id: usize) -> bool {
        self.nodes[id].running_in_subtree == 0
    }

    /// Take printable lines and build the live area in one pass, sharing the
    /// computed time column.
    pub fn frame(&mut self, d: &Draw) -> (Vec<String>, Vec<String>) {
        let column = self.column(d);
        self.column = self.column.max(column);
        let printed = self.take_printable_with_column(d, column);
        let live = if self.printed == self.order.len() {
            Vec::new()
        } else {
            self.live_with_column(d, column)
        };
        (printed, live)
    }

    /// Take the lines that can be printed for good, in tree order: none
    /// until the run's end, then the whole tree (decision 14: printed
    /// once, every line in one column, the column over every step; and
    /// at the end it is known which transient steps stay, decision 12).
    pub fn take_printable(&mut self, d: &Draw) -> Vec<String> {
        let column = self.column(d);
        // The furthest right so far, kept, so the live area never moves
        // left (decision 11).
        self.column = self.column.max(column);
        self.take_printable_with_column(d, column)
    }

    fn take_printable_with_column(&mut self, d: &Draw, column: usize) -> Vec<String> {
        let mut out = Vec::new();
        if !self.ended {
            return out;
        }
        let mut printed = self.printed;
        let tail_shown = self.tail_shown(d.rows);
        // A bounded loop over the steps not yet printed.
        for &next in &self.order[self.printed..] {
            if !self.settled(next) || self.last(next).is_none() {
                break;
            }
            out.push(self.line(next, d, column));
            out.extend(self.under(next, d, false, tail_shown));
            printed += 1;
        }
        self.printed = printed;
        out
    }

    /// The live lines: every step not yet printed, in tree order, with what
    /// hangs under it. A tree taller than the screen collapses its oldest
    /// settled steps (each with its subtree and what hangs under it) to
    /// "… N finished" (", M failed" in the warning role when failed
    /// steps are among them) until it fits, so the running steps and their
    /// output stay in view (ui-M1, hardening plan decision 17); the
    /// finished tree still prints every step (`take_printable`).
    ///
    /// Why not indicatif or ratatui: both clip a draw taller than the
    /// terminal and neither picks what to keep. indicatif stops drawing
    /// the bar's lines at the terminal's height (`draw_to_term`, "Stop
    /// here if printing this bar would exceed the terminal height",
    /// <https://docs.rs/indicatif/0.18.6/src/indicatif/draw_target.rs.html>),
    /// which hid the running step at the bottom; ratatui's inline viewport
    /// (not a term-ui dependency) "is clamped to the current terminal
    /// height"
    /// (<https://docs.rs/ratatui/0.30.2/ratatui/enum.Viewport.html#variant.Inline>).
    /// What to collapse is the tree's own rule.
    #[cfg(test)]
    pub fn live(&self, d: &Draw) -> Vec<String> {
        let column = self.column(d);
        self.live_with_column(d, column)
    }

    fn live_with_column(&self, d: &Draw, column: usize) -> Vec<String> {
        let unprinted = &self.order[self.printed..];
        let notice_cap = (d.rows / 4).clamp(1, TAIL);
        let tail_shown = self.tail_shown(d.rows);
        let counts: Vec<usize> = unprinted
            .iter()
            .map(|&id| self.live_line_count(id, notice_cap, tail_shown))
            .collect();
        let mut height: usize = counts.iter().sum();
        // Collapse settled steps from the top until the tree fits, each
        // with its whole subtree (settled too, and right after it in tree
        // order). A step joins the run of collapsed steps just above it
        // when it is a sibling of the run's first step (the step after a
        // collapsed subtree is its sibling or outside its parent); else
        // it starts a run of its own, one "… N finished" line, which also
        // says how many of them failed (Task 57, plan decision 35).
        let mut runs: Vec<Run> = Vec::new();
        let mut collapsed = vec![false; unprinted.len()];
        let mut i = 0;
        while i < unprinted.len() && height > d.rows {
            let id = unprinted[i];
            if !self.settled(id) {
                i += 1;
                continue;
            }
            let joins = i > 0
                && collapsed[i - 1]
                && runs
                    .last()
                    .is_some_and(|run| self.nodes[run.head].parent == self.nodes[id].parent);
            if !joins {
                runs.push(Run {
                    head: id,
                    steps: 0,
                    failed: 0,
                });
                height += 1;
            }
            let depth = self.nodes[id].depth;
            let end = i
                + 1
                + unprinted[i + 1..]
                    .iter()
                    .take_while(|&&below| self.nodes[below].depth > depth)
                    .count();
            let mut failed = 0;
            for j in i..end {
                collapsed[j] = true;
                height -= counts[j];
                failed += usize::from(self.nodes[unprinted[j]].status == Status::Failed);
            }
            if let Some(run) = runs.last_mut() {
                run.steps += end - i;
                run.failed += failed;
            }
            i = end;
        }
        let mut runs = runs.into_iter();
        let mut out = Vec::with_capacity(height);
        for (i, &id) in unprinted.iter().enumerate() {
            if !collapsed[i] {
                out.push(self.line(id, d, column));
                out.extend(self.under(id, d, true, tail_shown));
            } else if let Some(&Run {
                head,
                steps: count,
                failed,
            }) = runs.as_slice().first()
                && head == id
            {
                runs.next();
                let lead = format!(
                    "{}{}{}",
                    self.indent(head),
                    GLYPHS.middle_item,
                    GLYPHS.item_indent
                );
                let (role, text) = if failed > 0 {
                    (Role::Warn, format!("… {count} finished, {failed} failed"))
                } else {
                    (Role::Muted, format!("… {count} finished"))
                };
                let row = format!("{}{}", d.paint(Role::Faint, &lead), d.paint(role, &text));
                // Cut to the screen as a step's line is, so the live
                // area never wraps (console keeps escape codes whole).
                out.push(console::truncate_str(&row, d.width, "…").into_owned());
            }
        }
        out
    }
}

/// `text` cut to `room` columns with `…` (console's cut, which keeps
/// escape codes whole, then no space left before the `…`;
/// <https://docs.rs/console/0.16.6/console/fn.truncate_str.html>), or whole
/// when it fits.
fn cut(text: &str, room: usize) -> String {
    if room == 0 {
        String::new()
    } else if width(text) > room {
        let cut = console::truncate_str(text, room.saturating_sub(1), "");
        format!("{}…", cut.trim_end())
    } else {
        text.to_string()
    }
}

/// Display width, escape codes left out.
fn width(text: &str) -> usize {
    console::measure_text_width(text)
}

#[cfg(test)]
mod tests;

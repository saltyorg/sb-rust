//! The config grammar and its actions: one design found by name.
//!
//! Ported from boxes 2.3.2's `src/parser.y` and `src/parsecode.c`
//! (Copyright (c) 1999-2026 Thomas Jensen and the boxes contributors,
//! GPL-3.0-only). Each function below is one or more states of bison's
//! automaton for `parser.y`: it reads a lookahead token exactly where
//! bison does, so every message carries bison's line number, and errors
//! recover as bison's do: back to the file's level, the `error` token
//! shifted, tokens dropped until a `BOX`, a `parent` or the end, and no
//! "syntax error" printed until three tokens were shifted since the last
//! one. Speed mode is kept: a design that isn't asked for is skipped
//! through that same recovery, and the parse ends at the one asked for.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::Messages;
use crate::lexer::{Lexer, SHAPE_NAMES, Tok};
use crate::text::{self, BxStr};

/// shape.h's sides: `north_side`, `east_side`, `south_side`,
/// `west_side`, clockwise, by `shape_t` index.
pub(crate) const SIDES: [[usize; 5]; 4] = [
    [0, 1, 2, 3, 4],
    [4, 5, 6, 7, 8],
    [8, 9, 10, 11, 12],
    [12, 13, 14, 15, 0],
];
/// boxes.h: the sides, by index into `SIDES` and a design's padding.
pub(crate) const BTOP: usize = 0;
pub(crate) const BRIG: usize = 1;
pub(crate) const BBOT: usize = 2;
pub(crate) const BLEF: usize = 3;
pub(crate) const NW: usize = 0;
pub(crate) const NE: usize = 4;
pub(crate) const SE: usize = 8;
pub(crate) const SW: usize = 12;
/// shape.c: `corners`.
const CORNERS: [usize; 4] = [NW, NE, SE, SW];
/// sb's limit on a shape (boxes spec, "Limits").
const MAX_SHAPE_LINES: usize = 256;
const MAX_SHAPE_COLUMNS: usize = 1024;

/// boxes.h: `sentry_t`, one shape of a design.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Shape {
    pub(crate) lines: Vec<BxStr>,
    pub(crate) width: usize,
    pub(crate) height: usize,
    pub(crate) elastic: bool,
}

impl Shape {
    /// shape.c: `isempty`.
    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty() || self.width == 0 || self.height == 0
    }

    /// shape.c: `isdeepempty`: empty, or spaces and tabs only.
    pub(crate) fn is_deep_empty(&self) -> bool {
        self.is_empty()
            || self.lines.iter().all(|l| {
                l.ascii
                    .chars()
                    .take_while(|c| matches!(c, ' ' | '\t'))
                    .count()
                    == self.width
            })
    }

    /// shape.c: `genshape`: spaces only.
    fn blank(width: usize, height: usize, elastic: bool) -> Self {
        Self {
            lines: vec![BxStr::spaces(width); height],
            width,
            height,
            elastic,
        }
    }
}

/// boxes.h: `reprule_t`, a replace rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RepRule {
    pub(crate) search: BxStr,
    pub(crate) replace: BxStr,
    pub(crate) global: bool,
    /// The line it was defined on.
    pub(crate) line: usize,
}

/// boxes.h: `design_t`, what drawing reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Design {
    pub(crate) name: String,
    pub(crate) aliases: Vec<String>,
    /// `defined_in`, as messages show it.
    pub(crate) file: String,
    pub(crate) shape: [Shape; 16],
    pub(crate) minwidth: usize,
    pub(crate) minheight: usize,
    pub(crate) padding: [i64; 4],
    /// `b`, `t` or `n`, or the first letter as the file wrote it.
    pub(crate) indentmode: char,
    pub(crate) reprules: Vec<RepRule>,
    pub(crate) sample: bool,
    /// Its tags, case-folded.
    pub(crate) tags: HashSet<String>,
}

/// How a parse ended other than with its file read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    /// An error, recovered from at the file's level.
    Error,
    /// The design asked for was built (`YYACCEPT`).
    Accept,
    /// `YYABORT`: no designs from this file.
    Abort,
    /// flex's scanner stopped the program.
    Jammed,
    /// boxes 2.3.2 crashes here (a refused character it later reads).
    Crash,
}

type Step<T = ()> = Result<T, Stop>;

/// What the files' level needs from the lookup: `parent :global:` and
/// whether a parent can be opened.
pub(crate) trait Files {
    /// `discover_config_file(1)`, printing its message when nothing is
    /// found.
    fn global(&self, msgs: &mut Messages) -> Option<PathBuf>;
    /// Whether `path` opens for reading (`bx_fopens`).
    fn can_open(&self, path: &Path) -> bool;
}

/// What one file's parse gave.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    /// The design asked for, when this file has it.
    pub(crate) design: Option<Design>,
    /// Its `parent` files, in their order (each once), up to sb's limit on
    /// the config files of a run.
    pub(crate) parents: Vec<PathBuf>,
    /// The other parents it names past that limit, each once.
    pub(crate) more_parents: usize,
    /// flex stopped the program.
    pub(crate) jammed: bool,
    /// boxes would have crashed.
    pub(crate) crashed: bool,
}

/// The parser's state: bison's stack lives in the call stack; this is
/// the lookahead, `yyerrstatus` and `pass_to_bison`.
struct Parser<'a, 'm> {
    lx: Lexer<'a>,
    msgs: &'m mut Messages,
    files: &'m dyn Files,
    wanted: &'m str,
    /// Aliases of the designs found in earlier files.
    child_aliases: &'m [String],
    la: Option<Tok>,
    errstatus: u8,
    speeding: bool,
    skipping: bool,
    num_mandatory: u32,
    time_for_se_check: u32,
    num_shapespec: u32,
    cur: Design,
    parents: Vec<PathBuf>,
    /// Every parent named, recorded or past the limit, as written (boxes
    /// compares the strings: `a//b` isn't `a/b`, though `Path`'s `==`
    /// takes them as one).
    named: HashSet<OsString>,
    more_parents: usize,
}

/// Parses `buf`, the config file `file`, for the design `wanted`
/// (`parse_config_file` in speed mode).
pub(crate) fn parse(
    buf: &[u8],
    file: &str,
    wanted: &str,
    child_aliases: &[String],
    files: &dyn Files,
    msgs: &mut Messages,
) -> Parsed {
    msgs.set_file(file);
    let mut p = Parser {
        lx: Lexer::new(buf),
        msgs,
        files,
        wanted,
        child_aliases,
        la: None,
        errstatus: 0,
        speeding: false,
        skipping: false,
        num_mandatory: 0,
        time_for_se_check: 0,
        num_shapespec: 0,
        cur: Design::default(),
        parents: Vec::new(),
        named: HashSet::new(),
        more_parents: 0,
    };
    p.init_design();
    let end = p.config_file();
    let mut parsed = Parsed {
        parents: std::mem::take(&mut p.parents),
        more_parents: p.more_parents,
        ..Parsed::default()
    };
    match end {
        Err(Stop::Accept) => {
            parsed.design = Some(std::mem::take(&mut p.cur));
        }
        Err(Stop::Jammed) => parsed.jammed = true,
        Err(Stop::Crash) => parsed.crashed = true,
        // YYABORT drops the file's designs and its parents.
        Err(Stop::Abort) => {
            parsed.parents.clear();
            parsed.more_parents = 0;
        }
        Ok(()) | Err(Stop::Error) => {}
    }
    parsed
}

impl Parser<'_, '_> {
    /// parsecode.c: `init_design`.
    fn init_design(&mut self) {
        self.cur = Design {
            indentmode: 'b',
            file: self.msgs.file().to_owned(),
            ..Design::default()
        };
    }

    /// The lookahead, read when there is none.
    fn peek(&mut self) -> Step<&Tok> {
        if self.la.is_none() {
            let tok = self.lx.next(self.msgs).map_err(|_| Stop::Jammed)?;
            self.la = Some(tok);
        }
        Ok(self.la.as_ref().unwrap_or(&Tok::Eof))
    }

    /// The lookahead at the files' level, where every token but a `BOX`, a
    /// `parent` or the end is dropped (bison's error recovery drops it,
    /// with or without a "syntax error" first): read with the lexer told
    /// so, it doesn't build the text of a string it drops.
    fn peek_files(&mut self) -> Step<&Tok> {
        self.lx.dropping = true;
        let read = self.peek().map(drop);
        self.lx.dropping = false;
        read?;
        self.peek()
    }

    /// Shifts the lookahead, giving it back.
    fn shift(&mut self) -> Tok {
        self.errstatus = self.errstatus.saturating_sub(1);
        self.la.take().unwrap_or(Tok::Eof)
    }

    /// bison's `yyerrlab`: a syntax error at the lookahead.
    fn syntax_error(&mut self) -> Stop {
        if self.errstatus == 0 {
            self.error("syntax error");
        }
        // The lookahead that failed again right after a recovery goes.
        // (bison aborts when that is the end of the file, which only the
        // file's level could see again, and it accepts the end.)
        if self.errstatus == 3 {
            self.la = None;
        }
        Stop::Error
    }

    /// `yyerror`: a message at the scanner's line.
    fn error(&mut self, text: &str) {
        self.msgs.at(self.lx.line, text.as_bytes());
    }

    /// A rule that shifts one token when it's `want`.
    fn expect(&mut self, want: &Tok) -> Step {
        if self.peek()? == want {
            self.shift();
            Ok(())
        } else {
            Err(self.syntax_error())
        }
    }

    /// Shifts the lookahead when `pick` takes it, giving what it took;
    /// a syntax error otherwise.
    fn accept<T>(&mut self, pick: impl Fn(&Tok) -> Option<T>) -> Step<T> {
        match pick(self.peek()?) {
            Some(taken) => {
                self.shift();
                Ok(taken)
            }
            None => Err(self.syntax_error()),
        }
    }

    /// After a list's item: `,` (true, more to come) or `close`.
    fn more(&mut self, close: u8) -> Step<bool> {
        self.accept(|t| match t {
            Tok::Sym(b',') => Some(true),
            Tok::Sym(c) if *c == close => Some(false),
            _ => None,
        })
    }

    /// An `ASCII_ID`.
    fn ascii_id(&mut self) -> Step<String> {
        self.accept(|t| match t {
            Tok::AsciiId(id) => Some(id.clone()),
            _ => None,
        })
    }

    /// A rule's `STRING`.
    fn string(&mut self) -> Step<Option<BxStr>> {
        self.accept(|t| match t {
            Tok::Str(s) => Some(s.clone()),
            _ => None,
        })
    }

    /// States 2 and 8: `config_file`, its designs and parents, then the
    /// end of the file.
    fn config_file(&mut self) -> Step {
        let mut have_config = false;
        loop {
            let step = match self.peek_files()? {
                Tok::Eof if have_config => return Ok(()),
                Tok::Box => {
                    self.shift();
                    self.design()
                }
                Tok::Parent => {
                    self.shift();
                    self.parent_def()
                }
                _ => Err(self.syntax_error()),
            };
            match step {
                Ok(()) => {}
                Err(Stop::Error) => {
                    // yyerrlab1: `error` shifted, `design_or_error` reduced.
                    self.errstatus = 3;
                    self.design_or_error();
                }
                Err(other) => return Err(other),
            }
            have_config = true;
        }
    }

    /// `design_or_error: error`'s action.
    fn design_or_error(&mut self) {
        self.cur.aliases.clear();
        if !self.speeding && !self.skipping {
            self.recover();
            self.error("skipping to next design");
            self.skipping = true;
        }
    }

    /// parsecode.c: `recover`.
    fn recover(&mut self) {
        self.num_mandatory = 0;
        self.time_for_se_check = 0;
        self.num_shapespec = 0;
        self.init_design();
    }

    /// `parent_def: YPARENT FILENAME`.
    fn parent_def(&mut self) -> Step {
        let name = self.accept(|t| match t {
            Tok::Filename(name) => Some(name.clone()),
            _ => None,
        })?;
        self.parent_config(name)
    }

    /// parsecode.c: `action_parent_config`.
    fn parent_config(&mut self, name: Option<BxStr>) -> Step {
        let Some(name) = name.filter(|n| !n.mem.is_empty()) else {
            self.skipping = true;
            self.error("parent reference is empty");
            return Err(Stop::Error);
        };
        let colour = self.msgs.colour();
        let path = if name.ascii.eq_ignore_ascii_case(":global:") {
            let Some(global) = self.files.global(self.msgs) else {
                self.skipping = true;
                self.error("parent reference to global config which cannot be found");
                return Err(Stop::Error);
            };
            global
        } else if name.num_visible() == 0
            || name.num_invisible > 0
            || !name.mem.iter().all(|&c| text::is_allowed_in_value(c))
        {
            let shown = name.to_output(colour);
            self.error(&format!(
                "parent reference contains invalid characters: {shown}"
            ));
            return Err(Stop::Error);
        } else {
            let path = PathBuf::from(name.mem.iter().collect::<String>());
            // Named before: recorded, or past the limit already.
            if self.named.contains(path.as_os_str()) {
                return Ok(());
            }
            // Past sb's limit on a run's config files: counted, not opened.
            if self.parents.len() >= crate::MAX_FILES {
                self.named.insert(path.into_os_string());
                self.more_parents += 1;
                return Ok(());
            }
            if !self.files.can_open(&path) {
                self.skipping = true;
                let shown = name.to_output(colour);
                self.error(&format!("parent config file not found: {shown}"));
                return Err(Stop::Error);
            }
            path
        };
        if self.named.insert(path.clone().into_os_string()) {
            if self.parents.len() >= crate::MAX_FILES {
                self.more_parents += 1;
            } else {
                self.parents.push(path);
            }
        }
        Ok(())
    }

    /// States 6 to 71: `design: YBOX design_id $@2 layout YEND ASCII_ID`.
    fn design(&mut self) -> Step {
        if self.peek()? == &Tok::BxWord {
            self.shift();
            self.error("box design name must consist of printable standard ASCII characters.");
            return Err(Stop::Error);
        }
        let name = self.ascii_id()?;
        if self.peek()? == &Tok::Sym(b',') {
            self.shift();
            loop {
                let alias = self.ascii_id()?;
                self.add_alias(alias);
                if self.peek()? != &Tok::Sym(b',') {
                    break;
                }
                self.shift();
            }
        }
        self.start_parsing_design(&name)?;
        self.layout_item()?;
        while self.peek()? != &Tok::End {
            self.layout_item()?;
        }
        self.shift();
        let end_name = self.ascii_id()?;
        self.add_design(&name, &end_name)
    }

    /// parsecode.c: `action_add_alias` (the names of this file's earlier
    /// designs aren't kept in speed mode, so only the earlier files'
    /// aliases matter).
    fn add_alias(&mut self, alias: String) {
        if !self
            .child_aliases
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&alias))
        {
            self.cur.aliases.push(alias);
        }
    }

    /// parsecode.c: `action_start_parsing_design` and `design_needed`.
    fn start_parsing_design(&mut self, name: &str) -> Step {
        self.speeding = false;
        self.skipping = false;
        name.clone_into(&mut self.cur.name);
        let wanted = self.wanted;
        let needed = name.eq_ignore_ascii_case(wanted)
            || self
                .cur
                .aliases
                .iter()
                .any(|a| a.eq_ignore_ascii_case(wanted));
        if needed {
            Ok(())
        } else {
            self.speeding = true;
            Err(Stop::Error)
        }
    }

    /// parsecode.c: `action_add_design`, in speed mode.
    fn add_design(&mut self, name: &str, end_name: &str) -> Step {
        if !name.eq_ignore_ascii_case(end_name) {
            self.error("box design name differs at BOX and END");
            return Err(Stop::Error);
        }
        if self.num_mandatory < 3 {
            self.error("entries SAMPLE, SHAPES, and ELASTIC are mandatory");
            return Err(Stop::Error);
        }
        Err(Stop::Accept)
    }

    /// States 18 and 34: one `entry` or `block` of `layout`.
    fn layout_item(&mut self) -> Step {
        match self.peek()? {
            Tok::Shapes => {
                self.shift();
                self.shapes()
            }
            Tok::Elastic => {
                self.shift();
                self.elastic()
            }
            Tok::Padding => {
                self.shift();
                self.padding()
            }
            Tok::Sample => {
                self.shift();
                let sample = self.string()?;
                self.expect(&Tok::EndSample)?;
                self.sample_block(sample)
            }
            Tok::Replace | Tok::Reverse => self.rule(),
            Tok::ChgDel => {
                self.shift();
                self.expect(&Tok::DelimSpec)
            }
            Tok::Tags => {
                self.shift();
                self.tags()
            }
            Tok::Keyword(keyword) => {
                let keyword = keyword.clone();
                self.shift();
                let value = self.string()?;
                self.record_keyword(&keyword, value)
            }
            Tok::BxWord | Tok::AsciiId(_) => {
                self.shift();
                self.string().map(drop)
            }
            _ => Err(self.syntax_error()),
        }
    }

    /// parsecode.c: `action_record_keyword`.
    fn record_keyword(&mut self, keyword: &str, value: Option<BxStr>) -> Step {
        let bad = value.as_ref().map_or(Some(0), |v| {
            v.mem.iter().position(|&c| !text::is_allowed_in_value(c))
        });
        if let Some(pos) = bad {
            self.error(&format!(
                "invalid character in string value at position {pos}"
            ));
            return Err(Stop::Error);
        }
        if keyword.eq_ignore_ascii_case("indent") {
            let val = value.map_or_default(|v| v.ascii);
            if ["text", "box", "none"]
                .iter()
                .any(|w| val.eq_ignore_ascii_case(w))
            {
                self.cur.indentmode = val.chars().next().unwrap_or('b');
            } else {
                self.error("indent keyword must be followed by \"text\", \"box\", or \"none\"");
                return Err(Stop::Error);
            }
        }
        Ok(())
    }

    /// `YTAGS '(' tag_list ')' | YTAGS tag_entry`.
    fn tags(&mut self) -> Step {
        if self.peek()? == &Tok::Sym(b'(') {
            self.shift();
            loop {
                let tag = self.string()?;
                self.tag_record(tag)?;
                if !self.more(b')')? {
                    return Ok(());
                }
            }
        }
        let tag = self.string()?;
        self.tag_record(tag)
    }

    /// parsecode.c: `tag_record`; its faults are printed and tolerated.
    fn tag_record(&mut self, tag: Option<BxStr>) -> Step {
        let tag = tag.ok_or(Stop::Crash)?;
        if tag.num_invisible > 0 {
            self.error("invalid tag");
            return Ok(());
        }
        let mut start = 0;
        loop {
            let comma = tag.find_visible(',', start);
            let piece = tag.trimdup(start, comma.unwrap_or(tag.num_visible()));
            self.tag_add(&piece);
            match comma {
                Some(c) => start = c + 1,
                None => return Ok(()),
            }
        }
    }

    /// parsecode.c: `tag_add`, with tools.c's strict `is_ascii_id`
    /// (`^(?!.*?--|none)[a-z][a-z0-9-]*(?<!-)$`).
    fn tag_add(&mut self, tag: &BxStr) {
        let s: String = tag.mem.iter().collect();
        let valid = !s.contains("--")
            && !s.starts_with("none")
            && s.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && s.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
            && !s.ends_with('-');
        let shown = tag.to_output(self.msgs.colour());
        if !valid {
            self.error(&format!("invalid tag -- {shown}"));
        } else if !self.cur.tags.insert(tag.ascii.to_ascii_lowercase()) {
            self.error(&format!("duplicate tag -- {shown}"));
        }
    }

    /// `YSAMPLE STRING YENDSAMPLE`: parsecode.c's `action_sample_block`.
    fn sample_block(&mut self, sample: Option<BxStr>) -> Step {
        if self.cur.sample {
            self.error("duplicate SAMPLE block");
            return Err(Stop::Error);
        }
        // find_first_nonblank_line, then empty or not.
        let mem = sample.map_or_default(|s| s.mem);
        let mut line_start = 0;
        let mut i = 0;
        while i < mem.len() {
            while i < mem.len() && (text::uc_is_blank(mem[i]) || mem[i] == '\r') {
                i += 1;
            }
            if i < mem.len() && mem[i] == '\n' {
                i += 1;
                line_start = i;
            } else {
                break;
            }
        }
        if line_start >= mem.len() {
            self.error("SAMPLE block must not be empty");
            return Err(Stop::Error);
        }
        self.cur.sample = true;
        self.num_mandatory += 1;
        Ok(())
    }

    /// `YREPLACE rflag STRING YWITH STRING` and `YREVERSE rflag STRING
    /// YTO STRING`: parsecode.c's `action_add_regex_rule`.
    fn rule(&mut self) -> Step {
        let replace = self.shift() == Tok::Replace;
        let global = match self.peek()? {
            Tok::RxpFlag(g) => {
                let g = *g;
                self.shift();
                g
            }
            _ => true,
        };
        let search = self.string()?;
        self.expect(if replace { &Tok::With } else { &Tok::To })?;
        let with = self.string()?;
        let (Some(search), Some(with)) = (search, with) else {
            // bxs_strdup(NULL) fails, perror() with errno 0, YYABORT.
            self.msgs.plain("Success");
            return Err(Stop::Abort);
        };
        if replace {
            self.cur.reprules.push(RepRule {
                search,
                replace: with,
                global,
                line: self.lx.line,
            });
        }
        Ok(())
    }

    /// `YPADDING '{' wlist '}'`.
    fn padding(&mut self) -> Step {
        self.expect(&Tok::Sym(b'{'))?;
        loop {
            let area = self.ascii_id()?;
            let value = self.accept(|t| match t {
                Tok::Number(n) => Some(*n),
                _ => None,
            })?;
            self.padding_entry(&area, value);
            if self.peek()? == &Tok::Sym(b'}') {
                self.shift();
                return Ok(());
            }
        }
    }

    /// parsecode.c: `action_padding_entry`: an area by any prefix of its
    /// name, in boxes' order.
    fn padding_entry(&mut self, area: &str, value: i32) {
        if value < 0 {
            self.error(&format!(
                "padding must be a positive integer ({area} {value}) (ignored)"
            ));
            return;
        }
        let v = i64::from(value);
        let is = |full: &str| {
            area.len() <= full.len()
                && full.as_bytes()[..area.len()].eq_ignore_ascii_case(area.as_bytes())
        };
        let p = &mut self.cur.padding;
        if is("all") {
            *p = [v; 4];
        } else if is("horizontal") {
            (p[BRIG], p[BLEF]) = (v, v);
        } else if is("vertical") {
            (p[BTOP], p[BBOT]) = (v, v);
        } else if is("top") {
            p[BTOP] = v;
        } else if is("right") {
            p[BRIG] = v;
        } else if is("left") {
            p[BLEF] = v;
        } else if is("bottom") {
            p[BBOT] = v;
        } else {
            self.error(&format!("invalid padding area {area} (ignored)"));
        }
    }

    /// `YELASTIC '(' elist ')'`.
    fn elastic(&mut self) -> Step {
        self.expect(&Tok::Sym(b'('))?;
        loop {
            let s = self.accept(|t| match t {
                Tok::Shape(s) => Some(*s),
                _ => None,
            })?;
            self.cur.shape[s].elastic = true;
            if !self.more(b')')? {
                break;
            }
        }
        self.num_mandatory += 1;
        self.time_for_se_check += 1;
        if self.time_for_se_check > 1 {
            self.se_check()?;
        }
        Ok(())
    }

    /// `YSHAPES '{' slist '}'`.
    fn shapes(&mut self) -> Step {
        self.expect(&Tok::Sym(b'{'))?;
        let mut first = true;
        loop {
            match self.peek()? {
                Tok::Shape(s) => {
                    let s = *s;
                    self.shift();
                    let shape = self.shape_def()?;
                    self.slist_entry(s, shape)?;
                }
                Tok::Sym(b'}') if !first => {
                    self.shift();
                    break;
                }
                _ => return Err(self.syntax_error()),
            }
            first = false;
        }
        self.finalize_shapes()
    }

    /// `slist_entry: SHAPE shape_def`.
    fn slist_entry(&mut self, s: usize, shape: Shape) -> Step {
        if !self.cur.shape[s].is_empty() {
            self.error(&format!(
                "duplicate specification for {} shape",
                SHAPE_NAMES[s]
            ));
            return Err(Stop::Error);
        }
        if !shape.is_deep_empty() {
            self.num_shapespec += 1;
        }
        self.cur.shape[s] = shape;
        Ok(())
    }

    /// `shape_def: '(' shape_lines ')' | '(' ')'`.
    fn shape_def(&mut self) -> Step<Shape> {
        self.expect(&Tok::Sym(b'('))?;
        let mut shape = Shape::default();
        if self.peek()? == &Tok::Sym(b')') {
            self.shift();
            return Ok(shape);
        }
        loop {
            let line = self.string()?.ok_or(Stop::Crash)?;
            self.shape_line(&mut shape, line)?;
            if !self.more(b')')? {
                break;
            }
        }
        if shape.width == 0 || shape.height == 0 {
            self.error("minimum shape dimension is 1x1 - clearing");
            shape = Shape::default();
        }
        Ok(shape)
    }

    /// parsecode.c: `action_first_shape_line` and
    /// `action_add_shape_line`, with sb's limit on a shape's size.
    fn shape_line(&mut self, shape: &mut Shape, line: BxStr) -> Step {
        if shape.height > 0 && line.num_columns != shape.width {
            self.error("all elements of a shape spec must be of equal length");
            return Err(Stop::Error);
        }
        let bad = if line.num_visible() == 0 {
            Some(0)
        } else {
            line.mem.iter().position(|&c| !text::is_allowed_in_shape(c))
        };
        if let Some(pos) = bad {
            self.error(&format!(
                "invalid character in shape line at position {pos}"
            ));
            return Err(Stop::Error);
        }
        if line.num_columns > MAX_SHAPE_COLUMNS || shape.height >= MAX_SHAPE_LINES {
            self.error(&format!(
                "shape too large (more than {MAX_SHAPE_LINES} lines or {MAX_SHAPE_COLUMNS} columns)"
            ));
            return Err(Stop::Error);
        }
        shape.width = line.num_columns;
        shape.height += 1;
        shape.lines.push(line);
        Ok(())
    }

    /// parsecode.c: `action_finalize_shapes`.
    fn finalize_shapes(&mut self) -> Step {
        if self.num_shapespec < 1 {
            self.error("must specify at least one non-empty shape per design");
            return Err(Stop::Error);
        }
        complete_shapes(&mut self.cur.shape);
        self.check_sizes()?;
        self.num_mandatory += 1;
        self.time_for_se_check += 1;
        if self.time_for_se_check > 1 {
            self.se_check()?;
        }
        let shape = &self.cur.shape;
        for (i, side) in SIDES.iter().enumerate() {
            let present = side.iter().filter(|&&s| !shape[s].is_empty());
            if i % 2 == 1 {
                let c = present.map(|&s| shape[s].height).sum();
                self.cur.minheight = self.cur.minheight.max(c);
            } else {
                let c = present.map(|&s| shape[s].width).sum();
                self.cur.minwidth = self.cur.minwidth.max(c);
            }
        }
        Ok(())
    }

    /// parsecode.c: `check_sizes`: shapes on a side of equal height (top,
    /// bottom) or width (left, right). Its message ends in a newline of
    /// its own, as boxes prints it.
    fn check_sizes(&mut self) -> Step {
        for (i, side) in SIDES.iter().enumerate() {
            let horizontal = i % 2 == 0;
            let size = |s: &Shape| if horizontal { s.height } else { s.width };
            for j in 0..4 {
                let a = &self.cur.shape[side[j]];
                if size(a) == 0 {
                    continue;
                }
                for &k in &side[j + 1..] {
                    let b = &self.cur.shape[k];
                    if size(b) != 0 && size(a) != size(b) {
                        let (what, dim) = if horizontal {
                            ("horizontal", "height")
                        } else {
                            ("vertical", "width")
                        };
                        let text = format!(
                            "All shapes on {what} sides must be of equal {dim} ({}: {}, {}: {})\n",
                            SHAPE_NAMES[side[j]],
                            size(a),
                            SHAPE_NAMES[k],
                            size(b)
                        );
                        self.error(&text);
                        return Err(Stop::Error);
                    }
                }
            }
        }
        Ok(())
    }

    /// parsecode.c: `perform_se_check`.
    fn se_check(&mut self) -> Step {
        let shape = &self.cur.shape;
        let message = if let Some(s) = (0..16).find(|&s| shape[s].elastic && shape[s].is_empty()) {
            format!(
                "Shape {} has been specified as elastic but doesn't exist",
                SHAPE_NAMES[s]
            )
        } else if let Some(&c) = CORNERS.iter().find(|&&c| shape[c].elastic) {
            format!("Corners may not be elastic ({})", SHAPE_NAMES[c])
        } else if SIDES.iter().any(|side| {
            let n = side[1..4].iter().filter(|&&s| shape[s].elastic).count();
            n != 1 && n != 2
        }) {
            "There must be exactly one or two elastic shapes per side".to_owned()
        } else if SIDES.iter().any(|side| {
            side[1..4]
                .iter()
                .filter(|&&s| !shape[s].is_empty())
                .collect::<Vec<_>>()
                .windows(2)
                .any(|w| shape[*w[0]].elastic && shape[*w[1]].elastic)
        }) {
            "Two adjoining shapes may not be elastic".to_owned()
        } else {
            return Ok(());
        };
        self.error(&message);
        Err(Stop::Error)
    }
}

/// parsecode.c: `action_finalize_shapes`' generated shapes: the missing
/// corners, sized from their neighbours going round from the first side
/// with a shape, then a blank elastic middle for a side with none.
fn complete_shapes(shape: &mut [Shape; 16]) {
    let Some(mut fshape) = (0..16).find(|&i| !shape[i].is_empty()) else {
        return;
    };
    // shape.c: on_side(fshape, 0)
    let fside = SIDES.iter().position(|s| s.contains(&fshape)).unwrap_or(0);
    for sc in 0..4 {
        let side = (fside + sc) % 4;
        let c = SIDES[side][4];
        if shape[c].is_empty() {
            // findshape(c, SHAPES_PER_SIDE) walks the shape list from the
            // corner, not the side (boxes reads past the list at SW).
            let next = (c..c + 5).find(|&i| i < 16 && !shape[i].is_empty());
            let (w, h) = if side == BLEF || side == BRIG {
                (shape[fshape].width, next.map_or(1, |n| shape[n].height))
            } else {
                (next.map_or(1, |n| shape[n].width), shape[fshape].height)
            };
            shape[c] = Shape::blank(w, h, false);
        }
        fshape = c;
    }
    for (side, s) in SIDES.iter().enumerate() {
        if s[1..4].iter().all(|&i| shape[i].is_empty()) {
            let corner = &shape[s[0]];
            let (w, h) = if side == BLEF || side == BRIG {
                (corner.width, 1)
            } else {
                (1, corner.height)
            };
            shape[s[2]] = Shape::blank(w, h, true);
        }
    }
}

#[cfg(test)]
mod tests;

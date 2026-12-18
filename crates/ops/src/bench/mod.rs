//! `sb bench` (ops spec, "`sb bench`"; decision 11): this server's system
//! and its disk measured in Rust, in sb's own output. Progress is
//! term-ui's runner on stderr, one transient step per measurement, so a
//! run that succeeds leaves only the results; on a terminal the runner
//! draws the section in progress, as results arrive, in place of its
//! steps (term-ui's live block; decision 47). Each section goes to stdout
//! when it ends (through `Runner::suspend`, so the two never draw over
//! each other), then the total time and a timestamp. The sections follow
//! sb-go's bench.sh (`cmd/bench_script.sh`): System (with the network
//! rows), Disk write, Speedtest. They are drawn in the "ruled" layout
//! (ops spec, "Layout"; decision 43): term-ui's section heading, `sb
//! list`'s, over a ruled table of label and value rows, one label column
//! for every section and the footer.

pub mod disk;
pub mod network;
pub mod speedtest;
pub mod system;

/// Tests that write a stand-in program or start a child hold this, so no
/// other test's fork holds a stand-in's write descriptor when it runs
/// (exec fails with ETXTBSY otherwise), as sb-host's and sb-docker's.
#[cfg(test)]
pub(crate) static SPAWNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use sb_cli_core::cancel::Shutdown;
use sb_cli_core::exit::output_error;
use sb_cli_core::log::RunLog;
use sb_cli_core::theme::{self, Role, Theme};
use sb_host::DiskError;
use sb_term_ui::{Block, BlockFrame, Cell, Heading, Labels, Options, Runner, Table};

use disk::{Outcome, RunError, Size};
use network::Endpoints;
use sb_release::{Arch, Releases};
use speedtest::Pin;

/// What the Speedtest section needs: the client for the download, the
/// pinned archive, the machine it must run on, and the directory its
/// private directory goes in.
#[derive(Debug)]
pub struct Speedtest {
    pub releases: Releases,
    pub pin: Pin,
    pub arch: Arch,
    pub parent: PathBuf,
}

/// Where the Speedtest's private directory goes: `/tmp`, sticky and
/// root's, whatever `$TMPDIR` says (a non-sticky one another user can
/// write would let them swap the directory before it runs).
const SPEEDTEST_PARENT: &str = "/tmp";

/// What a run measures, and where: the working directory for the disk
/// test, its run size, the free-space reader, the System section's
/// sources, the network endpoints (none: nothing is asked) and the
/// Speedtest (or why it can't run). [`Bench::for_sb`] is the command's.
#[derive(Debug)]
pub struct Bench {
    dir: PathBuf,
    size: Size,
    free_space: fn(&Path) -> Result<u64, DiskError>,
    sources: system::Sources,
    endpoints: Option<Endpoints>,
    speedtest: Result<Speedtest, String>,
    /// Where the live block draws in sb-ops' own tests: a vt100 screen,
    /// always live (term-ui's `testing` feature); stderr without.
    #[cfg(test)]
    screen: Option<sb_term_ui::Screen>,
}

impl Bench {
    /// The command's: the disk test in `dir` (the working directory,
    /// decision 12), 1 GiB a run, host's `free_space`, this host's files,
    /// the real services and Ookla's pinned archive for this machine,
    /// with `User-Agent: <user_agent>`. In a `testing` build (sb's own
    /// tests), the fakes the test variables name instead
    /// ([`crate::testing`], and sb-release's), and nothing asked without
    /// them.
    #[must_use]
    pub fn for_sb(dir: impl Into<PathBuf>, user_agent: &str) -> Self {
        let (endpoints, pin) = services(user_agent);
        let speedtest = pin.and_then(|pin| {
            Ok(Speedtest {
                releases: Releases::for_sb(user_agent).map_err(|err| err.to_string())?,
                pin,
                arch: Arch::current().map_err(|err| err.to_string())?,
                parent: PathBuf::from(SPEEDTEST_PARENT),
            })
        });
        Self {
            dir: dir.into(),
            size: Size::default(),
            free_space: sb_host::free_space,
            sources: system::Sources::default(),
            endpoints,
            speedtest,
            #[cfg(test)]
            screen: None,
        }
    }

    /// `block` on the test screen, when the bench has one.
    #[cfg(test)]
    fn on_screen(&self, block: Block) -> Block {
        match &self.screen {
            Some(screen) => block.on(screen.clone()),
            None => block,
        }
    }
}

/// The live block of a section's runner: `live`'s text at each frame.
fn block(live: &Shared) -> Block {
    let shown = Arc::clone(live);
    Block::new(move |frame| {
        let shown = lock(&shown);
        shown.section.text(frame, theme::current(), shown.layout)
    })
}

/// The section in progress, as the live block draws it (ops spec, "`sb
/// bench`", Progress): what its measurements found so far.
#[derive(Debug, Default)]
enum Live {
    /// Nothing to draw: before the host's facts are read, or between
    /// sections.
    #[default]
    Nothing,
    /// The host's facts, the network being asked.
    System(Box<system::Facts>),
    /// The disk runs measured so far, the next one running.
    Disk(Vec<Option<f64>>),
    /// The Speedtest being downloaded.
    Preparing,
    /// The nodes measured so far, the next one being tested.
    Nodes(Vec<speedtest::Measured>),
}

/// What the live block draws: the section in progress, in the report's
/// layout as far as it is known ([`Out::layout_of`], then
/// [`Out::lay_out`]'s), so it is drawn as it will print.
#[derive(Debug, Default)]
struct LiveState {
    section: Live,
    layout: Layout,
}

/// The live state, shared by a section's steps and its block.
type Shared = Arc<Mutex<LiveState>>;

fn lock(live: &Mutex<LiveState>) -> MutexGuard<'_, LiveState> {
    // The state is whole between calls, so a poisoned lock is usable.
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Live {
    /// The section's text at `frame`, as [`Out::section`] writes it in
    /// `layout` at the frame's width, a blank line before every section
    /// but System; empty for [`Live::Nothing`].
    fn text(&self, frame: &BlockFrame, theme: &Theme, layout: Layout) -> String {
        let measuring = |word: &str| measuring(frame, word);
        let (gap, heading, table) = match self {
            Live::Nothing => return String::new(),
            Live::System(facts) => (
                "",
                heading("System"),
                system::live_table(facts, measuring("checking")),
            ),
            Live::Disk(runs) => (
                "\n",
                heading("Disk write"),
                disk::live_table(runs, measuring("running")),
            ),
            Live::Preparing => (
                "\n",
                heading("Speedtest"),
                speedtest::preparing_table(measuring("downloading Ookla Speedtest")),
            ),
            Live::Nodes(done) => (
                "\n",
                speedtest::live_heading(),
                speedtest::live_table(done, measuring("testing")),
            ),
        };
        let fit = match self {
            Live::Nodes(_) => Fit::Terminal,
            Live::Nothing | Live::System(_) | Live::Disk(_) | Live::Preparing => Fit::Rules,
        };
        let section = section(
            theme,
            frame.colour,
            frame.width,
            layout,
            &heading,
            &table,
            fit,
        );
        format!("{gap}{section}")
    }
}

/// The pending network row's value while System's layout is worked out:
/// as wide as the cell drawn there.
const PENDING: &str = "⠋ checking";

/// The cell being measured: term-ui's spinner and `word` in the Accent
/// role, or, once a signal interrupted the run, `interrupted` in Warn.
fn measuring(frame: &BlockFrame, word: &str) -> Cell {
    if frame.interrupted {
        Cell::new("interrupted").role(Role::Warn)
    } else {
        Cell::new(format!("{} {word}", frame.spinner)).role(Role::Accent)
    }
}

/// Set the live section.
fn show(live: &Mutex<LiveState>, now: Live) {
    lock(live).section = now;
}

/// Set the layout the live section is drawn in.
fn lay(live: &Mutex<LiveState>, layout: Layout) {
    lock(live).layout = layout;
}

/// A section's heading and rows, as [`Out::section`] writes them (its
/// blank line before and its line end after aside), on a terminal
/// `width` wide in `layout`.
fn section(
    theme: &Theme,
    colour: bool,
    width: usize,
    layout: Layout,
    heading: &Heading,
    table: &Table,
    fit: Fit,
) -> String {
    let heading = heading.render(theme, colour, layout.rule_len(width));
    let table = table.render(theme, colour, Some(layout.table_width(width, fit)));
    format!("{heading}{table}")
}

/// Print a finished section with `print` (which writes on stdout) above
/// the live block, which then draws nothing until the next section.
fn print_section(
    runner: &mut Runner,
    live: &Mutex<LiveState>,
    print: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    runner.suspend(|| {
        show(live, Live::Nothing);
        print()
    })
}

/// The network endpoints and the Speedtest pin: the real ones.
#[cfg(not(feature = "testing"))]
fn services(user_agent: &str) -> (Option<Endpoints>, Result<Pin, String>) {
    let pin = Arch::current()
        .map(Pin::for_arch)
        .map_err(|err| err.to_string());
    (Some(Endpoints::production(user_agent)), pin)
}

/// The network endpoints and the Speedtest pin: a `testing` build's, from
/// the test variable, or none (sb-ops' own tests too).
#[cfg(feature = "testing")]
fn services(user_agent: &str) -> (Option<Endpoints>, Result<Pin, String>) {
    match crate::testing::from_env(user_agent) {
        Ok((endpoints, pin)) => (Some(endpoints), Ok(pin)),
        Err(why) => (None, Err(why)),
    }
}

/// The width bench's tables lay out at when stdout isn't a terminal: a
/// long cell (a Speedtest that couldn't be prepared, its reason) wraps
/// as on a terminal this wide, instead of drawing the table at its
/// natural width (ops spec, "`sb bench`", Results; the maintainer,
/// 2026-11-18). This is bench's own choice; term-ui's piped tables
/// otherwise keep their natural width (term-ui spec, "Piped"). Why not
/// console's `Term::size()`, whose fallback is this width on Unix: that
/// number is undocumented (console 0.16.6, `unix_term.rs`'s
/// `DEFAULT_WIDTH`; 79 on Windows), and the spec fixes 80.
const PIPED_WIDTH: usize = 80;

/// The label column's width, every section's and the footer's: `TCP
/// Congestion Ctrl` and the two-space gap (ops spec, "Layout").
const LABEL: usize = 21;

/// The width of Disk write's rates column and Speedtest's Upload and
/// Download columns, the two-space gap included: `1234.56 Mbps` and the
/// gap, so the columns end flush over 1 Gbps too (the maintainer,
/// 2026-11-21, after the example's 13).
const RATE: usize = 14;

/// A section's heading: its name bold in the Service role, over a Muted
/// rule (`sb list`'s heading, term-ui's).
fn heading(name: &str) -> Heading {
    Heading::new(name, Role::Service)
}

/// A row's label, Muted.
fn label(text: &str) -> Cell {
    Cell::new(text).role(Role::Muted)
}

/// A ruled table of label and value rows, without headings, the label
/// column [`LABEL`] wide.
fn rows() -> Table {
    Table::ruled(Vec::<String>::new()).min_width(0, LABEL)
}

/// How a section's table is laid out ([`Out::table_width`]).
#[derive(Clone, Copy, Debug)]
enum Fit {
    /// Within the rules: label and value rows.
    Rules,
    /// At the terminal's width: Speedtest's node table.
    Terminal,
}

impl Fit {
    /// Speedtest's section's: its node table keeps the terminal's width.
    fn speedtest(outcome: &speedtest::Outcome) -> Self {
        match outcome {
            speedtest::Outcome::Nodes(_) => Fit::Terminal,
            speedtest::Outcome::Unavailable(_) => Fit::Rules,
        }
    }
}

/// How far the rules run past the report's widest line: the tables'
/// column gap (the maintainer, 2026-11-22).
const RULE_PAST: usize = 2;

/// `table`'s widest line laid out at a terminal `width` wide, plain.
fn shown_width(table: &Table, theme: &Theme, width: usize) -> usize {
    table
        .render(theme, false, Some(width))
        .lines()
        .map(console::measure_text_width)
        .max()
        .unwrap_or(0)
}

/// The widest disk rate the layout allows: `10000.0 MB/s`, 12 columns,
/// fills [`RATE`] with its gap.
const WIDEST_RATE: f64 = 9999.99;

/// What the sections after System will print, as far as it is known
/// before the first section prints: Disk write's runs, Speedtest's node
/// table (every node, as wide as its name and its widest cells allow) or
/// why it can't run (`unavailable`), and the footer with a timestamp like
/// `timestamp`.
fn later_tables(unavailable: Option<&str>, timestamp: &str) -> [Table; 3] {
    let disk = disk::table(&disk::Outcome::Runs(vec![Some(WIDEST_RATE); disk::RUNS]));
    let speedtest = match unavailable {
        Some(why) => speedtest::Outcome::Unavailable(why.to_owned()),
        None => speedtest::Outcome::Nodes(
            speedtest::NODES
                .iter()
                .map(|&node| (node, speedtest::Measured::Failed))
                .collect(),
        ),
    };
    [
        disk,
        speedtest::table(&speedtest),
        footer_table("", timestamp),
    ]
}

/// The footer's rows: `Finished in` and `Timestamp` in the label column.
fn footer_table(finished: &str, timestamp: &str) -> Table {
    let mut table = rows();
    table.row([label("Finished in"), Cell::new(finished)]);
    table.row([label("Timestamp"), Cell::new(timestamp)]);
    table
}

/// The run's timestamp, as the footer shows it.
fn timestamp() -> String {
    jiff::Timestamp::now()
        .to_zoned_datetime(sb_tui::line::local_zone())
        .strftime("%Y-%m-%d %H:%M:%S %Z")
        .to_string()
}

/// The report's layout at a terminal's width ([`Out::lay_out`]): where
/// its rules end and what width its tables take, from its widest line;
/// shared with the live block, so a live section is drawn as it prints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Layout {
    /// The report's widest line, once known.
    widest: Option<usize>,
}

impl Layout {
    /// The rules' length at a terminal `width` wide ([`Out::rule_len`]).
    fn rule_len(self, width: usize) -> usize {
        self.widest
            .map_or(width, |widest| (widest + RULE_PAST).min(width))
    }

    /// A table's width at a terminal `width` wide ([`Out::table_width`]).
    fn table_width(self, width: usize, fit: Fit) -> usize {
        match (fit, self.widest) {
            (Fit::Rules, Some(widest)) => widest.min(width),
            _ => width,
        }
    }
}

/// Stdout's terminal width, or [`PIPED_WIDTH`] when it isn't a
/// terminal: what [`Out::stdout`] reads as each section is written. Read
/// then, not once at the start: a run takes minutes, and a terminal
/// resized meanwhile (made full screen) gets its later sections at its
/// new width, as `sb list` reads its width after its steps
/// (crates/sb/src/ansible.rs). Each read is `TIOCGWINSZ` on stdout
/// (term-ui's `stdout_width`, console's `Term::size_checked`,
/// <https://docs.rs/console/0.16.6/console/struct.Term.html#method.size_checked>).
fn stdout_or_piped() -> usize {
    sb_term_ui::stdout_width().unwrap_or(PIPED_WIDTH)
}

/// Where the sections go: stdout, each section fitted to its terminal's
/// width when it is written ([`stdout_or_piped`]) or, piped, to [`PIPED_WIDTH`],
/// and in colour as its choice says, as term-ui's
/// `Table::print` does; or a test's buffer. Why not `Table::print`: it
/// writes to stdout only and keeps a piped table's natural width, and
/// the sections' order is tested on a buffer; this is `print`'s three
/// calls, from term-ui's own `render`, `stdout_width` and `colour_on`.
#[derive(Debug)]
pub struct Out<W> {
    writer: W,
    theme: Theme,
    colour: bool,
    /// The width a section is laid out at, read as it is written.
    width: fn() -> usize,
    /// The report's widest line ([`Out::lay_out`]), once known.
    widest: Option<usize>,
    /// How many sections are written: a blank line goes before every
    /// heading but the first.
    sections: usize,
}

impl Out<sb_cli_core::tail::Tracked<io::Stdout>> {
    /// Stdout, as [`Table::print`] writes it but at [`PIPED_WIDTH`] when
    /// it isn't a terminal, its width read at each section.
    #[must_use]
    pub fn stdout() -> Self {
        Out::new(
            // Recorded for the blank line at the end (cli-core's `tail`).
            sb_cli_core::tail::Tracked::stdout(io::stdout()),
            theme::current().clone(),
            sb_term_ui::colour_on(sb_term_ui::Stream::Stdout),
            stdout_or_piped,
        )
    }
}

impl<W: Write> Out<W> {
    /// Sections written to `writer` in `theme`, coloured when `colour` is
    /// on, each fitted to the width `width` gives when it is written.
    fn new(writer: W, theme: Theme, colour: bool, width: fn() -> usize) -> Self {
        Self {
            writer,
            theme,
            colour,
            width,
            widest: None,
            sections: 0,
        }
    }

    /// Fix the report's widest line before its first section prints, from
    /// `tables`: System's, printed first, and what the later sections
    /// will print as far as it is known then ([`later_tables`]). The
    /// sections print as they end, so the rules' one length has to be
    /// known at the first.
    fn lay_out(&mut self, tables: &[&Table]) {
        self.widest = self.layout_of(tables).widest;
    }

    /// The layout [`Out::lay_out`] would fix from `tables`, at the width
    /// a section would be written at now: the live block's for System,
    /// before its network rows are known.
    fn layout_of(&self, tables: &[&Table]) -> Layout {
        let (theme, width) = (&self.theme, (self.width)());
        Layout {
            widest: tables
                .iter()
                .map(|table| shown_width(table, theme, width))
                .max(),
        }
    }

    /// The layout fixed by [`Out::lay_out`], none before.
    fn layout(&self) -> Layout {
        Layout {
            widest: self.widest,
        }
    }

    /// The rules' length at a terminal `width` wide: [`RULE_PAST`]
    /// columns past the report's widest line, never past the terminal;
    /// the terminal's width before [`Out::lay_out`].
    fn rule_len(&self, width: usize) -> usize {
        self.layout().rule_len(width)
    }

    /// The width a table is laid out at on a terminal `width` wide:
    /// within the rules for label and value rows, so a value only found
    /// after the first section (why a Speedtest's download failed, why
    /// the disk test was skipped) wraps under them; the terminal's for
    /// Speedtest's node table, whose columns keep their widths (a node's
    /// `Failed to parse results` widens its Upload column, and the table
    /// then runs past the rules).
    fn table_width(&self, width: usize, fit: Fit) -> usize {
        self.layout().table_width(width, fit)
    }

    /// The writer, the sections written to it.
    #[cfg(test)]
    fn into_inner(self) -> W {
        self.writer
    }

    /// A section: a blank line unless it is the first, its heading, then
    /// its rows.
    ///
    /// # Errors
    ///
    /// The writer failing.
    fn section(&mut self, heading: &Heading, table: &Table, fit: Fit) -> anyhow::Result<()> {
        let gap = if self.sections == 0 { "" } else { "\n" };
        self.sections += 1;
        let section = section(
            &self.theme,
            self.colour,
            (self.width)(),
            self.layout(),
            heading,
            table,
            fit,
        );
        writeln!(self.writer, "{gap}{section}").map_err(output_error)?;
        Ok(())
    }

    /// The footer: a blank line, a Muted rule, then `Finished in` and
    /// `Timestamp` as rows of the label column.
    ///
    /// # Errors
    ///
    /// The writer failing.
    fn footer(&mut self, finished: &str, timestamp: &str) -> anyhow::Result<()> {
        let width = (self.width)();
        let rule = sb_term_ui::rule(&self.theme, Role::Muted, self.colour, self.rule_len(width));
        let width = self.table_width(width, Fit::Rules);
        let table = footer_table(finished, timestamp).render(&self.theme, self.colour, Some(width));
        writeln!(self.writer, "\n{rule}\n{table}").map_err(output_error)?;
        Ok(())
    }
}

/// `sb bench`, the disk test in `dir`, the tables on stdout, requests
/// sent with `User-Agent: <user_agent>`.
///
/// # Errors
///
/// As [`run`].
pub async fn bench(
    dir: &Path,
    user_agent: &str,
    shutdown: &Shutdown,
    log: Option<&RunLog>,
) -> anyhow::Result<()> {
    run(
        &Bench::for_sb(dir, user_agent),
        shutdown,
        log,
        &mut Out::stdout(),
    )
    .await
}

/// The sections in order, each table written to `out` when its section
/// ends, then the total time and the timestamp. A failed measurement is
/// its row; only sb itself failing ends the run (ops spec, "Exit").
///
/// # Errors
///
/// sysinfo unable to read the system, a write to `out` failing, or the
/// run interrupted (the runner's interrupted ending; the disk test's file
/// is gone by then).
pub async fn run<W: Write>(
    bench: &Bench,
    shutdown: &Shutdown,
    log: Option<&RunLog>,
    out: &mut Out<W>,
) -> anyhow::Result<()> {
    let started = Instant::now();
    let live: Shared = Arc::default();
    // A section's runner, `sb bench`'s title, drawing `live` in place of
    // its steps on a terminal.
    let start = |live: &Shared| {
        let block = block(live);
        #[cfg(test)]
        let block = bench.on_screen(block);
        Runner::start_block("sb bench", shutdown, log, Options::default(), block)
    };
    let unavailable = bench.speedtest.as_ref().err().map(String::as_str);
    let [disk, speedtest, footer] = later_tables(unavailable, &timestamp());
    let mut runner = start(&live);
    let facts = runner
        .step(
            Labels::new("Reading system information", "Read system information").transient(),
            async |step| {
                let token = step.token();
                let local = system::gather_local(&bench.sources, &token).await?;
                // The layout as far as it is known before the network
                // rows: the one `lay_out` fixes once they are.
                let pending = system::live_table(&local, Cell::new(PENDING));
                lay(
                    &live,
                    out.layout_of(&[&pending, &disk, &speedtest, &footer]),
                );
                show(&live, Live::System(Box::new(local.clone())));
                system::with_network(local, bench.endpoints.as_ref(), &token).await
            },
        )
        .await?;
    let system = system::table(&facts);
    out.lay_out(&[&system, &disk, &speedtest, &footer]);
    print_section(&mut runner, &live, || {
        out.section(&heading("System"), &system, Fit::Rules)
    })?;
    runner.finish();
    lay(&live, out.layout());

    show(&live, Live::Disk(Vec::new()));
    let mut runner = start(&live);
    let outcome = disk_test(&mut runner, bench, shutdown, &live).await?;
    print_section(&mut runner, &live, || {
        out.section(&heading("Disk write"), &disk::table(&outcome), Fit::Rules)
    })?;
    runner.finish();

    // No runner without steps: one with none would print its title.
    match &bench.speedtest {
        Ok(st) => {
            show(&live, Live::Preparing);
            let mut runner = start(&live);
            let outcome = speedtest_section(&mut runner, st, shutdown, &live).await?;
            print_section(&mut runner, &live, || {
                out.section(
                    &speedtest::heading(&outcome),
                    &speedtest::table(&outcome),
                    Fit::speedtest(&outcome),
                )
            })?;
            runner.finish();
        }
        Err(why) => {
            tracing::info!(why = why.as_str(), "speedtest unavailable");
            let outcome = speedtest::Outcome::Unavailable(why.clone());
            out.section(
                &speedtest::heading(&outcome),
                &speedtest::table(&outcome),
                Fit::speedtest(&outcome),
            )?;
        }
    }

    out.footer(&finished_in(started.elapsed()), &timestamp())
}

/// The Speedtest section's steps: `Preparing Speedtest` (the download,
/// the extraction and the ELF check), then `Speedtest: <node>` for each
/// of bench.sh's nodes. A Speedtest that can't be prepared is the
/// section's one row; an interrupt ends the run, the private directory
/// removed.
async fn speedtest_section(
    runner: &mut Runner,
    st: &Speedtest,
    shutdown: &Shutdown,
    live: &Mutex<LiveState>,
) -> Result<speedtest::Outcome, sb_cli_core::exit::Exit> {
    let prepared = runner
        .step(
            Labels::new("Preparing Speedtest", "Prepared Speedtest").transient(),
            async |step| match speedtest::prepare(
                &st.releases,
                &st.pin,
                st.arch,
                &st.parent,
                shutdown,
                step,
            )
            .await
            {
                Ok(prepared) => Ok(Ok(prepared)),
                Err(err) if step.token().is_cancelled() => Err(err),
                Err(err) => {
                    tracing::warn!(error = format!("{err:#}"), "speedtest unavailable");
                    Ok(Err(format!("{err:#}")))
                }
            },
        )
        .await?;
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(why) => return Ok(speedtest::Outcome::Unavailable(why)),
    };
    show(live, Live::Nodes(Vec::new()));
    run_nodes(
        runner,
        &prepared,
        &speedtest::NODES,
        speedtest::NODE_TIMEOUT,
        live,
    )
    .await
}

/// `prepared` against each of `nodes`, a step each, `timeout` each, each
/// result shown in `live` as it comes; the private directory goes when
/// `prepared` does, after the last.
async fn run_nodes(
    runner: &mut Runner,
    prepared: &speedtest::Prepared,
    nodes: &[speedtest::Node],
    timeout: Duration,
    live: &Mutex<LiveState>,
) -> Result<speedtest::Outcome, sb_cli_core::exit::Exit> {
    let mut results = Vec::with_capacity(nodes.len());
    for &node in nodes {
        let label = format!("Speedtest: {}", node.name);
        let measured = runner
            .step(Labels::new(&label, &label).transient(), async |step| {
                speedtest::run_node(
                    prepared.program(),
                    prepared.home(),
                    node,
                    timeout,
                    &step.token(),
                )
                .await
            })
            .await?;
        results.push((node, measured));
        show(
            live,
            Live::Nodes(results.iter().map(|(_, m)| m.clone()).collect()),
        );
    }
    Ok(speedtest::Outcome::Nodes(results))
}

/// What one disk step found.
enum DiskRun {
    Skipped(&'static str),
    Rate(Option<f64>),
}

/// The disk test's steps, `Disk write test (n/3)`: the first checks the
/// free space first; the blocking work runs on cli-core's `spawn::blocking`, its
/// file checked against the step's token between blocks.
async fn disk_test(
    runner: &mut Runner,
    bench: &Bench,
    shutdown: &Shutdown,
    live: &Mutex<LiveState>,
) -> Result<Outcome, sb_cli_core::exit::Exit> {
    let mut rates = Vec::with_capacity(disk::RUNS);
    for n in 1..=disk::RUNS {
        let label = format!("Disk write test ({n}/{})", disk::RUNS);
        let measured = runner
            .step(Labels::new(&label, &label).transient(), async |step| {
                let token = step.token();
                let (dir, size, free_space) = (bench.dir.clone(), bench.size, bench.free_space);
                let shutdown = shutdown.clone();
                let first = n == 1;
                let ran = sb_cli_core::spawn::blocking(move || {
                    if first && let Some(why) = short_of_space(&dir, free_space) {
                        return Ok(DiskRun::Skipped(why));
                    }
                    let result = disk::run(&dir, size, &shutdown, || !token.is_cancelled());
                    Ok(match result {
                        Ok(elapsed) => {
                            let rate = disk::rate(size.bytes(), elapsed);
                            tracing::info!(run = n, mb_per_s = rate, "disk write measured");
                            DiskRun::Rate(Some(rate))
                        }
                        Err(RunError::Interrupted) => anyhow::bail!("interrupted"),
                        // The first run finds the directory unwritable; a
                        // later one failing to create keeps the runs
                        // already measured.
                        Err(err @ RunError::Create(_)) if first => {
                            tracing::warn!(error = %err, "disk test skipped");
                            DiskRun::Skipped(disk::NO_WRITE)
                        }
                        Err(err @ (RunError::Create(_) | RunError::Write(_))) => {
                            tracing::warn!(run = n, error = %err, "disk write failed");
                            DiskRun::Rate(None)
                        }
                    })
                });
                ran.await?
            })
            .await?;
        match measured {
            DiskRun::Skipped(why) => return Ok(Outcome::Skipped(why)),
            DiskRun::Rate(rate) => {
                rates.push(rate);
                show(live, Live::Disk(rates.clone()));
            }
        }
    }
    Ok(Outcome::Runs(rates))
}

/// Why the disk test can't run in `dir` for its free space: under 2 GiB,
/// or unreadable; none when there is room.
fn short_of_space(
    dir: &Path,
    free_space: fn(&Path) -> Result<u64, DiskError>,
) -> Option<&'static str> {
    match free_space(dir) {
        Ok(free) if free < disk::MIN_FREE => {
            tracing::info!(free, "disk test skipped: not enough space");
            Some(disk::NO_SPACE)
        }
        Ok(_) => None,
        Err(err) => {
            tracing::warn!(error = %err, "disk test skipped: free space unknown");
            Some(disk::NO_FREE_SPACE)
        }
    }
}

/// The total time as bench.sh printed it: `<s> sec`, or `<m> min <s> sec`
/// past a minute.
fn finished_in(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    if seconds > 60 {
        format!("{} min {} sec", seconds / 60, seconds % 60)
    } else {
        format!("{seconds} sec")
    }
}

#[cfg(test)]
mod tests;

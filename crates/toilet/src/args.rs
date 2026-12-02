//! toilet's command line (`src/main.c` of toilet 0.3 with Debian's
//! `add-center-option.patch`) as glibc's `getopt_long` reads it through
//! `caca_getopt`: options and words in any order (GNU's permutation), `--`
//! ending the options, `-fname` and `--font=name`, a long option shortened
//! to any unique prefix, and glibc's messages, `toilet` being `argv[0]`.
//!
//! Why not clap or getopts: clap 4 reports an ambiguous long prefix as
//! unknown, where glibc lists the possibilities; stops at the first error,
//! where toilet acts on the options before it (`-h -z` prints the help);
//! and words its errors its own way. getopts 0.2 has no prefix matching and
//! refuses arguments that aren't UTF-8, which toilet takes.

/// One option as toilet's `switch` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Opt {
    Font(Vec<u8>),
    Directory(Vec<u8>),
    Width(Vec<u8>),
    TermWidth,
    Center,
    Mode(&'static str),
    Filter(Vec<u8>),
    Gay,
    Metal,
    Export(Vec<u8>),
    Irc,
    Html,
    Help,
    Infocode(Vec<u8>),
    Version,
}

/// The long options, in toilet's order (which glibc's ambiguity message
/// lists them in): name, whether it takes an argument, its short letter.
const LONG: [(&str, bool, Letter); 14] = [
    ("font", true, Letter::Short(b'f')),
    ("directory", true, Letter::Short(b'd')),
    ("width", true, Letter::Short(b'w')),
    ("termwidth", false, Letter::Short(b't')),
    ("center", false, Letter::Short(b'c')),
    ("filter", true, Letter::Short(b'F')),
    ("gay", false, Letter::Gay),
    ("metal", false, Letter::Metal),
    ("export", true, Letter::Short(b'E')),
    ("irc", false, Letter::Irc),
    ("html", false, Letter::Html),
    ("help", false, Letter::Short(b'h')),
    ("infocode", true, Letter::Short(b'I')),
    ("version", false, Letter::Short(b'v')),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Letter {
    Short(u8),
    Gay,
    Metal,
    Irc,
    Html,
}

/// The short options: `"f:d:w:ctsSkWoF:E:hI:v"`.
fn short(c: u8) -> Option<bool> {
    match c {
        b'f' | b'd' | b'w' | b'F' | b'E' | b'I' => Some(true),
        b'c' | b't' | b's' | b'S' | b'k' | b'W' | b'o' | b'h' | b'v' => Some(false),
        _ => None,
    }
}

fn opt(letter: Letter, arg: Vec<u8>) -> Opt {
    match letter {
        Letter::Gay => Opt::Gay,
        Letter::Metal => Opt::Metal,
        Letter::Irc => Opt::Irc,
        Letter::Html => Opt::Html,
        Letter::Short(c) => match c {
            b'f' => Opt::Font(arg),
            b'd' => Opt::Directory(arg),
            b'w' => Opt::Width(arg),
            b't' => Opt::TermWidth,
            b'c' => Opt::Center,
            b's' => Opt::Mode("default"),
            b'S' => Opt::Mode("smush"),
            b'k' => Opt::Mode("kern"),
            b'W' => Opt::Mode("none"),
            b'o' => Opt::Mode("overlap"),
            b'F' => Opt::Filter(arg),
            b'E' => Opt::Export(arg),
            b'h' => Opt::Help,
            b'I' => Opt::Infocode(arg),
            _ => Opt::Version,
        },
    }
}

/// What `getopt_long` returns, in order: the options up to the first
/// error (glibc's message for it, which toilet answers with exit 1), and
/// the words left once the options are taken out.
#[derive(Debug, Default)]
pub(crate) struct Parsed {
    pub(crate) opts: Vec<Opt>,
    pub(crate) error: Option<String>,
    pub(crate) words: Vec<Vec<u8>>,
}

/// Parses `args` (without `argv[0]`).
pub(crate) fn parse(args: &[Vec<u8>]) -> Parsed {
    let mut parsed = Parsed::default();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if arg.as_slice() == b"--" {
            parsed.words.extend(args[i..].iter().cloned());
            return parsed;
        }
        if arg.len() < 2 || arg[0] != b'-' {
            parsed.words.push(arg.clone());
            continue;
        }
        let result = if arg.starts_with(b"--") {
            long(&arg[2..], args, &mut i)
        } else {
            shorts(&arg[1..], args, &mut i)
        };
        let (opts, error) = result;
        parsed.opts.extend(opts);
        if error.is_some() {
            parsed.error = error;
            return parsed;
        }
    }
    parsed
}

/// A cluster of short options (`-tS`, `-fivrit`, `-f ivrit`).
fn shorts(cluster: &[u8], args: &[Vec<u8>], i: &mut usize) -> (Vec<Opt>, Option<String>) {
    let mut opts = Vec::new();
    for (k, &c) in cluster.iter().enumerate() {
        match short(c) {
            None => {
                return (
                    opts,
                    Some(format!("toilet: invalid option -- '{}'", show(&[c]))),
                );
            }
            Some(false) => opts.push(opt(Letter::Short(c), Vec::new())),
            Some(true) => {
                let rest = &cluster[k + 1..];
                if !rest.is_empty() {
                    opts.push(opt(Letter::Short(c), rest.to_vec()));
                } else if let Some(next) = args.get(*i) {
                    *i += 1;
                    opts.push(opt(Letter::Short(c), next.clone()));
                } else {
                    let msg = format!("toilet: option requires an argument -- '{}'", show(&[c]));
                    return (opts, Some(msg));
                }
                return (opts, None);
            }
        }
    }
    (opts, None)
}

/// `--name`, `--name=value`, `--name value`, a unique prefix of a name.
fn long(body: &[u8], args: &[Vec<u8>], i: &mut usize) -> (Vec<Opt>, Option<String>) {
    let eq = body.iter().position(|&b| b == b'=');
    let (name, value) = match eq {
        Some(at) => (&body[..at], Some(body[at + 1..].to_vec())),
        None => (body, None),
    };
    let options = &LONG[..];
    let found: Vec<_> = match options.iter().find(|(n, _, _)| n.as_bytes() == name) {
        Some(exact) => vec![exact],
        None => options
            .iter()
            .filter(|(n, _, _)| n.as_bytes().starts_with(name))
            .collect(),
    };
    let &(full, takes_arg, letter) = match found.as_slice() {
        [] => {
            return (
                Vec::new(),
                // glibc names the whole argument, any `=value` included.
                Some(format!("toilet: unrecognized option '--{}'", show(body))),
            );
        }
        [one] => *one,
        many => {
            let list: String = many.iter().fold(String::new(), |mut list, (n, _, _)| {
                list.push_str(" '--");
                list.push_str(n);
                list.push('\'');
                list
            });
            return (
                Vec::new(),
                // glibc names the whole argument here too.
                Some(format!(
                    "toilet: option '--{}' is ambiguous; possibilities:{list}",
                    show(body)
                )),
            );
        }
    };
    match (takes_arg, value) {
        (false, Some(_)) => (
            Vec::new(),
            Some(format!(
                "toilet: option '--{full}' doesn't allow an argument"
            )),
        ),
        (false, None) => (vec![opt(letter, Vec::new())], None),
        (true, Some(v)) => (vec![opt(letter, v)], None),
        (true, None) => match args.get(*i) {
            Some(next) => {
                *i += 1;
                (vec![opt(letter, next.clone())], None)
            }
            None => (
                Vec::new(),
                Some(format!("toilet: option '--{full}' requires an argument")),
            ),
        },
    }
}

/// Bytes as glibc prints them: as they are (lossily here; the message is
/// UTF-8 text).
fn show(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// C's `atoi` as glibc has it, `(int) strtol(s, NULL, 10)`: white space,
/// a sign, digits; `strtol` saturates at the long's range and the cast
/// keeps the low 32 bits.
pub(crate) fn atoi(s: &[u8]) -> i32 {
    let mut p = s
        .iter()
        .position(|&c| !crate::c_isspace(c))
        .unwrap_or(s.len());
    let neg = match s.get(p) {
        Some(b'-') => {
            p += 1;
            true
        }
        Some(b'+') => {
            p += 1;
            false
        }
        _ => false,
    };
    let mut value: i128 = 0;
    for &c in s[p..].iter().take_while(|c| c.is_ascii_digit()) {
        value = (value * 10 + i128::from(c - b'0')).min(i128::from(i64::MAX) + 1);
    }
    let value = if neg { -value } else { value };
    let long = i64::try_from(value.clamp(i128::from(i64::MIN), i128::from(i64::MAX))).unwrap_or(0);
    i32::from_le_bytes(long.to_le_bytes()[..4].try_into().unwrap_or([0; 4]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<Vec<u8>> {
        list.iter().map(|a| a.as_bytes().to_vec()).collect()
    }

    #[test]
    fn options_and_words_mix() {
        let p = parse(&args(&["Salt", "-f", "big", "box", "-tS"]));
        assert_eq!(
            p.opts,
            [
                Opt::Font(b"big".to_vec()),
                Opt::TermWidth,
                Opt::Mode("smush")
            ]
        );
        assert_eq!(p.words, args(&["Salt", "box"]));
        assert!(p.error.is_none());
    }

    #[test]
    fn a_double_dash_ends_the_options() {
        let p = parse(&args(&["-fbig", "--", "-x", "y"]));
        assert_eq!(p.opts, [Opt::Font(b"big".to_vec())]);
        assert_eq!(p.words, args(&["-x", "y"]));
        assert_eq!(parse(&args(&["-"])).words, args(&["-"]));
    }

    #[test]
    fn long_options_take_prefixes_and_values() {
        assert_eq!(parse(&args(&["--fo=a"])).opts, [Opt::Font(b"a".to_vec())]);
        assert_eq!(
            parse(&args(&["--font", "a"])).opts,
            [Opt::Font(b"a".to_vec())]
        );
        assert_eq!(parse(&args(&["--met"])).opts, [Opt::Metal]);
        assert_eq!(parse(&args(&["--c"])).opts, [Opt::Center]);
    }

    #[test]
    fn errors_read_as_glibcs() {
        let error = |list: &[&str]| parse(&args(list)).error.unwrap();
        assert_eq!(error(&["-z"]), "toilet: invalid option -- 'z'");
        assert_eq!(error(&["-f"]), "toilet: option requires an argument -- 'f'");
        assert_eq!(error(&["--zz"]), "toilet: unrecognized option '--zz'");
        assert_eq!(
            error(&["--f"]),
            "toilet: option '--f' is ambiguous; possibilities: '--font' '--filter'"
        );
        assert_eq!(
            error(&["--f=x"]),
            "toilet: option '--f=x' is ambiguous; possibilities: '--font' '--filter'"
        );
        assert_eq!(
            error(&["--help=x"]),
            "toilet: option '--help' doesn't allow an argument"
        );
        assert_eq!(
            error(&["--font"]),
            "toilet: option '--font' requires an argument"
        );
        // Options before the error still count.
        assert_eq!(parse(&args(&["-t", "-z"])).opts, [Opt::TermWidth]);
    }

    #[test]
    fn atoi_reads_as_c() {
        assert_eq!(atoi(b" 42x"), 42);
        assert_eq!(atoi(b"-5"), -5);
        assert_eq!(atoi(b"abc"), 0);
        assert_eq!(atoi(b"4294967296"), 0);
        assert_eq!(atoi(b"99999999999999999999"), -1);
    }
}

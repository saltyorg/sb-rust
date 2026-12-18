use super::*;
use crate::Section;

fn plain(key: &str) -> String {
    key.to_string()
}

#[test]
fn keys_are_padded_to_the_longest_shown_key_plus_two() {
    let results = [
        (
            Section::Distribution.key(),
            "Ubuntu 24.04 LTS (noble)".to_string(),
        ),
        (Section::Kernel.key(), "6.8.0-1-generic".to_string()),
    ];
    assert_eq!(
        render(&results, plain),
        "Distribution:  Ubuntu 24.04 LTS (noble)\n\
         Kernel:        6.8.0-1-generic\n\
         \n"
    );
}

/// A hidden empty value doesn't count towards the padding.
#[test]
fn empty_values_are_hidden_and_not_measured() {
    let results = [
        (Section::Kernel.key(), "k".to_string()),
        (Section::Queues.key(), String::new()),
        (Section::Plex.key(), "p".to_string()),
    ];
    assert_eq!(render(&results, plain), "Kernel:  k\nPlex:    p\n\n");
}

#[test]
fn continuation_lines_start_at_the_value_column() {
    let results = [
        (Section::Kernel.key(), "k".to_string()),
        (Section::Disk.key(), "/   10%\n[bar]".to_string()),
    ];
    assert_eq!(
        render(&results, plain),
        "Kernel:      k\nDisk Usage:  /   10%\n             [bar]\n\n"
    );
}

/// Padding counts the key, not the colour codes painted around it.
#[test]
fn colour_codes_around_a_key_do_not_change_the_padding() {
    let results = [
        (Section::Distribution.key(), "d".to_string()),
        (Section::Kernel.key(), "k".to_string()),
    ];
    let text = render(&results, |key| format!("\x1b[35m{key}\x1b[0m"));
    assert_eq!(
        text,
        "\x1b[35mDistribution:\x1b[0m  d\n\x1b[35mKernel:\x1b[0m        k\n\n"
    );
}

#[test]
fn nothing_shown_is_the_blank_line_alone() {
    assert_eq!(
        render(&[(Section::Kernel.key(), String::new())], plain),
        "\n"
    );
    assert_eq!(render(&[], plain), "\n");
}

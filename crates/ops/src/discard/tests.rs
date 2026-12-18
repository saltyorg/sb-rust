use sb_repo::Changes;

use super::*;

const UPDATE: Purpose<'static> = Purpose {
    doing: "updating to 'master'",
    then: "update",
    declined: "the rest of the update goes on",
    work: "update",
    flags: "--discard-local or --skip-git",
};

fn discards(tracked: &[&str], untracked: &[&str]) -> Discards {
    let owned = |names: &[&str]| names.iter().map(|&name| name.to_owned()).collect();
    Discards {
        branch: "master".to_owned(),
        commits: 1,
        detached: 0,
        changes: Changes {
            tracked: owned(tracked),
            untracked: owned(untracked),
        },
    }
}

#[test]
fn the_context_names_a_few_files_cut_to_fit() {
    let long = "x".repeat(100);
    let shown = discards(
        &["roles/a.yml", "bad\nname"],
        &["notes.txt", "d/", &long, "z"],
    );
    let text = context("Saltbox", &shown, UPDATE);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "Saltbox: updating to 'master' would discard 1 local commit on 'master', \
         2 tracked changes and 4 untracked files:"
    );
    assert_eq!(
        lines[1..4],
        ["  roles/a.yml", "  bad\\nname", "  notes.txt"]
    );
    assert_eq!(lines[5], format!("  {}…", "x".repeat(77)));
    assert_eq!(lines[6], "  and 1 more");
    assert_eq!(
        lines[7],
        "Declining leaves Saltbox as it is; the rest of the update goes on."
    );
    assert_eq!(lines.len(), 8);
    // Five or fewer: no "more" line.
    let few = context("Sandbox", &discards(&[], &["a"]), UPDATE);
    assert!(!few.contains("more"), "{few}");
}

#[test]
fn a_refusal_names_each_checkout_its_counts_and_the_flags() {
    let text = refusal(
        "no terminal (x)",
        &[
            ("Saltbox", "1 tracked change".to_owned()),
            ("Sandbox", "2 untracked files".to_owned()),
        ],
        UPDATE,
    );
    assert_eq!(
        text,
        "can't ask before discarding local changes: no terminal (x); answer with \
         --discard-local or --skip-git (Saltbox has 1 tracked change that the update \
         would discard; Sandbox has 2 untracked files that the update would discard)"
    );
}

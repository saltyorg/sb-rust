use std::path::Path;

use super::unborn_refusal;

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig {
        cases: 64,
        failure_persistence: None,
        ..proptest::prelude::ProptestConfig::default()
    })]

    /// The shell-quoted `mv` command in [`unborn_refusal`] round-trips back to
    /// the exact `.git` path through `shlex::split` for arbitrary Unix path
    /// names containing spaces, quotes, shell metacharacters, backslashes, and
    /// Unicode (ADR-040).
    #[test]
    fn unborn_refusal_quotes_arbitrary_paths_round_trip(
        seg in proptest::collection::vec(
            proptest::sample::select(vec![
                'a', 'b', ' ', '\'', '"', '$', '`', ';', '|', '&', '\\', '(', ')', 'x', 'é',
            ]),
            1..24,
        )
    ) {
        let name: String = seg.into_iter().collect();
        let root = Path::new("/tmp/saltbox-root").join(&name);
        let msg = unborn_refusal(&root);
        let start = msg.find("(mv ").expect("mv prefix") + 1;
        let end = msg.rfind(") and run").expect("mv suffix");
        let cmd = &msg[start..end];
        let pair = cmd
            .strip_prefix("mv ")
            .expect("mv")
            .strip_suffix(".bak-$(date +%Y%m%d%H%M%S)")
            .expect("bak suffix");
        let parsed = shlex::split(pair).expect("valid shell quoting");
        let expected_git = root.join(".git").to_string_lossy().into_owned();
        proptest::prop_assert_eq!(parsed, vec![expected_git.clone(), expected_git]);
    }
}

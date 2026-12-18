use super::*;

/// Each shell's stub registers `name` and calls `completer` with sb's
/// variable: clap's, as `CompleteEnv` prints it, but for zsh's last
/// line (`zsh_guard`).
#[test]
fn each_stub_is_claps_for_the_name_and_completer() {
    for shell in Shell::ALL {
        // An invented name and path.
        let stub = String::from_utf8(shell.registration("invented-sb", "/usr/bin/invented-sb"))
            .expect("UTF-8");
        assert!(stub.contains("invented-sb"), "{shell:?}: {stub}");
        assert!(stub.contains("/usr/bin/invented-sb"), "{shell:?}: {stub}");
        assert!(stub.contains("SB_COMPLETE"), "{shell:?}: {stub}");
        assert!(!stub.contains("COMPLETER"), "{shell:?}: {stub}");
    }
    let zsh = String::from_utf8(Shell::Zsh.registration("sb", "sb")).expect("UTF-8");
    assert!(zsh.starts_with("#compdef sb\n"), "{zsh}");
    let bash = String::from_utf8(Shell::Bash.registration("sb", "sb")).expect("UTF-8");
    assert!(bash.contains("-F _clap_complete_sb sb"), "{bash}");
    let fish = String::from_utf8(Shell::Fish.registration("sb", "sb")).expect("UTF-8");
    assert!(
        fish.starts_with("complete --keep-order --exclusive --command sb"),
        "{fish}"
    );
}

/// zsh's file ends by completing when it runs as the autoloaded
/// `_<name>` (verification item 1), and only then.
#[test]
fn the_zsh_stub_completes_on_its_first_load() {
    let zsh =
        String::from_utf8(Shell::Zsh.registration("sb-x", "/usr/local/bin/sb-x")).expect("UTF-8");
    // clap's trailing `compdef` is replaced, not followed: when the
    // file is autoloaded it would remap `sb-x` to a function with no
    // file (clap #6566).
    let guard = "\nif [[ \"${funcstack[1]}\" == \"_sb-x\" ]]; then\n    _clap_dynamic_completer_sb_x \"$@\"\nelse\n    compdef _clap_dynamic_completer_sb_x sb-x\nfi\n";
    assert!(zsh.ends_with(guard), "{zsh}");
    assert_eq!(
        zsh.matches("compdef _clap_dynamic_completer_sb_x sb-x")
            .count(),
        1,
        "{zsh}"
    );
    assert!(!zsh.contains("\ncompdef "), "an unguarded compdef: {zsh}");
    assert!(zsh.starts_with("#compdef sb-x\n"), "{zsh}");
    assert!(
        zsh.contains("function _clap_dynamic_completer_sb_x() {"),
        "{zsh}"
    );
    for shell in [Shell::Bash, Shell::Fish] {
        let stub = String::from_utf8(shell.registration("sb", "sb")).expect("UTF-8");
        assert!(!stub.contains("funcstack"), "{shell:?}: {stub}");
    }
}

/// The guard replaces clap's last line for the names sb writes
/// (`generate`'s `sb`, an invented second name, and the pattern's other
/// characters): a name whose `compdef` line didn't match would leave
/// clap's unguarded stub.
#[test]
fn every_name_gets_the_guard() {
    // `sb`, and invented names with the pattern's other characters.
    for name in ["sb", "invented-sb", "sb.2", "sb_x-2"] {
        let zsh =
            String::from_utf8(Shell::Zsh.registration(name, "/usr/local/bin/sb")).expect("UTF-8");
        let function = format!("_clap_dynamic_completer_{}", name.replace('-', "_"));
        assert!(
            zsh.ends_with(&zsh_guard(&format!("_{name}"), &function, name)),
            "{zsh}"
        );
        assert!(!zsh.contains("\ncompdef "), "{name}: {zsh}");
    }
}

/// clap 4.6.11's bash stub, whole, with sb's two changes: the
/// completer's stderr discarded (spec, decision 12) and `$COLUMNS`
/// passed for the descriptions (decision 13). A clap release that
/// changes the stub fails here, not silently on a host.
#[test]
fn the_bash_stub_discards_the_completers_stderr() {
    let bash =
        String::from_utf8(Shell::Bash.registration("sb", "/usr/local/bin/sb")).expect("UTF-8");
    let want = r#"
_clap_complete_sb() {
    local IFS=$'\013'
    local _CLAP_COMPLETE_INDEX=${COMP_CWORD}
    local _CLAP_COMPLETE_COMP_TYPE=${COMP_TYPE}
    if compopt +o nospace 2> /dev/null; then
        local _CLAP_COMPLETE_SPACE=false
    else
        local _CLAP_COMPLETE_SPACE=true
    fi
    local words=("${COMP_WORDS[@]}")
    if [[ "${BASH_VERSINFO[0]}" -ge 4 ]]; then
        words[COMP_CWORD]="$2"
    fi
    COMPREPLY=( $( \
        _CLAP_IFS="$IFS" \
        _CLAP_COMPLETE_INDEX="$_CLAP_COMPLETE_INDEX" \
        _CLAP_COMPLETE_COMP_TYPE="$_CLAP_COMPLETE_COMP_TYPE" \
        _CLAP_COMPLETE_SPACE="$_CLAP_COMPLETE_SPACE" \
        _SB_COMPLETE_COLUMNS="${COLUMNS-}" \
        SB_COMPLETE="bash" \
        "/usr/local/bin/sb" -- "${words[@]}" 2>/dev/null \
    ) )
    if [[ $? != 0 ]]; then
        unset COMPREPLY
    elif [[ $_CLAP_COMPLETE_SPACE == false ]] && [[ "${COMPREPLY-}" =~ [=/:]$ ]]; then
        compopt -o nospace
    fi
}
if [[ "${BASH_VERSINFO[0]}" -eq 4 && "${BASH_VERSINFO[1]}" -ge 4 || "${BASH_VERSINFO[0]}" -gt 4 ]]; then
    complete -o nospace -o bashdefault -o nosort -F _clap_complete_sb sb
else
    complete -o nospace -o bashdefault -F _clap_complete_sb sb
fi

"#;
    assert_eq!(bash, want);
}

/// clap 4.6.11's fish stub, whole, with sb's change: the completer's
/// stderr discarded and its reply used only when it exits 0 (spec,
/// decision 12).
#[test]
fn the_fish_stub_uses_only_a_successful_reply() {
    let fish =
        String::from_utf8(Shell::Fish.registration("sb", "/usr/local/bin/sb")).expect("UTF-8");
    let want = r#"complete --keep-order --exclusive --command sb --arguments "(set -l __sb_completion_reply (SB_COMPLETE=fish /usr/local/bin/sb -- (commandline --current-process --tokenize --cut-at-cursor) (commandline --current-token) 2>/dev/null); and string join \n -- \$__sb_completion_reply)"
"#;
    assert_eq!(fish, want);
}

/// clap 4.6.11's zsh stub, whole, with sb's changes: the reply used
/// only when the completer exits 0 (spec, decision 14) and the last
/// line guarded (verification item 1).
#[test]
fn the_zsh_stub_uses_only_a_successful_reply() {
    let zsh = String::from_utf8(Shell::Zsh.registration("sb", "sb")).expect("UTF-8");
    let want = r#"#compdef sb
function _clap_dynamic_completer_sb() {
    local _CLAP_COMPLETE_INDEX=$(expr $CURRENT - 1)
    local _CLAP_IFS=$'\n'

    local -a completions
    completions=("${(@f)$( \
        _CLAP_IFS="$_CLAP_IFS" \
        _CLAP_COMPLETE_INDEX="$_CLAP_COMPLETE_INDEX" \
        SB_COMPLETE="zsh" \
        sb -- "${words[@]}" 2>/dev/null \
    )}") || return

    if [[ -n $completions ]]; then
        local -a dirs=()
        local -a other=()
        local completion
        for completion in $completions; do
            local value="${completion%%:*}"
            if [[ "$value" == */ ]]; then
                local dir_no_slash="${value%/}"
                if [[ "$completion" == *:* ]]; then
                    local desc="${completion#*:}"
                    dirs+=("$dir_no_slash:$desc")
                else
                    dirs+=("$dir_no_slash")
                fi
            else
                other+=("$completion")
            fi
        done
        [[ -n $dirs ]] && _describe -V 'values' dirs -S '/' -r '/'
        [[ -n $other ]] && _describe -V 'values' other
    fi
}

if [[ "${funcstack[1]}" == "_sb" ]]; then
    _clap_dynamic_completer_sb "$@"
else
    compdef _clap_dynamic_completer_sb sb
fi
"#;
    assert_eq!(zsh, want);
}

/// A stub the patches don't match is left as clap wrote it (and the
/// tests above fail): never half patched.
#[test]
fn a_stub_the_patches_dont_match_is_kept() {
    assert_eq!(zsh_status("no array\n".to_owned()), "no array\n");
    assert_eq!(zsh_status(ZSH_DECLARE.to_owned()), ZSH_DECLARE);
    assert_eq!(zsh_status(ZSH_ASSIGNED.to_owned()), ZSH_ASSIGNED);
    assert_eq!(bash_columns("no line\n".to_owned()), "no line\n");
    let twice = format!("{BASH_SPACE}{BASH_SPACE}");
    assert_eq!(bash_columns(twice.clone()), twice);
    assert_eq!(quiet_bash("no call here\n".to_owned()), "no call here\n");
    let twice = format!("{BASH_CALL}{BASH_CALL}");
    assert_eq!(quiet_bash(twice.clone()), twice);
    assert_eq!(
        quiet_fish("complete --command sb\n".to_owned()),
        "complete --command sb\n"
    );
    let open = "complete --arguments \"(x)\" --arguments \"(y)\"\n";
    assert_eq!(quiet_fish(open.to_owned()), open);
    let unclosed = "complete --arguments \"(x\n";
    assert_eq!(quiet_fish(unclosed.to_owned()), unclosed);
}

/// The stub's functions are named after `bin`, the command it
/// registers, whatever `name` is: `CompleteEnv` passes sb's tree's
/// name, `sb`, as `name` (spec, "`sb completion generate`"), and two
/// names' stubs in one shell must not share a function.
#[test]
fn the_stubs_functions_are_named_after_bin() {
    let stub = |shell| {
        let mut stub = Vec::new();
        EnvCompleter::write_registration(&shell, VAR, "sb", "sb-x", "/bin/sb-x", &mut stub)
            .expect("memory");
        String::from_utf8(stub).expect("UTF-8")
    };
    let zsh = stub(Shell::Zsh);
    let guard = zsh_guard("_sb-x", "_clap_dynamic_completer_sb_x", "sb-x");
    assert!(zsh.ends_with(&guard), "{zsh}");
    assert!(zsh.starts_with("#compdef sb-x\n"), "{zsh}");
    assert!(!zsh.contains("\ncompdef "), "{zsh}");
    assert!(!zsh.contains("completer_sb("), "{zsh}");
    let bash = stub(Shell::Bash);
    assert!(bash.contains("\n_clap_complete_sb_x() {"), "{bash}");
    assert!(bash.contains("-F _clap_complete_sb_x sb-x\n"), "{bash}");
    assert!(!bash.contains("_clap_complete_sb "), "{bash}");
    let fish = stub(Shell::Fish);
    assert!(fish.contains("--command sb-x "), "{fish}");
    assert!(fish.contains("/bin/sb-x -- "), "{fish}");
}

/// The name sb was invoked as: the first given whose file name is
/// sb-go's pattern, else `sb` (spec, "Names").
#[test]
fn the_invoked_name_is_the_first_valid_file_name() {
    use std::os::unix::ffi::OsStrExt as _;
    let os = OsStr::new;
    assert_eq!(invoked_name([os("sb2")]), "sb2");
    assert_eq!(invoked_name([os("/usr/local/bin/sb3")]), "sb3");
    assert_eq!(invoked_name([os("./target/release/sb")]), "sb");
    assert_eq!(
        invoked_name([os("invented-sb"), os("/usr/local/bin/sb")]),
        "invented-sb"
    );
    for refused in [
        os("sb copy"),
        os(".sb"),
        os("-sb"),
        os(""),
        os("/"),
        OsStr::from_bytes(b"s\xffb"),
    ] {
        assert_eq!(invoked_name([refused]), "sb", "{refused:?}");
        assert_eq!(
            invoked_name([refused, os("/opt/sb.2")]),
            "sb.2",
            "{refused:?}"
        );
    }
    assert_eq!(invoked_name(None::<&OsStr>), "sb");
}

#[test]
fn names_are_sb_gos() {
    let names = Shell::ALL.map(Shell::name);
    assert_eq!(names, ["bash", "zsh", "fish"]);
}

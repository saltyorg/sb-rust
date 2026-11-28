//! A completion install root as sb-go left it, for the tests of sb-rust
//! taking over from sb-go (completion spec, "Names", replacing sb-go;
//! verification item 8): stand-in shells answering sb's probes, and
//! sb-go's own files for `sb`, its current ones and its old scripts, and
//! for a retired name, copied from the sb-go-written fixtures in
//! crates/completion/tests/fixtures/sb-go. `saltbox` there is the made-up
//! second name sb-go's own test gave its manager when the fixtures were
//! written; no Saltbox host has it. A module of its own, so test binaries
//! that don't need it don't carry it.

use std::path::{Path, PathBuf};

/// sb-go's files under a root: those sb replaces in place, its old
/// scripts and its retired name's files, which sb removes.
pub struct SbGo {
    installed: Vec<PathBuf>,
    gone: Vec<PathBuf>,
}

impl SbGo {
    /// bash (with bash-completion), zsh and fish stand-ins in `root`'s
    /// `usr/bin`, each shell's probe answered with `root`'s directories,
    /// and sb-go's files in them.
    pub fn place(root: &Path) -> Self {
        let bin = root.join("usr/bin");
        std::fs::create_dir_all(&bin).expect("usr/bin");
        let zsh_dir = root.join("usr/local/share/zsh/site-functions");
        let sysconf = root.join("etc/fish");
        for (shell, script) in [
            ("bash", "exit 0".to_owned()),
            ("zsh", format!("printf '%s\\n' '{}'", zsh_dir.display())),
            (
                "fish",
                format!("printf '3.7.0\\n%s\\n' '{}'", sysconf.display()),
            ),
        ] {
            sb_cli_core::testing::write_program(&bin.join(shell), format!("#!/bin/sh\n{script}\n"));
        }
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../completion/tests/fixtures/sb-go");
        let place = |to: &str, from: &str| {
            let to = root.join(to);
            std::fs::create_dir_all(to.parent().expect("parent")).expect("dirs");
            std::fs::copy(fixtures.join(from), &to).expect("fixture");
            to
        };
        let framework = root.join("usr/share/bash-completion/bash_completion");
        std::fs::create_dir_all(framework.parent().expect("parent")).expect("dirs");
        std::fs::write(&framework, "").expect("bash-completion");
        let installed = vec![
            place(
                "usr/local/share/bash-completion/completions/sb.bash",
                "current/bash/sb.bash",
            ),
            place("usr/local/share/zsh/site-functions/_sb", "current/zsh/_sb"),
            place("etc/fish/completions/sb.fish", "current/fish/sb.fish"),
        ];
        let gone = vec![
            place("etc/bash_completion.d/sb", "old/legacy-bash/sb"),
            place("usr/share/zsh/vendor-completions/_sb", "old/legacy-zsh/_sb"),
            place(
                "usr/local/share/zsh/site-functions/_saltbox",
                "current/zsh/_saltbox",
            ),
            place(
                "etc/fish/completions/saltbox.fish",
                "current/fish/saltbox.fish",
            ),
        ];
        Self { installed, gone }
    }

    /// sb's `sb` files in place of sb-go's, each calling `sb` and none of
    /// sb-go's text left; sb-go's old scripts and retired files gone; a
    /// line in `lines` for each.
    pub fn assert_replaced(&self, sb: &Path, lines: &str) {
        for path in &self.installed {
            let body = std::fs::read_to_string(path).expect("sb's file");
            let shown = path.display();
            assert!(body.contains("# sb completion "), "{shown}: {body}");
            assert!(!body.contains("sb-go"), "{shown}: {body}");
            assert!(!body.contains("__complete"), "{shown}: {body}");
            assert!(body.contains(&sb.display().to_string()), "{shown}: {body}");
            assert!(lines.contains(&format!("completion: {shown}\n")), "{lines}");
        }
        for path in &self.gone {
            let shown = path.display();
            assert!(!path.exists(), "{shown} is still there: {lines}");
            assert!(lines.contains(&format!("{shown}\n")), "{lines}");
        }
    }
}

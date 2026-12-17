//! The two checkouts ops' commands work on (ops spec, assumption 7):
//! Saltbox's, at the Saltbox root, and Sandbox's, under the inventory's
//! appdata path or at `SB_SANDBOX_DIR`. One type for the branch
//! commands, `update` and the announcements (module build M85:
//! `branch::Checkout`, M79, and `announcements::Repo`, M74, merged), and
//! [`Checkouts`], where both are.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sb_cli_core::config;

/// Which checkout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checkout {
    /// Saltbox's own checkout, the Saltbox directory itself.
    Saltbox,
    /// The Sandbox checkout, `<server_appdata_path>/sandbox` or
    /// `SB_SANDBOX_DIR`.
    Sandbox,
}

impl Checkout {
    /// Its name in labels, headings, the migration table and errors
    /// (sb-go's).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Saltbox => "Saltbox",
            Self::Sandbox => "Sandbox",
        }
    }

    /// The checkout `--repo` names, exactly as sb-go spells it.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "Saltbox" => Some(Self::Saltbox),
            "Sandbox" => Some(Self::Sandbox),
            _ => None,
        }
    }

    /// Its name in lower case, as `sb announcements preview --repo`
    /// takes it and as update's comparison record names it.
    #[must_use]
    pub fn repo_flag(self) -> &'static str {
        match self {
            Self::Saltbox => "saltbox",
            Self::Sandbox => "sandbox",
        }
    }

    /// Its branch command, for the runner's log record.
    #[must_use]
    pub fn command(self) -> &'static str {
        match self {
            Self::Saltbox => "sb branch",
            Self::Sandbox => "sb branch-sandbox",
        }
    }
}

/// Where both checkouts are, decided once by the caller: Saltbox at the
/// Saltbox root, Sandbox at `<server_appdata_path>/sandbox` unless the
/// binary's `SB_SANDBOX_DIR` moves it. ops reads no variable itself; the
/// binary passes the value in, as it passes `SB_SALTBOX_DIR`'s root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkouts {
    root: PathBuf,
    sandbox: PathBuf,
}

impl Checkouts {
    /// The checkouts of the Saltbox root `root`: Sandbox at `sandbox_var`
    /// (`SB_SANDBOX_DIR`'s value) when set and not empty, else under the
    /// inventory's appdata path (as sb finds its theme; cli-core's
    /// `appdata_path` and `sandbox_dir`).
    #[must_use]
    pub fn new(root: &Path, sandbox_var: Option<OsString>) -> Self {
        let sandbox = config::sandbox_dir_or(sandbox_var, || {
            config::appdata_path(&config::inventory_path(root))
        });
        Self {
            root: root.to_path_buf(),
            sandbox,
        }
    }

    /// The Saltbox root: Saltbox's checkout, its inventory and config.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Where `checkout` is.
    #[must_use]
    pub fn path(&self, checkout: Checkout) -> &Path {
        match checkout {
            Checkout::Saltbox => &self.root,
            Checkout::Sandbox => &self.sandbox,
        }
    }

    /// `checkout`'s playbook repository for ansible (the tags cache, the
    /// migrations), at [`Checkouts::path`].
    #[must_use]
    pub fn playbooks(&self, checkout: Checkout) -> sb_ansible::Repo {
        match checkout {
            Checkout::Saltbox => sb_ansible::Repo::saltbox(&self.root),
            Checkout::Sandbox => sb_ansible::Repo::sandbox(&self.sandbox),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_checkout_has_sb_gos_name_and_its_command() {
        assert_eq!(Checkout::Saltbox.name(), "Saltbox");
        assert_eq!(Checkout::Sandbox.name(), "Sandbox");
        assert_eq!(Checkout::Saltbox.command(), "sb branch");
        assert_eq!(Checkout::Sandbox.command(), "sb branch-sandbox");
        for checkout in [Checkout::Saltbox, Checkout::Sandbox] {
            assert_eq!(Checkout::from_name(checkout.name()), Some(checkout));
        }
        assert_eq!(Checkout::from_name("saltbox"), None);
    }

    #[test]
    fn the_saltbox_checkout_is_the_root_and_the_sandbox_is_under_appdata() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().join("saltbox");
        std::fs::create_dir_all(root.join("inventories/host_vars")).expect("inventory dir");
        std::fs::write(
            root.join("inventories/host_vars/localhost.yml"),
            "server_appdata_path: /data/appdata\n",
        )
        .expect("inventory");
        for unset in [None, Some(OsString::new())] {
            let checkouts = Checkouts::new(&root, unset);
            assert_eq!(checkouts.root(), root);
            assert_eq!(checkouts.path(Checkout::Saltbox), root);
            assert_eq!(
                checkouts.path(Checkout::Sandbox),
                Path::new("/data/appdata/sandbox")
            );
            // ansible's playbooks are in the same two places.
            for checkout in [Checkout::Saltbox, Checkout::Sandbox] {
                assert_eq!(
                    checkouts.playbooks(checkout).dir(),
                    checkouts.path(checkout)
                );
            }
        }
        let checkouts = Checkouts::new(&root, None);
        assert_eq!(
            checkouts.playbooks(Checkout::Sandbox).kind(),
            sb_ansible::Kind::Sandbox
        );
    }

    /// `SB_SANDBOX_DIR`'s value, passed in, moves Sandbox's checkout and
    /// its playbooks; Saltbox's stays at the root.
    #[test]
    fn the_sandbox_checkout_moves_with_the_value_passed_in() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        let checkouts = Checkouts::new(root, Some("/work/sandbox".into()));
        assert_eq!(checkouts.path(Checkout::Saltbox), root);
        assert_eq!(
            checkouts.path(Checkout::Sandbox),
            Path::new("/work/sandbox")
        );
        assert_eq!(
            checkouts.playbooks(Checkout::Sandbox).dir(),
            Path::new("/work/sandbox")
        );
    }
}

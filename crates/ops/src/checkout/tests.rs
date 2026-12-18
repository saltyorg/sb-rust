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

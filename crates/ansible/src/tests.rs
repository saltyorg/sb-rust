use super::*;

/// sb-go's layout: Saltbox at its root, Sandbox and `saltbox_mod` under
/// the appdata root, each with its own playbook.
#[test]
fn each_repo_has_its_directory_and_playbook() {
    let saltbox = Repo::saltbox(Path::new("/srv/git/saltbox"));
    assert_eq!(saltbox.kind(), Kind::Saltbox);
    assert_eq!(saltbox.dir(), Path::new("/srv/git/saltbox"));
    assert_eq!(
        saltbox.playbook_path(),
        Path::new("/srv/git/saltbox/saltbox.yml")
    );
    let sandbox = Repo::sandbox(Path::new("/opt/sandbox"));
    assert_eq!(sandbox.kind(), Kind::Sandbox);
    assert_eq!(
        sandbox.playbook_path(),
        Path::new("/opt/sandbox/sandbox.yml")
    );
    let modded = Repo::saltbox_mod(Path::new("/opt"));
    assert_eq!(modded.kind(), Kind::Mod);
    assert_eq!(
        modded.playbook_path(),
        Path::new("/opt/saltbox_mod/saltbox_mod.yml")
    );
}

/// Both listings at once from 2 physical cores up, in turn on 1; by
/// default host's rule.
#[test]
fn listings_run_at_once_from_two_cores() {
    let on = |cores| {
        Ansible::default()
            .with_listings_at_once(NonZeroUsize::new(cores).expect("cores"))
            .listings_at_once()
    };
    assert!(!on(1));
    assert!(on(2));
    assert!(on(4));
    assert_eq!(
        Ansible::default().listings_at_once(),
        sb_host::cores::children_at_once().get() >= 2
    );
}

#[test]
fn repos_are_found_under_the_root_and_appdata() {
    let repos = Repos::new(RepoPaths {
        saltbox: Path::new("/srv/git/saltbox"),
        appdata: Path::new("/data"),
        sandbox: Path::new("/work/sandbox"),
    });
    assert_eq!(repos.saltbox, Repo::saltbox(Path::new("/srv/git/saltbox")));
    assert_eq!(repos.sandbox.dir(), Path::new("/work/sandbox"));
    assert_eq!(repos.saltbox_mod.dir(), Path::new("/data/saltbox_mod"));
}

#[test]
fn the_program_is_saltboxs_unless_replaced() {
    assert_eq!(Ansible::default().program(), Path::new(PROGRAM));
    assert_eq!(
        Ansible::with_program("/x/fake").program(),
        Path::new("/x/fake")
    );
}

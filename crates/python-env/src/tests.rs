use super::*;

/// Tests that write a stand-in program and run it hold this from
/// writing it until its run is over, so no other test's fork holds its
/// write descriptor when it runs (exec fails with ETXTBSY otherwise).
pub(crate) static SPAWNS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// sb-go's layout.go, path for path.
#[test]
fn the_layout_is_sb_gos() {
    let layout = Layout::saltbox();
    let paths = [
        (&layout.checkout, "/srv/git/saltbox"),
        (&layout.git_dir, "/srv/git"),
        (&layout.python_pin, "/srv/git/saltbox/.python-version"),
        (&layout.uv_pin, "/srv/git/saltbox/.uv-version"),
        (
            &layout.lock,
            "/srv/git/saltbox/requirements/requirements-saltbox.txt",
        ),
        (&layout.ansible, "/srv/ansible"),
        (&layout.active_venv, "/srv/ansible/venv"),
        (&layout.ansible_releases, "/srv/ansible/releases"),
        (&layout.python, "/srv/python"),
        (&layout.python_releases, "/srv/python/releases"),
        (&layout.uv, "/usr/local/bin/uv"),
        (&layout.uvx, "/usr/local/bin/uvx"),
        (&layout.uv_cache, "/var/cache/sb-go/uv"),
        // Compared as text, never read: the layout's own path.
        (&layout.state, "/var/lib/sb"),
        (&layout.python_manifests, "/var/lib/sb/python-releases"),
        (&layout.wrappers, "/usr/local/bin"),
        (
            &layout.fact,
            "/srv/git/saltbox/ansible_facts.d/saltbox.fact",
        ),
        (&layout.scratch, "/tmp"),
    ];
    for (path, want) in paths {
        assert_eq!(path, Path::new(want));
    }
}

#[test]
fn a_test_layout_lives_under_its_root() {
    let layout = Layout::under(Path::new("/scratch/root"));
    assert_eq!(
        layout.active_venv,
        Path::new("/scratch/root/srv/ansible/venv")
    );
    assert_eq!(layout.wrappers, Path::new("/scratch/root/usr/local/bin"));
}

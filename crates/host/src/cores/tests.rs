use super::*;

fn n(value: usize) -> NonZeroUsize {
    NonZeroUsize::new(value).expect("non-zero")
}

/// A fake `/sys/devices/system/cpu` whose CPU `i` has `lists[i]` as
/// its `file` (`None`: no topology).
fn sysfs(file: &str, lists: &[Option<&str>]) -> tempfile::TempDir {
    let root = tempfile::tempdir().expect("root");
    for (cpu, list) in lists.iter().enumerate() {
        let topology = root.path().join(format!("cpu{cpu}/topology"));
        std::fs::create_dir_all(&topology).expect("topology");
        if let Some(list) = list {
            std::fs::write(topology.join(file), format!("{list}\n")).expect("list");
        }
    }
    root
}

/// Two SMT siblings are one core; separate cores count each; only the
/// CPUs sb may run on count.
#[test]
fn siblings_share_a_core() {
    // An Atom N450: one core, two threads.
    let atom = sysfs("core_cpus_list", &[Some("0-1"), Some("0-1")]);
    assert_eq!(physical_cores(atom.path(), &[0, 1]), Some(n(1)));
    // Two cores without SMT.
    let two = sysfs("core_cpus_list", &[Some("0"), Some("1")]);
    assert_eq!(physical_cores(two.path(), &[0, 1]), Some(n(2)));
    // Four threads on two cores, siblings listed as the kernel does
    // when they aren't neighbours (0 with 2, 1 with 3).
    let smt = sysfs(
        "core_cpus_list",
        &[Some("0,2"), Some("1,3"), Some("0,2"), Some("1,3")],
    );
    assert_eq!(physical_cores(smt.path(), &[0, 1, 2, 3]), Some(n(2)));
    assert_eq!(physical_cores(smt.path(), &[0, 2]), Some(n(1)));
    assert_eq!(physical_cores(smt.path(), &[1, 2]), Some(n(2)));
}

/// An older kernel's list is `thread_siblings_list`.
#[test]
fn an_older_kernels_list_is_read() {
    let old = sysfs(
        "thread_siblings_list",
        &[Some("0-1"), Some("0-1"), Some("2-3"), Some("2-3")],
    );
    assert_eq!(physical_cores(old.path(), &[0, 1, 2, 3]), Some(n(2)));
}

/// A CPU without a readable list, an empty one, or no CPUs at all:
/// the cores are unknown.
#[test]
fn unknown_cores_are_none() {
    let missing = sysfs("core_cpus_list", &[Some("0"), None]);
    assert_eq!(physical_cores(missing.path(), &[0, 1]), None);
    assert_eq!(physical_cores(missing.path(), &[0, 7]), None);
    let empty = sysfs("core_cpus_list", &[Some("")]);
    assert_eq!(physical_cores(empty.path(), &[0]), None);
    assert_eq!(physical_cores(missing.path(), &[]), None);
}

/// The physical cores, no more than the logical CPUs; in turn when
/// the cores are unknown.
#[test]
fn the_cap_is_the_cores_within_the_cpus() {
    assert_eq!(cap(Some(n(2)), Some(n(1))), n(1));
    assert_eq!(cap(Some(n(4)), Some(n(4))), n(4));
    assert_eq!(cap(Some(n(1)), Some(n(4))), n(1));
    assert_eq!(cap(None, Some(n(3))), n(3));
    assert_eq!(cap(Some(n(8)), None), n(1));
    assert_eq!(cap(None, None), n(1));
}

/// The affinity mask's CPUs, by number, sparse ones included.
#[test]
fn the_masks_cpus_are_listed() {
    let mut set = rustix::thread::CpuSet::new();
    for cpu in [0, 3, 40] {
        set.set(cpu);
    }
    assert_eq!(cpus_in(&set), [0, 3, 40]);
    assert_eq!(cpus_in(&rustix::thread::CpuSet::new()), Vec::<usize>::new());
}

/// The host's own answer, whatever its mask and topology (a container
/// without sysfs's CPU topology too): at least one child, and never
/// more than the CPUs sb may run on; where the mask and the topology
/// both read, exactly the lesser of the logical CPUs and their cores,
/// so the real `sched_getaffinity` and sysfs reads, which the invented
/// cases above stand in for, are joined as `children_at_once` joins
/// them.
#[test]
fn this_hosts_cap_is_within_its_cpus() {
    // At least one: the type's (`NonZeroUsize`).
    let at_once = children_at_once().get();
    let Ok(logical) = std::thread::available_parallelism() else {
        return;
    };
    assert!(at_once <= logical.get(), "{at_once} of {logical}");
    let cores = rustix::thread::sched_getaffinity(None)
        .ok()
        .and_then(|mask| physical_cores(Path::new(SYSFS_CPUS), &cpus_in(&mask)));
    if let Some(cores) = cores {
        assert_eq!(at_once, logical.get().min(cores.get()), "{cores} cores");
    }
}

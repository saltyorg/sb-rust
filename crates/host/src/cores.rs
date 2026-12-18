//! How many CPU-bound children sb runs at once: one per physical core sb
//! may run on, and no more than the CPUs it may use. Its users are
//! python-env's environment check (its probes) and ansible's tag
//! listings (Saltbox's and Sandbox's at once).
//!
//! Each such child is a Python process, busy on a CPU for its whole run,
//! so two of them on SMT siblings of one core only share that core: a
//! 1-core, 2-thread CPU (an Atom N450 or D410) runs them in turn.
//! `std::thread::available_parallelism` counts logical CPUs (the affinity
//! mask and a cgroup's CPU quota,
//! <https://doc.rust-lang.org/std/thread/fn.available_parallelism.html>);
//! the cores come from sysfs's CPU topology, each allowed CPU's
//! `core_cpus_list` (`thread_siblings_list` on older kernels): the CPUs
//! of its core, the same text for every CPU of one core
//! (<https://docs.kernel.org/admin-guide/cputopology.html>). The
//! affinity mask is rustix's `sched_getaffinity`.
//!
//! Why not a crate: `num_cpus::get_physical` (1.16) and sysinfo's
//! `System::physical_core_count` (0.40) count the machine's cores from
//! `/proc/cpuinfo`, whatever sb may run on, so a container or a cpuset of
//! two siblings would count every core. procfs's `CpuInfo` (0.18) indexes
//! `/proc/cpuinfo`'s entries, not CPU numbers, and arm64's has no core
//! ids; hwlocality binds the C library hwloc.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::path::Path;

/// Where sysfs lists the CPUs.
const SYSFS_CPUS: &str = "/sys/devices/system/cpu";

/// The children at once on this host: [`cap`] of the logical CPUs and
/// the physical cores of the CPUs sb may run on.
#[must_use]
pub fn children_at_once() -> NonZeroUsize {
    let logical = std::thread::available_parallelism().ok();
    // Fails (EINVAL) on a kernel built for more than rustix's 1024 CPUs:
    // the children then run in turn.
    let allowed = rustix::thread::sched_getaffinity(None)
        .ok()
        .map(|set| cpus_in(&set));
    let physical = allowed.and_then(|cpus| physical_cores(Path::new(SYSFS_CPUS), &cpus));
    cap(logical, physical)
}

/// The CPUs `set` holds, by number.
fn cpus_in(set: &rustix::thread::CpuSet) -> Vec<usize> {
    (0..rustix::thread::CpuSet::MAX_CPU)
        .filter(|&cpu| set.is_set(cpu))
        .collect()
}

/// The physical cores `cpus` lie on, from the topology under `root` (a
/// `/sys/devices/system/cpu`): how many different sibling lists they
/// have. `None` when a CPU's can't be read, or there are no CPUs.
fn physical_cores(root: &Path, cpus: &[usize]) -> Option<NonZeroUsize> {
    let mut cores = HashSet::new();
    for cpu in cpus {
        let topology = root.join(format!("cpu{cpu}/topology"));
        let siblings = std::fs::read_to_string(topology.join("core_cpus_list"))
            .or_else(|_| std::fs::read_to_string(topology.join("thread_siblings_list")))
            .ok()?;
        let siblings = siblings.trim();
        if siblings.is_empty() {
            return None;
        }
        cores.insert(siblings.to_string());
    }
    NonZeroUsize::new(cores.len())
}

/// The children at once: the physical cores, at most the logical CPUs
/// (a CPU quota below them, say); in turn when the cores can't be read.
fn cap(logical: Option<NonZeroUsize>, physical: Option<NonZeroUsize>) -> NonZeroUsize {
    match (logical, physical) {
        (_, None) => NonZeroUsize::MIN,
        // The logical CPUs unknown: the cores alone.
        (None, Some(physical)) => physical,
        (Some(logical), Some(physical)) => logical.min(physical),
    }
}

#[cfg(test)]
mod tests;

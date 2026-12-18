use super::*;

fn tail(boot: u8, monotonic: u64, realtime: u64, machine: u8) -> Tail {
    Tail {
        boot_id: [boot; 16],
        monotonic,
        realtime,
        machine_id: [machine; 16],
    }
}

/// Boots of one machine order by their newest tail's realtime.
#[test]
fn boots_order_by_their_tails_realtime() {
    let t = BootOrder::of([Some(tail(1, 50, 300, 9)), Some(tail(2, 5, 400, 9))]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Less);
    assert_eq!(t.compare(&[2; 16], &[1; 16]), Ordering::Greater);
    assert_eq!(t.compare(&[1; 16], &[1; 16]), Ordering::Equal);
    let same = BootOrder::of([Some(tail(1, 50, 300, 9)), Some(tail(2, 5, 300, 9))]);
    assert_eq!(same.compare(&[1; 16], &[2; 16]), Ordering::Equal);
}

/// A boot's newest file is the one with the highest tail monotonic
/// time, not realtime; on a tie, the first file.
#[test]
fn a_boots_newest_file_is_by_monotonic_time_then_first() {
    let t = BootOrder::of([
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 10, 400, 9)),
        Some(tail(2, 20, 200, 9)),
    ]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Greater);
    let t = BootOrder::of([
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 20, 200, 9)),
        Some(tail(2, 10, 400, 9)),
    ]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Greater);
    let tie = BootOrder::of([
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 20, 200, 9)),
        Some(tail(2, 20, 400, 9)),
    ]);
    assert_eq!(tie.compare(&[1; 16], &[2; 16]), Ordering::Greater);
    let tie = BootOrder::of([
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 20, 400, 9)),
        Some(tail(2, 20, 200, 9)),
    ]);
    assert_eq!(tie.compare(&[1; 16], &[2; 16]), Ordering::Less);
}

/// A boot not in the table, or two machines, compare equal (systemd
/// returns 0 and the realtime step decides).
#[test]
fn a_missing_boot_or_another_machine_compares_equal() {
    let t = BootOrder::of([Some(tail(1, 50, 300, 9)), None, Some(tail(2, 5, 400, 8))]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Equal);
    assert_eq!(t.compare(&[1; 16], &[3; 16]), Ordering::Equal);
    assert_eq!(t.compare(&[3; 16], &[1; 16]), Ordering::Equal);
    assert_eq!(
        BootOrder::none().compare(&[1; 16], &[2; 16]),
        Ordering::Equal
    );
}

/// 259.9's machine ids (`name_machines`): each boot's newest file is
/// asked for the machine its tail entry names, by its index in the
/// table's input, and that id replaces the header's; no other file is
/// asked, since the queue picks the newest by monotonic time alone.
/// A file naming none keeps its header's.
#[test]
fn named_machines_replace_the_newest_files_headers() {
    let tails = [
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 5, 400, 9)),
        Some(tail(2, 6, 450, 9)),
    ];
    let asked = std::cell::RefCell::new(Vec::new());
    let mut t = BootOrder::of(tails);
    t.name_machines(|i| {
        asked.borrow_mut().push(i);
        (i == 2).then_some([8; 16])
    });
    asked.borrow_mut().sort_unstable();
    assert_eq!(*asked.borrow(), [0, 2]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Equal);
    let mut t = BootOrder::of(tails);
    t.name_machines(|i| (i == 0).then_some([9; 16]));
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Less);
}

/// With fewer than two boots in the table no machine id is compared,
/// so none is asked for.
#[test]
fn one_boot_asks_for_no_machine() {
    let mut t = BootOrder::of([Some(tail(1, 50, 300, 9)), None, Some(tail(1, 5, 30, 9))]);
    t.name_machines(|i| panic!("asked for file {i}"));
    assert_eq!(t.compare(&[1; 16], &[1; 16]), Ordering::Equal);
    let mut empty = BootOrder::none();
    empty.name_machines(|i| panic!("asked for file {i}"));
}

/// The machine id that counts is the boot's newest file's.
#[test]
fn the_machine_is_the_newest_files() {
    let t = BootOrder::of([
        Some(tail(1, 50, 300, 9)),
        Some(tail(2, 5, 400, 8)),
        Some(tail(2, 6, 450, 9)),
    ]);
    assert_eq!(t.compare(&[1; 16], &[2; 16]), Ordering::Less);
}

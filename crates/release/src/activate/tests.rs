use super::*;

/// The stand-in sb's ELF (this build's architecture), changed by
/// `edit`, written to a file in `dir`.
fn elf(dir: &Path, edit: impl FnOnce(&mut Vec<u8>)) -> std::path::PathBuf {
    let mut bytes = crate::testing::stand_in("1.0.0");
    edit(&mut bytes);
    let path = dir.join("binary");
    std::fs::write(&path, bytes).expect("write");
    path
}

fn other(arch: Arch) -> Arch {
    match arch {
        Arch::Amd64 => Arch::Arm64,
        Arch::Arm64 => Arch::Amd64,
    }
}

/// `e_machine`, little-endian, at its offset in the ELF64 header.
fn set_machine(bytes: &mut [u8], arch: Arch) {
    let machine: u16 = match arch {
        Arch::Amd64 => 62,
        Arch::Arm64 => 183,
    };
    bytes[18..20].copy_from_slice(&machine.to_le_bytes());
}

#[test]
fn this_architecture_s_binary_passes() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    assert_eq!(check_elf(&elf(dir.path(), |_| {}), arch), Ok(()));
    // The stand-in is position independent (ET_DYN); a fixed-address
    // executable (ET_EXEC, as Go builds sb-go's releases) passes too.
    let exec = elf(dir.path(), |bytes| {
        bytes[16..18].copy_from_slice(&2u16.to_le_bytes());
    });
    assert_eq!(check_elf(&exec, arch), Ok(()));
    // The other architecture's machine, checked for that one.
    let path = elf(dir.path(), |bytes| set_machine(bytes, other(arch)));
    assert_eq!(check_elf(&path, other(arch)), Ok(()));
}

#[test]
fn another_architecture_is_the_wrong_machine() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    assert_eq!(
        check_elf(&elf(dir.path(), |_| {}), other(arch)),
        Err(ElfError::WrongMachine(other(arch)))
    );
    let path = elf(dir.path(), |bytes| set_machine(bytes, other(arch)));
    assert_eq!(check_elf(&path, arch), Err(ElfError::WrongMachine(arch)));
}

/// A 32-bit ELF (class 1) or a big-endian one (data 2, its machine
/// written big-endian too, as an `aarch64_be` binary's is) isn't this
/// architecture's either.
#[test]
fn a_32_bit_or_big_endian_elf_is_the_wrong_machine() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    let class32 = elf(dir.path(), |bytes| bytes[4] = 1);
    assert_eq!(check_elf(&class32, arch), Err(ElfError::WrongMachine(arch)));
    let big = elf(dir.path(), |bytes| {
        bytes[5] = 2;
        let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
        bytes[18..20].copy_from_slice(&machine.to_be_bytes());
    });
    assert_eq!(check_elf(&big, arch), Err(ElfError::WrongMachine(arch)));
}

#[test]
fn a_relocatable_object_or_a_core_dump_is_not_an_executable() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    for kind in [1u16, 4] {
        let path = elf(dir.path(), |bytes| {
            bytes[16..18].copy_from_slice(&kind.to_le_bytes());
        });
        assert_eq!(
            check_elf(&path, arch),
            Err(ElfError::NotElf(format!(
                "ELF type {kind} is neither an executable nor a shared object"
            )))
        );
    }
}

#[test]
fn a_truncated_elf_is_not_an_elf() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    let path = elf(dir.path(), |bytes| bytes.truncate(40));
    assert_eq!(
        check_elf(&path, arch),
        Err(ElfError::NotElf(
            "Invalid ELF header size or alignment".to_owned()
        ))
    );
}

#[test]
fn a_script_an_empty_file_or_no_file_is_not_an_elf() {
    let dir = tempfile::tempdir().expect("dir");
    let arch = Arch::current().expect("arch");
    let script = dir.path().join("script");
    std::fs::write(&script, "#!/bin/sh\necho 'not an ELF binary'\n").expect("script");
    assert_eq!(
        check_elf(&script, arch),
        Err(ElfError::NotElf("Unknown file magic".to_owned()))
    );
    let empty = dir.path().join("empty");
    std::fs::write(&empty, "").expect("empty");
    assert_eq!(
        check_elf(&empty, arch),
        Err(ElfError::NotElf("Could not read file magic".to_owned()))
    );
    let Err(ElfError::NotElf(cause)) = check_elf(&dir.path().join("gone"), arch) else {
        panic!("a missing file isn't an ELF");
    };
    assert!(cause.contains("No such file"), "{cause}");
    // A directory opens on Linux and fails `read` with EISDIR.
    let Err(ElfError::NotElf(cause)) = check_elf(dir.path(), arch) else {
        panic!("a directory isn't an ELF");
    };
    assert!(cause.contains("directory"), "{cause}");
}

#[test]
fn the_errors_say_why() {
    assert_eq!(
        ElfError::NotElf("Unknown file magic".to_owned()).to_string(),
        "not a valid ELF binary: Unknown file magic"
    );
    assert_eq!(
        ElfError::WrongMachine(Arch::Arm64).to_string(),
        "not a 64-bit little-endian AArch64 ELF binary"
    );
    assert_eq!(
        ElfError::WrongMachine(Arch::Amd64).to_string(),
        "not a 64-bit little-endian x86-64 ELF binary"
    );
}

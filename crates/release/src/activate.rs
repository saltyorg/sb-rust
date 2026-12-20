//! Activation (release spec, "Activation"): a verified staged file put in
//! place of its target atomically, with its mode, the directory synced.
//! And the ELF check (release spec, "ELF check") a staged binary passes
//! first, with object's ELF reader
//! (<https://docs.rs/object/0.41.0/object/read/elf/index.html>).
//! sb-go's `Activate` (release/asset.go) is the reference for the steps
//! and the texts. Why not `self-replace`: it copies once more and doesn't
//! sync the directory; tempfile's `persist` is the rename itself.

use std::fs::{File, Permissions};
use std::io::Read as _;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use object::elf::{self, FileHeader64};
use object::read::elf::FileHeader as _;
use object::{Endianness, FileKind};
use tempfile::TempPath;

use crate::{Arch, Error};

/// Put `staged` in place of `target` with `mode`: chmod, a rename over
/// `target` (tempfile's `persist`,
/// <https://docs.rs/tempfile/3.27.0/tempfile/struct.TempPath.html#method.persist>),
/// then an fsync of the directory so the rename survives a crash. `staged`
/// must be in `target`'s directory (else an error before anything
/// changes): a [`Staged`](crate::Staged) program, or a file the caller
/// staged and synced itself (`NamedTempFile::into_temp_path`; only the
/// directory is synced here), never a plain
/// [`Downloaded`](crate::Downloaded) file, which isn't synced; the directory
/// compared as written (another spelling of it is refused, safely), and
/// writable by root only. If anything fails before the rename, `staged` is
/// removed and `target` is as it was; a `sync release asset directory:`
/// error comes after it, with the new file already in place.
///
/// # Errors
///
/// [`Error::Activate`] with sb-go's texts (the directory's open and sync
/// in one).
pub fn activate(staged: impl Into<TempPath>, target: &Path, mode: u32) -> Result<(), Error> {
    let staged = staged.into();
    let dir = directory(target);
    if directory(&staged) != dir {
        return Err(Error::Activate(
            "staged release asset must be in the target directory".to_owned(),
        ));
    }
    std::fs::set_permissions(&staged, Permissions::from_mode(mode))
        .map_err(io_failed("set staged release asset permissions"))?;
    staged
        .persist(target)
        .map_err(|err| io_failed("activate release asset")(err.error))?;
    // A directory opened read-only can be synced on Linux
    // (<https://doc.rust-lang.org/std/fs/struct.File.html#method.sync_all>).
    File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(io_failed("sync release asset directory"))
}

/// `path`'s directory, `.` for a bare file name.
fn directory(path: &Path) -> &Path {
    path.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// An I/O failure while activating, after `what`.
fn io_failed(what: &'static str) -> impl FnOnce(std::io::Error) -> Error {
    move |err| Error::Activate(format!("{what}: {err}"))
}

/// Why a file isn't a binary for an architecture ([`check_elf`]). Each
/// caller words it with its own sb-go text (release spec, "ELF check").
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ElfError {
    /// Not an ELF executable: unreadable, too short, another format, or
    /// an ELF that is neither an executable nor a shared object (a
    /// relocatable object, a core dump). The cause is object's or the
    /// file system's.
    #[error("not a valid ELF binary: {0}")]
    NotElf(String),
    /// An ELF, but not a 64-bit little-endian one for this architecture
    /// (a 32-bit or big-endian one, another machine): the architecture
    /// asked for.
    #[error("not a 64-bit little-endian {} ELF binary", machine_name(*.0))]
    WrongMachine(Arch),
}

/// Whether `path` is an ELF executable that runs on `arch`: 64-bit,
/// little-endian, its machine `arch`'s, an executable or a shared object
/// (a position-independent executable). Only the header is read.
///
/// # Errors
///
/// [`ElfError`] saying why not.
pub fn check_elf(path: &Path, arch: Arch) -> Result<(), ElfError> {
    // Stack read loop up to 64 bytes: `Read::read_exact` discards the byte
    // count on `UnexpectedEof` (breaking 52-byte 32-bit ELFs and object's
    // short-file errors), `Read::read_buf` is unstable on Rust 1.100, and
    // `take().read_to_end()` allocates on the heap.
    let mut header = [0u8; ELF_HEADER_LEN];
    let read = File::open(path)
        .and_then(|mut file| {
            let mut filled = 0;
            while filled < header.len() {
                match file.read(&mut header[filled..]) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(err) => return Err(err),
                }
            }
            Ok(filled)
        })
        .map_err(|err| ElfError::NotElf(err.to_string()))?;
    let header = &header[..read];
    let not_elf = |err: object::Error| ElfError::NotElf(err.to_string());
    // The kind first: a 32-bit ELF is an ELF, for another machine.
    // (<https://docs.rs/object/0.41.0/object/read/enum.FileKind.html#method.parse>)
    if FileKind::parse(header).map_err(not_elf)? == FileKind::Elf32 {
        return Err(ElfError::WrongMachine(arch));
    }
    // The header's ident checked, its fields read in its own byte order
    // (<https://docs.rs/object/0.41.0/object/read/elf/trait.FileHeader.html#method.parse>).
    let header = FileHeader64::<Endianness>::parse(header).map_err(not_elf)?;
    let endian = header.endian().map_err(not_elf)?;
    if endian != Endianness::Little || header.e_machine(endian) != machine(arch) {
        return Err(ElfError::WrongMachine(arch));
    }
    let kind = header.e_type(endian);
    if kind != elf::ET_EXEC && kind != elf::ET_DYN {
        return Err(ElfError::NotElf(format!(
            "ELF type {} is neither an executable nor a shared object",
            kind.0
        )));
    }
    Ok(())
}

/// The length of a 64-bit ELF header (`Elf64_Ehdr`, elf(5)), object's
/// type for it: all [`check_elf`] reads.
const ELF_HEADER_LEN: usize = size_of::<FileHeader64<Endianness>>();

/// `arch`'s machine as ELF's documentation names it.
fn machine_name(arch: Arch) -> &'static str {
    match arch {
        Arch::Amd64 => "x86-64",
        Arch::Arm64 => "AArch64",
    }
}

/// `arch`'s `e_machine`.
fn machine(arch: Arch) -> elf::Machine {
    match arch {
        Arch::Amd64 => elf::EM_X86_64,
        Arch::Arm64 => elf::EM_AARCH64,
    }
}

#[cfg(test)]
mod tests;

//! The asset checks run before any download (release spec, "Asset
//! checks"): sb-go's (release/asset.go, `NewAsset`) plus the pinned URL
//! (decided.md D-Q2); assets pinned in source (bench's Speedtest); and
//! the streamed digest of an installed file ([`sha256_file`]).

use std::io::Read;
use std::path::Path;

use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};

use crate::{Error, GithubRepo};

/// A release asset as GitHub's API describes it; unknown fields ignored,
/// missing ones empty (and then refused by the checks).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct RawAsset {
    pub(crate) name: String,
    pub(crate) size: i64,
    pub(crate) digest: Option<String>,
    pub(crate) browser_download_url: String,
}

/// A checked asset: a name, a size above zero, a SHA-256 digest and a
/// download URL. It comes from a release, its URL on the release's own
/// GitHub path ([`Releases::release`](crate::Releases::release)), or is
/// pinned in source, its URL any `https` one ([`Asset::pinned`]). It
/// exists only when every check passed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    name: String,
    url: Url,
    size: u64,
    sha256: [u8; 32],
}

impl Asset {
    /// The asset's file name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The size in bytes (above zero): GitHub's, or the pin's.
    #[must_use]
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The SHA-256 digest: GitHub's, or the pin's.
    #[must_use]
    pub fn sha256(&self) -> [u8; 32] {
        self.sha256
    }

    /// The download URL: the release's own GitHub path, or the pin's.
    #[must_use]
    pub fn url(&self) -> &Url {
        &self.url
    }

    /// An asset pinned in source, such as bench's Speedtest.
    ///
    /// Downloaded with [`Releases::download`](crate::Releases::download)
    /// and verified against this size and digest as any asset is (ops
    /// spec, decision 13). Its name is the URL's last path segment. The
    /// URL is held to the pinned rule's form, `https` with no user info,
    /// query or fragment; the release path can't apply, since the pin is
    /// Ookla's own URL (sb-go's, host/benchmark.go, passes `NewAsset`'s
    /// https-and-a-host rule). A port is allowed, unlike a release
    /// asset's: the pin is the source's own, and its digest guards it.
    ///
    /// # Errors
    ///
    /// [`Error::Asset`] with sb-go's texts: no name, a size of zero, or
    /// another URL.
    pub fn pinned(url: Url, size: u64, sha256: [u8; 32]) -> Result<Self, Error> {
        let name = url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Error::Asset("release asset is missing a name".into()))?;
        if size == 0 {
            return Err(Error::Asset(format!(
                "release asset {name:?} has invalid size 0"
            )));
        }
        // url refuses an `https` URL without a host when it parses, so
        // sb-go's `Host == ""` check needs no counterpart here
        // (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.host_str>).
        let https = url.scheme() == "https"
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none();
        if !https {
            return Err(Error::Asset(format!(
                "release asset {name:?} must use an absolute HTTPS URL"
            )));
        }
        Ok(Asset {
            name,
            url,
            size,
            sha256,
        })
    }

    /// `raw` checked as an asset of `repo`'s release `tag`, downloaded from
    /// `download` (`https://github.com/` in production): sb-go's texts.
    pub(crate) fn check(
        raw: &RawAsset,
        download: &Url,
        repo: GithubRepo,
        tag: &str,
    ) -> Result<Self, Error> {
        let name = raw.name.as_str();
        if name.trim().is_empty() {
            return Err(Error::Asset("release asset is missing a name".into()));
        }
        let size = u64::try_from(raw.size)
            .ok()
            .filter(|&size| size > 0)
            .ok_or_else(|| {
                Error::Asset(format!(
                    "release asset {name:?} has invalid size {}",
                    raw.size
                ))
            })?;
        let sha256 = digest(raw.digest.as_deref(), name)?;
        let url = Url::parse(&raw.browser_download_url)
            .ok()
            .filter(|url| pinned(url, download, repo, tag, name))
            .ok_or_else(|| {
                Error::Asset(format!(
                    "release asset {name:?} is not served from {download}{}/{}/releases/download/",
                    repo.owner, repo.name
                ))
            })?;
        Ok(Asset {
            name: name.to_owned(),
            url,
            size,
            sha256,
        })
    }
}

/// The SHA-256 of the file at `path` ([`sha256_reader`] on it).
///
/// # Errors
///
/// The file's open or read error.
pub fn sha256_file(path: &Path) -> std::io::Result<[u8; 32]> {
    sha256_reader(std::fs::File::open(path)?)
}

/// The SHA-256 of what `reader` yields to its end.
///
/// Read in parts (python-env's lock digest; its digest rule, the
/// installed fact against its release's [`Asset::sha256`]; its
/// `--verify-venv` check, on files it opened itself), each given to the hasher's `update`; why not `io::copy`
/// into the hasher: digest 0.11's hashers implement no `io::Write` (its
/// crate docs point to `digest-io`, which isn't in the tree), and this
/// loop is all that wrapper would add.
///
/// The hasher is chosen by the CPU ([`has_sha_instructions`]): sha2's
/// (<https://docs.rs/sha2/0.11.1/sha2/>) where the CPU has SHA
/// instructions, which it uses; aws-lc's digest, already in sb for TLS
/// (<https://docs.rs/aws-lc-rs/1.18.2/aws_lc_rs/digest/struct.Context.html>),
/// where it hasn't, as sha2's code there is portable Rust and aws-lc's is
/// SSSE3/AVX assembly: 21.1 ms against 13.5 ms for 5 MiB (the size of
/// saltbox.fact), 278 against 176 ms for 64 MiB, on an x86-64 core with SHA
/// hidden from the guest's CPUID (KVM), and the same 3.3-3.4 ms for both
/// with it (performance research, round 5; the maintainer's decision,
/// 2026-11-21). Why not aws-lc's alone, which picks the SHA instructions
/// itself (aws-lc-sys 0.46.0, `sha256_block_data_order` in
/// crypto/fipsmodule/sha/sha256.c): with them its loop took 4% more
/// instructions than sha2's over a venv's 461 MB (1.109 against 1.067 G,
/// round 5), and the rule is no cost anywhere.
///
/// Scratch buffer size (64 KiB) used when streaming files into SHA-256.
pub const SHA256_BUF_LEN: usize = 65_536;

/// Streaming SHA-256 hasher using the same CPU-feature dispatch as
/// [`sha256_reader_with`]: `sha2` where the CPU has SHA instructions,
/// `aws-lc-rs` SSSE3/AVX assembly otherwise.
pub(crate) enum Sha256Hasher {
    Sha2(Sha256),
    AwsLc(aws_lc_rs::digest::Context),
}

impl Sha256Hasher {
    pub(crate) fn new() -> Self {
        if has_sha_instructions() {
            Self::Sha2(Sha256::new())
        } else {
            Self::AwsLc(aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256))
        }
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha2(hasher) => hasher.update(bytes),
            Self::AwsLc(hasher) => hasher.update(bytes),
        }
    }

    pub(crate) fn finalize(self) -> [u8; 32] {
        match self {
            Self::Sha2(hasher) => hasher.finalize().into(),
            Self::AwsLc(hasher) => {
                let mut digest = [0; 32];
                digest.copy_from_slice(hasher.finish().as_ref());
                digest
            }
        }
    }
}

/// # Errors
///
/// The reader's error.
pub fn sha256_reader(reader: impl Read) -> std::io::Result<[u8; 32]> {
    let mut buf = vec![0; SHA256_BUF_LEN];
    sha256_reader_with(reader, &mut buf)
}

/// The SHA-256 of `reader`, reusing a caller-supplied scratch buffer.
///
/// Callers hashing many files pass one buffer of [`SHA256_BUF_LEN`] bytes
/// per worker thread to avoid allocating 64 KiB per file. Falls back to a
/// fresh buffer if `buf` is empty.
///
/// # Errors
///
/// The reader's error.
pub fn sha256_reader_with(reader: impl Read, buf: &mut [u8]) -> std::io::Result<[u8; 32]> {
    if buf.is_empty() {
        return sha256_reader(reader);
    }
    if has_sha_instructions() {
        sha256_with_sha2_into(reader, buf)
    } else {
        sha256_with_aws_lc_into(reader, buf)
    }
}

/// Whether the CPU has the SHA-256 instructions sha2 uses, SHA and
/// SSE4.1 (sha2 0.11.1's `shani_cpuid`): std's runtime detection on
/// `x86_64` (<https://doc.rust-lang.org/std/arch/macro.is_x86_feature_detected.html>),
/// which caches its answer. Every other architecture keeps sha2's, which
/// uses `aarch64`'s SHA2 instructions where they are: aws-lc's code was
/// measured on `x86_64` only.
fn has_sha_instructions() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("sha")
        && std::arch::is_x86_feature_detected!("sse4.1");
    #[cfg(not(target_arch = "x86_64"))]
    true
}

/// `update(part)` for each part `reader` yields into `buf`, to its end.
fn parts(
    mut reader: impl Read,
    buf: &mut [u8],
    mut update: impl FnMut(&[u8]),
) -> std::io::Result<()> {
    loop {
        match reader.read(buf) {
            Ok(0) => return Ok(()),
            Ok(read) => update(&buf[..read]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

/// [`sha256_reader_with`] with sha2's hasher.
fn sha256_with_sha2_into(reader: impl Read, buf: &mut [u8]) -> std::io::Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    parts(reader, buf, |part| hasher.update(part))?;
    Ok(hasher.finalize().into())
}

/// [`sha256_reader_with`] with aws-lc's.
fn sha256_with_aws_lc_into(reader: impl Read, buf: &mut [u8]) -> std::io::Result<[u8; 32]> {
    let mut hasher = aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256);
    parts(reader, buf, |part| hasher.update(part))?;
    let mut digest = [0; 32];
    digest.copy_from_slice(hasher.finish().as_ref());
    Ok(digest)
}

#[cfg(test)]
fn sha256_with_sha2(reader: impl Read) -> std::io::Result<[u8; 32]> {
    sha256_with_sha2_into(reader, &mut vec![0; SHA256_BUF_LEN])
}

#[cfg(test)]
fn sha256_with_aws_lc(reader: impl Read) -> std::io::Result<[u8; 32]> {
    sha256_with_aws_lc_into(reader, &mut vec![0; SHA256_BUF_LEN])
}

/// `digest` as exactly `sha256:` and 64 hex digits (sb-go trims
/// whitespace around it).
fn digest(digest: Option<&str>, name: &str) -> Result<[u8; 32], Error> {
    let Some(hex_digits) = digest
        .map(str::trim)
        .and_then(|d| d.strip_prefix("sha256:"))
    else {
        return Err(Error::Asset(format!(
            "release asset {name:?} is missing a SHA-256 digest"
        )));
    };
    let mut sha256 = [0; 32];
    // `decode_to_slice` takes exactly twice the slice's length in hex
    // digits (<https://docs.rs/hex/0.4.3/hex/fn.decode_to_slice.html>).
    hex::decode_to_slice(hex_digits, &mut sha256).map_err(|_| {
        Error::Asset(format!(
            "release asset {name:?} has an invalid SHA-256 digest"
        ))
    })?;
    Ok(sha256)
}

/// The asset's URL must be the release's own download URL on GitHub
/// (decided.md D-Q2); the digest only proves the bytes match the metadata.
/// Owner and repository compare ASCII case-insensitively, as GitHub treats
/// them; the tag and the name exactly, as written in the URL (an encoded
/// `/` is not a `/`, and a tag or name with a character url encodes, a
/// space or non-ASCII, never matches: none of sb's, uv's or the fact's
/// do). The parts are url's
/// (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.path_segments>);
/// a default port reads as none
/// (<https://docs.rs/url/2.5.8/url/struct.Url.html#method.port>).
fn pinned(url: &Url, base: &Url, repo: GithubRepo, tag: &str, name: &str) -> bool {
    let want = [repo.owner, repo.name, "releases", "download", tag, name];
    url.scheme() == "https"
        && url.host_str() == base.host_str()
        && url.port() == base.port()
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.path_segments().is_some_and(|got| {
            let got: Vec<_> = got.collect();
            got.len() == want.len()
                && got[..2]
                    .iter()
                    .zip(&want[..2])
                    .all(|(g, w)| g.eq_ignore_ascii_case(w))
                && got[2..] == want[2..]
        })
}

#[cfg(test)]
mod tests;

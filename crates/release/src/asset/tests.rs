use super::*;

/// Both hashers give the same digests, and the known ones: empty, one
/// byte, either side of a part's 64 KiB, several parts, and a reader
/// that yields a few bytes at a time and is interrupted.
#[test]
fn both_hashers_give_the_same_digest() {
    /// Three bytes a read, an interruption before each.
    struct Trickle<'a> {
        left: &'a [u8],
        interrupted: bool,
    }
    impl Read for Trickle<'_> {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            self.interrupted = !self.interrupted;
            if self.interrupted {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let n = self.left.len().min(3).min(out.len());
            out[..n].copy_from_slice(&self.left[..n]);
            self.left = &self.left[n..];
            Ok(n)
        }
    }
    let mut x: u32 = 0x9e37_79b9;
    let bytes: Vec<u8> = (0..(5 << 20) + 7)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x.to_le_bytes()[0]
        })
        .collect();
    for len in [
        0,
        1,
        55,
        56,
        64,
        (64 << 10) - 1,
        64 << 10,
        (64 << 10) + 1,
        bytes.len(),
    ] {
        let data = &bytes[..len];
        let want: [u8; 32] = Sha256::digest(data).into();
        assert_eq!(sha256_with_sha2(data).expect("sha2"), want, "{len}");
        assert_eq!(sha256_with_aws_lc(data).expect("aws-lc"), want, "{len}");
        assert_eq!(sha256_reader(data).expect("chosen"), want, "{len}");
    }
    assert_eq!(
        hex::encode(sha256_with_aws_lc(&b"abc"[..]).expect("aws-lc")),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let data = &bytes[..1000];
    let want: [u8; 32] = Sha256::digest(data).into();
    assert_eq!(
        sha256_with_sha2(Trickle {
            left: data,
            interrupted: false
        })
        .expect("sha2"),
        want
    );
    assert_eq!(
        sha256_with_aws_lc(Trickle {
            left: data,
            interrupted: false
        })
        .expect("aws"),
        want
    );
}

/// A read error ends either hasher with it.
#[test]
fn a_read_error_ends_either_hasher() {
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("broken"))
        }
    }
    assert_eq!(sha256_with_sha2(Broken).unwrap_err().to_string(), "broken");
    assert_eq!(
        sha256_with_aws_lc(Broken).unwrap_err().to_string(),
        "broken"
    );
    assert_eq!(sha256_reader(Broken).unwrap_err().to_string(), "broken");
}

/// The choice follows std's detection of the CPU's SHA instructions:
/// the digests can't show which hasher ran, so this pins the choice.
#[test]
fn the_hasher_follows_the_cpus_sha_instructions() {
    #[cfg(target_arch = "x86_64")]
    assert_eq!(
        has_sha_instructions(),
        std::arch::is_x86_feature_detected!("sha") && std::arch::is_x86_feature_detected!("sse4.1")
    );
    #[cfg(not(target_arch = "x86_64"))]
    assert!(has_sha_instructions());
}

const REPO: GithubRepo = GithubRepo {
    owner: "saltyorg",
    name: "sb-rust",
};
const DIGEST: &str = "sha256:00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn github() -> Url {
    Url::parse("https://github.com/").expect("url")
}

fn raw(url: &str) -> RawAsset {
    RawAsset {
        name: "sb_linux_amd64".into(),
        size: 12,
        digest: Some(DIGEST.into()),
        browser_download_url: url.into(),
    }
}

const GOOD: &str = "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64";

fn check(raw: &RawAsset) -> Result<Asset, String> {
    Asset::check(raw, &github(), REPO, "v1.2.3").map_err(|err| err.to_string())
}

#[test]
fn a_complete_asset_passes() {
    let asset = check(&raw(GOOD)).expect("passes");
    assert_eq!(asset.name(), "sb_linux_amd64");
    assert_eq!(asset.size(), 12);
    assert_eq!(asset.url().as_str(), GOOD);
    assert_eq!(asset.sha256()[..3], [0x00, 0x11, 0x22]);
    assert_eq!(asset.sha256()[31], 0xff);
}

#[test]
fn a_name_and_a_size_are_required() {
    let nameless = RawAsset {
        name: "  ".into(),
        ..raw(GOOD)
    };
    assert_eq!(
        check(&nameless).unwrap_err(),
        "release asset is missing a name"
    );
    for size in [0, -1] {
        let sized = RawAsset { size, ..raw(GOOD) };
        assert_eq!(
            check(&sized).unwrap_err(),
            format!("release asset \"sb_linux_amd64\" has invalid size {size}")
        );
    }
}

#[test]
fn the_digest_is_sha256_and_64_hex_digits() {
    let missing = "release asset \"sb_linux_amd64\" is missing a SHA-256 digest";
    let invalid = "release asset \"sb_linux_amd64\" has an invalid SHA-256 digest";
    let with = |digest: Option<&str>| {
        check(&RawAsset {
            digest: digest.map(Into::into),
            ..raw(GOOD)
        })
    };
    assert_eq!(with(None).unwrap_err(), missing);
    assert_eq!(with(Some("")).unwrap_err(), missing);
    assert_eq!(with(Some("sha512:00")).unwrap_err(), missing);
    assert_eq!(
        with(Some(&DIGEST.replace("sha256", "SHA256"))).unwrap_err(),
        missing
    );
    assert_eq!(
        with(Some(&DIGEST[..DIGEST.len() - 2])).unwrap_err(),
        invalid
    );
    assert_eq!(with(Some(&format!("{DIGEST}00"))).unwrap_err(), invalid);
    assert_eq!(
        with(Some(&DIGEST.replace("ff", "zz"))).unwrap_err(),
        invalid
    );
    assert_eq!(with(Some("sha256:")).unwrap_err(), invalid);
    assert!(with(Some(&format!(" {DIGEST}\n"))).is_ok());
}

#[test]
fn the_url_is_the_releases_own_path_on_github() {
    let refused = "release asset \"sb_linux_amd64\" is not served from \
                   https://github.com/saltyorg/sb-rust/releases/download/";
    for url in [
        // Wrong owner, repository, tag, name.
        "https://github.com/someone/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://github.com/saltyorg/sb/releases/download/v1.2.3/sb_linux_amd64",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.4/sb_linux_amd64",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_arm64",
        "https://github.com/saltyorg/sb-rust/releases/download/V1.2.3/sb_linux_amd64",
        // Host, port, scheme, user info, query, fragment.
        "https://objects.githubusercontent.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://github.com:8443/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "http://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://u@github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://:p@github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64?x=1",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64#x",
        // Other paths: shorter, longer, an encoded `/`, another kind.
        "https://github.com/saltyorg/sb-rust/releases/download/sb_linux_amd64",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64/x",
        "https://github.com/saltyorg/sb-rust/releases/download/v1.2.3%2Fsb_linux_amd64",
        "https://github.com/saltyorg/sb-rust/archive/download/v1.2.3/sb_linux_amd64",
        // Not a URL.
        "",
        "not a url",
    ] {
        assert_eq!(check(&raw(url)).unwrap_err(), refused, "{url}");
    }
}

/// GitHub treats owner and repository names case-insensitively; the
/// default port is the same URL.
#[test]
fn owner_and_repository_compare_without_case() {
    for url in [
        "https://github.com/SaltyOrg/SB-RUST/releases/download/v1.2.3/sb_linux_amd64",
        "https://github.com:443/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
        "https://GITHUB.COM/saltyorg/sb-rust/releases/download/v1.2.3/sb_linux_amd64",
    ] {
        assert!(check(&raw(url)).is_ok(), "{url}");
    }
}

/// The download base decides the host and port (the fake server's in
/// tests), and the message names it.
#[test]
fn the_base_gives_the_host_and_port() {
    let base = Url::parse("https://127.0.0.1:4443/").expect("url");
    let uv = GithubRepo {
        owner: "astral-sh",
        name: "uv",
    };
    let good = RawAsset {
        name: "uv.tar.gz".into(),
        ..raw("https://127.0.0.1:4443/astral-sh/uv/releases/download/0.9.1/uv.tar.gz")
    };
    assert!(Asset::check(&good, &base, uv, "0.9.1").is_ok());
    let other_port = RawAsset {
        browser_download_url:
            "https://127.0.0.1:4444/astral-sh/uv/releases/download/0.9.1/uv.tar.gz".into(),
        ..good
    };
    assert_eq!(
        Asset::check(&other_port, &base, uv, "0.9.1")
            .unwrap_err()
            .to_string(),
        "release asset \"uv.tar.gz\" is not served from \
         https://127.0.0.1:4443/astral-sh/uv/releases/download/"
    );
}
const SPEEDTEST: &str =
    "https://install.speedtest.net/app/cli/ookla-speedtest-1.2.0-linux-x86_64.tgz";

fn pinned(url: &str, size: u64) -> Result<Asset, String> {
    let url = Url::parse(url).expect("url");
    Asset::pinned(url, size, [7; 32]).map_err(|err| err.to_string())
}

#[test]
fn a_pinned_asset_takes_its_name_from_the_url() {
    let asset = pinned(SPEEDTEST, 1_106_829).expect("pinned");
    assert_eq!(asset.name(), "ookla-speedtest-1.2.0-linux-x86_64.tgz");
    assert_eq!(asset.size(), 1_106_829);
    assert_eq!(asset.sha256(), [7; 32]);
    assert_eq!(asset.url().as_str(), SPEEDTEST);
}

#[test]
fn a_pinned_asset_needs_a_name_and_a_size() {
    assert_eq!(
        pinned("https://install.speedtest.net/app/cli/", 1),
        Err("release asset is missing a name".to_owned())
    );
    assert_eq!(
        pinned(SPEEDTEST, 0),
        Err(
            r#"release asset "ookla-speedtest-1.2.0-linux-x86_64.tgz" has invalid size 0"#
                .to_owned()
        )
    );
}

#[test]
fn a_pinned_url_is_https_without_user_info_query_or_fragment() {
    // Built from parts: a user-info URL reads like an address.
    let user_info = |info: &str| format!("https://{info}{}install.speedtest.net/s.tgz", '@');
    let refused = r#"release asset "s.tgz" must use an absolute HTTPS URL"#;
    for url in [
        "http://install.speedtest.net/s.tgz",
        &user_info("user"),
        &user_info("user:secret"),
        "https://install.speedtest.net/s.tgz?x=1",
        "https://install.speedtest.net/s.tgz#x",
        "file:///tmp/s.tgz",
    ] {
        assert_eq!(pinned(url, 1), Err(refused.to_owned()), "{url}");
    }
    // A port is the pin's own (the source names it).
    assert!(pinned("https://install.speedtest.net:8443/s.tgz", 1).is_ok());
}

#[test]
fn a_file_s_digest_is_its_sha256() {
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("file");
    // Past one part, so the loop reads more than once.
    let body: Vec<u8> = (0..200_000u32)
        .map(|i| u8::try_from(i % 251).expect("below 251"))
        .collect();
    std::fs::write(&path, &body).expect("write");
    let want: [u8; 32] = Sha256::digest(&body).into();
    assert_eq!(sha256_file(&path).expect("digest"), want);
    std::fs::write(&path, b"").expect("empty");
    assert_eq!(
        hex::encode(sha256_file(&path).expect("digest")),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    let err = sha256_file(&dir.path().join("gone")).expect_err("missing");
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    // A directory opens on Linux, then its read fails (EISDIR): the
    // read's error, not a loop.
    let err = sha256_file(dir.path()).expect_err("a directory");
    assert_eq!(err.kind(), std::io::ErrorKind::IsADirectory);
}

#[test]
fn sha256_hasher_matches_sha2_across_chunks() {
    let want: [u8; 32] = Sha256::digest(b"chunk one chunk two").into();
    for mut hasher in [
        Sha256Hasher::new(),
        Sha256Hasher::Sha2(Sha256::new()),
        Sha256Hasher::AwsLc(aws_lc_rs::digest::Context::new(&aws_lc_rs::digest::SHA256)),
    ] {
        hasher.update(b"chunk one ");
        hasher.update(b"chunk two");
        assert_eq!(hasher.finalize(), want);
    }
}

#[test]
fn sha256_reader_with_reuses_caller_buffer_and_handles_empty() {
    let a = b"first payload for reusable buffer";
    let b = b"second payload reusing the same buffer";
    let mut buf = [0u8; 8];
    assert_eq!(
        sha256_reader_with(&a[..], &mut buf).expect("a"),
        <[u8; 32]>::from(Sha256::digest(a))
    );
    assert_eq!(
        sha256_reader_with(&b[..], &mut buf).expect("b"),
        <[u8; 32]>::from(Sha256::digest(b))
    );
    assert_eq!(
        sha256_reader_with(&a[..], &mut []).expect("empty buf"),
        <[u8; 32]>::from(Sha256::digest(a))
    );
}

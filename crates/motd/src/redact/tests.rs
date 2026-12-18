use super::*;

#[test]
fn each_form_is_hidden() {
    let secrets = Secrets::from_values(["a b&c/d#", "short", ""]);
    assert_eq!(query_form("a b&c/d#"), "a+b%26c%2Fd%23");
    assert_eq!(path_form("a b&c/d#"), "a%20b&c/d%23");
    let text = "raw a b&c/d# q a+b%26c%2Fd%23 l a+b%26c%2fd%23 p a%20b&c/d%23 w short x shorter";
    assert_eq!(
        secrets.hide(text),
        "raw [REDACTED] q [REDACTED] l [REDACTED] p [REDACTED] w [REDACTED] x shorter"
    );
    assert_eq!(Secrets::default().hide("as is"), "as is");
    // Raw, query, its lowercase, path (no escape to lower) and short.
    assert_eq!(format!("{secrets:?}"), "Secrets(5)");
}

/// serde quotes a value it can't take with `Debug`'s escapes.
#[test]
fn the_debug_form_is_hidden() {
    let password = "pa\"ss\\word-123456\u{7}";
    assert_eq!(debug_form(password), "pa\\\"ss\\\\word-123456\\u{7}");
    let err = serde_json::from_str::<i64>(&serde_json::to_string(password).unwrap())
        .unwrap_err()
        .to_string();
    assert!(!err.contains(password), "{err}");
    let secrets = Secrets::from_values([password]);
    let hidden = secrets.hide(&err);
    assert!(
        hidden.starts_with("invalid type: string \"[REDACTED]\""),
        "{hidden}"
    );
}

#[test]
fn escapes_are_lowered_alone() {
    assert_eq!(lower_escapes("AB%2FCd%3A"), "AB%2fCd%3a");
    assert_eq!(lower_escapes("x%4"), "x%4");
    assert_eq!(lower_escapes("%"), "%");
    assert_eq!(lower_escapes("plain"), "plain");
}

/// A credential that holds another is hidden whole, not in part.
#[test]
fn the_longest_form_goes_first() {
    let secrets = Secrets::from_values(["abcdefgh", "abcdefgh-ijklmnop"]);
    assert_eq!(secrets.hide("k=abcdefgh-ijklmnop;"), "k=[REDACTED];");
}

fn share(urls: &[&str]) -> Share {
    Share::new(urls.iter().copied())
}

/// IPv4 and IPv6 in sb-go's masks, brackets, ports and zones kept;
/// what std's parser refuses stays (decision 7, criterion 7).
#[test]
fn addresses_are_masked() {
    let none = Share::default();
    for (text, masked) in [
        ("from 192.0.2.9 now", "from xxx.xxx.xxx.xxx now"),
        ("192.0.2.9:8080", "xxx.xxx.xxx.xxx:8080"),
        ("192.0.2.300 stays", "192.0.2.300 stays"),
        ("at 2001:db8::7 ok", "at xxxx:xxxx:xxxx:xxxx ok"),
        ("[2001:db8::7]:443", "[xxxx:xxxx:xxxx:xxxx]:443"),
        ("::1", "xxxx:xxxx:xxxx:xxxx"),
        ("fe80::1%eth0 up", "xxxx:xxxx:xxxx:xxxx%eth0 up"),
        ("(2001:db8:0:0:0:0:0:1),", "(xxxx:xxxx:xxxx:xxxx),"),
        ("::ffff:192.0.2.9", "xxxx:xxxx:xxxx:xxxx"),
        ("2001:db8::192.0.2.9 up", "xxxx:xxxx:xxxx:xxxx up"),
        (
            "connect to 2001:db8::1: Connection refused",
            "connect to xxxx:xxxx:xxxx:xxxx: Connection refused",
        ),
        (
            "addr:2001:db8::1 at 2001:db8::1.",
            "addr:xxxx:xxxx:xxxx:xxxx at xxxx:xxxx:xxxx:xxxx.",
        ),
        ("fe80:: and Plex :: 2", "xxxx:xxxx:xxxx:xxxx and Plex :: 2"),
        (
            "23:10 12:34:56 aa:bb:cc:dd:ee:ff",
            "23:10 12:34:56 aa:bb:cc:dd:ee:ff",
        ),
        ("g2001:db8::7 2001:db8::7z", "g2001:db8::7 2001:db8::7z"),
        ("Ubuntu 22.04.5 LTS", "Ubuntu 22.04.5 LTS"),
    ] {
        assert_eq!(none.mask(text, false), masked, "{text}");
    }
}

/// sb's colour codes stay, and one touching an address doesn't hide
/// it (`…m192.0.2.9`).
#[test]
fn colour_codes_are_kept_and_skipped() {
    let painted = "\x1b[38;2;1;2;3m192.0.2.9\x1b[0m from \x1b[1m2001:db8::7\x1b[0m";
    assert_eq!(
        Share::default().mask(painted, false),
        "\x1b[38;2;1;2;3mxxx.xxx.xxx.xxx\x1b[0m from \x1b[1mxxxx:xxxx:xxxx:xxxx\x1b[0m"
    );
}

/// Known hosts with a dot, in any case and as whole words, longest
/// first; single labels and IP hosts aren't names to hide.
#[test]
fn known_hosts_are_masked() {
    let share = share(&[
        "https://plex.example.org:32400",
        "http://media.plex.example.org/",
        "http://sonarr:8989",
        "http://192.0.2.4:8080",
        "http://[2001:db8::4]:80",
        "not a url",
    ]);
    assert_eq!(
        share.mask(
            "PLEX.example.org, media.plex.example.org and plexXexample.org",
            false
        ),
        "[HOST], [HOST] and plexXexample.org"
    );
    assert_eq!(share.mask("sonarr stopped", false), "sonarr stopped");
    assert_eq!(share.mask("at 192.0.2.4", false), "at xxx.xxx.xxx.xxx");
    assert_eq!(
        share.mask("myplex.example.org.uk", false),
        "[HOST].uk",
        "a name under the domain, cut where a label ends"
    );
    // A name of three labels masks its domain's other names too (a
    // certificate's), but not a name of two labels' parent.
    assert_eq!(
        share.mask(
            r#"valid for DnsName("*.example.org") and sonarr.example.org"#,
            false
        ),
        r#"valid for DnsName("[HOST]") and [HOST]"#
    );
    assert_eq!(
        Share::new(["https://example.org"]).mask("example.org and a.org", false),
        "[HOST] and a.org"
    );
    // The registrable domain, from the public suffix list.
    let uk = Share::new(["https://mine.co.uk", "https://media.plex.example.net"]);
    assert_eq!(
        uk.mask("a.mine.co.uk other.co.uk sonarr.example.net", false),
        "[HOST] other.co.uk [HOST]"
    );
    let shown = format!("{share:?}");
    assert_eq!(shown, "Share { hosts: true, every_name: false }");
    assert!(!shown.contains("example"), "{shown}");
}

/// motd.yml's instances, enabled or not, Traefik's base and
/// `DOCKER_HOST`.
#[test]
fn the_hosts_come_from_the_config_traefik_and_docker() {
    let instance = |url: &str, enabled: bool| crate::config::Instance {
        name: "x".into(),
        url: url.into(),
        apikey: None,
        token: None,
        user: None,
        password: None,
        timeout: None,
        enabled,
    };
    let motd = Motd {
        apps: [(
            crate::config::App::Plex,
            crate::config::AppSection {
                enabled: true,
                instances: vec![
                    instance("https://a.example.org", true),
                    instance("https://b.example.org", false),
                ],
            },
        )]
        .into(),
        ..Motd::default()
    };
    let share = Share::of(
        Some(&motd),
        "http://traefik.example.org:8080",
        Some("tcp://docker.example.net:2376"),
    );
    assert_eq!(
        share.mask(
            "a.example.org b.example.org traefik.example.org docker.example.net",
            false
        ),
        "[HOST] [HOST] [HOST] [HOST]"
    );
    let bare = Share::of(None, "http://traefik:8080", None);
    assert_eq!(
        bare.mask("traefik a.example.org", false),
        "traefik a.example.org"
    );
}

/// In an error line, and in Traefik's routers, every host-shaped
/// name is masked, configured or not; sb's own dotted words, paths and
/// calls stay.
#[test]
fn names_in_errors_and_routers_are_masked() {
    let none = Share::default();
    assert_eq!(
        none.mask(
            "Error: certificate not valid for name \"media.other.net\"",
            false
        ),
        "Error: certificate not valid for name \"[HOST]\""
    );
    assert_eq!(
        none.mask(
            "Sonarr: 0 items\nRadarr: Error: dns for radarr.home.lan failed",
            false
        ),
        "Sonarr: 0 items\nRadarr: Error: dns for [HOST] failed"
    );
    assert_eq!(
        none.mask("served by media.other.net", false),
        "served by media.other.net"
    );
    assert_eq!(
        none.mask(
            "plex-secure@docker: unable to obtain ACME certificate for domains \"plex.mine.io\"",
            true
        ),
        "plex-secure@docker: unable to obtain ACME certificate for domains \"[HOST]\""
    );
    let mine = share(&["https://mine.example.org"]);
    for (text, masked) in [
        (
            "Error: GET https://other.example.net/v1: 502",
            "Error: GET https://[HOST]/v1: 502",
        ),
        (
            "Error: account admin@other.example.net",
            "Error: account admin@[HOST]",
        ),
        (
            "Error: http://internal.example.org:8080 refused",
            "Error: http://[HOST]:8080 refused",
        ),
        (
            "Error: GET //cdn.other.net/a.json: 404",
            "Error: GET //[HOST]/a.json: 404",
        ),
        (
            "Error: GET https://user@other.example.net/x: 401",
            "Error: GET https://user@[HOST]/x: 401",
        ),
        (
            "Error: GET (//cdn.other.net/a.json) 404",
            "Error: GET (//[HOST]/a.json) 404",
        ),
        // A `//` inside a path is the path's, not an authority's.
        (
            "Error: clone /srv//saltbox.other.io failed",
            "Error: clone /srv//saltbox.other.io failed",
        ),
        (
            "Error: open \"/opt/a//b.other.io\": denied",
            "Error: open \"/opt/a//b.other.io\": denied",
        ),
    ] {
        assert_eq!(mine.mask(text, false), masked, "{text}");
    }
    assert_eq!(
        mine.mask("Error: read /etc/systemd/foo.service: gone", false),
        "Error: read /etc/systemd/foo.service: gone"
    );
    assert_eq!(
        mine.mask("Error: GET https://other.example.net/a/b.other.io", false),
        "Error: GET https://[HOST]/a/b.other.io",
        "a path's part after the host stays"
    );
    for kept in [
        "Error: could not connect to rtorrent: system.hostname XMLRPC call failed",
        "Error: api.Get(v3/queue): invalid status code",
        "Error: couldn't reach Docker at unix:///var/run/docker.sock: gone",
        "Error: systemctl list-units -- saltbox_managed_*.service: failed",
        "Error: motd.yml has 2 issues",
        "Error: d.multicall2 and throttle.global_down.rate failed",
    ] {
        assert_eq!(none.mask(kept, false), kept);
    }
}

/// Last login's source: sb-go's masks, a name as `[HOST]`, `local`
/// as it is.
#[test]
fn the_last_login_source_is_masked() {
    assert_eq!(mask_source("192.0.2.9"), "xxx.xxx.xxx.xxx");
    assert_eq!(mask_source("2001:db8::9"), "xxxx:xxxx:xxxx:xxxx");
    assert_eq!(mask_source("laptop.example.org"), "[HOST]");
    assert_eq!(mask_source("local"), "local");
    assert_eq!(mask_source(""), "");
    assert_eq!(mask_source("fe80::1%eth0"), "xxxx:xxxx:xxxx:xxxx");
}

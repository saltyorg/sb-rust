//! Schema 1 on invented files: every field, its defaults, and each shape
//! the format refuses (Saltbox's `schema/saltbox_role.v1.md` and its JSON
//! Schema).

use super::*;

/// `text` decoded as role `role`'s file in `roles/` (or `roles_retired/`).
fn decoded(role: &str, text: &str, retired: bool) -> Result<Metadata, String> {
    let root = crate::parse::parse("saltbox_role.yml", text)
        .map_err(|issues| issues.first().map_or_else(String::new, ToString::to_string))?;
    let place = if retired { Place::Retired } else { Place::Live };
    decode(&root, role, place)
}

fn valid(role: &str, text: &str) -> Metadata {
    decoded(role, text, false).unwrap_or_else(|reason| panic!("{reason}\n{text}"))
}

fn invalid(role: &str, text: &str) -> String {
    decoded(role, text, false).expect_err(text)
}

fn template(text: &str) -> Template {
    Template::parse(text).unwrap_or_else(|reason| panic!("{reason}"))
}

/// A file with `instances` and `rest` (each a YAML block at the root).
fn with(rest: &str) -> String {
    format!("schema: 1\ninstances:\n  multi: [\"x\"]\n{rest}")
}

#[test]
fn a_whole_file_reads_into_sbs_types() {
    let metadata = valid(
        "immich",
        "---\nschema: 1\ninstances:\n  multi: [\"immich\"]\npaths:\n  folder: \"{name}\"\n  \
         location: \"{appdata}/{folder}\"\nsidecars:\n  postgres:\n    \
         name: \"{parent.name}-postgres\"\n    folder: \"{parent.name}\"\n    \
         location: \"{appdata}/{folder}/postgres\"\n    shape: \"existing\"\n\
         renamed_from:\n  immich_role_paths_folder:\n    - {name: \"immich_paths_folder\"}\n    \
         - {name: \"immich_old\", instance: \"immich\"}\n",
    );
    assert_eq!(
        metadata,
        Metadata {
            instances: Instances::Multi(vec!["immich".into()]),
            paths: Some(Paths::Own {
                folder: template("{name}"),
                location: template("{appdata}/{folder}"),
            }),
            sidecars: vec![Sidecar {
                id: "postgres".into(),
                role: "postgres".into(),
                name: template("{parent.name}-postgres"),
                folder: Some(template("{parent.name}")),
                location: Some(template("{appdata}/{folder}/postgres")),
            }],
            renamed_from: vec![Renamed {
                key: "immich_role_paths_folder".into(),
                old: vec![
                    OldName {
                        name: "immich_paths_folder".into(),
                        instance: None,
                    },
                    OldName {
                        name: "immich_old".into(),
                        instance: Some("immich".into()),
                    },
                ],
            }],
            retired: None,
        }
    );
}

#[test]
fn templates_are_text_and_placeholders() {
    assert_eq!(
        template("{appdata}/a-{name}.d/{folder}").parts(),
        [
            Part::Appdata,
            Part::Text("/a-".into()),
            Part::Name,
            Part::Text(".d/".into()),
            Part::Folder,
        ]
    );
    assert_eq!(
        template("{parent.location}/{parent.folder}/{parent.name}").parts(),
        [
            Part::ParentLocation,
            Part::Text("/".into()),
            Part::ParentFolder,
            Part::Text("/".into()),
            Part::ParentName,
        ]
    );
    assert_eq!(
        template("{appdata}/{folder}").to_string(),
        "{appdata}/{folder}"
    );
}

#[test]
fn defaults_fill_what_a_file_leaves_out() {
    let metadata = valid(
        "sonarr",
        "schema: 1\ninstances:\n  single: \"sonarr\"\npaths: {}\n",
    );
    assert_eq!(metadata.instances, Instances::Single("sonarr".into()));
    assert_eq!(
        metadata.paths,
        Some(Paths::Own {
            folder: template("{name}"),
            location: template("{appdata}/{folder}"),
        })
    );
    let bare = valid("x", &with(""));
    assert_eq!(bare.paths, None, "no paths: no appdata folder");
    assert!(bare.sidecars.is_empty() && bare.renamed_from.is_empty());
    assert_eq!(
        valid("x", "schema: 1\ninstances:\n  multi: []\n").instances,
        Instances::Multi(Vec::new()),
        "users list their own"
    );
}

#[test]
fn a_sidecar_has_the_standard_layout_unless_it_keeps_its_shape() {
    let metadata = valid(
        "x",
        &with(
            "paths: {}\nsidecars:\n  redis: {}\n  db:\n    role: \"postgres\"\n    \
             shape: \"existing\"\n    location: \"{parent.location}\"\n  nginx:\n    data: false\n",
        ),
    );
    assert_eq!(
        metadata.sidecars,
        [
            Sidecar {
                id: "redis".into(),
                role: "redis".into(),
                name: template("{parent.name}-redis"),
                folder: Some(template("{parent.folder}/redis")),
                location: Some(template("{parent.location}/redis")),
            },
            Sidecar {
                id: "db".into(),
                role: "postgres".into(),
                name: template("{parent.name}-db"),
                folder: None,
                location: Some(template("{parent.location}")),
            },
            Sidecar {
                id: "nginx".into(),
                role: "nginx".into(),
                name: template("{parent.name}-nginx"),
                folder: None,
                location: None,
            },
        ]
    );
}

#[test]
fn shared_with_takes_the_place_of_folder_and_location() {
    assert_eq!(
        valid(
            "fireflyiii_importer",
            &with("paths:\n  shared_with: \"fireflyiii\"\n")
        )
        .paths,
        Some(Paths::SharedWith("fireflyiii".into()))
    );
    assert_eq!(
        invalid(
            "x",
            &with("paths:\n  shared_with: \"y\"\n  folder: \"{name}\"\n")
        ),
        "`paths` has `shared_with` and `folder`; `shared_with` stands alone"
    );
    assert_eq!(
        invalid("x", &with("paths:\n  shared_with: \"a/b\"\n")),
        "`paths.shared_with` `a/b` isn't a role name"
    );
    assert_eq!(
        invalid("x", &with("paths:\n  shared_with: \"x\"\n")),
        "`paths.shared_with` names role x itself"
    );
}

#[test]
fn the_version_is_read_first() {
    for (text, reason) in [
        ("instances: {}\n", "there's no `schema:`"),
        (
            "schema: 2\nnope: 1\n",
            "`schema: 2` isn't a version sb supports",
        ),
        ("schema: \"1\"\n", "`schema:` isn't a plain integer"),
        ("schema: 1.0\n", "`schema:` isn't a plain integer"),
        ("", "there's no `schema:`"),
    ] {
        assert_eq!(invalid("x", text), reason, "{text}");
    }
}

#[test]
fn only_known_fields() {
    for (rest, reason) in [
        ("other: \"a\"\n", "unknown field `other`"),
        ("paths:\n  base: \"a\"\n", "`paths`: unknown field `base`"),
        (
            "sidecars:\n  redis:\n    image: \"a\"\n",
            "`sidecars.redis`: unknown field `image`",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"b\", why: \"c\"}\n",
            "`renamed_from.x_a[0]`: unknown field `why`",
        ),
    ] {
        assert_eq!(invalid("x", &with(rest)), reason, "{rest}");
    }
    assert_eq!(
        invalid("x", "schema: 1\ninstances:\n  many: [\"x\"]\n"),
        "`instances`: unknown field `many`"
    );
}

#[test]
fn strings_are_double_quoted_and_untagged() {
    for (rest, reason) in [
        (
            "paths:\n  folder: a\n",
            "`paths.folder` isn't a double-quoted string",
        ),
        (
            "paths:\n  folder: 'a'\n",
            "`paths.folder` isn't a double-quoted string",
        ),
        (
            "paths:\n  folder: !!str \"a\"\n",
            "`paths.folder` has a tag",
        ),
        ("paths: [\"a\"]\n", "`paths` isn't a mapping"),
        (
            "sidecars:\n  redis:\n    data: \"false\"\n",
            "`sidecars.redis.data` can only be `false`",
        ),
        (
            "sidecars:\n  redis:\n    data: true\n",
            "`sidecars.redis.data` can only be `false`",
        ),
        (
            "paths:\n  shared_with: y\n",
            "`paths.shared_with` isn't a double-quoted string",
        ),
        (
            "sidecars:\n  redis:\n    shape: \"new\"\n",
            "`sidecars.redis.shape` can only be \"existing\"",
        ),
    ] {
        assert_eq!(invalid("x", &with(rest)), reason, "{rest}");
    }
}

#[test]
fn instances_are_one_model_with_valid_names() {
    for (instances, reason) in [
        ("{}", "`instances` has neither `single` nor `multi`"),
        (
            "{single: \"a\", multi: [\"a\"]}",
            "`instances` has both `single` and `multi`",
        ),
        (
            "{multi: [\"a\", \"a\"]}",
            "`instances.multi` lists `a` twice",
        ),
        (
            "{multi: [\"-a\"]}",
            "`instances.multi[0]` `-a` isn't an instance name",
        ),
        (
            "{single: \"a b\"}",
            "`instances.single` `a b` isn't an instance name",
        ),
        ("{multi: \"a\"}", "`instances.multi` isn't a sequence"),
    ] {
        assert_eq!(
            invalid("x", &format!("schema: 1\ninstances: {instances}\n")),
            reason,
            "{instances}"
        );
    }
    assert_eq!(invalid("x", "schema: 1\n"), "there's no `instances`");
    assert_eq!(
        valid("x", "schema: 1\ninstances: {multi: [\"a.b\", \"A-1_c\"]}\n").instances,
        Instances::Multi(vec!["a.b".into(), "A-1_c".into()])
    );
}

#[test]
fn placeholders_follow_the_grammar_and_their_place() {
    for (rest, reason) in [
        (
            "paths:\n  folder: \"{nme}\"\n",
            "`paths.folder` `{nme}`: `{nme}` isn't a placeholder",
        ),
        (
            "paths:\n  folder: \"{{ x }}\"\n",
            "`paths.folder` `{{ x }}`: a template holds no Jinja",
        ),
        (
            "paths:\n  folder: \"a b\"\n",
            "`paths.folder` `a b`: ` ` can't be in a template",
        ),
        ("paths:\n  folder: \"\"\n", "`paths.folder` is empty"),
        (
            "paths:\n  folder: \"/a\"\n",
            "`paths.folder` `/a` is absolute; a folder is relative",
        ),
        (
            "paths:\n  folder: \"{appdata}\"\n",
            "`paths.folder` `{appdata}`: a folder can't use `{appdata}`",
        ),
        (
            "paths:\n  folder: \"{parent.name}\"\n",
            "`paths.folder` `{parent.name}`: only a sidecar can use `{parent.name}`",
        ),
        (
            "paths:\n  location: \"/opt/{name}\"\n",
            "`paths.location` `/opt/{name}` doesn't start with `{appdata}`",
        ),
        (
            "paths:\n  location: \"{appdata}\"\n",
            "`paths.location` `{appdata}` names no folder under it",
        ),
        (
            "paths:\n  location: \"{appdata}/a/{appdata}\"\n",
            "`paths.location` `{appdata}/a/{appdata}`: `{appdata}` is only its first component",
        ),
        (
            "paths:\n  location: \"{appdata}x/a\"\n",
            "`paths.location` `{appdata}x/a`: `{appdata}` is only its first component",
        ),
        (
            "paths:\n  location: \"{appdata}//a\"\n",
            "`paths.location` `{appdata}//a` has an empty component",
        ),
        (
            "paths:\n  folder: \"a/../b\"\n",
            "`paths.folder` `a/../b` has a `..` component",
        ),
        (
            "paths:\n  folder: \"./a\"\n",
            "`paths.folder` `./a` has a `.` component",
        ),
        (
            "paths:\n  folder: \"{parent.folder}\"\n",
            "`paths.folder` `{parent.folder}`: only a sidecar can use `{parent.folder}`",
        ),
        (
            "paths:\n  location: \"{appdata}/{parent.location}\"\n",
            "`paths.location` `{appdata}/{parent.location}`: only a sidecar can use `{parent.location}`",
        ),
        (
            "paths:\n  folder: \"a/{folder}\"\n",
            "`paths.folder` `a/{folder}`: a folder can't use `{folder}`",
        ),
    ] {
        assert_eq!(invalid("x", &with(rest)), reason, "{rest}");
    }
    // Where each is allowed.
    valid(
        "x",
        &with(
            "paths:\n  location: \"{appdata}/{name}/{folder}\"\nsidecars:\n  redis:\n    \
             shape: \"existing\"\n    folder: \"{parent.folder}/r\"\n    \
             location: \"{parent.location}/{folder}/{parent.name}\"\n",
        ),
    );
}

#[test]
fn a_sidecars_placeholders_follow_its_rules() {
    for (rest, reason) in [
        (
            "sidecars:\n  redis:\n    name: \"{parent.name}/r\"\n",
            "`sidecars.redis.name` `{parent.name}/r` has a `/`",
        ),
        (
            "sidecars:\n  redis:\n    name: \"{name}\"\n",
            "`sidecars.redis.name` `{name}`: a name can only use `{parent.name}`",
        ),
        (
            "sidecars:\n  redis:\n    shape: \"existing\"\n    location: \"{appdata}/{folder}\"\n",
            "`sidecars.redis.location` `{appdata}/{folder}`: there's no folder for `{folder}`",
        ),
        (
            "sidecars:\n  redis:\n    folder: \"{parent.location}/r\"\n",
            "`sidecars.redis.folder` `{parent.location}/r`: a folder can't use `{parent.location}`",
        ),
        (
            "sidecars:\n  redis:\n    location: \"a/b\"\n",
            "`sidecars.redis.location` `a/b` doesn't start with `{appdata}` or `{parent.location}`",
        ),
        (
            "sidecars:\n  redis:\n    location: \"{parent.folder}/b\"\n",
            "`sidecars.redis.location` `{parent.folder}/b` doesn't start with `{appdata}` or `{parent.location}`",
        ),
        (
            "sidecars:\n  redis:\n    data: false\n    location: \"{appdata}/r\"\n",
            "`sidecars.redis` has `data: false` and `location`; a sidecar without data has no paths",
        ),
        (
            "sidecars:\n  redis:\n    data: false\n    folder: \"a\"\n",
            "`sidecars.redis` has `data: false` and `folder`; a sidecar without data has no paths",
        ),
    ] {
        assert_eq!(invalid("x", &with(rest)), reason, "{rest}");
    }
}

#[test]
fn renamed_from_lists_exact_old_names_as_mappings() {
    for (rest, reason) in [
        (
            "renamed_from:\n  x_a:\n    - \"x_b\"\n",
            "`renamed_from.x_a[0]` isn't a mapping",
        ),
        (
            "renamed_from:\n  y_a:\n    - {name: \"x_b\"}\n",
            "`renamed_from.y_a` isn't one of role x's variables (`x_…`)",
        ),
        (
            "renamed_from:\n  x_a: []\n",
            "`renamed_from.x_a` lists no old name",
        ),
        ("renamed_from: {}\n", "`renamed_from` is empty"),
        (
            "renamed_from:\n  x_a:\n    - {instance: \"b\"}\n",
            "`renamed_from.x_a[0]` has no `name`",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"x-b\"}\n",
            "`renamed_from.x_a[0].name` `x-b` isn't a variable name",
        ),
        (
            "renamed_from:\n  x_A:\n    - {name: \"b\"}\n",
            "`renamed_from` has `x_A`, which isn't a variable name",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"b\", instance: \"-c\"}\n",
            "`renamed_from.x_a[0].instance` `-c` isn't an instance name",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"x_b\"}\n  x_b:\n    - {name: \"c\"}\n",
            "`renamed_from.x_a` lists `x_b`, which is also a key of `renamed_from`",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"x_a\"}\n",
            "`renamed_from.x_a` lists `x_a`, which is also a key of `renamed_from`",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"b\"}\n  x_c:\n    - {name: \"b\"}\n",
            "`renamed_from.x_c` lists `b`, which `renamed_from.x_a` lists too",
        ),
        (
            "renamed_from:\n  x_a:\n    - {name: \"b\"}\n    - {name: \"b\"}\n",
            "`renamed_from.x_a` lists `b` twice",
        ),
    ] {
        assert_eq!(invalid("x", &with(rest)), reason, "{rest}");
    }
}

#[test]
fn retired_is_only_and_always_in_roles_retired() {
    let text = with("retired: \"2027-03-01\"\n");
    assert_eq!(
        decoded("x", &text, false),
        Err("`retired:` belongs only in roles_retired/".into())
    );
    assert_eq!(
        decoded("x", &text, true).map(|m| m.retired),
        Ok(Some("2027-03-01".into()))
    );
    assert_eq!(
        decoded("x", &with(""), true),
        Err("there's no `retired:`, which roles_retired/ needs".into())
    );
    for date in ["2027-01-00", "2027-01-32", "2027-00-01", "27-01-01"] {
        assert_eq!(
            decoded("x", &with(&format!("retired: \"{date}\"\n")), true),
            Err(format!("`retired` `{date}` isn't a date as YYYY-MM-DD")),
        );
    }
    assert_eq!(
        decoded("x", &with("retired: 2027-03-01\n"), true),
        Err("`retired` isn't a double-quoted string".into())
    );
    assert_eq!(
        decoded("x", &with("retired: \"2027-13-01\"\n"), true),
        Err("`retired` `2027-13-01` isn't a date as YYYY-MM-DD".into())
    );
}

#[test]
fn sidecar_ids_and_roles_are_role_names() {
    assert_eq!(
        invalid("x", &with("sidecars:\n  Redis: {}\n")),
        "`sidecars` has `Redis`, which isn't a role name"
    );
    assert_eq!(
        invalid("x", &with("sidecars:\n  redis:\n    role: \"a/b\"\n")),
        "`sidecars.redis.role` `a/b` isn't a role name"
    );
    assert_eq!(invalid("x", &with("sidecars: {}\n")), "`sidecars` is empty");
}

#[test]
fn a_file_that_isnt_there_or_isnt_yaml_is_a_reason() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saltbox_role.yml");
    assert_eq!(
        read(&path, "x", Place::Live),
        Err("there's no metadata file".into())
    );
    std::fs::write(&path, "schema: 1\nschema: 1\n").expect("write");
    let reason = read(&path, "x", Place::Live).expect_err("duplicate");
    assert!(
        reason.starts_with("it isn't YAML Ansible accepts: "),
        "{reason}"
    );
    std::fs::write(&path, with("paths: {}\n")).expect("write");
    assert!(read(&path, "x", Place::Live).is_ok());
}

#[test]
fn a_tag_on_a_collection_is_refused() {
    // The loaded tree keeps no core tag on a collection; the events do.
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saltbox_role.yml");
    for text in [
        "schema: 1\ninstances: !!map\n  single: \"x\"\n",
        "schema: 1\ninstances:\n  multi: !!seq [\"x\"]\n",
    ] {
        std::fs::write(&path, text).expect("write");
        assert_eq!(
            read(&path, "x", Place::Live),
            Err("it has a tag".into()),
            "{text}"
        );
    }
}

#[test]
fn anchors_and_aliases_are_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saltbox_role.yml");
    for text in [
        "schema: 1\ninstances: &i\n  single: \"x\"\n",
        "schema: 1\ninstances:\n  single: &n \"x\"\npaths:\n  folder: *n\n",
    ] {
        std::fs::write(&path, text).expect("write");
        assert_eq!(
            read(&path, "x", Place::Live),
            Err("it has an anchor or alias".into()),
            "{text}"
        );
    }
}

#[test]
fn the_version_is_read_before_the_rest_of_the_format() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("saltbox_role.yml");
    std::fs::write(
        &path,
        "schema: 2\ninstances: &i\n  single: \"x\"\nother: *i\n",
    )
    .expect("write");
    assert_eq!(
        read(&path, "x", Place::Live),
        Err("`schema: 2` isn't a version sb supports".into())
    );
}

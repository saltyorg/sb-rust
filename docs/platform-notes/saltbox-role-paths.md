# Saltbox role paths: how Ansible resolves a role's instances and folder

Verified 2026-12-08 for the announcement-conditions spec (its plan,
Task 1).

**Software:** ansible-core 2.22.0 with PyYAML 6.0.3; Saltbox at
https://github.com/saltyorg/Saltbox commit ab424061 and Sandbox at
https://github.com/saltyorg/Sandbox commit 484575fe, both read only.

**Method:** two experiments on invented inventories, never a host's
inventory or config files.

1. **Today's defaults.** A static resolver written to the rules below,
   against Ansible itself: one playbook per repository, run with an
   `ansible.cfg` that mirrors the repository's own (roles path, vars
   plugins in the same order), copies of Saltbox's lookup, filter and
   vars plugins and `group_vars/all.yml`, every role of `saltbox.yml` or
   `sandbox.yml` loaded and tagged `never`, and each instance role's
   loop reproduced as its `tasks/main.yml` writes it. 103 invented
   `localhost.yml` cases over every role that defines `_paths_location`
   (199 roles, 42 with instances) gave 2,657 values: no value differed
   from Ansible's. It ran no role task, so it shows how values resolve,
   not a deployment.
2. **Role metadata.** A copy of Saltbox's `saltbox_role_defaults` vars
   plugin, extended to read a per-role metadata file, in invented role
   trees and inventories, checking which source Ansible lets win.

## How a role's folder resolves today

- **`role_var`'s key order** (`lookup_plugins/role_var.py`): the prefix
  is the instance for an instance role, otherwise the resolved
  `<role>_name`; it tries `<prefix><suffix>`, then the same key with
  dashes turned into underscores, then `<role>_role<suffix>`. A null
  value is skipped; if no key is found, Ansible fails.
- **Scope:** `<role>_role_paths_location` or `_role_paths_folder` moves
  every instance; `<instance>_paths_location` moves only that instance,
  so `sonarr_paths_location` moves only the instance named `sonarr`.
  Instances `sonarr-4k` and `sonarr_4k` share the key
  `sonarr_4k_paths_location`.
- **Ignored keys:** `<instance>_paths_folder` has no effect, and neither
  has `<role>_name` on an instance role, because the loop's task var
  wins. Other roles still read `plex_name | default(plex_instances[0])`
  outside the loop.
- **The created folder** comes from `_paths_folders_list`, built from
  `<role>_role_paths_location`, so a per-instance `_paths_location`
  moves the location but not the folder created: with
  `qbittorrentvpn2_paths_location: /data/qb2`, the location is
  `/data/qb2` and the folder created is `/opt/qbittorrentvpn2`.
- **Instance lists:** a plain string is one instance for `with_items`
  roles (`"sonarr,sonarr4k"` is one instance of that name); for `loop:`
  roles (plex, qbittorrent) Ansible fails.
- **Values are kept as written:** a trailing slash on
  `server_appdata_path` gives `//` in the path, and a YAML literal block
  keeps its newline.
- **`server_appdata_path`** defaults to `/opt` in
  `inventories/group_vars/all.yml`.
- **whisparr:** its defaults read the old `whisparr_paths_location`
  through `| default(...)`, so that key moves `whisparr2` as well, unlike
  every other role's per-instance key.

## Precedence with a metadata vars plugin

With the extended plugin enabled before `host_group_vars`
(`vars_plugins_enabled = saltbox_role_defaults,host_group_vars,saltbox_config`),
on invented inventories:

- `host_vars/localhost.yml` beats `group_vars/all.yml`, which beats the
  plugin's values.
- `include_role` and task `vars:` beat the plugin's values.
- When the plugin loads only metadata, an inventory `[all:vars]` value
  still beats a role default, as in stock Ansible. When it also loads
  every role's defaults (Sandbox's current mode), those defaults become
  group variables and win over inventory group variables instead.
- A role default that also sets a key the metadata sets loses to the
  metadata silently, inside the plugin's own merge.
- Strings the plugin generates must be wrapped with
  `ansible.template.trust_as_template`: ansible-core 2.19 and later print
  an untagged string literally instead of templating it.

Not checked: a run that includes Saltbox's real `saltbox_config` plugin,
and sidecars declared with `shared_with` or `data: false`.

## A sidecar's location, before and with the metadata

Verified 2026-12-09: `lookup('role_var', '_postgres_paths_location',
role='immich')` with invented `localhost.yml` values, on Saltbox commit
26656a7d with Sandbox commit 484575fe, and on Saltbox's
feat/role-metadata branch.

| `localhost.yml` | Before the metadata | With the metadata |
|---|---|---|
| `immich_postgres_paths_folder: x` | `/opt/immich/postgres` | `/opt/x/postgres` |
| the same, and `immich_postgres_paths_location: /srv/kept` | `/srv/kept` | `/srv/kept` |
| the same, and `immich_role_postgres_paths_location: /srv/rolekept` | `/srv/rolekept` | `/srv/rolekept` |

- Before the metadata, a sidecar's default location reads only the
  role-level folder key, so a per-instance folder key moved nothing.
  With it, `{folder}` in a sidecar's location is `role_var`'s
  `_<id>_paths_folder`, so the per-instance key moves the sidecar's data.
- A location key, the instance's or the role's, gives the same path on
  both; `role_var` looks them up in its usual order and skips a null
  one.
- On the commit before the metadata, the includes of the postgres (15
  roles), mariadb (2), redis (2) and timescaledb (2) sidecars pass the
  location through `role_var`. A few inline sidecars hard-coded it and
  had no paths keys (immich's and paperless_ngx's redis,
  tubearchivist's redis and elasticsearch, koel's mariadb,
  unifi_network_application's and your_spotify's mongodb).

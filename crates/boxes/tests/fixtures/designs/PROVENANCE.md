# The fixture design files

`boxes-config-24.04` and `boxes-config-26.04` are copied unchanged from
the `/etc/boxes/boxes-config` that Ubuntu's `boxes` package installs;
none is built into sb. `capture.sh` checks each against its release's
file before a capture there. 22.04's file (boxes 2.1.1, GPL-2.0-only)
isn't copied: the matrix reads it inside its container only.

| File | Source package | Licence |
|---|---|---|
| `boxes-config-24.04` | Ubuntu 24.04, `boxes` 2.2.1-1 | GPL-3.0 (Copyright (c) 1999-2023 Thomas Jensen and the boxes contributors; the package's `copyright`) |
| `boxes-config-26.04` | Ubuntu 26.04, `boxes` 2.3.1-1build1 | GPL-3.0 (Copyright (c) 1999-2024 Thomas Jensen and the boxes contributors; the package's `copyright`) |

SHA-256:

```
e469d7f7a79e0cb2048bd6454a1f8eb8e5e7a27ca039f0a372940dd70949d366  boxes-config-24.04
577dd57ec611ea8a791b2b28765d0ef38fe966c4dd4af6a68205aa09fde383d4  boxes-config-26.04
```

Every other file here, under `../lookup/`, `../global/` and `../stdin/`
is invented for the tests. The texts named after toilet's fonts are
copies of the toilet goldens' outputs (`crates/toilet/tests/fixtures/expected/`)
for its invented titles.

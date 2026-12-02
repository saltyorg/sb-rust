# The fixture fonts

Copied unchanged; none is built into sb. They are the same bytes as the
files Ubuntu 22.04, 24.04 and 26.04 install in `/usr/share/figlet`, which
`capture.sh` checks before each capture.

| Files | Source | Licence |
|---|---|---|
| `banner.flf`, `bubble.flf`, `ivrit.flf`, `mini.flf`, `mnemonic.flf`, `smshadow.flf`, `standard.flf` | figlet, tag `2.2.5` (commit `38518633367046425e63fc3328888352ccaae9a3`), `fonts/`: https://github.com/cmatsuoka/figlet/tree/2.2.5/fonts | figlet's BSD-3-Clause (its `LICENSE`) |
| `ascii9.tlf`, `bigmono12.tlf`, `circle.tlf`, `mono9.tlf`, `pagga.tlf`, `smblock.tlf`, `wideterm.tlf` | toilet 0.3, commit `57eff2e09293783e1ed78ce45e793a3f016215ac`, `fonts/`: https://github.com/cacalabs/toilet/tree/57eff2e09293783e1ed78ce45e793a3f016215ac/fonts | WTFPL-2 (toilet's `COPYING`) |

`../here/mine.flf` and `../here/alt/wee.flf` are copies of `mini.flf`,
unchanged, under other names, for the working directory's lookup.
`../here/flat.flf` is invented for the tests: a font of one row whose
layout (old 0, full 128) makes the default mode smush. So are
`../here/h*.flf`: fonts of one row, a glyph a character, each with a
header at an edge of what sscanf and the layout checks read, a layout
for each mode and smush rule, a line length shorter than the glyphs,
hardblanks at the glyphs' edges, glyphs in SGR colours, fullwidth
glyphs, or one glyph fewer than the required 102.

SHA-256:

```
35492b39cee51e329dc066da7220ddfe78e055025c9e8337a424f823362f3387  ascii9.tlf
7312d534e44dbc1d5768ea34e588a8c58aad1842faa9bd721a472db561cb2522  banner.flf
8f58c6f8b5369c33297b67c6f691ea6b1a8becf1c1330a5bbe82466e2366c751  bigmono12.tlf
3e28f6fdc97e4e296de1b6fb08566c782f978c5912d6e53a957fa92ac8519c13  bubble.flf
0caf7ff6452907fb7a6f85818e6894fc9d31a93618e9c25e9e66589a3361caaf  circle.tlf
66a274a0c907b8c0c6b4edab8024b014187443da9accf18c4f9180e9c5e5a656  ivrit.flf
b5d0194157641407cb0d513f9fab2abf0c4b2c436f8c238a34d718b3911fa54b  mini.flf
4ed37ffa2cad45e806bc4218f191a0e7a26b9111b1e4ed619be3504e521f4acd  mnemonic.flf
ed239d3cd2b538958364ebf9a5fdb0d5de560de83e333816bb4235c626fe96ec  mono9.tlf
ac5693a0d48e73bc0ef816755fcb0ff04631fcc0a40ed35f22e21dfdafbbede2  pagga.tlf
53f60d05c830b49ec2b9efcf58ec83bc1e8df075ef9f9416ab4896136d93ef9c  smblock.tlf
ed037c8cec54ba091db1de4cc5fca79f3ed093ac419f373fb1631d0ed60d0cbf  smshadow.flf
5bb2c59267559c141cf440884cef9b24ef2ddb7466f1bb2a8cf074b67d727bfe  standard.flf
1ccf4011358b2d6685d5ef7a694c6e9a2aa00f101ae029cb5033f2f9dd55dcf3  wideterm.tlf
```

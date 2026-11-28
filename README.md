# ldrawjs-utils

The tools that turn the official [LDraw](https://www.ldraw.org) parts library
into the files the [ldrawjs](https://github.com/ldrawjs/ldrawjs) editor loads:
one 3D model and one picture per part, a searchable catalog and the colour
table.

The result is published from
[ldrawjs-db](https://github.com/ldrawjs/ldrawjs-db). This repository is how
that data is made, and made again whenever the LDraw library has a new
release.

## One command

```sh
scripts/update-data.sh
```

It downloads the library, converts every part and renders every thumbnail.
On a ten-core laptop the conversion takes about 8 seconds and the thumbnails
a little over a minute; the download depends on the connection.

| Option | |
|---|---|
| `--skip-download` | Use the library already in `data/ldraw`. |
| `--validate` | Also check every GLB with the Khronos glTF validator. Needs Node.js and takes a few minutes. |

Everything lands in two folders, neither of which is committed:

```
data/
├── complete.zip        the library as downloaded (about 145 MB)
└── ldraw/              the library unpacked (about 620 MB)

out/
├── parts/<id>.glb      one model per part (about 23,900 files, 1.3 GB)
├── thumbnails/<id>.png one 256 x 256 picture per part (about 350 MB)
├── catalog.json        what parts exist and how to find them
├── colors.json         the LDraw colour table
└── manifest.json       a report of the run: sizes, counts, problems
```

Running it again is safe. The output is deterministic: converting the same
library twice gives byte-identical files, with no timestamps in them. A full
run also removes the files of parts that are no longer in the library, and
the downloaded library is only replaced once the new one has arrived and
unpacked completely.

Publishing is a separate, manual step: copy the contents of `out/` into a
checkout of ldrawjs-db and push it.

## Requirements

- A recent stable Rust toolchain (1.77 or later).
- `curl` and `unzip`, for the download.
- Node.js, only for `--validate`.

## What is here

### `ldraw-to-glb/`

A Cargo workspace of two crates.

- **`parser/`** (`ldraw-parser`, no dependencies) reads LDraw files and
  flattens a part into plain geometry: it follows sub-file references, applies
  their transforms, resolves inherited colours and works out which way every
  face points (LDraw's BFC rules).
- **`pipeline/`** (`ldraw-pipeline`, binary `ldraw2glb`) welds vertices,
  computes smooth normals, writes the GLB files and builds the catalog and
  colour table.

```sh
cd ldraw-to-glb
cargo run --release -p ldraw-pipeline                     # the whole library
cargo run --release -p ldraw-pipeline -- --only 3001,3020 # just these parts
cargo run --release -p ldraw-pipeline -- --help
cargo test --release
```

A run with `--only` writes GLB files and nothing else, so it cannot leave the
catalog describing a handful of parts. Four of the tests check real parts and
are skipped when `data/ldraw` is not there.

`ldraw-to-glb/scripts/fetch-library.sh` downloads and unpacks the library on
its own, and `ldraw-to-glb/validate/` holds the glTF validation used by
`--validate`.

### `part-thumbnails/`

A small software renderer, with no GPU and no browser involved, so it runs
anywhere and gives the same picture every time: orthographic camera,
z-buffer, smooth shading, edge lines and silhouettes, drawn at three times
the size and scaled down.

```sh
cd part-thumbnails
cargo run --release                                   # every part in ../out/parts
cargo run --release -- --only 3001 --size 128 --color C91A09
cargo run --release -- --help
cargo test --release
```

It reads the GLB files written by `ldraw-to-glb` and depends on the
conventions below. If those change, its reader (`part-thumbnails/src/glb.rs`)
has to follow.

## The part files

Each part is a standard binary glTF 2.0 file. Anything that reads glTF can
open one. A few conventions matter to a program that wants to place parts in
a model and colour them:

- **Units and axes are baked in.** LDraw measures in LDU (0.4 mm) with -Y up;
  the files are in metres with +Y up, and a part's front faces +Z. A point
  `(x, y, z)` of LDraw is at `0.0004 · (x, −y, −z)`. The part's own origin is
  kept.
- **Placing a part.** An LDraw rotation matrix `M` becomes `C · M · C` with
  `C = diag(1, −1, −1)`, and its position `(x, y, z)` becomes
  `0.0004 · (x, −y, −z)`.
- **Positions are integers.** They are stored as 16-bit integers
  (`KHR_mesh_quantization`, the only extension used) on a grid of 1/128 LDU
  or, for parts that reach further than 256 LDU from their origin, a coarser
  power of two. The node's `scale`
  turns them into metres, so a reader must apply it. There is no translation
  on the node. Normals are normalised signed bytes.
- **Colours go by material name.** Geometry is split by which colour it
  takes once the part is placed:

  | Material | Meaning |
  |---|---|
  | `ldraw:16` | The colour the part is given. |
  | `ldraw:24` | The edge colour that goes with it. |
  | `ldraw:<code>` | A colour fixed in the part: prints, multi-colour parts. |
  | `ldraw:<code>:edge` | The edge colour that goes with a fixed colour. |
  | `ldraw:0x2RRGGBB` | A fixed colour given directly as RGB. |

- **One mesh, two kinds of primitive.** Surfaces are triangles with
  positions, normals and indices. Edge lines are `LINES` primitives.
- **Faces whose direction LDraw does not vouch for are written twice**, once
  each way, so every material can be single-sided.
- **Conditional lines are left out** unless asked for with
  `--conditional-lines`. They would be about a third of each file, and a
  renderer with smooth shading does not need them.
- **Attribution travels with the file.** `asset.copyright` holds the part's
  author and licence, and `asset.extras.ldraw` its original file name and
  description.

Every file passes the Khronos glTF validator without errors or warnings.

## The catalog

`catalog.json` is column-oriented: `parts.id`, `parts.description`,
`parts.category`, `parts.keywords` and `parts.flags` are arrays of the same
length, and the same index in each is the same part. `category` is an index
into `categories`. `flags` is a bit field whose meanings are listed under
`flags` at the top of the file: `pattern`, `sticker`, `internal`, `alias`,
`physicalColour`, `thirdParty` and `shortcut`. Parts are listed in LDraw's
own order, and `aliases` maps the ids of renamed parts to their current ids.

`libraryUpdate`, in both `catalog.json` and `manifest.json`, records which
release of the LDraw library the data came from.

## Known limits

- Textures (LDraw's `TEXMAP`) are not converted; such parts get their
  geometry without the image.
- There are no reduced-detail versions of parts.
- Only the official library is converted, not unofficial parts.
- Thumbnails draw every part opaque, in one neutral colour; a part that is
  normally transparent does not look it.

Design notes and the record of what was measured and checked are in each
tool's `TASKS.md`. They are written in Hebrew.

## Licence and credits

The code is MIT-licensed, as declared in the Cargo manifests.

The data it processes is the
[LDraw parts library](https://library.ldraw.org), the work of the LDraw
community, licensed under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). The generated
files are derived from it and carry the same licence; the attribution is
written into every part file. LDraw™ is a trademark owned and licensed by the
Jessiman Estate.

This is an independent, community project. It is not affiliated with,
sponsored by or endorsed by any toy manufacturer.

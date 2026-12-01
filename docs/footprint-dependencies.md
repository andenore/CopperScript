# Footprint dependencies

A reusable part can declare its footprint once. Physicalization, audit, layout,
routing and the mechanical editor use the same resolver. Geometry is fetched
from versioned dependencies when needed, and then reused from the managed cache.
Electrical compilation and simulation do not require footprint geometry.

## KiCad library identifiers

Declare the footprint in the part:

```copper
part R0402 {
    category = "passive.resistor";
    footprint = "Resistor_SMD:R_0402_1005Metric";
    pin A { number = "1"; domains = "analog"; directions = "passive"; }
    pin B { number = "2"; domains = "analog"; directions = "passive"; }
}
```

Bind that namespace in the consuming project's `copper.mod`:

```text
module example/my-board
require github.com/KiCad/kicad-footprints 7ebfa6b23cc292a56f751b7b5f4a0e12eeef69dd
footprint-library Resistor_SMD github.com/KiCad/kicad-footprints/Resistor_SMD.pretty
```

That revision is a complete pinned KiCad footprint repository commit. The binding
selects exactly `Resistor_SMD.pretty/R_0402_1005Metric.kicad_mod` inside that
revision. Repeat `footprint-library` for each namespace needed by the project;
all bindings to the same module share its download and inventory. A binding may
also select the module root. Duplicate namespace bindings, malformed paths and
bindings without matching `require` entries are errors.

The example uses the [KiCad footprint repository on GitHub](https://github.com/KiCad/kicad-footprints)
and pins a full commit SHA. GitLab repositories and subgroup paths are also
supported by the package transport. Choose an explicit published tag or full
commit SHA in `require`; the repository itself does not need to contain
CopperScript source files.

A `replace MODULE => SOURCE REVISION` directive fetches a module's content from
another GitHub/GitLab repository without changing its identity. For example, a
project can keep `github.com/KiCad/kicad-footprints` asset URLs while taking a
KiCad release from `gitlab.com/kicad/libraries/kicad-footprints 10.0.6`; see the
[language reference](language-reference.md) for the lock semantics.

## Exact module asset URLs

Instead of a namespace binding, set an exact asset path in a part or component:

```copper
footprint = "https://github.com/KiCad/kicad-footprints/Resistor_SMD.pretty/R_0402_1005Metric.kicad_mod";
```

The equivalent path without `https://` also works. The project's `require`
entry still supplies the revision. These are module identities, not browser
`blob`, `raw` or arbitrary web-download links: omit query strings, fragments,
percent encoding and embedded versions. Exact URLs always resolve the managed
asset and never search local roots. Paths must remain inside the module.

## Footprints bundled with parts

Inside an imported package, a relative `.kicad_mod` path belongs to the file
that declares it:

```copper
footprint = "footprints/MyConnector.kicad_mod";
```

The same rule applies to component overrides authored inside reusable modules.
Relative paths may reach another directory within the source module, such as
`../footprints/MyConnector.kicad_mod`; escaping the source module is rejected.
The compiler lowers these paths to portable module asset identities for external
dependencies, or entry-source-relative paths for workspace imports. Aliases and
nested instances preserve ownership. Identically named assets in two packages
stay distinct and cannot bind accidentally to a board-local file. Existing pinned
hard macros may retain a module-root-relative asset identity: binding verifies
that the footprint and macro belong to the same module and that the original
geometry digest still matches, then retains the canonical identity internally.

Relative `.kicad_mod` overrides written in the entry board retain their existing
board-source-directory behavior. Absolute local files are supported there.
Package-owned footprint paths must be relative, with forward slashes.
The project explicitly declares all external provider requirements; a library's
own manifest does not silently add or select a provider version.

## Preparing and reproducing a build

```text
copper lock board.copper
copper audit-footprints board.copper --locked --offline --json
copper export-kicad-pcb board.copper --locked --offline -o build/board.kicad_pcb
```

`audit-footprints` also reports resolved courtyard area and component-instance
counts. JSON includes exact `courtyard_area_twice_nm2` values per footprint and
the instance-weighted `summed_courtyard_area_twice_nm2`, plus convenience mm²
values and explicit measured/unknown counts. Missing, degenerate and unresolved
courtyards remain unknown; the existing audit verdict is unchanged. The sum
covers all sides and retains the importer's polygon representation: it is not
union occupancy, clearance-expanded packing, available routing space or a
placement result. Use the `components` lists to aggregate a known side allocation.

`lock` prepares selected managed footprint dependencies as well as imported
source packages, and creates/updates `copper.lock`. This inventories complete
module content, including individual footprint SHA-256 hashes. Downloaded
modules live in the project-local `.copper-cache/pkg` cache. The first geometry
resolution downloads a complete module; subsequent builds reuse it.

Inventory verification prunes ignored Git/cache directories and uses bounded
parallel reads for large libraries (four readers, at most 128 queued files).
What is hashed depends on the mode:

- **Without `--locked`**, and always in `copper lock`, a resolution inventories
  the whole module: every relevant file is read and hashed, and the result is
  compared with or written to `copper.lock`.
- **With `--locked`**, a module fetched into `.copper-cache/pkg` is checked
  where it is read. The locked files directly in each imported package
  directory must be exactly the lock's files there (none changed, added or
  missing), and every footprint, model, macro or template asset is hashed
  against its lock entry when it is resolved. Files the design does not read
  are not hashed, so a board that uses 30 footprints of a 12,000-footprint
  library reads 30 files. A mismatch falls back to the whole inventory and
  reports the usual lock error. Local `replace` directories are always
  inventoried whole. `copper lock BOARD.copper --locked` verifies every locked
  file of every module.

Canonical ordering, lock checksums and selected-asset checks remain unchanged.
A module can be inventoried many times in one run (once per imported package, and
again by each recompile in the editor); within the run a file whose size and
modification time have not changed keeps the hash of its first read, and a file
modified in the last two seconds is always read again. No digest from an
earlier run substitutes for current dependency bytes.

`COPPER_INVENTORY_CACHE=off` hashes every file on every inventory and makes
`--locked` inventory whole modules again.
`COPPER_INVENTORY_CACHE=stored` is an opt-in trade of that guarantee for
speed: the sizes, modification times and hashes of fetched modules are kept in
`.copper-cache/pkg/<id>.hashes`, and a later run trusts them for files whose
size and modification time still match. A file changed without changing either
would then go unnoticed, so do not use it for release builds.

| Flag | Behavior |
| --- | --- |
| `--locked` | Require the declared dependency revision and every file the design reads to match `copper.lock` (see above; `copper lock --locked` checks the complete inventory). Never rewrite the lock. Downloads remain allowed to refill missing cache entries. |
| `--offline` | Prevent remote fetching. Required modules must already be cached (including a remote replacement's source revision) or supplied through a local replacement. An unlocked offline operation may still create/update a lock. |

A lockfile alone does not contain the geometry. Prepare the cache before using
both flags. The editor already uses both flags, so prepare the project with
`copper lock` before opening an uncached managed-footprint design there.
For a local module replacement, the module's `cache/` directory is excluded
from the inventory so downloaded evidence cannot change a reproducible lock.

`copper check`/`compile` resolve imported source dependencies but do not download
geometry merely because a part declares a footprint. `copper lock` prepares only
selected managed references; it does not require unrelated local footprint files.
Physical commands still validate declared footprint names, numbered pad coverage
and supported geometry, whether the source is managed or local.

## Local overrides and provenance

Existing local files, explicit `--footprint-root` search directories and legacy
dependency `footprints/` lookup remain supported. A matching explicit local root
can override a manifest-bound namespace during an unlocked development operation.
Multiple matching roots are an error. In locked mode a bound namespace always
uses its verified managed provider, even if a matching local root was supplied.
An invalid/missing managed provider never falls through to a different library.

Footprint metadata and audit JSON retain the selected file path/SHA-256 and
resolution route. Managed assets also identify the module, revision, inventory
checksum and asset identity; namespace references identify their binding. Local
overrides are labeled `local_override`. Files outside required modules are
local inputs and are not pinned by the package lock. No system KiCad installation
is discovered implicitly.

See the [runnable project](../examples/managed_footprints/README.md) and
[specification decision CS-150](design-decisions.md#cs-150--footprints-as-resolvable-package-dependencies-accepted)
when investigating the language contract.

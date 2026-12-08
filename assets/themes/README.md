# Bundled palettes

Fastsonic puts these twelve palettes in the themes folder the first time it
starts, as ordinary files to use, change or delete (see
[Custom themes](../../docs/_reference/settings-and-files.md#custom-themes)).
Nothing rewrites them afterwards: `.installed-palettes` in the folder records
which have been put there, so a deleted one stays deleted, and a palette
added in a later version arrives once.

They are copied unchanged from `crates/fastframe-theme/themes/` in
[fastframe](https://github.com/crmne/fastframe) under the MIT License: eight
from 0.1.5 (commit `027ce53`), by Carmine Paolino, the author of Fastpotify,
and Catppuccin Frappe and Catppuccin Macchiato (commit `a7dc9bd`), which
follow the [official Catppuccin palette](https://github.com/catppuccin/palette),
and Dracula and Alucard (commit `46a5634`), Alucard being Dracula's
[official light palette](https://draculatheme.com/spec), from 0.19.0. The
notice is in [`THIRD-PARTY.md`](../../THIRD-PARTY.md).

Each sets the fourteen colours a palette usually changes and inherits
`shadow` and `tint` from its `base`, in the format described in the guide.
`overlay`, for menus and dialogs, is derived from the palette's own window.

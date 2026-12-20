# zune-jpeg pixel rows

The detector consumes baseline RGB pixels. The vendored zune-jpeg 0.5.15 source retains the published licenses, generic decoder and original color conversion. Its additional pixel-only header and baseline row APIs skip non-pixel metadata (APP1, APP2 and APP13) while preserving APP0 and APP14 interpretation. A caller supplies the row buffer; the existing MCU decoding and color conversion emit complete rows in order. The row API requires all components in the first scan because the detector has a one-scan input budget. The general decoder retains multi-scan and progressive support.

The package source archive, patch, and exact retained file hashes are pinned in `source.json` and checked by the architecture audit. The detector uses a direct path dependency so standalone products resolve the same qualified implementation.

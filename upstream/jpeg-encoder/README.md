# jpeg-encoder numerical block operations

The pinned 0.6.1 encoder retains its published licenses, bounded writer,
scalar transform and quantization, and AVX2 support. The patches expose the
existing numerical operations interface, align the coefficient blocks and
store the quantization factors in 16-bit lanes. An interleaved scan can also
receive level-shifted blocks directly from a packed image. The entropy writer
skips groups of zero AC coefficients while preserving run lengths and codes.
These paths preserve JPEG framing, quality tables and output storage.

The camera HAL qualifies its ESP32-S3 vector quantizer against scalar output
and checks its fixed-point DCT against a high-precision reference.
This source is based in part on the work of the Independent JPEG Group.
The archive identity and retained file hashes are pinned in `source.json`.

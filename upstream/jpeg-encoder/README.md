# jpeg-encoder numerical block operations

The pinned 0.6.1 encoder retains its published licenses, bounded writer,
scalar transform and quantization, and AVX2 support. The patch exposes the
existing numerical operations interface, aligns the coefficient blocks and
stores the bounded quantization factors in 16-bit lanes. A caller can replace
the arithmetic without changing JPEG framing, quality tables or output storage.

The camera HAL qualifies its ESP32-S3 vector quantizer against scalar output
and checks its fixed-point DCT against a high-precision reference.
This source is based in part on the work of the Independent JPEG Group.
The archive identity and retained file hashes are pinned in `source.json`.

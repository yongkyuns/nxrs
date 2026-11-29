# UDP progress qualification evidence

Raw evidence for NXRS PR #503 / case #490. The fixture archive contains the exact regenerated images, complete normal build receipts, source manifests, maps, ABI observations and three QEMU captures. The manifest records every member and the complete archive hash. Historical interrupted-run image identities are separate. Product evidence will follow after the matched Motion Tracker pair completes.

## Read the evidence

The upload interface limits request size, so the archive uses ordered parts. Concatenate them, then verify the SHA-256 from `fixture-manifest.json` before extracting:

```sh
cat fixture.tar.xz.part01 fixture.tar.xz.part02 > fixture.tar.xz
sha256sum fixture.tar.xz
tar -xJf fixture.tar.xz
```

The archive retains the directory layout required by `tests/nuttx-std/udp-progress/run.py`. Use `unbuffered/frozen/nuttx/nuttx` with `--expect-blocked-send` and `buffered/frozen/nuttx/nuttx` for the positive boots. Pinned ESP32-S3 tools remain necessary. `baseline.bundle` retains the exact local baseline commit and requires the already-published source commit867100e151679d1caaf22b0f66703ea202a49b5f. Import it into an NXRS checkout with `git fetch /path/to/baseline.bundle refs/nxrs-checkpoints/cellular-udp-baseline:refs/nxrs-checkpoints/cellular-udp-baseline`.

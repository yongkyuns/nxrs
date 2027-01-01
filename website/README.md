# NXRS website

The website is static HTML, CSS, and JavaScript generated from the guide and repository documentation. It uses the Rotor logo and architecture artwork from `docs/assets/`.

## Content

- `guide/`: tutorials, how-to guides, architecture explanations, reference summaries and application examples.
- `api.md` and `api.json`: the Rust API introduction and curated public-library catalog.
- `build_api.py`: the separate Rust documentation builder and artifact validator.
- `site.json`: page titles, guide sections, reference groups and reader-facing descriptions.
- `layout.html`: shared homepage and documentation layouts.
- `static/`: local styles, search, theme, and navigation behavior.
- [`../examples/`](../examples/README.md): independent runnable tutorial packages.
- `examples/`: browser demo assets and their reproduction instructions.
- `../docs/`: maintained engineering references, rendered from their original Markdown sources.

See [EDITORIAL.md](EDITORIAL.md) for the documentation structure and the external projects reviewed when organizing it. Retain a plain technical tone, concrete instructions, and links to implementation and tests.

## Build locally

Install Python 3.11 or newer and the Rust toolchain pinned in `rust-toolchain.toml`. From the repository root, install the pinned Python packages in a virtual environment. Build the Rust API artifact first, then render and check the site:

```sh
python3 -m venv target/website-venv
source target/website-venv/bin/activate
python -m pip install -r website/requirements.txt
python website/build_api.py --out target/rust-api
rustup target add wasm32-unknown-unknown
cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release
python website/build.py --api-docs target/rust-api --base-path / --out target/website-root
python website/check.py target/website-root --base-path /
python -m http.server 8000 --directory target/website-root
```

Open `http://localhost:8000/`. Use the equivalent activation command for your shell on Windows.

The Rust API builder rejects missing public item comments and broken intra-document links. It runs locked Cargo documentation generation for the curated libraries and selected software features. It uses the pinned host toolchain with capability bindings unselected. Its receipt records source inputs, configuration, and generated files; it retains a separate Cargo compilation cache while refreshing the documentation output.

The site renderer consumes the validated Rust API artifact and the separately compiled wearable browser fixture. The fixture is built from the current smartwatch and voice wearable sources. It does not run Rust builds, fetch remote assets, mutate source files, or deploy. Both builders only clean output directories marked as their own builds. In-repository output stays under `target/`.

The renderer adds NXRS navigation and uses the shared site colors, typography, and theme preference on Rustdoc pages. Rustdoc retains its own item navigation, settings, symbol search and source links. It omits an optional asynchronous trait-implementation request only when that trait's script is absent from the complete artifact, and records each omission in `build-report.json`. Existing implementation lists and all other resource requests remain intact and are checked.

Regenerate the API artifact after changing its Rust inputs, catalog, or builder. A missing, changed, or stale artifact must be corrected before the full site is rendered. The same artifact can be used for both `/nxrs/` and `/` builds.

## Tests

```sh
python website/build_api.py --out target/rust-api
python -m unittest discover -s website/tests -p 'test_*.py' -v
cargo test --locked -p led -p connectivity -p device --features device/led --doc
node --check website/static/site.js
node --check website/static/theme.js
node --check website/static/rust-api-theme.js
cargo build --locked -p nxrs-wearable-browser --target wasm32-unknown-unknown --release
python website/build.py --api-docs target/rust-api --base-path /nxrs/ --out target/website
python website/check.py target/website --base-path /nxrs/
```

Content tests check navigation coverage, relative links, source-backed Rust/manifest excerpts, generic introductory content, and existing reader anchors. Renderer tests cover Markdown, links, media, output ownership, and deterministic output. API checks cover the curated artifact's source identity, required entry points, and generated files; the complete-site check also follows local rustdoc links and source anchors.

With the toolchain from `rust-toolchain.toml` installed:

```sh
python website/tests/check_examples.py
```

This installs the Cargo subcommand temporarily and creates the greeting and [Blinky](guide/blinky.md) packages outside the checkout from their published tutorials. It checks host execution, target build selection, the worker’s unit tests, and the documented `std-demo` commands. Results are written to `target/website-examples.json`. This test covers host execution and build planning; target builds remain in the firmware test workflows.

Run the controller guide's source checks, Rust behavior tests, and host CLI cases with:

```sh
python website/tests/controller_example.py
```

After the [firmware guide](guide/firmware.md) tool setup, add `--target` to build the same package and execute its command and shutdown paths on NuttX/QEMU. The First firmware tutorial workflow runs the introductory applications, Blinky, controller and pulse tutorials and retains build records and console transcripts. Controller results are written to `target/controller-tutorial/`. Its target profile explicitly uses the LED mock; this checks the Rust/NuttX execution path without claiming physical LED behavior.

For browser tests:

```sh
python -m pip install playwright==1.57.0
python -m playwright install chromium
python website/tests/browser.py --site target/website --base-path /nxrs/
```

On Linux, use `python -m playwright install --with-deps chromium` if browser system packages are missing. The browser runner starts its own prefixed local server. It checks desktop and mobile navigation, search and focus, both themes, reference SVGs, code controls, and reading with JavaScript disabled. API checks follow the catalog into Rustdoc and back. Find screenshots and reports in `target/website-browser/`.

## Diagrams

The diagram source is [render-architecture.mjs](../docs/assets/render-architecture.mjs). Regenerate the committed light and dark SVGs from the repository root:

```sh
node docs/assets/render-architecture.mjs
node docs/assets/render-architecture.mjs --check
```

Keep the approved architecture's typography, rounded containers, muted connectors, and blue/orange accents. Each figure should answer one question, with a caption explaining its scope and meaningful alternative text. Use prose or a table for a short path inventory or a simple mapping. Reserve code blocks for commands, source, configuration, and actual output.

Use a single theme-aware SVG image per figure. A `<picture>` is only needed for a different layout at phone widths. Keep an SVG link in the caption when a detailed diagram needs a larger view. The Website workflow checks reproducibility and rejects missing or stale SVGs without changing files. The message-comparison chart reads the recorded physical-results table; changes to that source also trigger the existing website check.

## Links and examples

Use relative Markdown links between guide and reference sources. The build rewrites links to published pages; links to source code and directories point to the build's repository revision. Keep code and documentation synchronized through the excerpt tests.

Link to `api.md` when directing readers to the Rust API catalog. Maintain its package names, Rust library names, descriptions, and feature selection in `api.json`; the builder checks the catalog against the Cargo manifests. The generated item pages and rustdoc search belong to the artifact, and should not be edited or committed as website source. Website search indexes the library catalog, while Rustdoc supplies symbol search. Write public item contracts directly in Rust source following the [editorial guidance](EDITORIAL.md#public-rust-api-reference).

Add a guide to `site.json` and exactly one section. Add curated repository pages to `reference_groups` and describe them in `reference_descriptions`. A group with `section` appears under that reader purpose in the sidebar; the default is Reference. Register a reference owned outside `docs/` in `reference_sources`, using its repository path as the key and its path under `reference/` as the value. Ensure the Website workflow watches the source. Remaining references appear under Additional engineering notes. Mark historical groups with `"archive": true` to collapse their lists and limit search to their titles and descriptions. Keep current explanations at established routes, and preserve original reports under `docs/history/` or in a linked exact Git revision. Preserve old URL fragments when a heading is renamed.

The Tutorials section defines previous/next navigation for the learning path. A `reference_guides` entry connects an engineering reference to its practical introduction without duplicating its source. Keep the homepage reading paths and section navigation aligned with that organization.

The Motion Tracker guide opens a same-origin iframe when a reader starts the demo. The IMU and Home Cam guides embed their controls and load firmware only when the reader runs it. The website builders package each recorded firmware image and reuse the IMU emulator for Home Cam. These three guides permit same-origin frames. Other pages use `frame-src 'none'`.

## GitHub Pages

Repository Settings → Pages → Build and deployment → Source must be **GitHub Actions**. The source `docs/` directory is not the generated site.

The Website workflow builds the Rust API artifact once, renders both `/nxrs/` and `/`, checks examples and content, runs browser tests, and retains preview and API build records. Pull requests only validate. Publication runs from `main` after the build succeeds, using the generated `target/website` artifact and scoped Pages permissions.

The published address is `https://yongkyuns.github.io/nxrs/`. A successful validation run is separate from the Publish GitHub Pages job. Repository source files and artwork remain the maintained inputs.

Run host, QEMU, or on-board checks for the [pulse controller](guide/pulse-controller.md) with `website/tests/pulse_controller_example.py`. Its serial mode uses the receipts from an existing firmware build.

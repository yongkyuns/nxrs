# Documentation structure and writing

Introduce NXRS as an independent, general-purpose development environment for portable Rust firmware. Use project-neutral language in the homepage, titles, shared footer, metadata and overview diagrams. Name the selected operating system where readers need to understand a target, implementation, prerequisite or measured result. Current embedded boards use Apache NuttX as their RTOS. Keep the project-status label in the opening description.

Present the value of NXRS through modular firmware organization, typed Rust interfaces,
Cargo-based builds, board profiles, and the ability to test and reuse components across
targets. The included services, HALs, drivers and examples are resources developers can
choose for their projects. Rust std and the POSIX RTOS provide the development and runtime
foundation. Explain their costs and embedded constraints where they affect design decisions.

## Main learning path

Start with host setup and a minimal Cargo application on one page. Follow with the NuttX build and then hardware access. Develop the general topics independently: standard-library APIs, services and concurrency, hardware access, networking/storage, profiles, and tests.

Organize the site by the four reader needs in [Diátaxis](https://diataxis.fr/start-here/). Tutorials teach the skill through a working program. How-to guides solve a specific development task for an existing application. Architecture explains design choices, component boundaries and mechanisms. Reference provides precise contracts, supported settings and scoped measurements. Examples present full applications and interactive firmware demos.

Keep the first-build tutorial sequence independent of the later tasks. Put conceptual configuration, execution and resource models in Architecture. Put commands for editing configuration, integrating a board, testing and collecting measurements in How-to guides. Keep performance comparisons and raw evidence with their measured scope in Reference. Use direct links between these purposes rather than repeating the explanation or instructions.

Domain-specific applications belong under Examples or application-specific reference notes. They may illustrate a general concept, but a reader should not need to understand sensor fusion, a camera pipeline, or any other product to learn the framework.

Open a tutorial with what the reader will accomplish and what they need. Put prerequisites before the commands, then show the expected output and explain the files the reader will change. End with one practical next step. Label design examples so readers can tell which code they can run. Keep configuration requirements next to the step that uses them.

Tutorials teach a repeatable task. Describe the steps and the expected behavior
from the reader’s perspective. Keep historical run counts, qualification status,
instrumented results and pending test work in the relevant engineering reference.
Link that reference only where readers need the support or evidence. Identify the
shell when a command uses shell-specific syntax. Centralize alternate
environment-variable syntax in the host setup guide; never imply that Bash,
Zsh, Command Prompt or PowerShell commands are interchangeable.

Before the first long table, code block, or figure, give readers a reason to
keep reading. Open with a concrete task, problem, or decision. Supply the minimum
background and motivation for the approach, and put any prerequisite or limitation
that changes the reader’s decision up front. Lookup pages can do this briefly.
Design explanations and evaluations often need more room for the problem and setup.

During a site-wide review, follow the first-build sequence and enter each section
independently through its task or reference links. Check what the reader already
knows, which earlier page supplies it, and where the task leads next.

Use a small, consistent set of emoji markers at entry points where they help
readers distinguish documentation sections and example applications. Repeat the
same marker for the same destination on the homepage and in navigation or example
lists. Keep the text label, hide decorative markers from assistive technology,
and keep technical headings, prose, identifiers and stable anchors clear.

Use a compact `doc-callout` note for an important prerequisite, design decision
or limit that a reader needs before continuing. Reserve `doc-callout--caution`
for steps where a mistake can disrupt a build or run. Give each note a specific
text label and use `role="note"`; keep the advice in the original reading order.

Before outlining a technical guide, define what the reader should understand or be able to decide after reading it. Order sections around those decisions and the concepts they depend on. Use representative calculations or measured examples to explain the mechanism and its consequences. Historical evaluations belong in their owning references; include a result in a guide only when it supports a specific conclusion the reader needs.

Platform references describe the role of each board in NXRS, its hardware resources, the selected firmware profile and the scope of testing. Link to datasheets and hardware manuals for further detail. Keep the descriptions factual and avoid purchasing guidance or promotional language.

Keep one main explanation for a concept. Link to it from the task that needs it, with enough context for the current step. Make link text and table headings describe the reader’s task. Use the same name for an interface across the guide, the examples, and the API reference.

Use generated SVGs for topology, ownership, lifecycle, and build flow. Match the approved overall architecture; replace text sketches, including diagrams in tilde-fenced blocks. A directory inventory or a simple dependency mapping is usually clearer as a table. Preserve real code and terminal output. Explain a diagram's scope in its caption and keep small-screen reading possible
through descriptive prose and a link to the full SVG. Inspect each figure alongside
its surrounding text. Give detailed diagrams the width their labels need and keep
short flows and small charts compact. Keep the SVG’s aspect ratio at every width.

## Sources reviewed for this revision

Reviewed on 2026-11-10:

- [NuttX documentation](https://nuttx.apache.org/docs/latest/): separate getting started, task guides, OS design, API reference, and applications. The NXRS guide follows development tasks; detailed repository notes remain references.
- [Zephyr getting started](https://docs.zephyrproject.org/latest/develop/getting_started/) and [application development](https://docs.zephyrproject.org/latest/develop/application/index.html): begin with a small program and explain project files, configuration, build, and execution. NXRS uses its own Cargo and profile workflow, not Zephyr's commands.
- [openvela overview](https://doc.openvela.com/document?id=198&language=en&version=trunk) and [LED application guide](https://doc.openvela.com/document?id=211&language=en&version=trunk): describe generic subsystems separately from a concrete board/application walkthrough. IoT is useful context, not a restriction on NXRS.
- [PX4 first application](https://docs.px4.io/main/en/modules/hello_sky): establish a minimal application before adding domain-specific behavior. NXRS borrows that teaching sequence, not PX4's flight or messaging architecture.

These are documentation references, not compatibility, endorsement, or feature-parity claims. The wording and examples here are written for NXRS.

## Write finished evaluation reports

An evaluation reference is a completed report: objective, test setup and assumptions, results, interpretation, conclusions and focused follow-up, then evidence and reproduction. State the setup before the first finding or chart. Identify hardware, software/build revisions, workload, scheduling and memory settings, sample counts, warm-up and repetitions, measurement boundaries, correctness checks and exclusions. Include only settings relevant to interpreting the result; link full receipts and commands. If a material detail was not recorded, say so rather than inferring it.

Define unfamiliar metrics and denominators before using them. Separate experiments that used different firmware, workloads, observers or label rules. Put the scope beside each table or chart as well. Conclusions should follow from the stated evidence; avoid opening with a rhetorical question, repeating a recommendation, or narrating successive attempts. Keep detailed test procedures in the measurement guide and intermediate controls in the linked study archive.

Interpret the result rather than restating the table. Identify the dominant measured cost, the implementation mechanism that could explain a difference, and what is still unresolved. Distinguish measured effects, source inspection, hypotheses and calculated opportunities; do not turn correlation into a root-cause claim. Explain the consequence for the user's latency, memory or reliability budget. End with one or two prioritized follow-ups, stating which uncertainty each resolves and what evidence would justify the proposed improvement. Avoid an open-ended test catalogue.

Keep current explanations at their established routes. Keep original investigations accessible under `docs/history/` or through an exact Git revision, and link them from the maintained summary. Original numbers, failed controls and provenance remain intact. Do not combine different firmware, workloads or observers into a new apparent result, or turn historical “pending” statements into current status.

How-to navigation links measurement methods. Reference navigation separates current findings from historical evidence. Give each
entry a short description of the question it answers in `site.json`; a filename alone is not a
useful introduction. Add results to the appropriate summary instead of appending a new
chronology to the reader's main path. Keep detailed implementation contracts with their owning
reference or crate, and link from other guides. For small fixes and experiments, record the
durable conclusion and a test or issue link.

Charts use the existing SVG generator and themes, with named units, readable values, a source and a nearby textual/table equivalent. Use a zero baseline for magnitude bars. Conceptual flow diagrams must not imply measured durations. A documentation or chart refresh never implies a new hardware run.

## Public Rust API reference

Keep the reference organized around the public library and its Rust items.
Write the first sentence of each doc comment as a short, precise description
of the operation or type. Explain parameters, outputs, valid ranges, units,
default settings, and side effects where the signature leaves questions.
Use links to related items and concise examples near the interface. Use
`# Errors`, `# Panics`, and `# Safety` sections when applicable.

For embedded interfaces, document ownership, event delivery and loss,
blocking and deadline behavior, memory and buffer requirements, cancellation,
resource reuse, and feature or profile availability. State provider-specific
limits with their scope. Keep the reference factual and task-independent.
Use tutorials to teach a complete workflow, how-to guides for a specific
task, and architecture pages for design explanations.

Use executable Rustdoc examples for portable operations, and link to runnable
projects for workflows requiring target configuration. Add documentation to
new or changed public items in the owning source. The public API build rejects
missing Rustdoc comments. The generated HTML remains
an output of the source-checked API build.

These conventions follow [Diátaxis reference](https://diataxis.fr/reference/),
[Google API reference code comments](https://developers.google.com/style/api-reference-comments),
and [Google code samples](https://developers.google.com/style/code-samples),
adapted to Rust and the embedded execution requirements of NXRS.

## Maintainable examples

The runnable tutorial packages live in the repository’s `examples/` directory. `examples/basic-firmware` is an independent, dependency-free Cargo workspace. The first application and worker excerpts are checked against their source. Website CI creates an external workspace from the guide's `cargo new` command and published blocks, compiles and runs each tutorial revision, tests the worker lifecycle, and executes the documented `std-demo` commands.

Keep the source-project workflow runnable. Add real behavior only when it helps teach the next concept; do not turn the introductory template into a product or framework runtime.

## Navigation and reference ownership

`site.json` assigns every guide to one reader purpose. Existing repository sources stay at their published URLs. A reference group may specify `section` to put a tutorial, task guide or example in the appropriate sidebar section. Reference contracts, measurements and archived reports remain under Reference.

Pagination follows only the ordered tutorial sequence. Other pages use task-specific links and the grouped sidebar. Reference-to-guide links help a reader who arrives through search recover the user-facing introduction. The mobile section index is native HTML and remains useful without JavaScript.

The index renders every `docs/**/*.md` source once. Collapse historical groups and index their titles and descriptions for search. Keep current decisions, practical commands and durable findings in the reader-facing references; link original results without duplicating intermediate controls or progress reports.

Preserve existing routes and useful fragments when renaming headings. Browser tests cover the learning path, grouped navigation, reference coverage, search, themes, mobile layout, and no-JavaScript reading.

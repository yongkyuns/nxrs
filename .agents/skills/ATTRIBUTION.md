# Skill sources and adaptation

The repository engineering skills adapt selected practices from
[Matt Pocock's skills](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/README.md), reviewed at commit
`5863806dd4e15c63174bee4e7515a4256792ecfa`:

- [Diagnosing bugs](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/skills/engineering/diagnosing-bugs/SKILL.md):
  reproduce the reported symptom, test explanations, and verify the original case.
- [Code review](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/skills/engineering/code-review/SKILL.md):
  assess requirements and repository conventions explicitly.
- [Domain modeling](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/skills/engineering/domain-modeling/SKILL.md) and
  [Design It Twice](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/skills/engineering/codebase-design/DESIGN-IT-TWICE.md):
  use precise terms, compare concrete interfaces, and preserve consequential decisions.
- [Retrospectives](https://github.com/mattpocock/skills/blob/5863806dd4e15c63174bee4e7515a4256792ecfa/skills/engineering/retro/SKILL.md):
  improve tools and checks after observed failures.

The adaptation uses this repository's current architecture and validation sources,
covers committed and uncommitted review scopes, and leaves routine implementation
choices with the agent. Existing repository policies and the user's requested scope
continue to govern work. The documentation skill and its examples are written for
this repository; its references identify additional writing and accessibility sources.

The upstream material is MIT-licensed. Its copyright and permission notice are
retained in [LICENSE.mattpocock-skills](LICENSE.mattpocock-skills).

## Additional documentation influences

The consolidated documentation workflow is repository-authored, with guidance
informed by these references (no third-party skill files, scripts, or design
systems are vendored):

- [Diátaxis](https://diataxis.fr/) and [Matteo Collina's documentation skill](https://github.com/mcollina/skills/blob/main/skills/documentation/SKILL.md): distinguish learning, tasks, lookup and explanation.
- [Mthines' docs skill](https://github.com/mthines/agent-skills/tree/main/skills/authoring/docs): README curation and checking documentation against changes.
- [Vercel agent skills](https://github.com/vercel-labs/agent-skills) and [web design guidelines](https://vercel.com/design/guidelines): editorial and interface review.
- [Next.js docs-diagrams](https://github.com/vercel/next.js/tree/canary/.agents/skills/docs-diagrams) and [write-guide](https://github.com/vercel/next.js/tree/canary/.agents/skills/write-guide): reproducible diagrams and progressive examples; NXRS retains its own renderer.
- [Google developer documentation style](https://developers.google.com/style), [Rust API documentation guidelines](https://rust-lang.github.io/api-guidelines/documentation.html), and [Rustdoc doctests](https://doc.rust-lang.org/rustdoc/write-documentation/documentation-tests.html): clear prose and source-verified contracts.

## Firmware engineering influences

The shared firmware references are repository-authored, informed by concepts
from these external resources:

- [Jeffallan embedded-systems](https://github.com/Jeffallan/claude-skills)
  and [rovinax embedded-skills](https://github.com/rovinax/embedded-skills):
  peripheral, driver, ISR, RTOS and resource design.
- [actionbook Rust skills](https://github.com/actionbook/rust-skills):
  embedded ownership and resource awareness, without a blanket `no_std` or
  no-heap policy.
- [ESP32 Firmware Engineer](https://github.com/adamlipecz/esp32-firmware-engineer-skill)
  and [zhinkgit embeddedskills](https://github.com/zhinkgit/embeddedskills):
  device-specific bring-up and build/debug evidence, without substituting
  ESP-IDF or another build path for NXRS's native workflow.
- [Embedded AI Harness](https://github.com/SensorsIot/Embedded-AI-Harness)
  and [PX4](https://github.com/PX4/PX4-Autopilot):
  closed-loop hardware qualification and project-specific engineering workflows.

These links acknowledge conceptual influences; no third-party skill text, scripts
or executables are vendored by this addition. The linked NXRS architecture and
test guides remain the authoritative sources for project-specific behavior.

// Regenerate: node docs/assets/render-architecture.mjs
// Generate theme-aware SVGs with editable labels and accessible descriptions.
import { readFileSync, writeFileSync } from 'node:fs';

const palettes = {
  light: {
    canvas: '#FCFDFE', surface: '#FFFFFF', group: '#F4F7FB', border: '#D7E1EB',
    groupBorder: '#CCD9E6', ink: '#203042', secondary: '#596B7D', line: '#8A9CAF',
    blue: '#73B9E2', orange: '#F08A4B', shadow: '#24374A',
  },
  dark: {
    canvas: '#10161F', surface: '#1A2533', group: '#141E2B', border: '#34465A',
    groupBorder: '#3B5066', ink: '#E5EDF5', secondary: '#ACBDCE', line: '#8199B1',
    blue: '#83C5EA', orange: '#F2A06A', shadow: '#000000',
  },
};

const palette = Object.fromEntries(Object.keys(palettes.light).map(key => [key, `var(--${key})`]));
const paletteRules = Object.entries(palettes.light).map(([key, value]) => `--${key}: ${value};`).join(' ');
const darkPaletteRules = Object.entries(palettes.dark).map(([key, value]) => `--${key}: ${value};`).join(' ');

const edge = (from, to, d, dashed = false) =>
  `<path id="edge-${from}-${to}" data-from="${from}" data-to="${to}" d="${d}" class="edge"${dashed ? ' stroke-dasharray="4 6"' : ''}/>`;
const card = ({ id, x, y, w, h, title, subtitle, accent, size = 24 }) =>
  `<g id="node-${id}">
      <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="15" class="card" filter="url(#shadow)"/>
      ${accent ? `<rect x="${x + 20}" y="${y + 24}" width="4" height="${h - 48}" rx="2" fill="${accent}"/>` : ''}
      <text x="${x + w / 2 + (accent ? 8 : 0)}" y="${y + (subtitle ? 35 : h / 2 + 8)}" text-anchor="middle" class="label" font-size="${size}">${title}</text>
      ${subtitle ? `<text x="${x + w / 2 + (accent ? 8 : 0)}" y="${y + 65}" text-anchor="middle" class="subtitle">${subtitle}</text>` : ''}
    </g>`;

function definitions(p, subtitleSize = 19) {
  return `  <defs>
    <marker id="arrow" viewBox="0 0 8 8" refX="6" refY="4" markerWidth="8" markerHeight="8" markerUnits="userSpaceOnUse" orient="auto">
      <path d="M1 1 L6 4 L1 7" fill="none" stroke="${p.line}" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round"/>
    </marker>
    <filter id="shadow" x="-10%" y="-20%" width="120%" height="145%">
      <feGaussianBlur in="SourceAlpha" stdDeviation="3" result="blur"/>
      <feOffset in="blur" dx="0" dy="3" result="offset-blur"/>
      <feFlood flood-color="${p.shadow}" flood-opacity="0.055" result="shadow-color"/>
      <feComposite in="shadow-color" in2="offset-blur" operator="in" result="card-shadow"/>
      <feMerge><feMergeNode in="card-shadow"/><feMergeNode in="SourceGraphic"/></feMerge>
    </filter>
    <style>
      :root { ${paletteRules} }
      @media (prefers-color-scheme: dark) { :root { ${darkPaletteRules} } }
      text { font-family: Inter, "Helvetica Neue", Arial, sans-serif; }
      .card { fill: ${p.surface}; stroke: ${p.border}; stroke-width: 1.2; }
      .label { fill: ${p.ink}; font-weight: 500; letter-spacing: -0.4px; }
      .subtitle { fill: ${p.secondary}; font-size: ${subtitleSize}px; }
      .edge { fill: none; stroke: ${p.line}; stroke-width: 1.8; stroke-linecap: round; stroke-linejoin: round; marker-end: url(#arrow); }
      .edge-label { fill: ${p.secondary}; font-size: 16px; }
    </style>
  </defs>`;
}

// A cover illustration: layered firmware above a generic embedded board.
function cover(p) {
  const plane = y => `matrix(.866 .5 -.866 .5 380 ${y})`;
  const pins = Array.from({ length: 12 }, (_, i) => {
    const x = -182 + i * 32;
    return `<rect x="${x}" y="-146" width="12" height="19" rx="3"/>
    <rect x="${x}" y="127" width="12" height="19" rx="3"/>`;
  }).join('\n    ');
  const chipPins = Array.from({ length: 6 }, (_, i) => {
    const y = -50 + i * 18;
    return `<rect x="-82" y="${y}" width="14" height="7" rx="2"/>
    <rect x="68" y="${y}" width="14" height="7" rx="2"/>`;
  }).join('\n    ');

  return `<svg xmlns="http://www.w3.org/2000/svg" width="760" height="620" viewBox="0 0 760 620" role="img" aria-labelledby="title description">
  <title id="title">Embedded firmware cover illustration</title>
  <desc id="description">Two stylized software layers float above a microcontroller circuit board. The illustration uses NXRS's blue and orange accents.</desc>
  <defs>
    <style>
      :root { ${paletteRules} }
      @media (prefers-color-scheme: dark) { :root { ${darkPaletteRules} } }
    </style>
    <radialGradient id="ambient">
      <stop stop-color="${p.blue}" stop-opacity=".19"/>
      <stop offset="1" stop-color="${p.blue}" stop-opacity="0"/>
    </radialGradient>
    <linearGradient id="surface" x2="1" y2="1">
      <stop stop-color="${p.surface}"/>
      <stop offset="1" stop-color="${p.group}"/>
    </linearGradient>
  </defs>

  <ellipse cx="380" cy="344" rx="378" ry="276" fill="url(#ambient)"/>
  <ellipse cx="380" cy="562" rx="240" ry="32" fill="${p.shadow}" opacity=".10"/>

  <!-- Embedded board, drawn as an isometric substrate with a visible edge. -->
  <path d="M62 342 L429 554 L698 399 V414 L429 569 L62 357 Z" fill="${p.groupBorder}" stroke="${p.line}" stroke-width="2" stroke-linejoin="round"/>
  <g transform="${plane(370)}">
    <rect x="-212" y="-155" width="424" height="310" rx="22" fill="url(#surface)" stroke="${p.line}" stroke-width="2"/>
    <rect x="-200" y="-143" width="400" height="286" rx="17" fill="none" stroke="${p.groupBorder}" stroke-width="1.5"/>
    <g fill="${p.orange}" opacity=".86">
    ${pins}
    </g>
    <g fill="none" stroke="${p.blue}" stroke-width="3" stroke-linejoin="round" stroke-linecap="round">
      <path d="M-82 -48 H-112 V-90 H-176 M-82 -30 H-136 V-64 H-188 M-82 2 H-156 V28 H-190 M-82 40 H-116 V92 H-170"/>
      <path d="M82 -48 H112 V-98 H172 M82 -12 H134 V-52 H184 M82 24 H152 V56 H186 M82 42 H112 V94 H172"/>
      <path d="M-38 -58 V-94 H-54 V-127 M0 -58 V-127 M38 -58 V-94 H54 V-127 M-38 58 V100 H-54 V127 M0 58 V127 M38 58 V100 H54 V127"/>
    </g>
    <g fill="${p.groupBorder}" stroke="${p.line}" stroke-width="1.5">
      <rect x="-187" y="-31" width="31" height="24" rx="5"/>
      <rect x="156" y="-31" width="31" height="24" rx="5"/>
      <rect x="-188" y="61" width="34" height="23" rx="5"/>
      <rect x="151" y="-84" width="37" height="22" rx="5"/>
    </g>
    <g fill="${p.line}">
    ${chipPins}
    </g>
    <rect x="-69" y="-58" width="138" height="116" rx="10" fill="${p.groupBorder}" stroke="${p.line}" stroke-width="2"/>
    <rect x="-49" y="-38" width="98" height="76" rx="7" fill="${p.blue}" opacity=".32"/>
    <circle cx="-52" cy="-41" r="4" fill="${p.orange}"/>
    <g fill="${p.surface}" stroke="${p.line}" stroke-width="2">
      <circle cx="-188" cy="-108" r="7"/>
      <circle cx="188" cy="108" r="7"/>
      <circle cx="-188" cy="108" r="7"/>
      <circle cx="188" cy="-108" r="7"/>
    </g>
  </g>

  <!-- The floating layers establish depth; their symbols are illustrative. -->
  <g fill="none" stroke="${p.blue}" stroke-width="1.8" stroke-dasharray="5 9" opacity=".68">
    <path d="M226 116 V347 M534 134 V394 M396 214 V459 M358 36 V238"/>
  </g>

  <g transform="${plane(264)}">
    <rect x="-110" y="-85" width="220" height="170" rx="17" fill="${p.groupBorder}" stroke="${p.line}" stroke-width="2"/>
  </g>
  <g transform="${plane(249)}">
    <rect x="-110" y="-85" width="220" height="170" rx="17" fill="url(#surface)" stroke="${p.blue}" stroke-width="2.5"/>
    <rect x="-110" y="-85" width="220" height="170" rx="17" fill="${p.blue}" opacity=".11"/>
    <rect x="-85" y="-60" width="170" height="120" rx="11" fill="none" stroke="${p.blue}" stroke-width="1.4" opacity=".40"/>
    <g fill="none" stroke="${p.blue}" stroke-width="7" stroke-linecap="round">
      <path d="M-52 -34 H52 M-52 0 H52 M-52 34 H52"/>
    </g>
    <g fill="${p.orange}">
      <circle cx="-20" cy="-34" r="9"/><circle cx="24" cy="0" r="9"/><circle cx="-8" cy="34" r="9"/>
    </g>
  </g>

  <g transform="${plane(140)}">
    <rect x="-98" y="-80" width="196" height="160" rx="16" fill="${p.groupBorder}" stroke="${p.line}" stroke-width="2"/>
  </g>
  <g transform="${plane(125)}">
    <rect x="-98" y="-80" width="196" height="160" rx="16" fill="url(#surface)" stroke="${p.orange}" stroke-width="2.5"/>
    <rect x="-98" y="-80" width="196" height="160" rx="16" fill="${p.orange}" opacity=".09"/>
    <rect x="-76" y="-58" width="152" height="116" rx="10" fill="none" stroke="${p.orange}" stroke-width="1.4" opacity=".38"/>
    <path d="M-27 -26 L-54 0 L-27 26 M27 -26 L54 0 L27 26 M11 -36 L-11 36" fill="none" stroke="${p.orange}" stroke-width="8" stroke-linecap="round" stroke-linejoin="round"/>
  </g>
</svg>
`;
}

function diagram(p) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="800" height="650" viewBox="0 0 800 650" role="img" aria-labelledby="title description">
  <title id="title">NXRS architecture</title>
  <desc id="description">Profiles select devices, resources and configuration at build time. Possible runtime calls connect Rust applications, services, capability HALs and chip drivers through their interfaces. Standard Rust APIs use the target operating system. Peripheral adapters use native device controls. The operating system and board support provide scheduling, I/O and device resources on the target hardware.</desc>
${definitions(p, 18)}

  <rect width="800" height="650" rx="18" fill="${p.canvas}"/>

  ${card({ id: 'P', x: 228, y: 20, w: 344, h: 80, title: 'Profiles and overlays', subtitle: 'Devices · resources · configuration', size: 22 })}
  ${edge('P', 'F', 'M400 100 V130', true)}
  <text x="414" y="120" class="edge-label">build-time selection</text>

  <g id="node-F">
    <rect x="20" y="132" width="760" height="126" rx="16" fill="${p.group}" stroke="${p.groupBorder}" stroke-width="1.2"/>
    <text x="40" y="161" class="label" font-size="21">Rust firmware components</text>
    ${card({ id: 'A', x: 38, y: 180, w: 166, h: 58, title: 'Application', size: 20 })}
    ${card({ id: 'S', x: 224, y: 180, w: 166, h: 58, title: 'Services', size: 20 })}
    ${card({ id: 'H', x: 410, y: 180, w: 166, h: 58, title: 'HALs', size: 20 })}
    ${card({ id: 'D', x: 596, y: 180, w: 166, h: 58, title: 'Chip drivers', size: 20 })}
    ${edge('A', 'S', 'M204 209 H222')}
    ${edge('S', 'H', 'M390 209 H408')}
    ${edge('H', 'D', 'M576 209 H594')}
  </g>

  ${edge('F', 'R', 'M194 258 V310')}
  <text x="208" y="289" class="edge-label">standard APIs</text>
  ${edge('F', 'W', 'M606 258 V310')}
  <text x="620" y="289" class="edge-label">device access</text>
  ${card({ id: 'R', x: 44, y: 312, w: 300, h: 84, title: 'Rust std', subtitle: 'Files · sockets · threads', accent: p.blue, size: 23 })}
  ${card({ id: 'W', x: 456, y: 312, w: 300, h: 84, title: 'Peripheral adapters', subtitle: 'Native device controls', accent: p.orange, size: 22 })}

  ${edge('R', 'N', 'M194 396 V456')}
  <text x="208" y="429" class="edge-label">Native OS APIs</text>
  ${edge('W', 'N', 'M606 396 V456')}
  ${card({ id: 'N', x: 116, y: 458, w: 568, h: 86, title: 'Target operating system', subtitle: 'Scheduler · I/O · device resources', size: 25 })}
  ${edge('N', 'M', 'M400 544 V582')}
  ${card({ id: 'M', x: 248, y: 584, w: 304, h: 48, title: 'Target hardware', size: 20 })}
</svg>
`;
}

function eventCommunication(p) {
  // The navigation demo uses FusionConfig::default(), with a 64-slot inbox.
  const capacity = 64;
  const slots = Array.from({ length: capacity }, (_, i) =>
    `<rect x="${110 + (i % 16) * 29}" y="${218 + Math.floor(i / 16) * 9}" width="25" height="6" rx="2" fill="${i < 4 ? p.blue : p.group}" stroke="${p.groupBorder}"/>`,
  ).join('\n    ');
  return `<svg xmlns="http://www.w3.org/2000/svg" width="680" height="644" viewBox="0 0 680 644" role="img" aria-labelledby="title description">
  <title id="title">Event-driven communication in the navigation demo</title>
  <desc id="description">The IMU HAL, GNSS HAL and application control send typed events to a bounded inbox with 64 slots reserved at setup. One Fusion worker owns one or two independent estimators. It waits at one receive point for input or a freshness deadline, handles the input or expiry, and returns to the same wait.</desc>
${definitions(p, 22)}

  <rect width="680" height="644" rx="24" fill="${p.canvas}"/>
  ${card({ id: 'imu', x: 24, y: 28, w: 192, h: 86, title: 'IMU HAL', subtitle: 'IMU samples', size: 27 })}
  ${card({ id: 'gnss', x: 244, y: 28, w: 192, h: 86, title: 'GNSS HAL', subtitle: 'GNSS fixes', size: 27 })}
  ${card({ id: 'control', x: 464, y: 28, w: 192, h: 86, title: 'App control', subtitle: 'Stop request', size: 27 })}
  ${edge('imu', 'inbox', 'M120 114 V140 H214 V164')}
  ${edge('gnss', 'inbox', 'M340 114 V164')}
  ${edge('control', 'inbox', 'M560 114 V140 H466 V164')}

  <g id="node-inbox">
    <rect x="96" y="166" width="488" height="124" rx="15" class="card" filter="url(#shadow)"/>
    <text x="340" y="205" text-anchor="middle" class="label" font-size="29">Bounded inbox</text>
    ${slots}
    <text x="340" y="280" text-anchor="middle" class="subtitle">${capacity} slots reserved at setup</text>
  </g>

  <g id="node-owner">
    <rect x="96" y="332" width="488" height="288" rx="21" fill="${p.group}" stroke="${p.groupBorder}" stroke-width="1.2"/>
    <text x="122" y="369" class="label" font-size="28">Fusion worker</text>
    <text x="558" y="369" text-anchor="end" class="subtitle">1–2 estimators</text>
    ${card({ id: 'wait', x: 166, y: 390, w: 348, h: 80, title: 'One wait point', subtitle: 'Input or freshness expiry', accent: p.blue, size: 28 })}
    ${card({ id: 'handle', x: 166, y: 514, w: 348, h: 80, title: 'Handle input or expiry', subtitle: 'Run to completion', accent: p.orange, size: 28 })}
    ${edge('wait', 'handle', 'M340 470 V512')}
    ${edge('handle', 'wait', 'M514 554 H549 Q557 554 557 546 V438 Q557 430 549 430 H516')}
  </g>
  ${edge('inbox', 'wait', 'M340 290 V388')}
</svg>
`;
}

// Reader-guide figures use the overview's palette, rounded cards and connectors.
// The nominal width is the guide's reading width, so labels stay readable inline.
const xml = value => String(value).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');
function panel({ id, x, y, w, h = 88, title, lines = [], accent }) {
  const labelY = lines.length ? y + 32 : y + h / 2 + 7;
  return `<g id="node-${id}" data-panel="true">
    <rect x="${x}" y="${y}" width="${w}" height="${h}" rx="15" class="card" filter="url(#shadow)"/>
    ${accent ? `<rect x="${x + 15}" y="${y + 20}" width="4" height="${h - 40}" rx="2" fill="${accent}"/>` : ''}
    <text x="${x + w / 2}" y="${labelY}" text-anchor="middle" class="label" font-size="22">${xml(title)}</text>
    ${lines.map((line, i) => `<text x="${x + w / 2}" y="${y + 59 + i * 25}" text-anchor="middle" class="subtitle">${xml(line)}</text>`).join('\n    ')}
  </g>`;
}
function guideFigure(p, title, description, height, body, subtitleSize = 18, width = 800) {
  return `<svg xmlns="http://www.w3.org/2000/svg" width="${width}" height="${height}" viewBox="0 0 ${width} ${height}" role="img" aria-labelledby="title description">
  <title id="title">${xml(title)}</title>
  <desc id="description">${xml(description)}</desc>
${definitions(p, subtitleSize)}
  <rect width="${width}" height="${height}" rx="24" fill="${p.canvas}"/>
${body}
</svg>\n`;
}
const label = (x, y, text, anchor = 'middle') => `<text x="${x}" y="${y}" text-anchor="${anchor}" class="edge-label">${xml(text)}</text>`;
const group = (p, id, x, y, w, h, title) => `<g id="group-${id}"><rect x="${x}" y="${y}" width="${w}" height="${h}" rx="21" fill="${p.group}" stroke="${p.groupBorder}" stroke-width="1.2"/><text x="${x + 24}" y="${y + 35}" class="label" font-size="21">${xml(title)}</text></g>`;

function buildWorkflow(p) {
  return guideFigure(p, 'From source inputs to a NuttX firmware image',
    'An application manifest, a profile with ordered overlays, and pinned native sources enter the host build controller. It resolves configuration, prepares the compiler and native sources, asks Cargo for selected dependencies, prepares generated instances and native helpers, compiles and links, then checks the actual image and writes build records. Application behavior remains in handwritten Rust.', 756, `
  ${panel({ id: 'app', x: 24, y: 24, w: 236, title: 'Application', lines: ['Manifest · Rust source'], accent: p.blue })}
  ${panel({ id: 'profile', x: 282, y: 24, w: 236, title: 'Profile + overlays', lines: ['Board · resources'], accent: p.orange })}
  ${panel({ id: 'sources', x: 540, y: 24, w: 236, title: 'Pinned sources', lines: ['NuttX · Rust · patches'] })}
  ${edge('app', 'resolve', 'M142 112 V134 H276 V156', true)}
  ${edge('profile', 'resolve', 'M400 112 V156', true)}
  ${edge('sources', 'resolve', 'M658 112 V134 H524 V156', true)}
  ${panel({ id: 'resolve', x: 120, y: 158, w: 560, title: 'Resolve the build', lines: ['Entry settings · capability checks · configuration'] })}
  ${edge('resolve', 'prepare', 'M400 246 V284')}
  ${panel({ id: 'prepare', x: 120, y: 286, w: 560, h: 112, title: 'Prepare selected inputs', lines: ['Compiler and sources → Cargo dependency graph', 'Instances · native headers and helpers'], accent: p.blue })}
  ${edge('prepare', 'compile', 'M400 398 V436')}
  ${panel({ id: 'compile', x: 120, y: 438, w: 560, title: 'Compile and link', lines: ['Cargo builds Rust · NuttX builds the native image'] })}
  ${edge('compile', 'inspect', 'M400 526 V564')}
  ${panel({ id: 'inspect', x: 120, y: 566, w: 560, title: 'Inspect the actual outputs', lines: ['Effective configuration · ABI · symbols · image hashes'], accent: p.orange })}
  ${edge('inspect', 'image', 'M276 654 V676 H210 V694')}
  ${edge('inspect', 'records', 'M524 654 V676 H590 V694')}
  ${panel({ id: 'image', x: 24, y: 696, w: 372, h: 40, title: 'Firmware image' })}
  ${panel({ id: 'records', x: 420, y: 696, w: 356, h: 40, title: 'Build records + receipts' })}
`);
}

function profileComposition(p) {
  return guideFigure(p, 'Profiles bind resources, devices and logical names',
    'A base profile and ordered overlays resolve into resources, physical devices, and aliases. Shared tooling derives native configuration from resource bindings and generates canonical device instances and alias accessors. NuttX registers the resources. Multiple aliases borrow the same device identity instead of allocating another device. The figure describes composition; application behavior is separate.', 664, `
  ${panel({ id: 'profile', x: 160, y: 24, w: 480, title: 'Base profile + ordered overlays', lines: ['Resolve and validate at build time'] })}
  ${group(p, 'declarations', 24, 160, 752, 182, 'Resolved composition')}
  ${panel({ id: 'resource', x: 44, y: 220, w: 218, title: 'Resource', lines: ['Bus · endpoint · pins'] })}
  ${panel({ id: 'device', x: 290, y: 220, w: 218, title: 'Device', lines: ['Part · bus · address'], accent: p.blue })}
  ${panel({ id: 'alias', x: 536, y: 220, w: 218, title: 'Alias', lines: ['Logical product name'] })}
  ${edge('profile', 'declarations', 'M400 112 V158', true)}
  ${edge('device', 'resource', 'M290 264 H264')}
  ${edge('alias', 'device', 'M536 264 H510')}
  ${edge('resource', 'bsp', 'M153 308 V426', true)}
  ${edge('device', 'instance', 'M399 308 V426', true)}
  ${edge('alias', 'accessor', 'M645 308 V426', true)}
  ${label(169, 388, 'Native settings', 'start')}
  ${label(415, 388, 'Generated identity', 'start')}
  ${label(661, 388, 'Generated name', 'start')}
  ${panel({ id: 'bsp', x: 44, y: 428, w: 218, h: 112, title: 'NuttX BSP', lines: ['Initializes hardware', 'Registers resources'] })}
  ${panel({ id: 'instance', x: 290, y: 428, w: 218, h: 112, title: 'Device instance', lines: ['One opaque object', 'Exclusive acquisition'], accent: p.blue })}
  ${panel({ id: 'accessor', x: 536, y: 428, w: 218, h: 112, title: 'Alias accessor', lines: ['Borrows the same', 'device instance'] })}
  ${edge('accessor', 'instance', 'M536 484 H510')}
  ${label(400, 586, 'Dashed: build-time configuration. Solid: refers to.')}
  ${label(400, 616, 'One driver can serve multiple independently configured devices.')}
`);
}

function imuProfileOwnership(p) {
  return guideFigure(p, 'IMU module ownership and profile selection',
    'The application owns its event inbox and session handle and opens the primary IMU through the generated device bindings. The profile and ordered overlays select the chip, bus and wake source at build time. The profile resolver uses the BSP resource mapping to derive both the typed Rust endpoint bindings and native Kconfig requirements. The NuttX build combines these requirements and explicit profile settings with the board defconfig, runs olddefconfig, checks the effective configuration and compiles the selected upper halves. The generated device bindings create the typed static HAL instance. During acquisition, the HAL owns the active device, worker, exclusive lease and cancellation pipe. The selected BMI270 or LSM6DSO driver owns its bus adapter and uses the injected delay. The I2C or SPI resource adapter owns its NuttX file descriptor. The I2C character driver receives I2CIOC_TRANSFER and dispatches to an i2c_master_s transfer callback. The SPI character driver receives SPIIOC_TRANSFER and drives a spi_dev_s through lock, select and exchange callbacks. For this demo both lower halves call the fixture sensor register and FIFO model. The HAL owns either the BMI270 GPIO interrupt handle, backed by the fixture edge, or the LSM6DSO periodic deadline, backed by an OS timed wait. Each image selects one combination. Physical boards register their controller lower halves and configure pins.', 1440, `
  ${panel({ id: 'app', x: 24, y: 20, w: 352, h: 104, title: 'Application', lines: ['Owns inbox · session handle', 'Requests settings + sink'], accent: p.blue })}
  ${panel({ id: 'profile', x: 424, y: 20, w: 352, h: 104, title: 'Profile + overlay', lines: ['Compatible · bus binding · wake', 'Kconfig values & requirements'], accent: p.orange })}
  ${edge('profile', 'resolve', 'M600 124 V158', true)}
  ${panel({ id: 'resolve', x: 424, y: 160, w: 352, h: 104, title: 'Resolved profile', lines: ['BSP resource mapping', 'Typed endpoints + Kconfig'] })}
  ${edge('app', 'catalogue', 'M200 124 V312')}
  ${label(216, 200, 'Named device', 'start')}
  ${edge('resolve', 'catalogue', 'M510 264 V290 H320 V312', true)}
  ${label(420, 283, 'Rust bindings')}
  ${edge('resolve', 'native-config', 'M680 264 V312', true)}
  ${panel({ id: 'catalogue', x: 24, y: 314, w: 352, h: 104, title: 'Generated device bindings', lines: ['device::imu()', 'static Instance<S, R>'] })}
  ${panel({ id: 'native-config', x: 424, y: 314, w: 352, h: 132, title: 'NuttX configuration', lines: ['Board defconfig + profile settings', 'olddefconfig → checked .config', 'Compile selected native drivers'] })}
  ${edge('catalogue', 'hal', 'M200 418 V478')}
  ${label(216, 452, 'open()', 'start')}
  ${edge('native-config', 'nuttx', 'M776 380 H788 V954 H778', true)}

  ${group(p, 'hal', 24, 480, 752, 419, 'IMU HAL (hal/imu) · active acquisition')}
  ${panel({ id: 'session', x: 48, y: 529, w: 704, title: 'Instance + session', lines: ['Active device · lease · worker · cancel pipe · sink'], accent: p.blue })}
  ${edge('session', 'chip', 'M219 617 V647')}
  ${edge('session', 'wake', 'M581 617 V647')}
  ${panel({ id: 'chip', x: 48, y: 649, w: 342, h: 104, title: 'Selected chip driver', lines: ['driver/bmi270 or driver/lsm6dso', 'Uses injected shared/delay'] })}
  ${panel({ id: 'wake', x: 410, y: 649, w: 342, h: 104, title: 'Selected wake source', lines: ['BMI270: GPIO IRQ handle', 'LSM6DSO: periodic deadline'] })}
  ${edge('chip', 'bus', 'M219 753 V783')}
  ${label(235, 774, 'Owns', 'start')}
  ${panel({ id: 'bus', x: 48, y: 785, w: 342, h: 100, title: 'Selected bus adapter', lines: ['driver/i2c or driver/spi', 'Owns File · bus Hz · SPI CS / mode'] })}
  ${edge('bus', 'i2c-upper', 'M219 885 V915 H156 V933')}
  ${edge('bus', 'spi-upper', 'M219 885 V915 H400 V933')}
  ${label(313, 909, 'I²C or SPI')}
  ${edge('wake', 'wake-upper', 'M581 753 V915 H644 V933')}

  ${group(p, 'nuttx', 24, 935, 752, 459, 'NuttX · selected upper and lower halves')}
  ${panel({ id: 'i2c-upper', x: 44, y: 985, w: 224, h: 129, title: 'I²C upper half', lines: ['CONFIG_I2C_DRIVER', '/dev/i2c0 · 400 kHz', 'I2CIOC_TRANSFER'] })}
  ${panel({ id: 'spi-upper', x: 288, y: 985, w: 224, h: 129, title: 'SPI upper half', lines: ['CONFIG_SPI_DRIVER', '/dev/spi2 · 4 MHz', 'SPIIOC_TRANSFER'] })}
  ${panel({ id: 'wake-upper', x: 532, y: 985, w: 224, h: 129, title: 'GPIO / timed wait', lines: ['CONFIG_DEV_GPIO', '/dev/gpio-sim-imu', 'or poll timeout'] })}
  ${edge('i2c-upper', 'i2c-lower', 'M156 1114 V1148')}
  ${edge('spi-upper', 'spi-lower', 'M400 1114 V1148')}
  ${edge('wake-upper', 'wake-lower', 'M644 1114 V1148')}
  ${panel({ id: 'i2c-lower', x: 44, y: 1150, w: 224, h: 104, title: 'I²C lower half', lines: ['Fixture: i2c_master_s', 'transfer()'], accent: p.orange })}
  ${panel({ id: 'spi-lower', x: 288, y: 1150, w: 224, h: 104, title: 'SPI lower half', lines: ['Fixture: spi_dev_s', 'lock/select/exchange'], accent: p.orange })}
  ${panel({ id: 'wake-lower', x: 532, y: 1150, w: 224, h: 104, title: 'Wake source', lines: ['Fixture GPIO edge', 'or NuttX timer'] })}
  ${edge('i2c-lower', 'sensor', 'M156 1254 V1288')}
  ${edge('spi-lower', 'sensor', 'M400 1254 V1288')}
  ${panel({ id: 'sensor', x: 44, y: 1290, w: 468, title: 'Selected sensor model', lines: ['Fixture: BMI270 or LSM6DSO registers and FIFO'] })}
  ${edge('sensor', 'wake-lower', 'M512 1334 H644 V1256')}
  ${label(578, 1322, 'BMI270 IRQ', 'middle')}
  ${label(400, 1421, 'Dashed: build-time selection. Solid: runtime access, ownership or signal.')}
`);
}

function trackerProduct(p) {
  return guideFigure(p, 'Motion Tracker profile and resource ownership',
    'The profile selects two BMI270 devices, a UBX receiver, touch, display, BLE and TLS. The resolved profile supplies generated Rust device bindings and validated NuttX configuration. Motion Tracker constructs independent sensor handles, fusion and telemetry endpoints, UI state and the communications worker. Its acquisition HALs own the sensor workers and device handles. The dashboard uses display and touch contracts. Communications uses the BLE and TLS providers, with the simulated controller on UART2. The browser firmware uses NuttX I2C and SPI character drivers with fixture lower halves, the FT5x06 native input driver, and physical UART register models connected to GNSS and H4 peers. Settings are stored on fixture RAM MTD.', 1180, `
  ${panel({id:'app',x:24,y:20,w:352,h:104,title:'Motion Tracker',lines:['Startup · UI state · joined shutdown'],accent:p.blue})}
  ${panel({id:'profile',x:424,y:20,w:352,h:104,title:'Profile + overlays',lines:['Devices · aliases · capabilities','Native Kconfig requirements'],accent:p.orange})}
  ${edge('profile','resolve','M600 124 V158',true)}
  ${panel({id:'resolve',x:424,y:160,w:352,h:104,title:'Resolved profile',lines:['BSP resource mapping','Device bindings + Kconfig']})}
  ${edge('app','bindings','M200 124 V302')}
  ${edge('resolve','bindings','M500 264 V284 H320 V302',true)}
  ${edge('resolve','config','M680 264 V302',true)}
  ${panel({id:'bindings',x:24,y:304,w:352,h:104,title:'Generated device bindings',lines:['Default IMU + named secondary','Named GNSS, display and touch']})}
  ${panel({id:'config',x:424,y:304,w:352,h:104,title:'NuttX configuration',lines:['Board defconfig + profile settings','olddefconfig → checked .config']})}
  ${edge('bindings','rust','M200 408 V446')}
  ${edge('config','nuttx','M776 356 H788 V844 H778',true)}
  ${group(p,'rust',24,448,752,348,'Rust application and reusable owners')}
  ${panel({id:'sensors',x:44,y:498,w:224,h:104,title:'Sensor streams',lines:['IMU / GNSS handles','Fusion inputs'],accent:p.blue})}
  ${panel({id:'dashboard',x:288,y:498,w:224,h:104,title:'Dashboard',lines:['Latest observations','UI and touch state']})}
  ${panel({id:'comms',x:532,y:498,w:224,h:104,title:'Communications',lines:['Telemetry capture','BLE / TLS worker']})}
  ${edge('sensors','sensor-hal','M156 602 V632')}
  ${edge('dashboard','ui-hal','M400 602 V632')}
  ${edge('comms','radio-hal','M644 602 V632')}
  ${panel({id:'sensor-hal',x:44,y:634,w:224,h:144,title:'IMU / GNSS HALs',lines:['Acquisition workers','BMI270 / UBX drivers','I²C / UART handles']})}
  ${panel({id:'ui-hal',x:288,y:634,w:224,h:144,title:'UI device HALs',lines:['Display · touch · settings','Device handles','Native input / output']})}
  ${panel({id:'radio-hal',x:532,y:634,w:224,h:144,title:'BLE / TLS librarys',lines:['GATT service','PSK TLS session','Native radio provider']})}
  ${edge('sensor-hal','sensor-os','M156 778 V818')}
  ${edge('ui-hal','ui-os','M400 778 V818')}
  ${edge('radio-hal','radio-os','M644 778 V818')}
  ${group(p,'nuttx',24,820,752,312,'NuttX · native interfaces and fixture resources')}
  ${panel({id:'sensor-os',x:44,y:870,w:224,h:104,title:'I²C and UART1',lines:['/dev/i2c0 · /dev/ttyS1','I2CIOC_TRANSFER']})}
  ${panel({id:'ui-os',x:288,y:870,w:224,h:104,title:'Touch and SPI',lines:['/dev/input0 · /dev/spi2','FT5x06 / SPI driver']})}
  ${panel({id:'radio-os',x:532,y:870,w:224,h:104,title:'H4 controller',lines:['/dev/ttyS2 · UART2','Native H4 UART shim']})}
  ${edge('sensor-os','models','M156 974 V1002')}
  ${edge('ui-os','panel','M400 974 V1002')}
  ${edge('radio-os','peer','M644 974 V1002')}
  ${panel({id:'models',x:44,y:1004,w:224,h:104,title:'Sensor models',lines:['BMI270 ×2 · AXP2101','UBX GNSS peer'],accent:p.orange})}
  ${panel({id:'panel',x:288,y:1004,w:224,h:104,title:'Board models',lines:['FT6336 · LCD pixels','RAM MTD'],accent:p.orange})}
  ${panel({id:'peer',x:532,y:1004,w:224,h:104,title:'Browser BLE peer',lines:['HCI H4 controller','Authenticated client'],accent:p.orange})}
  ${label(400,1158,'Dashed: build-time selection. Solid: runtime resource access.')}
`);
}

function homeCamProduct(p) {
  return guideFigure(p, 'Home Cam capture and stream ownership across profiles',
    'The ESP32-S3 camera qualification profile chooses a compact software JPEG camera configuration and native TCP loopback; the physical WROOM profile chooses its camera controller, Wi-Fi and detector. Profile resolution supplies Rust camera settings and NuttX configuration. Home Cam LiveCamera owns the capture session and stream output. Capture owns its history and staging storage, and the media-stream service owns its outgoing frame. The browser firmware injects a borrowed YUYV recording at the Camera trait and the software encoder produces JPEG. The firmware streams that image over an actual NuttX TCP loopback socket to a test peer, which exposes the received bytes over UART to the browser. On hardware the camera HAL opens the video character device, whose native lower half owns sensor and DMA capture. Production output uses the TLS worker and TCP over the native Wi-Fi station; optional detection receives an independent bounded copy. The browser preview covers only the capture and cleartext loopback qualification path.', 1260, `
  ${panel({id:'profile',x:424,y:20,w:352,h:104,title:'Profile + overlays',lines:['Camera format · codec · capabilities','Native Kconfig requirements'],accent:p.orange})}
  ${panel({id:'app',x:24,y:20,w:352,h:104,title:'Home Cam core',lines:['LiveCamera · capture + output','Starts, polls and stops owners'],accent:p.blue})}
  ${edge('profile','resolve','M600 124 V158',true)}
  ${panel({id:'resolve',x:424,y:160,w:352,h:104,title:'Resolved profile',lines:['Camera binding + dimensions','Native resource configuration']})}
  ${edge('app','settings','M200 124 V302')}
  ${edge('resolve','settings','M500 264 V284 H320 V302',true)}
  ${edge('resolve','config','M680 264 V302',true)}
  ${panel({id:'settings',x:24,y:304,w:352,h:104,title:'Rust build inputs',lines:['STREAM_BUDGET · camera provider','Selected codec implementation']})}
  ${panel({id:'config',x:424,y:304,w:352,h:104,title:'NuttX configuration',lines:['Board defconfig + profile settings','olddefconfig → checked .config']})}
  ${edge('settings','runtime','M200 408 V446')}
  ${edge('config','fixture','M776 356 H796 V742 H778',true)}
  ${edge('config','physical','M776 356 H796 V978 H778',true)}
  ${group(p,'runtime',24,448,752,246,'Shared Rust pipeline')}
  ${panel({id:'capture',x:44,y:498,w:344,h:144,title:'Camera HAL',lines:['CaptureSession','History + capture staging','Selected camera + JPEG codec'],accent:p.blue})}
  ${panel({id:'stream',x:412,y:498,w:344,h:144,title:'Media stream',lines:['MJPEG server','Outgoing frame buffer','std::net socket'],accent:p.blue})}
  ${edge('capture','stream','M388 570 H410')}
  ${edge('capture','replay','M216 642 V710')}
  ${edge('stream','loopback','M584 642 V710')}
  ${group(p,'fixture',24,712,752,232,'Browser qualification · selected by the demo profile')}
  ${panel({id:'replay',x:44,y:762,w:344,h:104,title:'Borrowed raw recording',lines:['Replay implements Camera','Software YUYV → JPEG'],accent:p.orange})}
  ${panel({id:'loopback',x:412,y:762,w:344,h:104,title:'NuttX TCP loopback',lines:['CONFIG_NET_LOOPBACK','Test peer receives actual JPEGs'],accent:p.orange})}
  ${edge('loopback','browser','M584 866 V892')}
  ${label(584,916,'UART preview → browser')}
  ${group(p,'physical',24,956,752,252,'Physical Home Cam · board-selected providers')}
  ${panel({id:'video',x:44,y:1006,w:344,h:129,title:'NuttX video driver',lines:['/dev/video0 · VIDIOC_DQBUF','Sensor and capture DMA','Board-specific lower half']})}
  ${panel({id:'wifi',x:412,y:1006,w:344,h:129,title:'TLS / TCP over Wi-Fi',lines:['TLS output worker','NuttX networking + station','Native radio driver']})}
  ${edge('capture','video','M44 570 H12 V1070 H42')}
  ${edge('stream','wifi','M756 570 H782 V1070 H758')}
  ${label(400,1178,'Production can also admit the independent detector worker.')}
  ${label(400,1238,'Dashed: build-time selection. Solid: resource access and frame delivery.')}
`);
}

function trackerSoftware(p) {
  return guideFigure(p, 'Motion Tracker software communication',
    'The IMU and GNSS HAL acquisition workers publish latest observations and deliver typed events directly on their acquisition tasks. App-injected callbacks also offer ordered events to the navigation fusion inbox and measurements to the telemetry capture pool. The dashboard reads a snapshot, while the communications worker reads the second observation reader and drains ordered capture. Only fault and clock notices, touch events and link changes enter the app inbox. The app draws via the display HAL, and the communications worker uses the connectivity service and BLE and TLS librarys to exchange sensor data and map requests and responses.', 990, `
  ${group(p,'acquisition',24,20,752,194,'Acquisition tasks · HAL owns each device and worker')}
  ${panel({id:'imu-hal',x:44,y:70,w:344,h:129,title:'IMU HAL ×2',lines:['FIFO drain on IRQ or timer','Typed imu::Event','Publish latest sample'],accent:p.blue})}
  ${panel({id:'gnss-hal',x:412,y:70,w:344,h:129,title:'GNSS HAL',lines:['UART readiness · UBX parsing','Typed gnss::Event','Publish fixes and status'],accent:p.blue})}
  ${edge('imu-hal','fanout','M216 199 V256 H268 V276')}
  ${edge('gnss-hal','fanout','M584 199 V256 H532 V276')}
  ${panel({id:'fanout',x:160,y:278,w:480,h:84,title:'Publish and deliver typed events',lines:['Callbacks on the acquisition tasks']})}
  ${panel({id:'fusion-inbox',x:44,y:452,w:224,h:92,title:'Navigation',lines:['Bounded fusion inbox'],accent:p.orange})}
  ${panel({id:'latest',x:288,y:452,w:224,h:92,title:'Telemetry',lines:['Latest observations'],accent:p.orange})}
  ${panel({id:'capture',x:532,y:452,w:224,h:92,title:'Telemetry',lines:['Ordered capture pool'],accent:p.orange})}
  ${edge('fanout','fusion-inbox','M240 362 V384 H156 V450')}
  ${edge('fanout','latest','M400 362 V450')}
  ${edge('fanout','capture','M560 362 V384 H644 V450')}
  ${label(168,421,'try_send','start')}
  ${label(412,421,'publish','start')}
  ${label(656,421,'record','start')}
  ${panel({id:'fusion-worker',x:44,y:612,w:224,h:104,title:'Fusion worker',lines:['One computation task','Latest estimate → log'],accent:p.blue})}
  ${panel({id:'app',x:288,y:612,w:224,h:142,title:'Application loop',lines:['32-slot event inbox','Dashboard and clock','Startup / shutdown'],accent:p.blue})}
  ${panel({id:'comms',x:532,y:612,w:224,h:142,title:'Communications',lines:['App-owned worker','Pairs and streams','Reads capture + state'],accent:p.blue})}
  ${edge('fusion-inbox','fusion-worker','M156 544 V610')}
  ${edge('latest','app','M376 544 V610')}
  ${edge('latest','comms','M424 544 V580 H600 V610')}
  ${edge('capture','comms','M644 544 V610')}
  ${edge('fusion-worker','app','M268 660 H286')}
  ${edge('app','comms','M512 690 H530')}
  ${edge('comms','app','M532 722 H514')}
  ${panel({id:'ui-hal',x:288,y:822,w:224,h:104,title:'Display / touch HALs',lines:['Draw calls','Typed touch events']})}
  ${panel({id:'radio',x:532,y:822,w:224,h:104,title:'Connectivity service',lines:['BLE / TLS librarys','Sensor export ↔ maps']})}
  ${edge('app','ui-hal','M364 754 V820')}
  ${edge('ui-hal','app','M436 822 V756')}
  ${edge('comms','radio','M600 754 V820')}
  ${edge('radio','comms','M688 822 V756')}
  ${edge('fanout','app','M160 320 H12 V776 H278 V734 H286')}
  ${label(28,350,'Fault / clock','start')}
  ${label(28,369,'notices','start')}
  ${label(400,966,'App ↔ communications: pair / stop, link notices and map exchange.')}
`);
}

function trackerTelemetry(p, mobile = false) {
  // Keep the same two paths and vertical spacing at both reading widths.
  // Short phone labels give the figure a readable type size on narrow screens.
  const width = mobile ? 520 : 800;
  const x = mobile ? 20 : 44;
  const w = mobile ? 230 : 344;
  const right = width - x - w;
  const leftCenter = x + w / 2;
  const rightCenter = right + w / 2;
  const size = mobile ? 26 : 29;
  const lane = (id, side, y, title, subtitle, accent) => card({
    id, x: side === 'left' ? x : right, y, w, h: 86,
    title, subtitle, accent, size,
  });
  return guideFigure(p, 'Motion Tracker sensor and diagnostic telemetry',
    'IMU and GNSS acquisition tasks deliver typed measurements into navigation capture (44 KiB requested-heap ceiling) and latest observation storage. Rust and C tasks format diagnostics on their calling tasks and write to the 4,096-byte native NuttX RAMLOG ring, which overwrites its oldest bytes. The application communications worker encodes sensor batches and summaries, then admits a log read of at most 96 bytes per 100 milliseconds when telemetry allows it. The Protobuf LogChunk frame is at most 113 bytes. The existing publication paths send full-rate sensor batches to an authenticated BLE peer and JSON summaries to a TLS collector. Compatible peers can also receive binary logs; each log chunk goes to one selected destination. No additional log worker or queue is required.', 626, `
  ${lane('sensors','left',20,mobile?'IMU/GNSS tasks':'IMU and GNSS tasks',mobile?'Typed samples':'Typed measurements',p.blue)}
  ${lane('callers','right',20,mobile?'Rust / C tasks':'Rust and C tasks',mobile?'Formatted text':'Formatted syslog text',p.orange)}
  ${edge('sensors','capture',`M${leftCenter} 106 V128`)}
  ${edge('callers','ramlog',`M${rightCenter} 106 V128`)}
  ${lane('capture','left',130,mobile?'Sensor buffers':'Navigation buffers',mobile?'Capture ≤44 KiB':'Capture pool ≤44 KiB')}
  ${lane('ramlog','right',130,'NuttX RAMLOG',mobile?'4,096 B · overwrite':'4,096 B · overwrites oldest')}
  <g id="group-comms">
    <rect x="${mobile?8:24}" y="242" width="${width-2*(mobile?8:24)}" height="262" rx="21" fill="${p.group}" stroke="${p.groupBorder}" stroke-width="1.2"/>
    <text x="${width/2}" y="279" text-anchor="middle" class="label" font-size="${mobile?23:27}">${mobile?'Communications task':'App communications worker'}</text>
    ${lane('sensor-codec','left',298,mobile?'Navigation':'Navigation encoder','Protobuf / JSON',p.blue)}
    ${lane('log-codec','right',298,mobile?'Log Protobuf':'LogChunk Protobuf',mobile?'96 B → ≤113 B':'96 B → ≤113 B framed',p.orange)}
    ${edge('sensor-codec','admission',`M${leftCenter} 384 V408`)}
    ${edge('log-codec','admission',`M${rightCenter} 384 V408`)}
    ${card({id:'admission',x:mobile?58:136,y:410,w:mobile?404:528,h:78,title:'Ordered transmission',subtitle:'Sensor work first · logs ≤10/s',size})}
  </g>
  ${edge('capture','sensor-codec',`M${leftCenter} 216 V296`)}
  ${edge('ramlog','log-codec',`M${rightCenter} 216 V296`)}
  ${edge('admission','ble',`M${leftCenter} 488 V528`)}
  ${edge('admission','tls',`M${rightCenter} 488 V528`)}
  ${lane('ble','left',530,'BLE peer',mobile?'Full-rate · logs':'Full-rate sensors · logs')}
  ${lane('tls','right',530,'TLS collector','Summaries · logs')}
`, mobile ? 23 : 24, width);
}

function homeCamSoftware(p) {
  return guideFigure(p, 'Home Cam production software communication',
    'A camera HAL capture session supplies a borrowed frame and capture identity to the application-owned LiveCamera, which is polled by the runtime. The connectivity service supplies online state using the Wi-Fi HAL. The optional detection service session receives a borrowed input and offers a bounded owned copy to its independent inference worker, which calls the detector HAL synchronously. Results return to the session for freshness and confirmation policy; published observation metadata goes through LiveCamera to the output. A nonblocking handoff of a single owned JPEG and metadata is offered to the application TLS output worker. That worker drives the media-stream service and TLS library over TCP, with a gateway as the external receiver. The browser fixture uses the caller-polled stream service directly on a loopback socket.', 1060, `
  ${panel({id:'camera',x:44,y:24,w:344,h:129,title:'Camera HAL',lines:['CaptureSession · camera + codec','History and staging storage','Borrowed Frame with identity'],accent:p.blue})}
  ${panel({id:'wifi',x:412,y:24,w:344,h:104,title:'Wi-Fi HAL',lines:['Station control and state','Native radio provider'],accent:p.blue})}
  ${panel({id:'connectivity',x:412,y:166,w:344,h:104,title:'Connectivity service',lines:['Caller-polled network state','Online status and deadlines']})}
  ${edge('wifi','connectivity','M584 128 V164')}
  ${panel({id:'live',x:44,y:210,w:344,h:104,title:'Application · LiveCamera',lines:['Runtime polls capture and output','Owns lifecycle and recovery'],accent:p.blue})}
  ${edge('camera','live','M216 153 V208')}
  ${label(228,184,'Frame','start')}
  ${edge('connectivity','live','M412 250 H390')}
  ${panel({id:'handoff',x:44,y:372,w:344,h:129,title:'TLS output handoff',lines:['One owned JPEG + metadata','try_lock · send only when ready','Busy → keep latest capture'],accent:p.orange})}
  ${panel({id:'detection',x:412,y:372,w:344,h:129,title:'Person detection',lines:['Optional · caller-polled','Freshness and confirmation','Encodes observation metadata']})}
  ${edge('live','handoff','M216 314 V370')}
  ${edge('live','detection','M388 285 H584 V370')}
  ${edge('detection','live','M412 394 H400 V326 H350 V316')}
  ${label(596,310,'New frame','start')}
  ${label(596,329,'+ identity','start')}
  ${label(410,351,'Metadata','start')}
  ${label(225,349,'JPEG + metadata','start')}
  ${panel({id:'tls-worker',x:44,y:568,w:344,h:104,title:'TLS output worker',lines:['App-owned network task','Owns session and send progress'],accent:p.blue})}
  ${panel({id:'inference-worker',x:412,y:568,w:344,h:104,title:'Inference worker',lines:['Service-owned · one image','No backlog of frames'],accent:p.blue})}
  ${edge('handoff','tls-worker','M216 501 V566')}
  ${label(228,537,'Transfer + wake','start')}
  ${edge('detection','inference-worker','M520 501 V566')}
  ${edge('inference-worker','detection','M680 568 V503')}
  ${label(530,537,'Owned copy','start')}
  ${label(690,536,'Result','start')}
  ${panel({id:'stream',x:44,y:722,w:344,h:104,title:'Media stream',lines:['HTTP / MJPEG frame delivery','Outgoing buffer + metadata']})}
  ${panel({id:'detector',x:412,y:722,w:344,h:104,title:'Detector HAL',lines:['Synchronous inference call','Model and compute provider']})}
  ${edge('tls-worker','stream','M216 672 V720')}
  ${edge('inference-worker','detector','M584 672 V720')}
  ${panel({id:'tls',x:44,y:872,w:344,h:92,title:'TLS library',lines:['Encrypted TCP via std::net']})}
  ${edge('stream','tls','M216 826 V870')}
  ${panel({id:'gateway',x:412,y:872,w:344,h:92,title:'Gateway',lines:['External video + metadata receiver'],accent:p.orange})}
  ${edge('tls','gateway','M388 918 H410')}
  ${label(400,1010,'Production media path. The browser uses the plain loopback output.')}
  ${label(400,1034,'Copies and worker ownership isolate capture from the two consumers.')}
`);
}

function stackPaths(p) {
  const columns = [
    { id: 'rust', title: 'Rust path', x: 144, w: 230 },
    { id: 'native', title: 'Native call', x: 396, w: 178 },
    { id: 'nuttx', title: 'NuttX implementation', x: 596, w: 180 },
  ];
  const paths = [
    {
      id: 'network', name: 'Networking',
      rust: ['UdpSocket::send_to', 'std::net'],
      native: ['sendto', 'via libc'],
      nuttx: ['IP stack', '→ network driver'],
    },
    {
      id: 'uart', name: 'UART',
      rust: ['GNSS HAL → UBX', '→ File::read (std)'],
      native: ['read', 'via libc'],
      nuttx: ['UART endpoint', 'VFS → serial driver'],
    },
    {
      id: 'storage', name: 'Storage',
      rust: ['std::fs::File', 'Write::write_all'],
      native: ['write', 'via libc'],
      nuttx: ['File endpoint', 'VFS → filesystem', '→ backing storage'],
    },
    {
      id: 'imu', name: 'IMU', accent: p.orange,
      rust: ['IMU HAL → BMI270', '→ I²C resource adapter'],
      native: ['ioctl', 'I2CIOC_TRANSFER', 'private binding'],
      nuttx: ['I²C driver', '→ controller', '→ sensor'],
    },
    {
      id: 'led', name: 'LED', accent: p.orange,
      rust: ['led::Led::set', 'Selected LED HAL'],
      native: ['ioctl', 'ULEDIOC_SETLED', 'private binding'],
      nuttx: ['USERLED driver', '→ board LED'],
    },
    {
      id: 'threads', name: 'Threads',
      rust: ['Builder::spawn', 'JoinHandle::join'],
      native: ['POSIX threads', 'pthread_create', 'pthread_join'],
      nuttx: ['Thread lifecycle', 'Scheduler → worker', 'Join waits for exit'],
    },
  ];
  const headings = columns.map(({ title, x, w }) => label(x + w / 2, 33, title)).join('\n  ');
  const rows = paths.map((path, i) => {
    const y = 54 + i * 110;
    const h = 96;
    const center = y + h / 2;
    const nodes = columns.map(({ id, x, w }) => {
      const [title, ...lines] = path[id];
      return panel({ id: `${path.id}-${id}`, x, y, w, h, title, lines });
    });
    return `<text x="24" y="${center + 7}" class="label" font-size="21">${xml(path.name)}</text>
  ${edge(`${path.id}-rust`, `${path.id}-native`, `M374 ${center} H394`)}
  ${edge(`${path.id}-native`, `${path.id}-nuttx`, `M574 ${center} H594`)}
  ${nodes.join('\n  ')}
  <rect x="149" y="${center - 24}" width="4" height="48" rx="2" fill="${path.accent ?? p.blue}"/>`;
  }).join('\n\n  ');
  return guideFigure(p, 'Six call paths from Rust into NuttX',
    'Read each row from left to right. UDP send reaches the IP stack and network driver through sendto. The GNSS HAL and UBX driver read a Rust File, reaching the UART through read and the virtual filesystem. An ordinary file write reaches the filesystem and backing storage through write. The IMU HAL uses a BMI270 driver and an I²C adapter to issue a private ioctl to the I²C driver. The LED HAL uses a private ioctl to set a board LED through the NuttX USERLED driver. Rust thread creation and joining use pthread_create and pthread_join. NuttX schedules the worker, and join waits for it to exit.', 724, `
  ${label(24, 33, 'Operation', 'start')}
  ${headings}

  ${rows}
`);
}

function interfaceBoundaries(p) {
  return guideFigure(p, 'Application-facing interfaces and implementation boundaries',
    'The application constructs reusable services. Application and service code may call a capability HAL or use ordinary Rust standard-library APIs directly. A capability selects its provider below the portable interface. The provider may use a chip driver, a resource adapter, or standard-library operations. On an MCU these paths reach the NuttX operating system and BSP. Platform profiles select configuration without becoming a runtime layer.', 688, `
  ${group(p, 'portable', 24, 24, 752, 166, 'Portable application code')}
  ${panel({ id: 'app', x: 54, y: 90, w: 300, h: 68, title: 'Application main()' })}
  ${panel({ id: 'service', x: 444, y: 90, w: 300, h: 68, title: 'Reusable services' })}
  ${edge('app', 'service', 'M354 124 H442')}
  ${edge('portable', 'hal', 'M214 190 V252')}
  ${edge('portable', 'std', 'M600 190 V252')}
  ${label(232, 226, 'Subsystem behavior', 'start')}
  ${label(618, 226, 'Ordinary Rust APIs', 'start')}
  ${panel({ id: 'hal', x: 44, y: 254, w: 340, title: 'Capability HAL', lines: ['Types · errors · ownership contract'], accent: p.blue })}
  ${panel({ id: 'std', x: 444, y: 254, w: 312, title: 'Rust std', lines: ['Files · sockets · threads'], accent: p.orange })}
  ${edge('hal', 'provider', 'M214 342 V404')}
  ${panel({ id: 'provider', x: 44, y: 406, w: 340, title: 'Selected provider', lines: ['Acquisition · cleanup · native I/O'] })}
  ${panel({ id: 'driver', x: 444, y: 406, w: 312, title: 'Driver / resource adapter', lines: ['Device protocol · bus operations'] })}
  ${edge('provider', 'driver', 'M384 450 H442')}
  ${edge('provider', 'os', 'M214 494 V576')}
  ${edge('driver', 'os', 'M600 494 V576')}
  ${edge('std', 'os', 'M756 298 H778 V548 H692 V576')}
  ${panel({ id: 'os', x: 104, y: 578, w: 592, title: 'NuttX + BSP', lines: ['Scheduling · device registration · hardware'], accent: p.blue })}
`);
}

function ownerEventLoop(p) {
  const slots = Array.from({ length: 10 }, (_, i) => `<rect x="${225 + i * 36}" y="238" width="30" height="20" rx="4" fill="${i < 3 ? p.blue : p.group}" stroke="${p.groupBorder}"/>`).join('\n');
  return guideFigure(p, 'One owner, one bounded inbox, one wait point',
    'Commands and peer or I/O events enter one bounded inbox. A single owner waits for the next message or its next deadline, updates private state synchronously, and submits outputs with a declared capacity policy before returning to the wait. Interrupt notifications are deferred to task context before this path. A deadline may expire the wait without enqueuing another message.', 768, `
  ${panel({ id: 'commands', x: 44, y: 24, w: 328, title: 'Commands', lines: ['Application control'] })}
  ${panel({ id: 'events', x: 428, y: 24, w: 328, title: 'Peer and I/O events', lines: ['Delivered in task context'] })}
  ${edge('commands', 'inbox', 'M208 112 V140 H280 V166')}
  ${edge('events', 'inbox', 'M592 112 V140 H520 V166')}
  ${panel({ id: 'inbox', x: 160, y: 168, w: 480, h: 128, title: 'Bounded typed inbox', lines: ['Capacity and full-queue policy are explicit'] })}
  ${slots}
  ${group(p, 'owner', 64, 336, 672, 408, 'One owner · private mutable state')}
  ${panel({ id: 'wait', x: 132, y: 392, w: 520, title: 'Wait for an event or deadline', lines: ['recv() or recv_timeout()'], accent: p.blue })}
  ${panel({ id: 'handle', x: 132, y: 516, w: 520, title: 'Handle one event', lines: ['Synchronous, bounded state update'], accent: p.orange })}
  ${panel({ id: 'output', x: 176, y: 640, w: 432, h: 76, title: 'Submit outputs', lines: ['Apply the chosen delivery policy'] })}
  ${edge('inbox', 'wait', 'M400 296 V390')}
  ${edge('wait', 'handle', 'M400 480 V514')}
  ${edge('handle', 'output', 'M400 604 V638')}
  ${edge('output', 'wait', 'M608 678 H700 V436 H654')}
`);
}

function ownerLifecycle(p) {
  return guideFigure(p, 'Explicit startup and shutdown ownership',
    'Allocate bounded resources and construct the owners, then start producers. During operation the owner tracks accepted work. To stop, close admission, request cancellation, wake blocked waits and join the owners that successfully started. Release resources only after cleanup completes. A cleanup failure retains ownership and an observable error for the capability-specific retry or quarantine policy.', 836, `
  ${panel({ id: 'construct', x: 160, y: 24, w: 480, title: 'Construct bounded resources', lines: ['Inboxes · buffers · handles'] })}
  ${panel({ id: 'start', x: 160, y: 148, w: 480, title: 'Start producers and owners', lines: ['Track which components started'], accent: p.blue })}
  ${panel({ id: 'run', x: 160, y: 272, w: 480, title: 'Process accepted work', lines: ['Each owner maintains its state'] })}
  ${panel({ id: 'cancel', x: 160, y: 396, w: 480, title: 'Close admission and request stop', lines: ['Complete or cancel admitted work'], accent: p.orange })}
  ${panel({ id: 'join', x: 160, y: 520, w: 480, h: 112, title: 'Wake blocked waits and join', lines: ['Stop callbacks and resource access', 'Attempt every started owner’s cleanup'] })}
  ${edge('construct', 'start', 'M400 112 V146')}
  ${edge('start', 'run', 'M400 236 V270')}
  ${edge('run', 'cancel', 'M400 360 V394')}
  ${edge('cancel', 'join', 'M400 484 V518')}
  ${edge('join', 'release', 'M280 632 V664 H206 V702')}
  ${edge('join', 'retain', 'M520 632 V664 H594 V702')}
  ${label(224, 688, 'Cleanup completed', 'start')}
  ${label(612, 688, 'Cleanup failed', 'start')}
  ${panel({ id: 'release', x: 24, y: 704, w: 364, h: 108, title: 'Release resources', lines: ['No producer can access them', 'Shutdown is complete'], accent: p.blue })}
  ${panel({ id: 'retain', x: 412, y: 704, w: 364, h: 108, title: 'Retain ownership', lines: ['Keep the failure observable', 'Apply retry / quarantine policy'], accent: p.orange })}
`);
}

function logComposition(p) {
  return guideFigure(p, 'Connect a typed log source during application setup',
    'The application selects the sources, rates and destination routes, then constructs bounded endpoints. The producer handle moves into a capability while the consumer handle moves into the communications owner. Both refer to the reserved storage.', 394, `
  ${panel({ id: 'app', x: 40, y: 20, w: 480, title: 'Application setup', lines: ['Select sources, rates and routes'], accent: p.blue })}
  ${edge('app', 'channel', 'M280 108 V138')}
  ${panel({ id: 'channel', x: 40, y: 140, w: 480, title: 'Construct bounded endpoints', lines: ['Reserve storage and return both handles'] })}
  ${edge('channel', 'producer', 'M190 228 V248 H144 V268')}
  ${edge('channel', 'consumer', 'M370 228 V248 H416 V268')}
  ${panel({ id: 'producer', x: 14, y: 270, w: 260, h: 104, title: 'Producer handle', lines: ['Sink<T>', 'Move into capability'], accent: p.blue })}
  ${panel({ id: 'consumer', x: 286, y: 270, w: 260, h: 104, title: 'Consumer handle', lines: ['Source<T>', 'Move into comms owner'], accent: p.orange })}
`, 18, 560);
}

function logDataflow(p) {
  return guideFigure(p, 'Structured records and system logs share delivery',
    'A capability admits typed observations to a bounded source. Rust log and native syslog calls enter NuttX RAMLOG. The existing communications owner reads both sources and admits one frame into the generic telemetry stream. Connectivity supplies an admitted IP route and the receiver validates and archives both types at the gateway.', 690, `
  ${panel({ id: 'capability', x: 14, y: 20, w: 260, title: 'Capability', lines: ['sink.record(value)'], accent: p.blue })}
  ${panel({ id: 'diagnostics', x: 286, y: 20, w: 260, title: 'Any module', lines: ['log::info!() / syslog()'], accent: p.orange })}
  ${edge('capability', 'source', 'M144 108 V138')}
  ${edge('diagnostics', 'ramlog', 'M416 108 V138')}
  ${panel({ id: 'source', x: 14, y: 140, w: 260, title: 'Bounded source', lines: ['Inbox or capture pool'] })}
  ${panel({ id: 'ramlog', x: 286, y: 140, w: 260, title: 'NuttX RAMLOG', lines: ['Native byte ring'] })}
  ${group(p, 'communications', 14, 270, 532, 286, 'Existing communications owner')}
  ${edge('source', 'telemetry', 'M144 228 V248 H350 V320')}
  ${edge('ramlog', 'telemetry', 'M416 228 V248 H450 V320')}
  ${panel({ id: 'telemetry', x: 40, y: 322, w: 480, h: 112, title: 'Telemetry', lines: ['Encode Protobuf or read syslog bytes', 'One bounded frame · shared sequence'], accent: p.blue })}
  ${edge('telemetry', 'connectivity', 'M280 434 V464')}
  ${panel({ id: 'connectivity', x: 40, y: 466, w: 480, h: 80, title: 'Connectivity + TLS', lines: ['Admitted Wi-Fi or cellular route'] })}
  ${edge('connectivity', 'gateway', 'M280 546 V580')}
  ${panel({ id: 'gateway', x: 40, y: 582, w: 480, title: 'Gateway receiver', lines: ['Validate and archive both log types'], accent: p.orange })}
`, 18, 560);
}

function blinkyArchitecture(p) {
  return guideFigure(p, 'Blinky thread and device boundaries',
    'The LED worker owns the LED and sends ordered typed events through a six-slot inbox to the application thread, which waits for a queued LED event or its one-second deadline and dispatches both as typed events. Host selection binds the LED HAL to a mock. Native profiles bind the same API to NuttX USERLED, which uses the board configuration for the specific device.', 542, `
  ${panel({id:'worker',x:18,y:18,w:216,h:76,title:'LED worker',lines:['Owns LED · 4 KiB'],accent:p.blue})}
  ${panel({id:'inbox',x:286,y:18,w:216,h:76,title:'Bounded inbox',lines:['6 typed events'],accent:p.blue})}
  ${edge('worker','inbox','M234 56 H284')}
  ${edge('worker','hal','M126 94 V122')}
  ${edge('inbox','main','M394 94 V122')}
  ${panel({id:'hal',x:18,y:124,w:216,h:76,title:'LED HAL',lines:['open() · set()']})}
  ${panel({id:'main',x:286,y:124,w:216,h:76,title:'App event loop',lines:['LED or timer'],accent:p.blue})}
  ${panel({id:'selection',x:18,y:230,w:216,h:76,title:'Build selection',lines:['Mock or profile'],accent:p.orange})}
  ${edge('selection','hal','M126 230 V202',true)}
  ${edge('main','logging','M394 200 V228')}
  ${panel({id:'logging',x:286,y:230,w:216,h:76,title:'Logging service',lines:['Terminal sink']})}
  ${edge('hal','mock','M234 162 H260 V326 H126 V344')}
  ${edge('hal','native','M234 162 H260 V326 H394 V344')}
  ${panel({id:'mock',x:18,y:346,w:216,h:96,title:'Host mock',lines:['Simulated LED','Native OS']})}
  ${panel({id:'native',x:286,y:346,w:216,h:96,title:'NuttX USERLED',lines:['/dev/userleds','Board Kconfig + driver']})}
  ${edge('native','device','M394 442 V468')}
  ${card({id:'device',x:254,y:470,w:248,h:56,title:'QEMU / WROOM · Pico · CoreS3',size:16})}
  ${label(18,329,'Selected path','start')}
`, 17, 520);
}

function blinkyTiming(p) {
  const start = 128, step = 66, end = start + 6 * step;
  const ticks = Array.from({length:7}, (_, i) => start + i * step);
  return guideFigure(p, 'Nominal Blinky timing',
    'At nominal half-second intervals the worker alternates LED on and off, sending six events. The same blocking wait returns LED transitions or timer events at about one and two seconds. The worker ends after the last off interval and the application joins. This is a conceptual timeline, not a timing measurement.', 300, `
  ${ticks.map((x,i) => `<path d="M${x} 38 V268" stroke="${p.groupBorder}" stroke-dasharray="3 5"/><text x="${x}" y="26" text-anchor="middle" class="edge-label">${i/2} s</text>`).join('')}
  <text x="20" y="70" class="label" font-size="19">LED</text>
  <text x="115" y="55" text-anchor="end" class="edge-label">On</text>
  <text x="115" y="91" text-anchor="end" class="edge-label">Off</text>
  <path d="M${start} 52 ${ticks.slice(1).map((x,i) => `H${x}${i===5?'':` V${i%2===0?88:52}`}`).join(' ')}" fill="none" stroke="${p.blue}" stroke-width="4" stroke-linejoin="round"/>
  <text x="20" y="130" class="label" font-size="19">LED event</text>
  <path d="M${start} 124 H${end}" stroke="${p.groupBorder}" stroke-width="2"/>
  ${ticks.slice(0,6).map(x => `<circle cx="${x}" cy="124" r="5" fill="${p.blue}"/>`).join('')}
  <text x="20" y="190" class="label" font-size="17">Timer event</text>
  <path d="M${start} 184 H${end}" stroke="${p.groupBorder}" stroke-width="2"/>
  ${[ticks[2],ticks[4]].map(x => `<path d="M${x} 176 l8 8 -8 8 -8 -8Z" fill="${p.orange}"/>`).join('')}
  <text x="20" y="246" class="label" font-size="19">App thread</text>
  ${ticks.slice(0,6).map((x,i) => `<rect x="${x+12}" y="226" width="${step-20}" height="22" rx="4" fill="${p.groupBorder}"/><rect x="${x-4}" y="226" width="8" height="22" rx="2" fill="${p.blue}"/>`).join('')}
  ${[ticks[2],ticks[4]].map(x => `<rect x="${x+4}" y="226" width="7" height="22" rx="2" fill="${p.orange}"/>`).join('')}
  <rect x="${end-4}" y="226" width="8" height="22" rx="2" fill="${p.orange}"/>
  <text x="${start}" y="279" text-anchor="start" class="edge-label">Handle event</text>
  <text x="326" y="279" text-anchor="middle" class="edge-label">Blocking waits</text>
  <text x="${end}" y="279" text-anchor="end" class="edge-label">Join</text>
`, 17, 560);
}

function controllerCommand(p) {
  return guideFigure(p, 'Controller command completion and joined shutdown',
    'The application owns the only command sender. try_command attempts admission to an inbox with two waiting slots and returns a completion ticket when accepted. A single controller thread owns the LED and software-tracked state, handles each command synchronously, and sends one result to its ticket. Ticket.wait observes handling completion, not electrical readback. stop consumes the controller, drops its sole sender, drains accepted commands, requests the output off, and joins the worker. The returned Stopped object retains the output and final state even when the final off request fails. Synchronous Led.set has no cancellation or elapsed-time guarantee.', 944, `
  ${group(p, 'command', 24, 24, 752, 448, 'Follow one command to its result')}
  ${panel({ id: 'caller', x: 44, y: 88, w: 304, h: 112, title: 'Application caller', lines: ['Owns the sole sender', 'try_command(command)'] })}
  ${panel({ id: 'inbox', x: 452, y: 88, w: 304, h: 112, title: 'Bounded inbox', lines: ['2 waiting commands', 'Reject when full'], accent: p.blue })}
  ${panel({ id: 'ticket', x: 44, y: 288, w: 304, h: 112, title: 'Completion ticket', lines: ['Ticket::wait()', 'State or device error'], accent: p.blue })}
  ${panel({ id: 'owner', x: 452, y: 288, w: 304, h: 112, title: 'Controller owner', lines: ['One thread · state + LED', 'Led::set(...) or Status'], accent: p.orange })}
  ${edge('caller', 'inbox', 'M348 144 H450')}
  ${label(400, 126, 'try_send')}
  ${edge('inbox', 'owner', 'M604 200 V286')}
  ${label(620, 248, 'recv()', 'start')}
  ${edge('owner', 'ticket', 'M452 344 H350')}
  ${label(400, 326, 'reply')}
  ${edge('ticket', 'caller', 'M196 288 V202')}
  ${label(212, 248, 'wait returns', 'start')}
  ${label(400, 444, 'Status is software-tracked; it does not read the pin.')}

  ${group(p, 'shutdown', 24, 508, 752, 376, 'stop() consumes the controller')}
  ${panel({ id: 'close', x: 44, y: 568, w: 218, h: 112, title: 'Close admission', lines: ['Drop the sole sender', 'No stop message'], accent: p.orange })}
  ${panel({ id: 'drain', x: 290, y: 568, w: 218, h: 112, title: 'Drain the inbox', lines: ['Finish admitted work', 'Then recv() disconnects'] })}
  ${panel({ id: 'off', x: 536, y: 568, w: 218, h: 112, title: 'Request output off', lines: ['One final Led::set', 'Track its result'] })}
  ${edge('close', 'drain', 'M262 624 H288')}
  ${edge('drain', 'off', 'M508 624 H534')}
  ${panel({ id: 'joined', x: 132, y: 744, w: 536, h: 112, title: 'join() returns Stopped<L>', lines: ['Output ownership returns after the worker ends', 'An off failure keeps the output and its error'], accent: p.blue })}
  ${edge('off', 'joined', 'M645 680 V710 H400 V742')}
  ${label(400, 920, 'A synchronous Led::set call has no shutdown deadline.')}
`);
}

function pulseControllerCommand(p) {
  return guideFigure(p, 'Controller command completion and joined shutdown',
    'The application owns the persistent command sender. try_command attempts admission to an inbox with sixteen waiting slots and returns a completion ticket when accepted. Task-context pulse observations enter the same inbox through a weak callback sender. One controller thread owns the pulse session and command state, handles each command, and sends one result to its ticket. Ticket.wait observes handling completion, not electrical readback. Receipt and dispatch times describe task execution, not physical edge timestamps. stop drops persistent admission, drains accepted work, shuts down output and acquisition, and joins the owner. Cleanup failures remain visible in Stopped; native operations have no hard shutdown deadline.', 944, `
  ${group(p, 'command', 24, 24, 752, 448, 'Follow one command to its result')}
  ${panel({ id: 'caller', x: 44, y: 88, w: 304, h: 112, title: 'Application caller', lines: ['Owns persistent sender', 'try_command(command)'] })}
  ${panel({ id: 'inbox', x: 452, y: 88, w: 304, h: 112, title: 'Bounded inbox', lines: ['16 commands / observations', 'Reject when full'], accent: p.blue })}
  ${panel({ id: 'ticket', x: 44, y: 288, w: 304, h: 112, title: 'Completion ticket', lines: ['Ticket::wait()', 'Status or device error'], accent: p.blue })}
  ${panel({ id: 'owner', x: 452, y: 288, w: 304, h: 112, title: 'Controller owner', lines: ['State + pulse session', 'Commands + receipt statistics'], accent: p.orange })}
  ${edge('caller', 'inbox', 'M348 144 H450')}
  ${label(400, 126, 'try_send')}
  ${edge('inbox', 'owner', 'M604 200 V286')}
  ${label(620, 248, 'receive', 'start')}
  ${edge('owner', 'ticket', 'M452 344 H350')}
  ${label(400, 326, 'reply')}
  ${edge('ticket', 'caller', 'M196 288 V202')}
  ${label(212, 248, 'wait returns', 'start')}
  ${label(400, 444, 'Task-context observations use weak, nonblocking admission.')}

  ${group(p, 'shutdown', 24, 508, 752, 376, 'stop() consumes the controller')}
  ${panel({ id: 'close', x: 44, y: 568, w: 218, h: 112, title: 'Close admission', lines: ['Drop owned sender', 'No stop message'], accent: p.orange })}
  ${panel({ id: 'drain', x: 290, y: 568, w: 218, h: 112, title: 'Drain the inbox', lines: ['Finish admitted work', 'Observe disconnect'] })}
  ${panel({ id: 'off', x: 536, y: 568, w: 218, h: 112, title: 'Stop acquisition', lines: ['Output off · cancel', 'Join source worker'] })}
  ${edge('close', 'drain', 'M262 624 H288')}
  ${edge('drain', 'off', 'M508 624 H534')}
  ${panel({ id: 'joined', x: 132, y: 744, w: 536, h: 112, title: 'join() returns Stopped', lines: ['Owner ends after source shutdown is attempted', 'Retain final state, statistics and cleanup errors'], accent: p.blue })}
  ${edge('off', 'joined', 'M645 680 V710 H400 V742')}
  ${label(400, 920, 'Native operations must return for joined shutdown to finish.')}
`);
}

function navigationDataflow(p) {
  return guideFigure(p, 'Acquisition and service ownership in the navigation example',
    'IMU IRQ or HAL timer readiness wakes a HAL worker that drains the FIFO and produces typed samples. GNSS UART readiness wakes a HAL worker that reads and parses UBX into typed fixes. Each HAL sends ordered inputs to the fusion owner directly on its acquisition task. Optional stream control shares a bounded gate. Interrupts only notify acquisition.', 632, `
  ${panel({ id: 'imu-wake', x: 64, y: 24, w: 300, title: 'IMU readiness', lines: ['IRQ or HAL timer'] })}
  ${panel({ id: 'gnss-wake', x: 436, y: 24, w: 300, title: 'GNSS readiness', lines: ['UART readable'] })}
  ${panel({ id: 'imu-hal', x: 64, y: 172, w: 300, h: 112, title: 'IMU acquisition worker', lines: ['FIFO drain · typed Sample', 'Publish and stream control'], accent: p.blue })}
  ${panel({ id: 'gnss-hal', x: 436, y: 172, w: 300, h: 112, title: 'GNSS acquisition worker', lines: ['Read / UBX parse · typed Fix', 'Publish and stream control'], accent: p.blue })}
  ${edge('imu-wake', 'imu-hal', 'M214 112 V170')}
  ${edge('gnss-wake', 'gnss-hal', 'M586 112 V170')}
  ${label(400, 320, 'Direct acquisition callbacks')}
  ${panel({ id: 'fusion', x: 224, y: 376, w: 352, h: 100, title: 'FusionService', lines: ['One inbox · private state'], accent: p.orange })}
  ${edge('imu-hal', 'fusion', 'M214 284 V344 H312 V374')}
  ${edge('gnss-hal', 'fusion', 'M586 284 V344 H488 V374')}
  ${panel({ id: 'commands', x: 240, y: 532, w: 320, h: 76, title: 'Application commands', lines: ['Typed control inputs'] })}
  ${edge('commands', 'imu-hal', 'M240 570 H24 V228 H62')}
  ${edge('commands', 'gnss-hal', 'M560 570 H776 V228 H738')}
  ${edge('commands', 'fusion', 'M400 532 V478')}

`);
}

function serviceDependencies(p) {
  return guideFigure(p, 'Capability dependencies in portable service qualification',
    'The camera-support fixture uses the camera HAL capture session, a recording adapter and an injected packet output. Navigation services use IMU and GNSS contracts with build-selected providers.', 744, `
  ${group(p, 'test', 24, 24, 752, 392, 'Camera qualification fixture')}
  ${panel({ id: 'fixture', x: 188, y: 80, w: 424, h: 68, title: 'tests/camera-support' })}
  ${panel({ id: 'camera', x: 44, y: 204, w: 218, title: 'camera', lines: ['capture::Session'], accent: p.blue })}
  ${panel({ id: 'recording-service', x: 290, y: 204, w: 218, title: 'Recording adapter', lines: ['Camera test support'] })}
  ${panel({ id: 'telemetry-service', x: 536, y: 204, w: 218, title: 'Packet summary', lines: ['Camera test support'] })}
  ${panel({ id: 'storage', x: 290, y: 332, w: 218, h: 60, title: 'Media recording', accent: p.blue })}
  ${panel({ id: 'transport', x: 536, y: 332, w: 218, h: 60, title: 'std::net / fixture' })}
  ${edge('fixture', 'camera', 'M272 148 V174 H153 V202')}
  ${edge('fixture', 'recording-service', 'M400 148 V202')}
  ${edge('fixture', 'telemetry-service', 'M528 148 V174 H645 V202')}
  ${edge('recording-service', 'storage', 'M399 292 V330')}
  ${edge('telemetry-service', 'transport', 'M645 292 V330')}
  ${group(p, 'navigation', 24, 456, 752, 264, 'Navigation service dependencies')}
  ${panel({ id: 'navigation', x: 44, y: 516, w: 290, title: 'service/navigation', lines: ['Reusable behavior'] })}
  ${panel({ id: 'sensors', x: 412, y: 516, w: 342, title: 'imu / gnss', lines: ['Provider-independent contracts'], accent: p.blue })}
  ${edge('navigation', 'sensors', 'M334 560 H410')}
  ${panel({ id: 'provider', x: 412, y: 646, w: 342, h: 54, title: 'Build-selected providers' })}
  ${edge('sensors', 'provider', 'M583 604 V644')}
`);
}

function aoStress(p) {
  return guideFigure(p, 'Active-object stress traffic and ownership',
    'P configured producer threads send paced or bursty work to W worker active objects. Each worker has a bounded inbox, private state and one event/deadline wait. Workers send results to one collector with its own bounded inbox and state. Both transfer boundaries use nonblocking try_send with counted drop-newest overload. Counts and queue capacities are configured by the test.', 456, `
  ${group(p, 'producers', 24, 32, 220, 318, 'P producer threads')}
  ${panel({ id: 'producer', x: 44, y: 112, w: 180, h: 100, title: 'Traffic source', lines: ['Paced or bursty'] })}
  ${label(134, 270, 'Configured rate')}
  ${label(134, 298, 'and producer count')}
  ${group(p, 'workers', 294, 32, 220, 318, 'W worker owners')}
  ${panel({ id: 'worker', x: 314, y: 112, w: 180, h: 100, title: 'Bounded inbox', lines: ['One per worker'], accent: p.blue })}
  ${label(404, 270, 'Private state')}
  ${label(404, 298, 'Event / deadline wait')}
  ${group(p, 'collector', 564, 32, 212, 318, 'One collector')}
  ${panel({ id: 'collector', x: 580, y: 112, w: 180, h: 100, title: 'Bounded inbox', lines: ['Collected results'], accent: p.orange })}
  ${label(670, 270, 'Private state')}
  ${label(670, 298, 'Completion counts')}
  ${edge('producer', 'worker', 'M224 162 H312')}
  ${edge('worker', 'collector', 'M494 162 H578')}
  ${label(400, 394, 'Both boundaries: try_send · drop newest when full · count each rejection')}
  ${label(400, 424, 'Queue capacity is bounded separately for each worker and the collector.')}
`);
}

function cameraPipeline(p) {
  return guideFigure(p, 'Independent streaming and bounded inference paths',
    'Home-cam polls the camera HAL capture session. Its frames feed MJPEG streaming and a bounded inference worker. The worker invokes the detector HAL synchronously; Monitor turns results into typed state and events. The bounded copy separates inference lifetime from camera buffers, and an occupied worker rejects additional offers instead of queuing video frames.', 792, `
  ${panel({ id: 'camera-hal', x: 240, y: 24, w: 320, title: 'Home-cam', lines: ['Polls capture and consumers'] })}
  ${panel({ id: 'camera-service', x: 240, y: 150, w: 320, title: 'Camera HAL', lines: ['Capture session and frame history'], accent: p.blue })}
  ${edge('camera-hal', 'camera-service', 'M400 112 V148')}
  ${panel({ id: 'stream', x: 24, y: 302, w: 320, title: 'MJPEG service', lines: ['Streaming keeps progressing'] })}
  ${panel({ id: 'jpeg', x: 436, y: 302, w: 340, title: 'One owned JPEG', lines: ['Bounded copy; excess offers drop'], accent: p.orange })}
  ${edge('camera-service', 'stream', 'M320 238 V270 H184 V300')}
  ${edge('camera-service', 'jpeg', 'M480 238 V270 H606 V300')}
  ${panel({ id: 'worker', x: 436, y: 430, w: 340, title: 'Inference worker', lines: ['Owns the copied frame'] })}
  ${panel({ id: 'detector', x: 436, y: 558, w: 340, title: 'Detector HAL', lines: ['Synchronous model execution'] })}
  ${panel({ id: 'monitor', x: 24, y: 558, w: 320, title: 'Monitor', lines: ['Confirmation · freshness policy'], accent: p.blue })}
  ${panel({ id: 'events', x: 24, y: 686, w: 320, title: 'Typed state and events', lines: ['Application-visible results'] })}
  ${edge('jpeg', 'worker', 'M606 390 V428')}
  ${edge('worker', 'detector', 'M606 518 V556')}
  ${edge('detector', 'monitor', 'M436 602 H346')}
  ${edge('monitor', 'events', 'M184 646 V684')}
`);
}

function matterRoomToApp(p) {
  return guideFigure(p, 'From a room to an app',
    'The camera board runs Nxrs firmware. It sends video and person updates to the gateway computer. The gateway’s Matter bridge presents a camera and a room sensor. The Home Assistant server adds the device, opens the video session, and runs automations. The phone or browser receives live video directly from the bridge.', 810, `
  ${panel({ id: 'board', x: 24, y: 24, w: 752, h: 94, title: 'Camera board in the room',
    lines: ['Nxrs firmware captures video and detects people'], accent: p.blue })}
  ${group(p, 'host', 24, 171, 752, 315, 'Gateway computer')}
  ${edge('board', 'gateway', 'M298 118 V224')}
  ${label(314, 149, 'Video and person updates', 'start')}
  ${panel({ id: 'gateway', x: 52, y: 226, w: 492, h: 82, title: 'Nxrs gateway',
    lines: ['Shares live video and room occupancy'] })}
  ${edge('gateway', 'bridge', 'M298 308 V365')}
  ${label(314, 342, 'Camera feed and room status', 'start')}
  ${panel({ id: 'bridge', x: 52, y: 367, w: 492, h: 88, title: 'Matter bridge',
    lines: ['Presents a camera and a room occupancy sensor'], accent: p.blue })}
  ${edge('home-assistant', 'bridge', 'M298 538 V457')}
  ${label(314, 515, 'Pairing and camera commands', 'start')}
  ${panel({ id: 'home-assistant', x: 52, y: 538, w: 492, h: 88, title: 'Home Assistant server',
    lines: ['Adds the device, opens live view and runs rules'], accent: p.orange })}
  ${edge('bridge', 'app', 'M544 411 H669 V697')}
  ${label(655, 565, 'Live video', 'end')}
  ${label(655, 588, 'direct to app', 'end')}
  ${edge('home-assistant', 'app', 'M298 626 V697')}
  ${label(314, 664, 'Controls and room status', 'start')}
  ${panel({ id: 'app', x: 52, y: 699, w: 696, h: 87, title: 'Phone app or web dashboard',
    lines: ['See the live image and check whether the room is occupied'], accent: p.blue })}
`);
}

function matterArchitecture(p) {
  return guideFigure(p, 'Nxrs camera and Matter gateway',
    'The ESP32 sends one authenticated feed to gateway ingest. MediaMTX serves Nxrs viewers and a shared RTSP reader in the Matter bridge. Gateway control feeds a separate detection subscription. The bridge serves snapshots and occupancy through Matter commands, and streams WebRTC media directly to each receiver.', 970, `
  ${panel({ id: 'camera', x: 24, y: 24, w: 752, h: 100, title: 'ESP32 camera · Nxrs on NuttX',
    lines: ['Product profile → camera and detector HALs → home-cam'], accent: p.blue })}
  ${group(p, 'gateway', 24, 176, 752, 274, 'Nxrs gateway')}
  ${group(p, 'bridge', 24, 517, 502, 279, 'Matter bridge')}
  ${edge('camera', 'ingest', 'M400 124 V220')}
  ${label(416, 152, 'Authenticated camera feed', 'start')}
  ${panel({ id: 'ingest', x: 224, y: 222, w: 352, h: 80, title: 'Camera ingest',
    lines: ['Encodes H.264 and optional Opus'] })}
  ${edge('ingest', 'media', 'M313 302 V327 H203 V349')}
  ${label(186, 321, 'Encoded media')}
  ${edge('ingest', 'control', 'M487 302 V327 H597 V349')}
  ${label(632, 321, 'Validated detection')}
  ${panel({ id: 'media', x: 46, y: 351, w: 314, h: 80, title: 'RTSP publisher · MediaMTX',
    lines: ['One publication per camera'] })}
  ${panel({ id: 'control', x: 440, y: 351, w: 314, h: 80, title: 'Gateway control',
    lines: ['Catalogue · grants · detection SSE'] })}
  ${edge('media', 'reader', 'M146 431 V505 H204 V571')}
  ${label(158, 479, 'Scoped loopback RTSP', 'start')}
  ${edge('control', 'occupancy', 'M548 431 V496 H406 V571')}
  ${label(437, 479, 'Scoped loopback SSE')}
  ${edge('gateway', 'native', 'M662 450 V571')}
  ${panel({ id: 'native', x: 548, y: 573, w: 228, h: 112, title: 'Nxrs Home / API',
    lines: ['HTTPS API and WHEP', 'WebRTC media'] })}
  ${panel({ id: 'reader', x: 40, y: 573, w: 212, h: 80, title: 'Shared RTSP input',
    lines: ['H.264 and snapshots'] })}
  ${panel({ id: 'occupancy', x: 284, y: 573, w: 222, h: 80, title: 'Occupancy',
    lines: ['Freshness · reachability'] })}
  ${edge('reader', 'peer', 'M146 653 V684')}
  ${edge('reader', 'matter', 'M220 653 V673 H313 V684')}
  ${label(268, 667, 'JPEG')}
  ${edge('occupancy', 'matter', 'M406 653 V684')}
  ${panel({ id: 'peer', x: 40, y: 686, w: 212, h: 76, title: 'WebRTC per viewer' })}
  ${panel({ id: 'matter', x: 284, y: 686, w: 222, h: 100, title: 'Matter node',
    lines: ['0 Root · 1 Camera', '2 Aggregator · 3 Sensor'] })}
  ${edge('peer', 'receiver', 'M146 762 V847')}
  ${label(158, 829, 'Direct ICE and media', 'start')}
  ${edge('controller', 'matter', 'M395 849 V788')}
  ${label(408, 829, 'LAN discovery and control', 'start')}
  ${panel({ id: 'receiver', x: 40, y: 849, w: 212, h: 96, title: 'Video receiver',
    lines: ['Home Assistant or app'] })}
  ${panel({ id: 'controller', x: 284, y: 849, w: 222, h: 96, title: 'Matter controller',
    lines: ['Home Assistant or SDK'] })}
`);
}

function matterPlayback(p) {
  const lanes = [
    { id: 'receiver', x: 106, title: 'Video receiver' },
    { id: 'controller', x: 302, title: 'Matter controller' },
    { id: 'bridge', x: 498, title: 'Matter bridge' },
    { id: 'media', x: 694, title: 'Gateway media' },
  ];
  const messages = [
    [1, 2, 'Commission and discover endpoints'],
    [1, 2, 'Subscribe to occupancy and reachability'],
    [0, 1, 'Open with a WebRTC offer'],
    [1, 2, 'ProvideOffer on Camera'],
    [2, 3, 'Use the shared RTSP source'],
    [3, 2, 'H.264 access units', true],
    [2, 1, 'Session, SDP answer and ICE', true],
    [1, 0, 'SDP answer and ICE', true],
    [0, 2, 'Direct ICE negotiation'],
    [2, 0, 'Encrypted WebRTC media', true],
    [0, 1, 'Close the live view'],
    [1, 2, 'EndSession'],
    [2, 1, 'Release viewer session', true],
  ];
  return guideFigure(p, 'Matter camera playback session',
    'A Matter controller commissions the bridge, subscribes to occupancy, and passes the receiver’s WebRTC offer to the bridge. A shared RTSP stream supplies H.264. The receiver negotiates ICE and receives encrypted video directly from the bridge. Closing the live view sends EndSession through the controller.', 705, `
  ${lanes.map(({id, x, title}) => `
  <path d="M${x} 91 V680" stroke="${p.line}" stroke-width="1" stroke-dasharray="4 6"/>
  ${panel({ id, x: x - 90, y: 24, w: 180, h: 67, title })}`).join('\n')}
  ${messages.map(([from, to, text, dashed], i) => {
    const a = lanes[from], b = lanes[to], y = 133 + i * 44;
    return `  ${edge(a.id + '-' + i, b.id, `M${a.x} ${y} H${b.x}`, dashed)}
  ${label((a.x + b.x) / 2, y - 8, text)}`;
  }).join('\n')}
`);
}

function deviceAccess(p) {
  return guideFigure(p, 'Typed Rust access to NuttX device endpoints',
    'Portable code calls a capability contract. Its private NuttX provider uses Rust standard-library file operations for ordinary opens and data transfer. Controls that std cannot express use small private target-header ABI helpers. Both paths reach NuttX native operations and the registered VFS driver; NuttX owns lower-half hardware access. Ordinary networking instead uses qualified std::net socket operations.', 792, `
  ${panel({ id: 'api', x: 160, y: 24, w: 480, title: 'Portable capability API', lines: ['Typed operations · errors · lifecycle'], accent: p.blue })}
  ${panel({ id: 'provider', x: 160, y: 150, w: 480, title: 'Private NuttX provider', lines: ['Rust owns behavior and resource lifetime'] })}
  ${edge('api', 'provider', 'M400 112 V148')}
  ${panel({ id: 'std', x: 24, y: 302, w: 348, title: 'Rust std file I/O', lines: ['OpenOptions · Read · Write'], accent: p.blue })}
  ${panel({ id: 'ffi', x: 428, y: 302, w: 348, title: 'Private target ABI helper', lines: ['Device controls not expressed by std'], accent: p.orange })}
  ${edge('provider', 'std', 'M280 238 V270 H198 V300')}
  ${edge('provider', 'ffi', 'M520 238 V270 H602 V300')}
  ${panel({ id: 'native', x: 160, y: 454, w: 480, title: 'NuttX native operations', lines: ['open / read / write · ioctl'] })}
  ${edge('std', 'native', 'M198 390 V422 H280 V452')}
  ${edge('ffi', 'native', 'M602 390 V422 H520 V452')}
  ${panel({ id: 'vfs', x: 160, y: 580, w: 480, title: 'Registered VFS driver', lines: ['Device lookup · driver file operations'] })}
  ${edge('native', 'vfs', 'M400 542 V578')}
  ${panel({ id: 'hardware', x: 160, y: 706, w: 480, h: 60, title: 'NuttX lower-half / hardware' })}
  ${edge('vfs', 'hardware', 'M400 668 V704')}
`);
}

function priorityInboxes(p) {
  return guideFigure(p, 'Independent queue capacity with one selection point',
    'Lifecycle stop requests have a reserved bounded queue. Critical commands and terminal faults use an important queue. Ordinary HAL solutions and peer events use an ordinary queue. One owner selects across the queues and processes one event at a time. Separate capacity does not preempt a running handler or provide fairness without an explicit scheduling policy.', 514, `
  ${panel({ id: 'stop-source', x: 24, y: 24, w: 250, title: 'Lifecycle owner', lines: ['Stop requests'] })}
  ${panel({ id: 'important-source', x: 24, y: 170, w: 250, title: 'Critical events', lines: ['Commands · terminal faults'] })}
  ${panel({ id: 'ordinary-source', x: 24, y: 316, w: 250, title: 'Ordinary inputs', lines: ['HAL data · peer events'] })}
  ${panel({ id: 'stop', x: 314, y: 24, w: 212, title: 'Stop queue', lines: ['Reserved capacity'], accent: p.orange })}
  ${panel({ id: 'important', x: 314, y: 170, w: 212, title: 'Important queue', lines: ['Independent bound'] })}
  ${panel({ id: 'ordinary', x: 314, y: 316, w: 212, title: 'Ordinary queue', lines: ['Independent bound'], accent: p.blue })}
  ${panel({ id: 'select', x: 584, y: 170, w: 192, h: 114, title: 'One selection', lines: ['One owner', 'Bounded handlers'] })}
  ${edge('stop-source', 'stop', 'M274 68 H312')}
  ${edge('important-source', 'important', 'M274 214 H312')}
  ${edge('ordinary-source', 'ordinary', 'M274 360 H312')}
  ${edge('stop', 'select', 'M526 68 H554 V196 H582')}
  ${edge('important', 'select', 'M526 214 H582')}
  ${edge('ordinary', 'select', 'M526 360 H554 V258 H582')}
  ${label(400, 452, 'All producers of a class share its queue; each class has a separate bound.')}
  ${label(400, 484, 'Selection order, deadlines and fairness remain explicit owner policy.')}
`);
}

function acquisitionBoundary(p) {
  return guideFigure(p, 'Acquisition produces typed input for an application owner',
    'Device readiness wakes the HAL acquisition path, which waits, reads, parses and normalizes device data. Its narrow typed delivery endpoint admits data to the destination service queues. Commands and peer events enter those queues separately. One owner waits or selects and applies local processing policy. The endpoint runs in producer task context and never runs the receiving handler inline.', 654, `
  ${panel({ id: 'device', x: 24, y: 24, w: 340, title: 'Device readiness', lines: ['Qualified wake / cancellation'] })}
  ${panel({ id: 'hal', x: 24, y: 150, w: 340, h: 112, title: 'HAL acquisition', lines: ['Wait · read · parse · normalize', 'Own device resources'], accent: p.blue })}
  ${edge('device', 'hal', 'M194 112 V148')}
  ${panel({ id: 'sink', x: 24, y: 302, w: 340, title: 'Typed delivery endpoint', lines: ['Map and admit; never handle inline'] })}
  ${edge('hal', 'sink', 'M194 262 V300')}
  ${panel({ id: 'control', x: 436, y: 302, w: 340, title: 'Commands / peer events', lines: ['Independent producers'] })}
  ${panel({ id: 'queues', x: 160, y: 454, w: 480, title: 'Service queues', lines: ['Bounded admission · explicit full policy'] })}
  ${edge('sink', 'queues', 'M194 390 V422 H280 V452')}
  ${edge('control', 'queues', 'M606 390 V422 H520 V452')}
  ${panel({ id: 'owner', x: 160, y: 578, w: 480, h: 52, title: 'One wait / selection · local processing', accent: p.orange })}
  ${edge('queues', 'owner', 'M400 542 V576')}
`);
}


function queueDeadline(p) {
  return guideFigure(p, 'Queue capacity and the response deadline',
    'A queue that starts empty and cannot drain for 50 milliseconds needs nine slots for four burst and five regular arrivals. Each record contains 64 bytes of inline payload. The record arriving at the start misses its 20 millisecond deadline before draining resumes.', 286, `
  <text x="400" y="44" text-anchor="middle" class="label" font-size="27">Queue capacity and the response deadline</text>
  <rect x="112" y="78" width="576" height="66" rx="12" fill="${p.group}" stroke="${p.groupBorder}"/>
  <text x="400" y="119" text-anchor="middle" class="label" font-size="23">Consumer cannot drain</text>
  <path d="M112 144 H688 M112 140 V154 M688 140 V154" stroke="${p.line}" stroke-width="2" fill="none"/>
  <path d="M342.4 144 V155" stroke="${p.orange}" stroke-width="4"/>
  <text x="112" y="179" text-anchor="middle" class="subtitle">0 ms · pause starts</text>
  <text x="342.4" y="179" text-anchor="middle" class="label" font-size="20">20 ms · deadline</text>
  <text x="688" y="179" text-anchor="middle" class="subtitle">50 ms · draining resumes</text>
  ${panel({ id: 'slots', x: 136, y: 199, w: 528, h: 70, title: '9 slots hold the arrivals', lines: ['4 burst + 5 regular arrivals · 576 B of payload'], accent: p.blue })}
`);
}

function shutdownWaitCycle(p) {
  return guideFigure(p, 'Shutdown can wait on its own queue',
    'The consumer calls join and stops draining a full queue. The producer cannot exit until its blocking send completes. The send needs a free slot that only the joining consumer can make available.', 380, `
  <text x="400" y="44" text-anchor="middle" class="label" font-size="27">Shutdown can wait on its own queue</text>
  ${panel({ id: 'join', x: 130, y: 68, w: 480, h: 76, title: 'Consumer calls join', lines: ['The consumer stops draining the queue'], accent: p.orange })}
  ${panel({ id: 'send', x: 130, y: 176, w: 480, h: 76, title: 'Producer must exit', lines: ['Its send is blocked waiting for space'], accent: p.blue })}
  ${panel({ id: 'drain', x: 130, y: 284, w: 480, h: 76, title: 'Queue needs a free slot', lines: ['Only the consumer can drain it'] })}
  ${edge('join', 'send', 'M370 144 V174')}
  ${edge('send', 'drain', 'M370 252 V282')}
  ${edge('drain', 'join', 'M610 322 H680 V106 H612')}
  ${label(697, 210, 'waits', 'start')}
  ${label(697, 231, 'for join', 'start')}
`);
}

function latencyBoundaries(p) {
  return guideFigure(p, 'Measure the path that matters',
    'An event is acquired, admitted to a queue, received by a worker and processed into output. Channel delivery covers admission through receive; end-to-end response includes acquisition and useful processing. Widths and spacing are conceptual, not durations.', 640, `
  <text x="400" y="42" text-anchor="middle" class="label" font-size="26">Measure the path that matters</text>
  ${panel({ id: 'acquire', x: 240, y: 80, w: 320, title: 'Acquire and normalize', lines: ['Device readiness → typed event'] })}
  ${panel({ id: 'admit', x: 240, y: 206, w: 320, title: 'Offer to the inbox', lines: ['Queue admission / full policy'], accent: p.blue })}
  ${panel({ id: 'receive', x: 240, y: 332, w: 320, title: 'Worker receives', lines: ['Queue residence + scheduling'], accent: p.blue })}
  ${panel({ id: 'output', x: 240, y: 458, w: 320, title: 'Handle and output', lines: ['Useful work completes'], accent: p.orange })}
  ${edge('acquire', 'admit', 'M400 168 V204')}
  ${edge('admit', 'receive', 'M400 294 V330')}
  ${edge('receive', 'output', 'M400 420 V456')}
  <path d="M204 80 H180 V546 H204 M596 206 H620 V420 H596" fill="none" stroke="${p.line}" stroke-width="2"/>
  <text transform="translate(152 313) rotate(-90)" text-anchor="middle" class="label" font-size="22">End-to-end response</text>
  <text transform="translate(654 313) rotate(-90)" text-anchor="middle" class="label" font-size="22">Channel delivery</text>
  <text x="400" y="592" text-anchor="middle" class="subtitle">Elapsed time includes waiting and preemption.</text>
  <text x="400" y="618" text-anchor="middle" class="subtitle">CPU time counts execution; measure it separately.</text>
`);
}

function messageComparison(p) {
  const evidence = JSON.parse(readFileSync(new URL('../../tests/rtos-characterization/wroom-review-2026-11-17.json', import.meta.url), 'utf8'));
  const cases = [
    ['stream-p4-b16-q8', '16-byte messages'],
    ['stream-p4-b64-q8', '64-byte messages'],
  ];
  const arms = [['timing-std', 'NuttX std', p.blue], ['timing-zephyr', 'Zephyr native', p.orange]];
  const x = 230, scale = 500 / 100;
  const ticks = [0, 25, 50, 75, 100];
  const rows = cases.map(([key, title], groupIndex) => {
    const top = 126 + groupIndex * 140;
    return `<text x="30" y="${top}" class="label" font-size="22">${xml(title)}</text>\n`
      + arms.map(([build, name, color], i) => {
        const runs = evidence.timing.filter(run => run.case === key && run.build === build);
        if (runs.length !== 3 || new Set(runs.map(run => run.pass)).size !== 3 ||
            runs.some(run => !run.normal_loss_gate || !Number.isFinite(run.delivery_p99_us))) {
          throw new Error(`Missing or invalid comparison evidence: ${key} ${build}`);
        }
        const value = Math.max(...runs.map(run => run.delivery_p99_us));
        if (value <= 0 || value > 100) throw new Error(`Comparison value outside chart: ${value}`);
        const y = top + 22 + i * 36, width = value * scale;
        return `<text x="30" y="${y + 15}" class="subtitle">${name}</text>
  <rect x="${x}" y="${y}" width="${width.toFixed(2)}" height="20" rx="4" fill="${color}"/>
  <text x="${x + width + 9}" y="${y + 15}" class="subtitle">${value.toFixed(3)}</text>`;
      }).join('\n');
  }).join('\n');
  return guideFigure(p, 'WROOM stream delivery latency',
    'Maximum of three per-run delivery p99 values in microseconds; lower is better. Four producers, eight slots. 16-byte messages: NuttX std 50.375, Zephyr 52.000. 64-byte messages: NuttX std 85.438, Zephyr 85.313. One physical WROOM; nominal on-chip clock. November 17, 2026.', 480, `
  <text x="30" y="43" class="label" font-size="26">WROOM stream delivery p99</text>
  <text x="30" y="75" class="subtitle">Four producers · eight slots · lower is better</text>
  ${ticks.map(t => `<path d="M${x + t * scale} 146 V354" stroke="${p.border}" stroke-width="1"/>`).join('\n  ')}
  ${rows}
  ${ticks.map(t => `<text x="${x + t * scale}" y="390" text-anchor="middle" class="subtitle">${t}</text>`).join('\n  ')}
  <text x="480" y="423" text-anchor="middle" class="subtitle">Delivery latency (µs) · nominal on-chip clock</text>
  <text x="30" y="458" class="subtitle">Maximum per-run p99 across three boots; not a worst-case bound.</text>
`);
}

function emulationLevels(p) {
  const columns = [
    { id: 'cpu', x: 20, title: 'CPU instruction', layers: [
      ['App + services', p.blue], ['Capability HALs', p.blue],
      ['Chip + bus drivers', p.blue], ['NuttX kernel', p.blue],
      ['MCU + devices', p.orange],
    ] },
    { id: 'sim', x: 282, title: 'NuttX SIM', layers: [
      ['App + services', p.blue], ['Capability HALs', p.blue],
      ['Chip + bus drivers', p.blue], ['NuttX kernel', p.blue],
      ['SIM devices', p.orange],
    ] },
    { id: 'hal', x: 544, title: 'HAL-level fixture', layers: [
      ['App + services', p.blue], ['HAL mock / replay', p.orange],
      ['Selected runtime', p.blue],
    ] },
  ];
  return guideFigure(p, 'Where emulation enters the firmware stack',
    'The CPU instruction and NuttX SIM examples run the same application, service, HAL and driver logic with the NuttX kernel. CPU instruction emulation models the target processor and devices; SIM supplies device models through its host execution environment. A HAL-level fixture supplies typed capability inputs to the application and services on a selected host or target runtime. Individual resources may use different test boundaries.', 460, `
  ${columns.map(({ id, x, title, layers }) => `
    <text x="${x + 118}" y="40" text-anchor="middle" class="label" font-size="22">${title}</text>
    ${layers.map(([title, accent], i) => {
      const y = 58 + i * 72;
      const node = `${id}-${i}`;
      return `${panel({ id: node, x, y, w: 236, h: 56, title, accent })}
    ${i < layers.length - 1 ? edge(node, `${id}-${i+1}`, `M${x+118} ${y+56} V${y+70}`) : ''}`;
    }).join('\n')}
  `).join('\n')}
  <rect x="44" y="430" width="6" height="18" rx="3" fill="${p.blue}"/>
  ${label(60, 444, 'Production execution', 'start')}
  <rect x="430" y="430" width="6" height="18" rx="3" fill="${p.orange}"/>
  ${label(446, 444, 'Emulated device boundary', 'start')}
`);
}

function emulationModelReuse(p) {
  return guideFigure(p, 'Share device behavior across execution environments',
    'The same native fixture source is compiled into an instruction-emulated firmware image or a NuttX SIM image. Each execution environment has its own bridge to device memory and UART. The bridges carry data between the real kernel and shared browser peers for touch, display and the Bluetooth controller. The application and its HAL APIs remain the same.', 482, `
  ${panel({ id: 'models', x: 146, y: 20, w: 508, h: 82, title: 'Shared device fixture source', lines: ['I²C registers · SPI panel · settings'], accent: p.orange })}
  ${edge('models', 'cpu', 'M290 102 V126 H202 V148', true)}
  ${edge('models', 'sim', 'M510 102 V126 H598 V148', true)}
  ${panel({ id: 'cpu', x: 24, y: 150, w: 356, title: 'CPU emulator image', lines: ['NuttX + compiled fixture'], accent: p.blue })}
  ${panel({ id: 'sim', x: 420, y: 150, w: 356, title: 'NuttX SIM image', lines: ['NuttX + same fixture'], accent: p.blue })}
  ${edge('cpu', 'cpu-bridge', 'M202 238 V268')}
  ${edge('sim', 'sim-bridge', 'M598 238 V268')}
  ${panel({ id: 'cpu-bridge', x: 24, y: 270, w: 356, title: 'CPU emulator bridge', lines: ['Emulated memory · UART'] })}
  ${panel({ id: 'sim-bridge', x: 420, y: 270, w: 356, title: 'SIM host bridge', lines: ['Mailbox memory · RAM UART'] })}
  ${edge('cpu-bridge', 'peer', 'M202 358 V376 H290 V396')}
  ${edge('sim-bridge', 'peer', 'M598 358 V376 H510 V396')}
  ${panel({ id: 'peer', x: 146, y: 398, w: 508, h: 72, title: 'Shared browser peer', lines: ['H4 controller · TLS · panel · touch'], accent: p.orange })}
`);
}

const guideDiagrams = [
  ['nxrs-emulation-levels', emulationLevels],
  ['nxrs-emulation-model-reuse', emulationModelReuse],
  ['nxrs-queue-deadline', queueDeadline],
  ['nxrs-shutdown-wait-cycle', shutdownWaitCycle],
  ['nxrs-latency-boundaries', latencyBoundaries],
  ['nxrs-message-comparison', messageComparison],
  ['nxrs-build-workflow', buildWorkflow],
  ['nxrs-profile-composition', profileComposition],
  ['nxrs-imu-profile-ownership', imuProfileOwnership],
  ['nxrs-motion-tracker-product', trackerProduct],
  ['nxrs-home-cam-product', homeCamProduct],
  ['nxrs-motion-tracker-software', trackerSoftware],
  ['nxrs-motion-tracker-telemetry', trackerTelemetry],
  ['nxrs-motion-tracker-telemetry-mobile', p => trackerTelemetry(p, true)],
  ['nxrs-home-cam-software', homeCamSoftware],
  ['nxrs-stack-paths', stackPaths],
  ['nxrs-interface-boundaries', interfaceBoundaries],
  ['nxrs-owner-event-loop', ownerEventLoop],
  ['nxrs-owner-lifecycle', ownerLifecycle],
  ['nxrs-log-composition', logComposition],
  ['nxrs-log-dataflow', logDataflow],
  ['nxrs-blinky-architecture', blinkyArchitecture],
  ['nxrs-blinky-timing', blinkyTiming],
  ['nxrs-controller-command', controllerCommand],
  ['nxrs-pulse-controller-command', pulseControllerCommand],
  ['nxrs-navigation-dataflow', navigationDataflow],
  ['nxrs-service-dependencies', serviceDependencies],
  ['nxrs-ao-stress', aoStress],
  ['nxrs-camera-pipeline', cameraPipeline],
  ['nxrs-matter-room-to-app', matterRoomToApp],
  ['nxrs-matter-architecture', matterArchitecture],
  ['nxrs-matter-playback', matterPlayback],
  ['nxrs-device-access', deviceAccess],
  ['nxrs-priority-inboxes', priorityInboxes],
  ['nxrs-acquisition-boundary', acquisitionBoundary],
];

const checkOnly = process.argv.includes('--check');
if (process.argv.slice(2).some(arg => arg !== '--check')) throw new Error('Usage: node docs/assets/render-architecture.mjs [--check]');
const stale = [];
let outputCount = 0;
for (const [name, render] of [
  ['nxrs-cover', cover],
  ['nxrs-architecture', diagram],
  ['nxrs-event-communication', eventCommunication],
  ...guideDiagrams,
]) {
  const file = new URL(`${name}.svg`, import.meta.url);
  const output = render(palette).replace(/[ \t]+$/gm, '');
  if (checkOnly) {
    let current;
    try { current = readFileSync(file, 'utf8'); } catch (error) {
      if (error.code !== 'ENOENT') throw error;
    }
    if (current !== output) stale.push(`${name}.svg`);
  } else {
    writeFileSync(file, output);
  }
  outputCount += 1;
}

if (stale.length) {
  console.error(`Stale or missing diagrams: ${stale.join(', ')}. Run node docs/assets/render-architecture.mjs.`);
  process.exitCode = 1;
} else {
  console.log(`${checkOnly ? 'Checked' : 'Generated'} ${outputCount} architecture SVG files.`);
}

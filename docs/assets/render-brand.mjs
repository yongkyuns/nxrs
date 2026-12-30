// The six Rotor blades share one triangle, positioned at 60° increments.
import { readFileSync, writeFileSync } from 'node:fs';

const triangle = '62.38,18.10 100.67,27.65 56.87,40.21';
const blades = Array.from({ length: 6 }, (_, index) =>
  `  <use href="#blade" class="${index === 0 ? 'accent' : 'base'}" transform="rotate(${index * 60} 64 64)"/>`
).join('\n');

function logo(wordmark) {
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${wordmark ? 360 : 128} 128" role="img" aria-labelledby="title">
  <title id="title">NXRS</title>
  <style>
    .base { fill: #246d9b; }
    .accent { fill: #e5793e; }
    @media (prefers-color-scheme: dark) {
      .base { fill: #8dcef3; }
      .accent { fill: #f2a06a; }
    }
  </style>
  <defs><polygon id="blade" points="${triangle}"/></defs>
${blades}${wordmark ? '\n  <text class="base" x="138" y="92" font-family="Avenir Next, Inter, system-ui, sans-serif" font-size="98" font-weight="700" letter-spacing="-3.5" textLength="207" lengthAdjust="spacingAndGlyphs">nxrs</text>' : ''}
</svg>
`;
}

for (const [name, wordmark] of [['nxrs-logo.svg', true], ['nxrs-mark.svg', false]]) {
  const file = new URL(name, import.meta.url);
  const content = logo(wordmark);
  if (process.argv.includes('--check')) {
    if (readFileSync(file, 'utf8') !== content) {
      throw new Error(`${name} differs from its generator`);
    }
  } else {
    writeFileSync(file, content);
  }
}

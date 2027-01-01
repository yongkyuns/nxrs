const root = document.documentElement;
const base = document.body.dataset.base;
const themeButton = document.querySelector('#theme-toggle');
function updateThemeButton() {
  const next = root.dataset.theme === 'dark' ? 'light' : 'dark';
  themeButton.textContent = next === 'dark' ? 'Dark' : 'Light';
  themeButton.setAttribute('aria-label', `Switch to ${next} theme`);

}
themeButton.addEventListener('click', () => {
  root.dataset.theme = root.dataset.theme === 'dark' ? 'light' : 'dark';
  try { localStorage.setItem('nxrs-theme', root.dataset.theme); } catch { /* Storage is optional. */ }
});
new MutationObserver(updateThemeButton).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
updateThemeButton();

const menu = document.querySelector('#menu-toggle');
const menuPanel = document.getElementById(menu?.getAttribute('aria-controls'));
function closeMenu(restoreFocus = false) {
  if (menu?.getAttribute('aria-expanded') !== 'true') return;
  menu.setAttribute('aria-expanded', 'false');
  menuPanel.dataset.open = 'false';
  if (restoreFocus) menu.focus();
}
menu?.addEventListener('click', () => {
  const open = menu.getAttribute('aria-expanded') !== 'true';
  if (!open) { closeMenu(true); return; }
  menu.setAttribute('aria-expanded', 'true');
  menuPanel.dataset.open = 'true';
  (menuPanel.querySelector('[aria-current="page"]') || menuPanel.querySelector('a, summary'))?.focus();
});
menuPanel?.addEventListener('click', event => {
  if (event.target.closest('a')) closeMenu();
});
document.addEventListener('click', event => {
  if (!menuPanel?.contains(event.target) && !menu?.contains(event.target)) closeMenu();
});
document.addEventListener('focusin', event => {
  if (!menuPanel?.contains(event.target) && !menu?.contains(event.target)) closeMenu();
});
matchMedia('(max-width: 900px)').addEventListener('change', () => closeMenu());

for (const block of document.querySelectorAll('.prose pre')) {
  const code = block.querySelector('code');
  if (!code) continue;
  const caption = code.matches('.language-text, .language-console') ? 'Copy output' : 'Copy code';
  const button = document.createElement('button');
  button.type = 'button'; button.className = 'copy-code';
  function setCopyLabel(label, shortLabel) {
    button.textContent = label;
    button.setAttribute('aria-label', label);
    button.dataset.shortLabel = shortLabel;
  }
  setCopyLabel(caption, 'Copy');
  const wrapper = document.createElement('div');
  wrapper.className = 'code-block';
  block.before(wrapper);
  wrapper.append(block, button);
  button.addEventListener('click', async () => {
    try {
      await navigator.clipboard.writeText(code.textContent);
      setCopyLabel('Copied', 'Done');
    } catch {
      setCopyLabel('Copy failed', 'Failed');
      button.title = 'Select the text to copy manually.';
    }
    setTimeout(() => { setCopyLabel(caption, 'Copy'); button.removeAttribute('title'); }, 1800);
  });
}

// Label and expose horizontal scrolling only when the table needs it.
const tableHints = new Map();
const tableResize = new ResizeObserver(entries => {
  for (const { target } of entries) {
    const overflow = target.scrollWidth > target.clientWidth + 1;
    tableHints.get(target).hidden = !overflow;
    target.tabIndex = overflow ? 0 : -1;
  }
});
for (const table of document.querySelectorAll('.prose table:not(.comparison-table table)')) {
  const region = table.closest('.wide-table') || table;
  const hint = document.createElement('p');
  hint.className = 'table-hint'; hint.hidden = true;
  hint.textContent = 'Scroll horizontally to see all columns.';
  region.before(hint);
  tableHints.set(region, hint);
  tableResize.observe(region);
}

const dialog = document.querySelector('#search-dialog');
const searchButton = document.querySelector('.search-open');
const input = document.querySelector('#search-input');
const results = document.querySelector('#search-results');
const status = document.querySelector('#search-status');
const apiSearch = document.querySelector('#api-symbol-search');
let searchIndex, timer, generation = 0;
const normalize = value => value.normalize('NFKD').replace(/\p{M}/gu, '').toLowerCase();
function openSearch() { closeMenu(); if (!dialog.open) dialog.showModal(); input.focus(); }
searchButton.addEventListener('click', openSearch);
document.querySelector('#search-close').addEventListener('click', () => dialog.close());
dialog.addEventListener('close', () => { searchButton.focus(); });
document.addEventListener('keydown', event => {
  // A search input can consume Escape to clear its value before the browser
  // cancels the dialog. Close the modal on the first press, with or without a
  // query, and leave focus restoration to the dialog's close handler.
  if (event.key === 'Escape' && dialog.open) {
    event.preventDefault(); dialog.close(); return;
  }
  const editing = event.target.matches('input,textarea,select') || event.target.isContentEditable;
  if ((!editing && event.key === '/') || ((event.metaKey || event.ctrlKey) && event.key.toLowerCase() === 'k')) {
    event.preventDefault(); openSearch();
  }
  if (event.key === 'Escape') closeMenu(true);
});
function updateApiSearch(query) {
  if (!apiSearch) return;
  const crate = query.split('::')[0];
  const entry = searchIndex?.find(item => item.section === 'Rust API' && item.normalizedTitle === normalize(crate));
  const url = new URL(entry?.url || apiSearch.dataset.defaultUrl, location.origin);
  if (query) url.searchParams.set('search', query);
  apiSearch.href = url.href;
}
async function search() {
  const run = ++generation;
  const rawQuery = input.value.trim().slice(0, 180);
  const query = normalize(rawQuery);
  updateApiSearch(rawQuery);
  results.replaceChildren();
  if (query.length < 2) { status.textContent = 'Enter at least two characters.'; return; }
  status.textContent = 'Searching…';
  try {
    if (!searchIndex) {
      const response = await fetch(`${base}search.json`);
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      const entries = await response.json();
      if (!Array.isArray(entries)) throw new Error('Invalid search index');
      searchIndex = entries.filter(item => typeof item.url === 'string' && item.url.startsWith(base))
        .map(item => ({ ...item, normalizedTitle: normalize(item.title),
          normalizedDescription: normalize(item.description ?? ''),
          normalizedRoute: normalize(item.url).replace(/[-_/]+/g, ' '),
          normalizedHeadings: normalize(item.headings), normalizedText: normalize(item.text) }));
    }
    if (run !== generation) return;
    updateApiSearch(rawQuery);
    const words = query.split(/\s+/).filter(Boolean);
    const matches = searchIndex.map(item => {
      const haystack = `${item.normalizedTitle} ${item.normalizedRoute} ${item.normalizedHeadings} ${item.normalizedDescription} ${item.normalizedText}`;
      if (!words.every(word => haystack.includes(word))) return null;
      let score = item.section === 'User guide' ? 2 : 0;
      for (const word of words) score += (item.normalizedTitle.includes(word) ? 12 : 0) + (item.normalizedHeadings.includes(word) ? 5 : 0);
      if (item.normalizedTitle === query) score += 60;
      else if (item.normalizedTitle.includes(query)) score += 25;
      if (item.normalizedRoute.includes(query)) score += 30;
      if (item.normalizedHeadings.includes(query)) score += 24;
      if (item.normalizedDescription.includes(query)) score += 20;
      const matchedHeading = item.normalizedTitle === query ? null : item.headings_by_id?.find(heading => normalize(heading.title).includes(query));
      return { item, score, matchedHeading };
    }).filter(Boolean).sort((a, b) => b.score - a.score || a.item.title.localeCompare(b.item.title));
    for (const { item, matchedHeading } of matches.slice(0, 12)) {
      const li = document.createElement('li'), link = document.createElement('a');
      const heading = document.createElement('strong'), section = document.createElement('small'), excerpt = document.createElement('p');
      link.href = matchedHeading ? `${item.url}#${encodeURIComponent(matchedHeading.id)}` : item.url;
      heading.textContent = item.title;
      section.textContent = `${item.purpose || item.section}${matchedHeading ? ` · ${matchedHeading.title}` : ''}`;
      const at = Math.max(0, item.normalizedText.indexOf(words[0]) - 55);
      const preview = item.text || item.description || '';
      excerpt.textContent = `${at ? '…' : ''}${preview.slice(at, at + 210)}${preview.length > at + 210 ? '…' : ''}`;
      link.append(heading, section, excerpt); li.append(link); results.append(li);
    }
    status.textContent = matches.length ? `${matches.length} matching pages${matches.length > 12 ? '; showing the first 12' : ''}.` : 'No matching pages. Try fewer words or browse the reference library.';
  } catch {
    if (run === generation) status.textContent = 'Search could not load. Try again, or use the guide and reference navigation.';
  }
}
input.addEventListener('input', () => { clearTimeout(timer); generation++; timer = setTimeout(search, 120); });
for (const demo of document.querySelectorAll('.tracker-demo, .imu-demo, .camera-demo, .wearable-demo')) {
  const frame = demo.querySelector('iframe');
  const summary = demo.querySelector('summary');
  let resize;
  const fitFrame = () => {
    resize?.disconnect();
    const content = frame.contentDocument?.querySelector('main');
    if ((summary && !demo.open) || !content) return;
    resize = new ResizeObserver(() => {
      frame.style.height = `${Math.ceil(content.getBoundingClientRect().height) + 28}px`;
    });
    resize.observe(content);
  };
  frame.addEventListener('load', fitFrame);
  fitFrame();
  if (summary) {
    demo.addEventListener('toggle', () => {
      summary.textContent = demo.open ? 'Close browser demo' : 'Start browser demo';
      if (demo.open) frame.src = frame.dataset.src;
      else {
        resize?.disconnect();
        frame.removeAttribute('src');
        frame.style.removeProperty('height');
      }
    });
  }
}

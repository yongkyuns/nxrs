/* Apply one preference to the site and same-origin embedded demos before paint. */
(() => {
  const root = document.documentElement;
  const media = matchMedia('(prefers-color-scheme: dark)');
  let parentRoot;
  try { if (window.parent !== window) parentRoot = window.parent.document.documentElement; } catch { /* Cross-origin embed. */ }
  root.classList.add('js');
  function update() {
    let preference = parentRoot?.dataset.theme;
    if (preference !== 'light' && preference !== 'dark') {
      try { preference = localStorage.getItem('nxrs-theme'); } catch { /* Storage is optional. */ }
    }
    const theme = preference === 'light' || preference === 'dark' ? preference : media.matches ? 'dark' : 'light';
    if (root.dataset.theme !== theme) root.dataset.theme = theme;
  }
  update();
  if (parentRoot) {
    const observer = new MutationObserver(update);
    const observe = () => {
      observer.observe(parentRoot, { attributes: true, attributeFilter: ['data-theme'] });
      update();
    };
    observe();
    window.addEventListener('pagehide', () => observer.disconnect());
    window.addEventListener('pageshow', observe);
  }
  window.addEventListener('pageshow', update);
  media.addEventListener('change', update);
  window.addEventListener('storage', event => { if (event.key === 'nxrs-theme' || event.key === null) update(); });
})();

/* Keep the website theme and rustdoc's native theme settings in sync. */
(() => {
  const root = document.documentElement;
  function read(key) {
    try { return localStorage.getItem(key); } catch { return null; }
  }
  function write(key, value) {
    try {
      if (value === null) localStorage.removeItem(key);
      else localStorage.setItem(key, value);
    } catch { /* Storage is optional. */ }
  }
  const siteTheme = () => root.dataset.theme === 'light' ? 'light' : 'dark';

  function select(theme) {
    write('nxrs-theme', theme);
    write('rustdoc-use-system-theme', 'false');
    // Rustdoc's storage script is loaded before this integration.
    if (typeof switchTheme === 'function') switchTheme(theme, true);
    else root.dataset.theme = theme;
  }

  function applyPreference() {
    const preference = read('nxrs-theme');
    if (preference === 'light' || preference === 'dark') {
      if (read('rustdoc-use-system-theme') !== 'false' || siteTheme() !== preference) {
        select(preference);
      }
    } else if (read('rustdoc-use-system-theme') !== 'false' && typeof updateTheme === 'function') {
      updateTheme();
    }
  }

  applyPreference();
  window.addEventListener('pageshow', applyPreference);
  window.addEventListener('storage', event => {
    if (event.key === 'nxrs-theme' || event.key === null) applyPreference();
  });
  document.addEventListener('DOMContentLoaded', () => {
    const button = document.getElementById('nxrs-api-theme');
    const updateButton = () => {
      if (!button) return;
      const next = siteTheme() === 'dark' ? 'light' : 'dark';
      button.textContent = next === 'light' ? 'Light' : 'Dark';
      button.setAttribute('aria-label', `Switch to ${next} theme`);
      button.hidden = false;
    };
    button?.addEventListener('click', () => select(siteTheme() === 'dark' ? 'light' : 'dark'));
    new MutationObserver(updateButton).observe(root, { attributes: true, attributeFilter: ['data-theme'] });
    updateButton();

    // Native rustdoc settings can also change the theme or restore OS selection.
    document.addEventListener('change', event => {
      if (event.target.name !== 'theme') return;
      write('nxrs-theme', read('rustdoc-use-system-theme') === 'false' ? siteTheme() : null);
    });
  });
})();

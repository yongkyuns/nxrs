// Preserve old section links when a documentation page is consolidated.
const destination = new URL(document.querySelector('#destination').href);
if (location.hash) destination.hash += '-' + location.hash.slice(1);
location.replace(destination.href);

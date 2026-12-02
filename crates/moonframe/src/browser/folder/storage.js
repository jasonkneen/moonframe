// A folder app's localStorage, standing in for the one its opaque origin
// lacks, with an empty sessionStorage beside it. First checks that the
// document actually runs in an opaque origin ("null"): if not, it stops the
// load and tells the host so no folder content is served without confinement.
// What it holds arrives in a <meta name="moonframe-storage">, read the first
// time the page uses its storage; each change goes to the host whole.
(() => {
  if (location.href === 'about:blank') return;
  if (window.origin !== 'null') {
    if (window.ipc) {
      window.ipc.postMessage(JSON.stringify({ unboxed: String(window.origin) }));
    }
    try { window.stop(); } catch (_) {}
    try { location.replace('about:blank'); } catch (_) {}
    return;
  }
  if (window.ipc) window.ipc.postMessage('{"opaque":true}');
  const hasOwn = (items, key) => Object.prototype.hasOwnProperty.call(items, key);
  const seed = () => {
    const items = Object.create(null);
    const meta = document.querySelector('meta[name="moonframe-storage"]');
    if (meta) {
      try {
        const stored = JSON.parse(meta.getAttribute('content') || '{}');
        for (const key of Object.keys(stored)) items[key] = String(stored[key]);
      } catch (_) {}
      meta.remove();
    }
    return items;
  };
  const make = (load, keep) => {
    let items = null;
    const all = () => (items ??= load());
    const send = () => {
      if (keep && window.ipc) window.ipc.postMessage(JSON.stringify({ storage: all() }));
    };
    const methods = {
      key(n) { return Object.keys(all())[n] ?? null; },
      getItem(key) { key = String(key); return hasOwn(all(), key) ? all()[key] : null; },
      setItem(key, value) { all()[String(key)] = String(value); send(); },
      removeItem(key) { key = String(key); if (hasOwn(all(), key)) { delete all()[key]; send(); } },
      clear() { const kept = all(); for (const key of Object.keys(kept)) delete kept[key]; send(); },
    };
    const own = (key) => typeof key === 'string' && !(key in methods) && key !== 'length';
    return new Proxy(Object.create(null), {
      get(_, key) {
        if (key === 'length') return Object.keys(all()).length;
        if (key in methods) return methods[key];
        if (key === Symbol.toStringTag) return 'Storage';
        return own(key) && hasOwn(all(), key) ? all()[key] : undefined;
      },
      set(_, key, value) {
        if (own(key)) methods.setItem(key, value);
        return true;
      },
      deleteProperty(_, key) {
        if (own(key)) methods.removeItem(key);
        return true;
      },
      has(_, key) { return key === 'length' || key in methods || (own(key) && hasOwn(all(), key)); },
      ownKeys() { return Object.keys(all()); },
      getOwnPropertyDescriptor(_, key) {
        if (!own(key) || !hasOwn(all(), key)) return undefined;
        return { value: all()[key], writable: true, enumerable: true, configurable: true };
      },
    });
  };
  const local = make(seed, true);
  const session = make(() => Object.create(null), false);
  try { Object.defineProperty(window, 'localStorage', { value: local, configurable: false }); } catch (_) {}
  try { Object.defineProperty(window, 'sessionStorage', { value: session, configurable: false }); } catch (_) {}
})();

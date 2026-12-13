// Ad/tracker blocker, injected by Rust into every page and iframe at document
// start. The line below is replaced with the real domain list before injection.
(() => {
  if (window.__liteBlock) return;
  window.__liteBlock = true;

  // Sites where the user switched the blocker off. In an iframe we look at the
  // page that contains it (ancestorOrigins), not at the iframe's own address.
  try {
    const exempt = new Set(__EXEMPT__);
    const ao = location.ancestorOrigins;
    const top = ao && ao.length ? new URL(ao[ao.length - 1]).hostname : location.hostname;
    if (exempt.has(top.toLowerCase())) return;
  } catch (_) {}

  const blocked = new Set(__DOMAINS__);

  // ---- counting: tell Rust how many requests we stopped (batched) ----------
  let pending = 0;
  let timer = 0;
  const flush = () => {
    timer = 0;
    const n = pending;
    pending = 0;
    try { window.ipc.postMessage(JSON.stringify({ cmd: 'blocked', n })); } catch (_) {}
  };
  const count = () => { pending++; if (!timer) timer = setTimeout(flush, 400); };

  // ---- matching: "a.b.example.com" is blocked if any parent domain is listed
  const hostBlocked = (host) => {
    host = String(host).toLowerCase();
    for (;;) {
      if (blocked.has(host)) return true;
      const dot = host.indexOf('.');
      if (dot < 0) return false;
      host = host.slice(dot + 1);
    }
  };
  const urlBlocked = (value) => {
    if (!value) return false;
    try {
      const url = new URL(String(value), location.href);
      if (url.protocol !== 'http:' && url.protocol !== 'https:') return false;
      return hostBlocked(url.hostname);
    } catch (_) { return false; }
  };

  // ---- network APIs ---------------------------------------------------------
  const realFetch = window.fetch;
  if (realFetch) {
    window.fetch = function (input) {
      const target = (typeof input === 'string' || input instanceof URL) ? input : input && input.url;
      if (urlBlocked(target)) { count(); return Promise.reject(new TypeError('Failed to fetch')); }
      return realFetch.apply(this, arguments);
    };
  }

  const realOpen = XMLHttpRequest.prototype.open;
  const realSend = XMLHttpRequest.prototype.send;
  XMLHttpRequest.prototype.open = function (method, url) {
    this.__lbBlocked = urlBlocked(url);
    return realOpen.apply(this, arguments);
  };
  XMLHttpRequest.prototype.send = function () {
    if (this.__lbBlocked) {
      count();
      const xhr = this;
      setTimeout(() => {
        xhr.dispatchEvent(new ProgressEvent('error'));
        xhr.dispatchEvent(new ProgressEvent('loadend'));
      }, 0);
      return;
    }
    return realSend.apply(this, arguments);
  };

  const realBeacon = navigator.sendBeacon;
  if (realBeacon) {
    navigator.sendBeacon = function (url) {
      if (urlBlocked(url)) { count(); return false; }
      return realBeacon.apply(this, arguments);
    };
  }

  // ---- elements created by scripts (most ads are loaded this way) ----------
  const URL_ATTR = { SCRIPT: 'src', IMG: 'src', IFRAME: 'src', LINK: 'href', SOURCE: 'src', EMBED: 'src' };

  const guardSetter = (proto, prop) => {
    const desc = Object.getOwnPropertyDescriptor(proto, prop);
    if (!desc || !desc.set) return;
    Object.defineProperty(proto, prop, {
      ...desc,
      set(value) {
        if (urlBlocked(value)) { count(); return; }
        desc.set.call(this, value);
      },
    });
  };
  guardSetter(HTMLScriptElement.prototype, 'src');
  guardSetter(HTMLImageElement.prototype, 'src');
  guardSetter(HTMLIFrameElement.prototype, 'src');
  guardSetter(HTMLLinkElement.prototype, 'href');
  guardSetter(HTMLSourceElement.prototype, 'src');
  guardSetter(HTMLEmbedElement.prototype, 'src');

  const realSetAttribute = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, value) {
    if (URL_ATTR[this.tagName] === String(name).toLowerCase() && urlBlocked(value)) { count(); return; }
    return realSetAttribute.apply(this, arguments);
  };

  // ---- elements already written in the page's HTML --------------------------
  const SELECTOR = 'script[src],img[src],iframe[src],link[href],source[src],embed[src]';
  const check = (el) => {
    const attr = URL_ATTR[el.tagName];
    if (attr && urlBlocked(el.getAttribute(attr))) { count(); el.remove(); }
  };

  // ---- hide leftover empty ad containers -------------------------------------
  const CSS = [
    'ins.adsbygoogle',
    'iframe[src*="doubleclick.net"]',
    'iframe[src*="googlesyndication.com"]',
    '[id^="div-gpt-ad"]',
    '[id^="google_ads_iframe"]',
    '[data-google-query-id]',
  ].join(',') + '{display:none!important}';
  let styled = false;
  const addStyle = () => {
    if (styled || !document.documentElement) return;
    styled = true;
    const style = document.createElement('style');
    style.textContent = CSS;
    (document.head || document.documentElement).appendChild(style);
  };

  addStyle();
  new MutationObserver((records) => {
    addStyle();
    for (const record of records) {
      for (const node of record.addedNodes) {
        if (node.nodeType !== 1) continue;
        check(node);
        if (node.firstElementChild) node.querySelectorAll(SELECTOR).forEach(check);
      }
    }
  }).observe(document, { childList: true, subtree: true });
})();

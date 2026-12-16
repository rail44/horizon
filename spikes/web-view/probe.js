(() => {
  const count = (selector) => document.querySelectorAll(selector).length;
  const supports = (rule) => { try { return CSS.supports(rule); } catch (_) { return null; } };
  return JSON.stringify({
    title: document.title,
    url: location.href,
    readyState: document.readyState,
    scrollHeight: document.documentElement.scrollHeight,
    scrollY: window.scrollY,
    textLength: document.body ? document.body.innerText.length : 0,
    elements: count("*"),
    tables: count("table"),
    diffCells: count("td.blob-code, td.diff-text-cell, [class*='diff-text'], code.diff-text"),
    diffFiles: count("[data-file-path], [data-tagsearch-path], copilot-diff-entry, [id^='diff-']"),
    textareas: count("textarea"),
    defined: ["turbo-frame", "include-fragment", "relative-time", "tool-tip", "details-menu", "react-app", "clipboard-copy"]
      .filter((name) => typeof customElements !== "undefined" && customElements.get(name)),
    pending: count("include-fragment:not([loaded]), [data-hpc] .Skeleton, .Skeleton"),
    features: {
      IntersectionObserver: typeof IntersectionObserver,
      ResizeObserver: typeof ResizeObserver,
      MutationObserver: typeof MutationObserver,
      customElements: typeof customElements,
      attachShadow: typeof Element.prototype.attachShadow,
      adoptedStyleSheets: "adoptedStyleSheets" in document,
      startViewTransition: typeof document.startViewTransition,
      navigation: typeof navigation,
      popover: "popover" in HTMLElement.prototype,
      clipboard: typeof navigator.clipboard,
      serviceWorker: typeof navigator.serviceWorker,
      credentials: typeof navigator.credentials,
      PublicKeyCredential: typeof PublicKeyCredential,
      indexedDB: typeof indexedDB,
      execCommand: typeof document.execCommand,
      containerQueries: supports("container-type: inline-size"),
      has: supports("selector(:has(a))"),
      nesting: supports("selector(&)"),
      sticky: supports("position: sticky"),
      subgrid: supports("grid-template-columns: subgrid"),
    },
  });
})()

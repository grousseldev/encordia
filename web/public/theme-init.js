// Sets the applied Theme before the first paint, so a light page never
// flashes dark. The same rule as `src/lib/themeState.ts` (`appliedTheme`,
// `readThemeChoice`), copied because it cannot import it this early.
// Any failure leaves no attribute: the page is dark.
(function () {
  try {
    var choice = null
    try {
      choice = localStorage.getItem('encordia.theme')
    } catch {}
    var light =
      choice === 'light' ||
      (choice !== 'dark' &&
        typeof matchMedia === 'function' &&
        matchMedia('(prefers-color-scheme: light)').matches)
    document.documentElement.setAttribute('data-theme', light ? 'light' : 'dark')
  } catch {}
})()

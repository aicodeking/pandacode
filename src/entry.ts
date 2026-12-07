// Keep the launcher and menu bar popover isolated: importing main loads the full workspace and its listeners.
import { catalogLocale, languagePref, registerBackendCatalog, registerCatalog, resolvedLocale, setAvailableLocales, setActiveLocale, notifyNativeLanguage } from './i18n.ts';

type Catalog = { default: Record<string, string>; backend?: Record<string, string> };

// The active catalog loads before any view module, so module-level t() calls resolve in the right language.
// Catalogs land one locale per PR, so src/locales/ is globbed rather than listed: each file there is its own
// lazy chunk, and which files exist decides the languages the Settings picker offers.
const catalogs = import.meta.glob<Catalog>('./locales/*.ts');
setAvailableLocales(Object.keys(catalogs).flatMap(path => catalogLocale(path) ?? []));

void (async () => {
  const locale = resolvedLocale(languagePref());
  setActiveLocale(locale);
  try {
    const load = catalogs[`./locales/${locale}.ts`];
    if (load) {
      const module = await load();
      registerCatalog(locale, module.default);
      if (module.backend) registerBackendCatalog(locale, module.backend);
    }
  } catch { /* a missing catalog falls back to the source English strings */ }
  notifyNativeLanguage(locale);
  const view = new URLSearchParams(location.search).get('view');
  if (view === 'launcher') await import('./overlay');
  else if (view === 'tray') await import('./tray-popover');
  else await import('./main');
})();

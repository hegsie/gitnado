# Localisation

Gitnado uses [`@lit/localize`](https://lit.dev/docs/localization/overview/) in
**runtime mode**. The active locale is a normal setting (Settings → Appearance →
Language): changing it swaps the templates in place and every migrated component
re-renders, with no restart and no page reload. Transform mode — the other option
— compiles one bundle per locale and needs a reload to switch, which is the wrong
trade for a desktop app with a language picker.

## What is localised today

Localisation is being adopted incrementally, so this list is partial — but it is
not hand-kept: `scripts/i18n-coverage.test.mjs` fails if a file gains or loses a
`msg()` call and this list does not follow. Every file with at least one `msg()`
call site is here, and nothing else in `src/` has one.

- `src/app-shell.ts` — the Settings modal's title.
- `src/palette-commands.ts` — the active history view indicator.
- `src/services/keyboard.service.ts` — history command descriptions.
- `src/services/app-menu.service.ts` — the history submenu title.
- `src/components/dialogs/gn-clone-dialog.ts` — the recursive submodule clone option.
- `src/components/dialogs/gn-settings-dialog.ts` — everything the dialog
  renders (section titles, setting names and descriptions, options, buttons,
  status text) plus the language picker's own error toast.
- `src/components/graph/gn-graph-canvas.ts` — history view selection and missing-object notices.
- `src/components/graph/gn-history-map.ts` — history exploration, routes, and path evidence.
- `src/components/welcome/gn-welcome.ts` — the whole component, including its
  toast messages and accessible labels.
- `src/services/local-ai.service.ts` — the model tier labels the Settings
  dialog shows next to each local model.
- `src/stores/settings.store.ts` — the whitespace-mode menu and the graph
  palette names (`getGraphColorSchemes()`), both built where the setting lives
  rather than frozen into a module-level constant at the startup locale.
- `src/utils/avatar-policy.ts` — why the avatar setting is unavailable when a
  security setting has turned it off.

Everything else in the app is still hard-coded English, including most of the
imperative toast/error strings inside the handlers of the files above (many of
them wrap a message that comes back from the Rust backend in English anyway).
Migrating a component is a mechanical change; see below.

## Locales we ship

| Code | Name     | Status                              |
| ---- | -------- | ----------------------------------- |
| `en` | English  | Source locale — the strings in code |
| `fr` | Français | Translated for the surfaces above   |

On a fresh install the language defaults to the system language when it is one we
ship (`fr-CA`, `fr-FR`, … all resolve to `fr`) and English otherwise. A persisted
locale we no longer ship falls back to English rather than failing to render.

## Adding a localised string

1. Import the helpers and mark the class:

   ```ts
   import { localized, msg, str } from '@lit/localize';

   @customElement('gn-thing')
   @localized() // re-renders the component when the locale changes
   export class GnThing extends LitElement { … }
   ```

2. Wrap user-visible text in `msg()`:

   ```ts
   html`<button>${msg('Open')}</button>`;
   showToast(msg('Failed to open repository'), 'error');
   ```

   For text with interpolation use the `str` tag, so the placeholder survives
   translation:

   ```ts
   msg(str`Opened workspace: ${workspace.name}`);
   ```

   `msg()` is not limited to components — it works anywhere, as long as whatever
   renders the result re-renders on a locale change.

3. Extract the new strings into the XLIFF files:

   ```bash
   npm run localize:extract
   ```

   This rewrites `src/i18n/xliff/<locale>.xlf`, adding a `<trans-unit>` for every
   `msg()` call and keeping the translations that already exist.

4. Translate. For each new `<trans-unit>` in `src/i18n/xliff/fr.xlf`, add a
   `<target>` next to the `<source>`:

   ```xml
   <trans-unit id="s1f7698c061c208c9">
     <source>Open</source>
     <target>Ouvrir</target>
   </trans-unit>
   ```

   Copy any `<x id="0" …/>` placeholder tags from the source into the target,
   in whatever order the sentence needs. A unit with no `<target>` falls back to
   the English source, so an untranslated string is a missing translation, not a
   broken build.

5. Regenerate the runtime template modules:

   ```bash
   npm run localize:build
   ```

6. Commit the component, the XLIFF files **and** the regenerated
   `src/i18n/generated/` modules.

## Adding a locale

1. Add its code to `targetLocales` in `lit-localize.json`.
2. Add its display name (endonym, e.g. `Deutsch`) to `localeNames` in
   `src/i18n/index.ts`, and add a loader entry to `localeLoaders` in the same
   file. TypeScript fails the build if the name is missing.
3. Run `npm run localize:extract`, translate the new
   `src/i18n/xliff/<locale>.xlf`, then `npm run localize:build`.

## Generated files: committed on purpose

`src/i18n/generated/locale-codes.ts` and `src/i18n/generated/locales/*.ts` are
generated by `npm run localize:build`, and they **are committed**. The app
imports them directly, so `npm run build`, `npm test` and the Tauri build would
all fail on a fresh clone if they were ignored, and CI does not run the
localisation toolchain. They are excluded from ESLint (see `eslint.config.mjs`)
because they are machine output — never edit them by hand; re-run the build
instead.

`src/i18n/xliff/*.xlf` is the translator-facing source of truth and is committed
too.

/**
 * Host tokens tokens.css derives differently at night (its
 * `prefers-color-scheme: dark` block). A chosen mode writes its own, so
 * Light or Dark overrides the device fully; checks/theme.test.ts keeps this
 * table equal to tokens.css.
 */
export const MODE_TOKENS: Record<'light' | 'dark', Record<string, string>> = {
  light: {'--rail-indicator': 'var(--theme-on-hero)', '--shadow-overlay': '0 12px 32px rgb(0 0 0 / 18%)'},
  dark: {'--rail-indicator': 'var(--theme-primary)', '--shadow-overlay': '0 12px 32px rgb(0 0 0 / 50%)'},
};

import { invoke, isTauri } from '@tauri-apps/api/core';
import english from './en.json';

export type Locale = 'ko' | 'en';
export type LanguagePreference = Locale | 'system';
const preference = 'lollipop.ui.language';

function readPreference(): LanguagePreference {
  try {
    const saved = localStorage.getItem(preference);
    return saved === 'ko' || saved === 'en' ? saved : 'system';
  } catch { return 'system'; }
}

let selection = $state<LanguagePreference>(readPreference());
let system = $state<Locale>(/^ko(?:[-_]|$)/i.test(navigator.language) ? 'ko' : 'en');
const current = $derived(selection === 'system' ? system : selection);

export async function initializeLanguage() {
  if (isTauri()) {
    try {
      const detected = await invoke<Locale>('get_system_language');
      if (detected === 'ko' || detected === 'en') system = detected;
    } catch { /* Use the WebView language if native detection is unavailable. */ }
  }
  document.documentElement.lang = current;
}

export const language = {
  get preference() { return selection; },
  get code() { return current; },
  get tag() { return current === 'en' ? 'en-US' : 'ko-KR'; },
};

export function setLanguage(value: LanguagePreference) {
  selection = value;
  try {
    if (value === 'system') localStorage.removeItem(preference);
    else localStorage.setItem(preference, value);
  }
  catch { /* The current session can still use the selected language. */ }
}

export function t(key: keyof typeof english, ...values: unknown[]): string {
  const message = current === 'en' ? english[key] : key;
  return values.length ? message.replace(/\{(\d+)\}/g, (_, index) => String(values[Number(index)])) : message;
}

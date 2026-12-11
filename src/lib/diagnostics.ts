import catalog from './backend-en.json';
import { language } from './i18n.svelte';

const messages: Readonly<Record<string, string>> = catalog;
const templates = Object.entries(messages).filter(([key]) => key.includes('{0}')).map(([key, english]) => {
  const parts = key.split(/\{\d+\}/);
  const pattern = parts.map(part => part.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')).join('(.+?)');
  return { pattern: new RegExp('^' + pattern + '$'), english };
});

function translate(message: string, depth: number): string {
  if (!/[가-힣]/.test(message) || depth > 6) return message;
  if (Object.hasOwn(messages, message)) return messages[message];
  // Preserve the verbatim details of external errors. Only match known message formats.
  for (const { pattern, english } of templates) {
    const match = pattern.exec(message);
    if (match) return english.replace(/\{(\d+)\}/g, (_, i) => translate(match[1 + Number(i)], depth + 1));
  }
  // anyhow uses ": " for cause chains. Node probes join independent errors with " · ".
  return message.split(/( · |: |\n)/).map(part => messages[part] ?? part).join('');
}

export function diagnostic(message: string): string {
  return language.code === 'en' && message.length <= 4096 ? translate(message, 0) : message;
}

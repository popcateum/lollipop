import { writable } from 'svelte/store';

type Toast = { id: number; message: string; kind: 'success' | 'error'; key?: string };
export const toasts = writable<Toast[]>([]);
let sequence = 0;

export function notify(message: string, kind: Toast['kind'] = 'success', key?: string) {
  const toast = { id: ++sequence, message, kind, key };
  toasts.update(items => [...items.filter(item => !key || item.key !== key).slice(-2), toast]);
}
export function dismiss(id: number) {
  toasts.update(items => items.filter(item => item.id !== id));
}
export function clearNotice(key: string) {
  toasts.update(items => items.filter(item => item.key !== key));
}

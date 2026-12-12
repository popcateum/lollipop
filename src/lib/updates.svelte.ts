import { applyUpdate, checkUpdate, errorText } from './api';

const preference = 'lollipop.updates.automatic';
function readAutomatic() {
  try { return localStorage.getItem(preference) !== 'off'; }
  catch { return true; }
}

export const updates = $state({
  automatic: readAutomatic(), busy: false, available: null as string | null,
  checkedAt: 0, error: '', installing: false,
});

export function setAutomatic(enabled: boolean) {
  localStorage.setItem(preference, enabled ? 'on' : 'off');
  updates.automatic = enabled;
}

export async function checkForUpdate() {
  if (updates.busy) return;
  updates.busy = true;
  updates.error = '';
  try {
    updates.available = await checkUpdate();
    updates.checkedAt = Date.now();
    return updates.available;
  } catch (reason) { updates.error = errorText(reason); }
  finally { updates.busy = false; }
}

export async function installUpdate(version: string) {
  if (updates.busy || version !== updates.available) return;
  updates.busy = updates.installing = true;
  updates.error = '';
  try { await applyUpdate(version); }
  catch (reason) { updates.error = errorText(reason); }
  finally { updates.installing = updates.busy = false; }
}

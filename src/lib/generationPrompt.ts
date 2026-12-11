import { t } from './i18n.svelte';
// English prompts from the pinned EthStaker release. Only structured steps reach the DOM.
export type KeyStep = 'online' | 'password' | 'confirmPassword' | 'withdrawal' | 'backup' | 'verify' | 'clipboard' | 'enter' | 'finish';
const prompts: [string, KeyStep][] = [
  ['Press any key to continue', 'online'],
  ['decrypt them when you setup your Ethereum validators.', 'password'],
  ['Repeat your keystore password for confirmation', 'confirmPassword'],
  ['Repeat your withdrawal address for confirmation', 'withdrawal'],
  ['Press any key when you have written down', 'backup'],
  ['Please type your mnemonic', 'verify'],
  ['Press any key to clear the clipboard', 'clipboard'],
  ['Please press enter', 'enter'],
  ['Press any key.', 'finish'],
];

export function generationPrompt(buffer: string): { step: KeyStep; words: string[]; retry: boolean } | null {
  const text = buffer.replace(/\x1b\[[0-?]*[ -/]*[@-~]/g, '').replace(/\r/g, '');
  // ConPTY can wrap long lines, including the recovery words.
  const normalized = text.replace(/\s+/g, ' ');
  if (normalized.includes('Please enter the optional withdrawal address')) {
    throw new Error(t("출금 주소의 대소문자 체크섬이 올바르지 않습니다. 지갑에서 체크섬 주소를 복사해 다시 입력하세요."));
  }
  for (const [marker, step] of prompts) {
    if (!normalized.includes(marker)) continue;
    let words: string[] = [];
    if (step === 'backup') {
      const before = normalized.split(marker)[0].trimEnd();
      words = before.split(' ').slice(-24);
      if (words.length !== 24 || words.some(word => !/^[a-z]+$/.test(word)))
        throw new Error(t("복구 문구 24개를 읽을 수 없어 키 생성을 중단했습니다."));
    }
    return { step, words, retry: normalized.includes('[Error]') };
  }
  return null;
}

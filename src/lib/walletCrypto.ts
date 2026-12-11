import { t } from './i18n.svelte';
import { getNumber, HDNodeWallet, Mnemonic, Wallet } from 'ethers';
import type { Quote } from './funding';

export const accountBranch = "m/44'/60'/0'/0";
export const scanWindow = 20;
export function newPhrase() {
  return Wallet.createRandom().mnemonic!.phrase;
}
export function phraseRoot(words: string) {
  try {
    const phrase = words.trim().normalize('NFKD').split(/\s+/).join(' ');
    return HDNodeWallet.fromMnemonic(Mnemonic.fromPhrase(phrase), accountBranch);
  } catch {
    throw new Error(t("영문 복구 문구의 단어와 순서를 확인하세요."));
  }
}
export function privateWallet(key: string) {
  try {
    return new Wallet('0x' + key.trim().replace(/^0x/i, ''));
  } catch {
    throw new Error(t("개인키는 64자리 16진수로 입력하세요."));
  }
}
export interface Candidate {
  index: number;
  address: string;
  wei: string | null;
}
export async function discover(
  root: HDNodeWallet,
  start: number,
  read: (addresses: string[]) => Promise<string[]>,
  report: (rows: Candidate[]) => void
) {
  let empty = 0,
    index = start;
  // Each pass has a bounded cost. The user can continue beyond gaps.
  while (empty < scanWindow && index < start + 100 && index < 0x80000000) {
    const count = Math.min(scanWindow, 0x80000000 - index);
    const addresses = Array.from({ length: count }, (_, i) => root.deriveChild(index + i).address);
    const values = await read(addresses);
    if (values.length !== count || values.some((v) => !/^\d+$/.test(v)))
      throw new Error(t("잔액 응답이 완전하지 않습니다. 다시 조회하세요."));
    report(addresses.map((address, i) => ({ index: index + i, address, wei: values[i] })));
    for (const v of values) empty = BigInt(v) === 0n ? empty + 1 : 0;
    index += count;
  }
  return index;
}
export async function encryptAccount(key: string, password: string) {
  try {
    return await new Wallet(key).encrypt(new TextEncoder().encode(password));
  } catch {
    throw new Error(t("지갑을 암호화하지 못했습니다."));
  }
}
export async function unlock(json: string, password: string) {
  try {
    if (json.length > 65536) throw new Error();
    const data = JSON.parse(json);
    const c = data.crypto ?? data.Crypto,
      k = c?.kdfparams;
    const int = (n: unknown, min: number, max: number) =>
      typeof n === 'number' && Number.isSafeInteger(n) && n >= min && n <= max;
    if (
      data.version !== 3 ||
      c?.cipher !== 'aes-128-ctr' ||
      !/^[a-f\d]{64}$/i.test(c.ciphertext) ||
      k?.dklen !== 32
    )
      throw new Error();
    if (c.kdf === 'scrypt') {
      if (
        !int(k.n, 2, 1 << 20) ||
        k.n & (k.n - 1) ||
        !int(k.r, 1, 32) ||
        !int(k.p, 1, 16) ||
        k.n * k.r > 2097152 ||
        k.n * k.r * k.p > 4194304
      )
        throw new Error();
    } else if (c.kdf !== 'pbkdf2' || k.prf !== 'hmac-sha256' || !int(k.c, 1, 5000000))
      throw new Error();
    // Ignore optional vendor metadata. Only the standard encrypted account key is needed.
    const keystore = JSON.stringify({ version: 3, id: data.id, address: data.address, crypto: c });
    // Geth uses the original UTF-8 bytes. Some other V3 exporters normalize text first.
    let wallet;
    try {
      wallet = await Wallet.fromEncryptedJson(keystore, new TextEncoder().encode(password));
    } catch (err) {
      if (password === password.normalize('NFKC')) throw err;
      wallet = await Wallet.fromEncryptedJson(keystore, password);
    }
    return new Wallet(wallet.privateKey);
  } catch {
    throw new Error(t("암호화된 V3 키스토어 형식과 지갑 암호를 확인하세요."));
  }
}
export async function signQuote(quote: Omit<Quote, 'rows'>, file: string, password: string) {
  const wallet = await unlock(file, password);
  if (wallet.address.toLowerCase() !== quote.from.toLowerCase())
    throw new Error(t("검토한 발신 계정과 키 파일의 주소가 다릅니다."));
  try {
    return await wallet.signTransaction({
      type: 0,
      chainId: quote.chainId,
      to: quote.to,
      nonce: getNumber(quote.nonce),
      value: BigInt(quote.value),
      gasPrice: BigInt(quote.gasPrice),
      gasLimit: BigInt(quote.gasLimit),
      data: quote.data,
    });
  } catch {
    throw new Error(t("거래에 서명할 수 없습니다. 거래 내용을 다시 확인하세요."));
  }
}

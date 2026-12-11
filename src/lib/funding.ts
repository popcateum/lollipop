import { invoke } from '@tauri-apps/api/core';
import { formatUnits, getAddress } from 'ethers';
import type { ExecutionAccount } from './api';

export const connection = (profile: string) =>
  invoke<ExecutionAccount | null>('funding_connection', { profile });
export const connect = (profile: string, fileName: string | null) =>
  invoke<void>('connect_funding_wallet', { profile, fileName });
export const balances = (profile: string, addresses: string[]) =>
  invoke<string[]>('pop_balances', { profile, addresses });
export const saveKey = (profile: string, encrypted: string) =>
  invoke<ExecutionAccount>('save_funding_key', { profile, encrypted });
export const encryptedKey = (profile: string, fileName: string) =>
  invoke<string>('read_funding_key', { profile, fileName });
export function pop(value: string | bigint, decimals = 18) {
  return formatUnits(value, decimals).replace(/\.0$/, '');
}
export function addressText(address: string) {
  return getAddress(address.toLowerCase());
}
export function gwei(text: string) {
  if (!/^\d{1,4}(?:\.\d{1,9})?$/.test(text)) return null;
  const [whole, fraction = ''] = text.split('.');
  return Number(whole) * 1_000_000_000 + Number(fraction.padEnd(9, '0'));
}

export interface DepositRow {
  pubkey: string;
  withdrawal_credentials: string;
  amount: number;
  signature: string;
  fork_version: string;
  deposit_message_root: string;
  deposit_data_root: string;
}
export interface Quote {
  id: string;
  from: string;
  fileName: string;
  to: string;
  chainId: number;
  value: string;
  nonce: string;
  gasLimit: string;
  gasPrice: string;
  fee: string;
  data: string;
  rows: DepositRow[];
}
export interface DepositStatus {
  hash: string;
  state:
    | 'unknown'
    | 'unseen'
    | 'pending'
    | 'included'
    | 'confirmed'
    | 'reverting'
    | 'reverted'
    | 'replaced'
    | 'rejected';
  confirmations: number;
  value: string;
  from: string;
  detail: string;
  blockNumber: number | null;
  feeWei: string | null;
  entries: {
    pubkey: string;
    withdrawalCredentials: string;
    amountGwei: string;
    depositIndex: string;
  }[];
}
export type DepositLookup =
  { kind: 'found'; status: DepositStatus } | { kind: 'notFound' | 'notDeposit' };
export function awaitingDeposit(state: DepositStatus['state']) {
  return ['unknown', 'unseen', 'pending', 'included', 'reverting'].includes(state);
}
export const removeDepositHistory = (profile: string, hashes: string[]) =>
  invoke<string[]>('remove_deposit_history', { profile, hashes });
export const listDepositTransactions = (profile: string) =>
  invoke<string[]>('list_deposit_transactions', { profile });
export const lookupDepositTransaction = (profile: string, hash: string) =>
  invoke<DepositLookup>('lookup_deposit_transaction', { profile, hash });
export const readDeposit = (profile: string, path: string) =>
  invoke<DepositRow[]>('read_deposit_file', { profile, path });
export const prepareDeposit = (profile: string, path: string, pubkeys: string[]) =>
  invoke<Quote>('prepare_wallet_deposit', { profile, path, pubkeys });
export const submitDeposit = (profile: string, id: string, signed: string) =>
  invoke<DepositStatus>('submit_wallet_deposit', { profile, id, signed });
export const depositStatus = (profile: string) =>
  invoke<DepositStatus | null>('wallet_deposit_status', { profile });
export const retryDeposit = (profile: string, hash: string) =>
  invoke<DepositStatus>('retry_wallet_deposit', { profile, hash });

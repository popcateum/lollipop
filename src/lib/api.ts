import { Channel, invoke, isTauri } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';

export const desktop = isTauri();
export const roles = ['execution', 'beacon', 'validator'] as const;
export type Role = typeof roles[number];
export type Page = 'overview' | Role | 'wallet' | 'logs' | 'settings';
export const roleNames: Record<Role, string> = { execution: '실행 노드', beacon: '비콘 노드', validator: '검증자' };
export const binaries: Record<Role, string> = { execution: 'gpop', beacon: 'poprysm beacon', validator: 'poprysm validator' };
export interface NodeStatus {
  role: Role;
  running: boolean;
  waitingForSync?: boolean;
  pid: number | null;
  lastError: string | null;
  ownershipUncertain: boolean;
}
export interface Snapshot {
  nodes: NodeStatus[];
  storageUsage?: (Record<Role, number | null> & { measuredAt: number | null }) | null;
  chainId: number | null;
  blockHeight: number | null;
  executionPeers: number | null;
  executionSyncing: boolean | null;
  executionSyncCurrentBlock: number | null;
  executionSyncHighestBlock: number | null;
  headSlot: number | null;
  beaconPeers: number | null;
  beaconSyncing: boolean | null;
  beaconReadyForSigning?: boolean | null;
  finalizedEpoch: number | null;
  latestBlockTime: number | null;
  syncDistance: number | null;
  lastAttestedSlot: number | null;
  rpcError: string | null;
  startingApis?: Role[];
}
export interface Settings {
  dataDir: string;
  feeRecipient: string | null;
  walletPasswordFile: string | null;
  graffiti: string;
  doppelganger: boolean;
  groupStartValidator: boolean;
}
export interface SessionOutput {
  bytes: number[];
  exitCode: number | null;
  depositFile: string | null;
  error: string | null;
  pubkeys: string[];
}

export const getSnapshot = () => invoke<Snapshot>('get_snapshot');
export const getSettings = () => invoke<Settings>('get_settings');
export const saveSettings = (settings: Settings, expectedProfile: string, newWalletPassword: string | null = null) =>
  invoke<Settings>('save_settings', { settings, expectedProfile, newWalletPassword });
export const controlNodeGroup = (start: boolean) => invoke<void>('control_node_group', { start });
export const controlNode = (role: Role, start: boolean) => invoke<void>(start ? 'start_node' : 'stop_node', { role });
export const getLogs = (role: Role, limit = 150) => invoke<string[]>('get_logs', { role, limit });
export async function subscribeLogs(role: Role, onRows: (rows: string[]) => void): Promise<() => Promise<void>> {
  const channel = new Channel<string[]>(onRows);
  const id = await invoke<string>('subscribe_logs', { role, channel });
  return () => invoke<void>('unsubscribe_logs', { id });
}
export const startKeySession = (outputDir: string, withdrawalAddress: string, count: number, terms: { compounding: boolean; amountGwei: number }) =>
  invoke<string>('start_key_session', { outputDir, withdrawalAddress, count, terms });
export const startImportSession = (keysDir: string, previouslySigned: boolean, historyFile: string | null, previousSignerStopped: boolean, accountPassword: string) =>
  invoke<string>('start_import_session', { keysDir, previouslySigned, historyFile, previousSignerStopped, accountPassword });
export const readKeySession = (id: string) => invoke<SessionOutput>('read_key_session', { id });
export const writeKeySession = (id: string, input: string) => invoke<void>('write_key_session', { id, input });
export const copyRecoveryPhrase = (id: string, phrase: string) => invoke<void>('copy_recovery_phrase', { id, phrase });
export const closeKeySession = (id: string) => invoke<void>('close_key_session', { id });
export async function pickPath(directory: boolean) {
  return open({ directory, multiple: false });
}
export const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);
export function numberText(value: number | null | undefined) {
  return value == null ? '—' : value.toLocaleString('ko-KR');
}
export function nodeState(node: NodeStatus | undefined) {
  if (!node) return '확인 대기';
  return node.waitingForSync ? '동기화 대기 중' : node.running ? '실행 중' : node.lastError ? '오류' : '중지됨';
}
export function syncState(value: boolean | null | undefined) {
  return value == null ? '응답 대기' : value ? '동기화 중' : '동기화 완료';
}

export type BootMode = 'off' | 'node' | 'validator';
export const getBootRoles = () => invoke<BootMode>('get_boot_roles');
export const setBootRoles = (mode: BootMode) => invoke<void>('set_boot_roles', { mode });
export const exportBootService = (outputDir: string) => invoke<string>('export_boot_service', { outputDir });

export interface ValidatorStatus {
  index: string | null;
  status: string;
  balanceGwei: string | null;
  observedAt: number;
}
export interface Distribution {
  version: string;
  updatesEnabled: boolean;
  depositPageEnabled: boolean;
}
export const getValidatorParticipation = (profile: string, pubkeys: string[]) =>
  invoke<number>('get_validator_participation', { profile, pubkeys });
export const getValidatorStatus = (pubkey: string) => invoke<ValidatorStatus>('get_validator_status', { pubkey });
export const listImportedValidatorKeys = (profile: string) =>
  invoke<string[]>('list_imported_validator_keys', { profile });
export const removeImportedValidatorKeys = (profile: string, pubkeys: string[], all: boolean) =>
  invoke<string[]>('remove_imported_validator_keys', { profile, pubkeys, all });
export const exportSlashingHistory = (profile: string, destination: string) =>
  invoke<string>('export_slashing_history', { profile, destination });
export interface DepositReceipt {
  state: 'unknown' | 'awaitingReceipt' | 'reverted' | 'noMatchingDeposit' | 'depositIncluded';
  blockNumber: number | null;
  confirmations: number | null;
}
export const getDepositReceipt = (txHash: string, pubkey: string) => invoke<DepositReceipt>('get_deposit_receipt', { txHash, pubkey });
export const getDistribution = () => invoke<Distribution>('get_distribution');
export const openDepositPage = () => invoke<void>('open_deposit_page');
export const checkUpdate = () => invoke<string | null>('check_update');
export const applyUpdate = (version: string) => invoke<void>('apply_update', { version });

export interface ExecutionOptions {
  historyChain: string;
  syncMode: 'snap' | 'full'; nat: 'any' | 'upnp' | 'pmp' | 'none';
  httpIp: string; rpcPort: number; enginePort: number; p2pPort: number; discoveryPort: number;
  maxPeers: number; noDiscovery: boolean; jsonLogs: boolean;
}
export interface BeaconOptions {
  syncMode: 'genesis' | 'checkpoint';
  checkpointSyncUrl: string;
  enableUpnp: boolean;
  httpIp: string; restPort: number; grpcPort: number; metricsPort: number;
  tcpPort: number; udpPort: number; quicPort: number; maxPeers: number;
  noDiscovery: boolean; subscribeAllSubnets: boolean;
  advanced?: Record<string, number>;
  peers?: string[];
  additionalBootnodes?: string[];
}
export interface BeaconFlag { name: string; label: string; defaultValue: number; min: number; max: number }
export interface ClientOptions { execution: ExecutionOptions; beacon: BeaconOptions }
export const saveLaunchOptions = (profile: string, options: Partial<ClientOptions>) =>
  invoke<void>('save_launch_options', {profile, options});
export const executeRpc = (profile: string, command: string) =>
  invoke<string>('execute_rpc', {profile, command});
export type SyncScope = 'execution' | 'beacon' | 'both' | { withBeaconPeerId: { execution: boolean; beacon: boolean } };
export const resetSyncData = (profile: string, scope: SyncScope) => invoke<void>('reset_sync_data', {profile, scope});
export interface ExecutionAccount { address: string; fileName: string }
export const listExecutionAccounts = (profile: string) => invoke<ExecutionAccount[]>('list_execution_accounts', {profile});
export const exportExecutionAccount = (profile: string, fileName: string, destination: string) =>
  invoke<void>('export_execution_account', {profile, fileName, destination});
export const revealExecutionAccount = (profile: string, fileName: string) =>
  invoke<void>('reveal_execution_account', {profile, fileName});
export const createExecutionAccount = (profile: string, password: string) =>
  invoke<ExecutionAccount>('create_execution_account', {profile, password});
export type NodeQuery = 'clientVersion' | 'chainId' | 'latestBlock' | 'executionPeers' | 'executionSync' | 'accounts'
  | 'beaconVersion' | 'beaconSync' | 'beaconPeers' | 'finality' | 'genesis'
  | { balance: {address: string} } | { header: {slot: string} };
export const queryNodeApi = (profile: string, query: NodeQuery) => invoke<unknown>('query_node_api', { profile, query });

export interface Network {
  walletReady: boolean;
  clients: ClientOptions;
  beaconAdvancedFlags: BeaconFlag[];
  isolatedExecution: boolean;
  isolatedBeacon: boolean;
  name: string;
  chainId: number;
  mainnet: boolean;
}
export const getNetwork = () => invoke<Network>('get_network');
export const configureRehearsal = (dataDir: string, manifestFile: string) =>
  invoke<Settings>('configure_rehearsal', { dataDir, manifestFile });

export interface RuntimeControls {
  trayAvailable: boolean;
  closeToTray: boolean;
  exiting: boolean;
  platform: string;
}
export const getRuntimeControls = () => invoke<RuntimeControls>('get_runtime_controls');
export const requestCompleteExit = () => invoke<void>('request_complete_exit');
export const hideToTray = () => invoke<void>('hide_to_tray');

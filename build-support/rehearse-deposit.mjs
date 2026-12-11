// Run the desktop's signed deposit path against a disposable loopback EVM.
import { spawn } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:net';
import { join } from 'node:path';
import { setTimeout as wait } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { ContractFactory, JsonRpcProvider, keccak256, toBeHex } from 'ethers';

const [artifacts, anvil = 'anvil'] = process.argv.slice(2);
if (!artifacts)
  throw new Error(
    'Usage: node build-support/rehearse-deposit.mjs <deposit-contracts/artifacts> [anvil executable]'
  );
const root = fileURLToPath(new URL('../', import.meta.url));
const standard = '0x909ca70000000000000000000000000000000001';
const batch = '0xB58274b42eC0e792a95dBF97a3Fdbdaa3485cE5b';

async function freePort() {
  const listener = createServer();
  await new Promise((resolve, reject) =>
    listener.once('error', reject).listen(0, '127.0.0.1', resolve)
  );
  const port = listener.address().port;
  await new Promise((resolve, reject) =>
    listener.close((error) => (error ? reject(error) : resolve()))
  );
  return port;
}

async function installContracts(provider) {
  const signer = await provider.getSigner();
  async function deploy(name, target, hash, args) {
    const artifact = JSON.parse(await readFile(join(artifacts, name + '.json'), 'utf8'));
    const contract = await new ContractFactory(artifact.abi, artifact.bytecode, signer).deploy(
      ...args
    );
    await contract.waitForDeployment();
    const address = await contract.getAddress();
    const runtime = await provider.getCode(address);
    if (keccak256(runtime) !== hash) throw new Error('Unexpected runtime for ' + name);
    await provider.send('anvil_setCode', [target, runtime]);
    return address;
  }
  const deployed = await deploy(
    'deposit_contract',
    standard,
    '0x6c029a231254fadb724d63be769f75eedd66362df034a3e663252b49d062a666',
    []
  );
  // Keep the standard constructor's empty-tree hashes when relocating its runtime.
  for (let slot = 0; slot < 65; slot++) {
    const value = await provider.getStorage(deployed, slot);
    if (BigInt(value) !== 0n)
      await provider.send('anvil_setStorageAt', [standard, toBeHex(slot, 32), value]);
  }
  await deploy(
    'BatchDepositV2',
    batch,
    '0x9f1e530e0836b6d73b0e95f5f205f874fcff381ee22816b63978a9d770198067',
    [standard]
  );
}

const port = await freePort();
const url = 'http://127.0.0.1:' + port;
const node = spawn(
  anvil,
  [
    '--host',
    '127.0.0.1',
    '--port',
    String(port),
    '--chain-id',
    '1213',
    '--hardfork',
    'osaka',
    '--accounts',
    '1',
    '--gas-limit',
    '60000000',
    '--quiet',
  ],
  { stdio: 'ignore' }
);
let launchError, provider;
node.once('error', (err) => {
  launchError = err;
});
try {
  for (let attempt = 0; ; attempt++) {
    if (launchError) throw launchError;
    if (node.exitCode !== null || attempt === 100) throw new Error('Local Anvil failed to start');
    const reply = await fetch(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      redirect: 'error',
      body: JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'web3_clientVersion', params: [] }),
      signal: AbortSignal.timeout(1000),
    })
      .then((r) => r.json())
      .catch(() => null);
    if (reply?.result?.toLowerCase().includes('anvil')) break;
    await wait(100);
  }
  provider = new JsonRpcProvider(url, 1213, { staticNetwork: true, cacheTimeout: -1 });
  provider.pollingInterval = 50;
  await installContracts(provider);
  const child = spawn(
    'cargo',
    [
      'test',
      '--locked',
      '-p',
      'lollipop-desktop',
      'isolated_evm_deposit_submission_and_confirmation',
      '--',
      '--ignored',
    ],
    { cwd: root, stdio: 'inherit', env: { ...process.env, LOLLIPOP_TEST_ANVIL_PORT: String(port) } }
  );
  const code = await new Promise((resolve, reject) =>
    child.once('error', reject).once('exit', resolve)
  );
  if (code !== 0) throw new Error('Deposit transaction rehearsal failed');
} finally {
  provider?.destroy();
  node.kill();
}

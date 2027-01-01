// Developer-side offline input verification only. Does not install or run Paseo.
import { createHash } from 'node:crypto';
import { constants } from 'node:fs';
import { open } from 'node:fs/promises';
import { basename, join } from 'node:path';
import { pathToFileURL } from 'node:url';

// The exact official Linux layers pinned by test-rust-vm-linux-paseo.mjs.
// These are regression pins, not manufacturer signature verification.
export const release = Object.freeze({
  version: '0.22.4', os: 'linux', arch: 'arm64',
  registry: 'ghcr.io/getpaseo/paseo',
  manifest: 'sha256:0f8cb4d4f94d2dfde06a02a574ffd3286bfda06239448813a2b76b9d7e19e576',
  layers: Object.freeze([
    Object.freeze({file: 'paseo-arm64.tar.gz', bytes: 45491483, sha256: '2f92cb82e8c97724f654f9ae065b3e92ad7ed9a1902abc552809a424a22f267e'}),
    Object.freeze({file: 'node-layer-arm64.tar.gz', bytes: 50078470, sha256: '042c2244eb12952989fd54fc98cf6e825a5c90ca290a0b2bc18288496fd8e684'}),
  ]),
  guestPlugins: Object.freeze(['paseo-host-shell-request-plugin']),
});

export async function verifyLayer(directory, layer) {
  if (basename(layer.file) !== layer.file || !/^[a-f0-9]{64}$/.test(layer.sha256))
    throw new Error('Invalid layer pin');
  const handle = await open(join(directory, layer.file),
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await handle.stat({bigint: true});
    if (!before.isFile() || before.size <= 0n) throw new Error(layer.file + ': not a nonempty regular file');
    if (layer.bytes !== undefined && before.size !== BigInt(layer.bytes)) throw new Error(layer.file + ': size mismatch');
    const hash = createHash('sha256');
    for await (const chunk of handle.createReadStream({autoClose: false})) hash.update(chunk);
    const after = await handle.stat({bigint: true});
    if (before.size !== after.size || before.mtimeNs !== after.mtimeNs || before.ctimeNs !== after.ctimeNs)
      throw new Error(layer.file + ': changed during verification');
    if (hash.digest('hex') !== layer.sha256) throw new Error(layer.file + ': SHA256 mismatch');
    return {file: layer.file, sha256: layer.sha256, bytes: before.size.toString()};
  } finally {
    await handle.close();
  }
}

export async function verifyPack(directory) {
  const layers = [];
  for (const layer of release.layers) layers.push(await verifyLayer(directory, layer));
  return {
    component: 'relyra-guest-paseo',
    version: release.version, os: release.os, arch: release.arch,
    registry: release.registry, manifest: release.manifest,
    status: 'verified-inputs-only',
    layers, previouslyTestedGuestPlugins: release.guestPlugins,
    installed: false,
  };
}

if (process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url) {
  if (process.argv.length !== 3) {
    console.error('Usage: node verify-pack.mjs <offline-artifacts-directory>');
    process.exitCode = 64;
  } else {
    try {
      console.log(JSON.stringify(await verifyPack(process.argv[2]), null, 2));
    } catch (error) {
      // Do not leak absolute build-system paths into logs.
      console.error('relyra guest Paseo inputs unavailable or invalid (' +
        (error.code ?? 'integrity check failed') + '); not installed');
      process.exitCode = 1;
    }
  }
}

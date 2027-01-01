import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, readFile, writeFile, symlink, mkdir, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { release, verifyLayer, verifyPack } from './verify-pack.mjs';

test('pins are exactly those of the previous Linux ARM64 integration test', async () => {
  assert.equal(release.version, '0.22.4');
  assert.equal(release.arch, 'arm64');
  assert.equal(release.layers.length, 2);
  const linuxTest = await readFile(new URL('../../test-rust-vm-linux-paseo.mjs', import.meta.url), 'utf8');
  for (const layer of release.layers) {
    assert(linuxTest.includes(layer.file));
    assert(linuxTest.includes(layer.sha256));
  }
  assert.deepEqual(release.guestPlugins, ['paseo-host-shell-request-plugin']);
});

test('accepts a pinned fixture, rejects wrong, missing, directory and symlink inputs', async () => {
  const root = await mkdtemp(join(tmpdir(), 'relyra-paseo-verify-'));
  const cleanup = () => rm(root, {recursive: true, force: true});
  try {
    const payload = 'test-only archive';
    const sha256 = createHash('sha256').update(payload).digest('hex');
    await writeFile(join(root, 'test.tar.gz'), payload);
    assert.deepEqual(await verifyLayer(root, {file: 'test.tar.gz', sha256}),
      {file: 'test.tar.gz', sha256, bytes: String(Buffer.byteLength(payload))});
    await assert.rejects(verifyLayer(root, {file: 'test.tar.gz', sha256: '0'.repeat(64)}), /SHA256 mismatch/);
    await assert.rejects(verifyLayer(root, {file: 'test.tar.gz', sha256, bytes: 1}), /size mismatch/);
    await assert.rejects(verifyLayer(root, {file: 'missing.tar.gz', sha256}), {code: 'ENOENT'});
    await mkdir(join(root, 'directory.tar.gz'));
    await assert.rejects(verifyLayer(root, {file: 'directory.tar.gz', sha256}));
    await symlink('test.tar.gz', join(root, 'link.tar.gz'));
    await assert.rejects(verifyLayer(root, {file: 'link.tar.gz', sha256}));
    await assert.rejects(verifyLayer(root, {file: '../test.tar.gz', sha256}), /Invalid layer pin/);
    await assert.rejects(verifyPack(root), {code: 'ENOENT'});
    await writeFile(join(root, release.layers[0].file), payload);
    await assert.rejects(verifyPack(root), /size mismatch/);
  } finally {
    await cleanup();
  }
});

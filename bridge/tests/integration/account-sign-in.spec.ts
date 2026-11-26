import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import type { AccountStatusResult } from '../../src/types.js';
import { createDshHarness, type DshTestHarness } from './harness.js';

interface AccountState {
  status: 'signed-out' | 'credential-stored';
  attempt: {
    id: string;
    phase: string;
    authorizeUrl?: string;
    errorCode?: string;
  } | null;
}

const fixtureToken = ['fixture', 'account', 'token'].join('-');

const fakeSecretTool = `#!/usr/bin/env node
const fs = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const [command, ...args] = process.argv.slice(2);
const attributes = args.filter((value) => !value.startsWith('--'));
if (!['store', 'lookup', 'clear'].includes(command) || attributes.length !== 6) process.exit(2);
if (attributes[0] !== 'application' || attributes[1] !== 'dsh-libadwaita' ||
    attributes[2] !== 'dsh-home' || attributes[4] !== 'credential-key') process.exit(2);
const dir = process.env.DSH_LIBADWAITA_TEST_KEYRING_DIR;
if (!dir) process.exit(2);
fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
const file = path.join(dir, createHash('sha256').update(attributes.join('\0')).digest('hex'));
if (command === 'lookup') {
  if (!fs.existsSync(file)) process.exit(1);
  process.stdout.write(fs.readFileSync(file));
} else if (command === 'store') {
  if (process.env.DSH_LIBADWAITA_TEST_SECRET_MODE === 'fail-store' &&
      attributes[5] === 'deepseek-account-platform/default') process.exit(3);
  const input = fs.readFileSync(0);
  fs.writeFileSync(file, input, { mode: 0o600 });
} else if (fs.existsSync(file)) fs.unlinkSync(file);
`;

class MockAccountPlatform {
  readonly server = http.createServer((req, res) => void this.handle(req, res));
  origin = '';
  challenge = '';
  state = '';
  redirectUri = '';
  exchangeCount = 0;
  error: Error | undefined;

  async start(): Promise<void> {
    await new Promise<void>((resolve) => this.server.listen(0, '127.0.0.1', resolve));
    const address = this.server.address();
    if (address === null || typeof address === 'string') throw new Error('No mock port');
    this.origin = `http://127.0.0.1:${address.port}`;
  }

  async close(): Promise<void> {
    this.server.closeAllConnections();
    await new Promise<void>((resolve) => this.server.close(() => resolve()));
  }

  private async handle(req: http.IncomingMessage, res: http.ServerResponse): Promise<void> {
    try {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(Buffer.from(chunk));
      const body = JSON.parse(Buffer.concat(chunks).toString('utf8')) as Record<string, string>;
      let data: object;
      if (req.url === '/auth-api/v0/dsh/auth_init') {
        this.challenge = body.code_challenge;
        this.state = body.state;
        this.redirectUri = body.redirect_uri;
        assert.equal(body.login_source, 'desktop');
        assert.match(this.redirectUri, /^http:\/\/127\.0\.0\.1:\d+\/oauth\/callback$/);
        data = {
          authorize_url: `${this.origin}/dsh/authorize?state=${this.state}`,
          authorize_id: 'mock-authorization',
          expires_in: 30,
        };
      } else if (req.url === '/auth-api/v0/dsh/auth_exchange') {
        this.exchangeCount++;
        assert.equal(body.code, 'fixture-code');
        assert.equal(body.redirect_uri, this.redirectUri);
        assert.match(body.device_id, /^[0-9a-f-]{36}$/i);
        assert.equal(
          createHash('sha256').update(body.code_verifier).digest('base64url'),
          this.challenge,
        );
        data = { token: fixtureToken, authorized_url: `${this.origin}/dsh/authorized` };
      } else if (
        req.url === '/auth-api/v0/dsh/auth_cancel' ||
        req.url === '/auth-api/v0/users/logout'
      ) {
        data = {};
      } else {
        res.writeHead(404).end();
        return;
      }
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ code: 0, data: { biz_code: 0, biz_data: data } }));
    } catch (error) {
      this.error = error instanceof Error ? error : new Error(String(error));
      res.writeHead(400).end();
    }
  }
}

async function initialize(harness: DshTestHarness): Promise<void> {
  await harness.transport.request('libadwaita/initialize', {
    clientVersion: '0.1.0',
    protocolVersion: 1,
  });
}

async function state(harness: DshTestHarness): Promise<AccountState> {
  const result = (await harness.transport.request(
    'libadwaita/account/status',
    {},
  )) as AccountStatusResult;
  return result.state as AccountState;
}

async function waitForState(
  harness: DshTestHarness,
  predicate: (value: AccountState) => boolean,
): Promise<AccountState> {
  const deadline = Date.now() + 5000;
  do {
    const value = await state(harness);
    if (predicate(value)) return value;
    await new Promise((resolve) => setTimeout(resolve, 30));
  } while (Date.now() < deadline);
  throw new Error('Account state did not settle');
}

function optionsFor(origin: string, rootDir: string, tool: string, preserveRoot = false) {
  return {
    rootDir,
    preserveRoot,
    env: {
      DSH_LIBADWAITA_SECRET_TOOL: tool,
      DSH_LIBADWAITA_TEST_KEYRING_DIR: path.join(rootDir, 'keyring'),
    },
    extraCordisPatch:
      `- id: deepseek-account
  name: '@deepseek-ai/dsh-deepseek-account'
  config:
    platformOrigin: ` +
      origin +
      `
    allowLoopbackHttp: true
    rewriteBrowserOrigin: true
`,
  };
}

describe('native account sign-in', () => {
  it('validates callback state, exchanges PKCE, and retains grant after restart without exposing it in RPCs', async () => {
    const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-account-test-'));
    const tool = path.join(rootDir, 'secret-tool-fixture');
    fs.writeFileSync(tool, fakeSecretTool, { mode: 0o700 });
    const platform = new MockAccountPlatform();
    await platform.start();
    let harness: DshTestHarness | undefined;
    try {
      harness = await createDshHarness(undefined, optionsFor(platform.origin, rootDir, tool, true));
      await initialize(harness);
      assert.equal((await state(harness)).status, 'signed-out');
      const start = (await harness.transport.request(
        'libadwaita/account/sign-in',
        {},
      )) as AccountStatusResult;
      assert.ok((start.state as AccountState).attempt?.id);
      const waiting = await waitForState(
        harness,
        (current) => current.attempt?.phase === 'waiting-browser',
      );
      assert.equal(new URL(waiting.attempt?.authorizeUrl ?? '').origin, platform.origin);
      assert.equal(waiting.attempt?.id, (start.state as AccountState).attempt?.id);
      const rejected = await fetch(`${platform.redirectUri}?code=fixture-code&state=invalid`);
      assert.equal(rejected.status, 400);
      assert.equal(platform.exchangeCount, 0);
      const callback = await fetch(
        `${platform.redirectUri}?code=fixture-code&state=${platform.state}`,
        { redirect: 'manual' },
      );
      assert.equal(callback.status, 302);
      assert.equal(new URL(callback.headers.get('location') ?? '').pathname, '/dsh/authorized');
      const success = await waitForState(
        harness,
        (current) => current.status === 'credential-stored',
      );
      assert.equal(success.attempt?.phase, 'succeeded');
      assert.equal(JSON.stringify(success).includes(fixtureToken), false);
      for (const method of ['read', 'modify', 'delete']) {
        await assert.rejects(
          harness.transport.request(`libadwaita/credentials/records/${method}`, {
            key: 'deepseek-account-platform/default',
          }),
          /Use account settings/,
        );
      }
      assert.equal(platform.error, undefined);
      assert.equal(platform.exchangeCount, 1);
      assert.equal(fs.existsSync(path.join(harness.homeDir, '.credentials.yaml')), false);
      await harness.cleanup();
      harness = undefined;
      harness = await createDshHarness(undefined, optionsFor(platform.origin, rootDir, tool));
      await initialize(harness);
      const restored = await state(harness);
      assert.equal(restored.status, 'credential-stored');
      assert.equal(restored.attempt, null);
      await harness.transport.request('libadwaita/account/sign-out', {});
      assert.equal((await state(harness)).status, 'signed-out');
    } finally {
      await harness?.cleanup();
      await platform.close();
      fs.rmSync(rootDir, { recursive: true, force: true });
    }
  });

  it('cancels an active attempt without ever storing a grant', async () => {
    const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-account-cancel-'));
    const tool = path.join(rootDir, 'secret-tool-fixture');
    fs.writeFileSync(tool, fakeSecretTool, { mode: 0o700 });
    const platform = new MockAccountPlatform();
    await platform.start();
    let harness: DshTestHarness | undefined;
    try {
      harness = await createDshHarness(undefined, optionsFor(platform.origin, rootDir, tool));
      await initialize(harness);
      await harness.transport.request('libadwaita/account/sign-in', {});
      const waiting = await waitForState(
        harness,
        (current) => current.attempt?.phase === 'waiting-browser',
      );
      const cancelled = (await harness.transport.request('libadwaita/account/cancel-sign-in', {
        attemptId: waiting.attempt?.id,
      })) as AccountStatusResult;
      assert.equal((cancelled.state as AccountState).status, 'signed-out');
      assert.equal((cancelled.state as AccountState).attempt?.phase, 'cancelled');
      assert.equal(platform.exchangeCount, 0);
      assert.equal(platform.error, undefined);
    } finally {
      await harness?.cleanup();
      await platform.close();
      fs.rmSync(rootDir, { recursive: true, force: true });
    }
  });

  it('fails closed when the Secret Service cannot commit a grant', async () => {
    const rootDir = fs.mkdtempSync(path.join(os.tmpdir(), 'dsh-account-storage-'));
    const tool = path.join(rootDir, 'secret-tool-fixture');
    fs.writeFileSync(tool, fakeSecretTool, { mode: 0o700 });
    const platform = new MockAccountPlatform();
    await platform.start();
    let harness: DshTestHarness | undefined;
    try {
      const options = optionsFor(platform.origin, rootDir, tool);
      harness = await createDshHarness(undefined, {
        ...options,
        env: { ...options.env, DSH_LIBADWAITA_TEST_SECRET_MODE: 'fail-store' },
      });
      await initialize(harness);
      await harness.transport.request('libadwaita/account/sign-in', {});
      await waitForState(harness, (current) => current.attempt?.phase === 'waiting-browser');
      const callback = await fetch(
        `${platform.redirectUri}?code=fixture-code&state=${platform.state}`,
        { redirect: 'manual' },
      );
      assert.equal(callback.status, 204);
      const failed = await waitForState(harness, (current) => current.attempt?.phase === 'failed');
      assert.equal(failed.status, 'signed-out');
      assert.equal(failed.attempt?.errorCode, 'storage');
      assert.equal(platform.error, undefined);
    } finally {
      await harness?.cleanup();
      await platform.close();
      fs.rmSync(rootDir, { recursive: true, force: true });
    }
  });
});

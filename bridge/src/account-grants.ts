import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { realpath } from 'node:fs/promises';
import path from 'node:path';
import type { CredentialKey, CredentialRecord } from '@deepseek-ai/dsh-credentials';

const ACCOUNT_KEYS = new Set([
  'deepseek-account-platform/default',
  'deepseek-account-platform/device',
]);
const MAX_SECRET_BYTES = 8192;

export function isAccountGrant(key: string): boolean {
  return ACCOUNT_KEYS.has(key);
}

export class AccountGrants {
  private readonly homeHash: Promise<string>;
  private readonly tool: string;
  private readonly pending = new Map<string, Promise<void>>();

  constructor(
    home = process.env.DSH_HOME,
    tool = process.env.DSH_LIBADWAITA_SECRET_TOOL || 'secret-tool',
  ) {
    this.tool = tool;
    this.homeHash =
      home && path.isAbsolute(home)
        ? realpath(home).then((canonical) => createHash('sha256').update(canonical).digest('hex'))
        : Promise.reject(new Error('Account credential storage unavailable'));
    void this.homeHash.catch(() => undefined);
  }

  async read(key: CredentialKey): Promise<CredentialRecord | undefined> {
    const result = await this.execute('lookup', key);
    if (result === undefined) return undefined;
    try {
      const record: unknown = JSON.parse(result);
      if (
        typeof record === 'object' &&
        record !== null &&
        'kind' in record &&
        record.kind === 'grant' &&
        'payload' in record &&
        record.payload !== undefined
      )
        return record as CredentialRecord;
    } catch {}
    throw new Error('Account credential storage is invalid');
  }

  async modify(
    key: CredentialKey,
    mutate: (current: CredentialRecord | undefined) => Promise<CredentialRecord | undefined>,
  ): Promise<{ record: CredentialRecord | undefined; changed: boolean }> {
    return this.exclusive(key, async () => {
      const current = await this.read(key);
      const next = await mutate(current);
      if (next === undefined) return { record: current, changed: false };
      if (next.kind !== 'grant') throw new Error('Account credential must be a grant');
      const value = JSON.stringify(next);
      if (value === undefined || Buffer.byteLength(value) >= MAX_SECRET_BYTES) {
        throw new Error('Account credential is invalid or too large');
      }
      await this.execute('store', key, value);
      return { record: next, changed: true };
    });
  }

  async delete(key: CredentialKey): Promise<boolean> {
    return this.exclusive(key, async () => {
      if ((await this.read(key)) === undefined) return false;
      await this.execute('clear', key);
      return true;
    });
  }

  private async exclusive<T>(key: CredentialKey, operation: () => Promise<T>): Promise<T> {
    const previous = this.pending.get(key) ?? Promise.resolve();
    const active = previous.catch(() => undefined).then(operation);
    const settled = active.then(
      () => undefined,
      () => undefined,
    );
    this.pending.set(key, settled);
    try {
      return await active;
    } finally {
      if (this.pending.get(key) === settled) this.pending.delete(key);
    }
  }

  private async execute(
    command: 'store' | 'lookup' | 'clear',
    key: CredentialKey,
    input?: string,
  ): Promise<string | undefined> {
    const scope = await this.homeHash;
    const args: string[] = [command];
    if (command === 'store') args.push('--label=dsh libadwaita account');
    args.push('application', 'dsh-libadwaita', 'dsh-home', scope, 'credential-key', key);
    return new Promise((resolve, reject) => {
      let done = false;
      let output = '';
      let stderr = '';
      const child = spawn(this.tool, args, { stdio: ['pipe', 'pipe', 'pipe'] });
      const finish = (error?: Error, result?: string) => {
        if (done) return;
        done = true;
        clearTimeout(timeout);
        if (error) reject(error);
        else resolve(result);
      };
      const timeout = setTimeout(() => {
        child.kill();
        finish(new Error('Account credential storage timed out'));
      }, 15000);
      child.stdout.on('data', (chunk: Buffer) => {
        output += chunk.toString('utf8');
        if (Buffer.byteLength(output) > MAX_SECRET_BYTES) {
          child.kill();
          finish(new Error('Account credential storage output exceeded the limit'));
        }
      });
      child.stderr.on('data', (chunk: Buffer) => {
        stderr += chunk.toString('utf8');
        if (Buffer.byteLength(stderr) > MAX_SECRET_BYTES) {
          child.kill();
          finish(new Error('Account credential storage failed'));
        }
      });
      child.stdin.on('error', () => undefined);
      child.on('error', () => finish(new Error('Account credential storage unavailable')));
      child.on('close', (code) => {
        if (command === 'lookup' && code === 1 && stderr.length === 0 && output.length === 0) {
          finish();
        } else if (code === 0) {
          finish(undefined, output);
        } else {
          finish(new Error('Account credential storage failed'));
        }
      });
      child.stdin.end(input);
    });
  }
}

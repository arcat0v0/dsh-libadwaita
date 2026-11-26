import { copyFile, mkdir, readdir, readFile, rm, writeFile } from 'node:fs/promises';

const root = new URL('../', import.meta.url);
const compiled = new URL('dist/src/', root);
const profile = new URL('dist/profile/', root);
const profileSource = new URL('dist/src/', profile);
const {
  name,
  version,
  private: isPrivate,
  type,
  exports,
  engines,
  dsh,
  peerDependencies,
} = JSON.parse(await readFile(new URL('package.json', root), 'utf8'));

await rm(profile, { recursive: true, force: true });
await mkdir(profileSource, { recursive: true });
await copyFile(new URL('cordis.patch.yml', root), new URL('cordis.patch.yml', profile));
for (const entry of await readdir(compiled, { withFileTypes: true })) {
  if (entry.isFile() && entry.name.endsWith('.js')) {
    await copyFile(new URL(entry.name, compiled), new URL(entry.name, profileSource));
  }
}
const manifest = {
  name,
  version,
  private: isPrivate,
  type,
  exports,
  engines,
  dsh,
  peerDependencies,
};
await writeFile(new URL('package.json', profile), JSON.stringify(manifest, null, 2) + '\n');

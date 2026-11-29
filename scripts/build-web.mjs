import { execFileSync } from 'node:child_process';
import { mkdirSync } from 'node:fs';
import { resolve, join } from 'node:path';

const root = resolve(import.meta.dir, '..');
const run = (command, args) => execFileSync(command, args, { cwd: root, stdio: 'inherit' });
run('cargo', ['build', '--locked', '--release', '-p', 'velocore-web', '--target', 'wasm32-unknown-unknown']);
const metadata = JSON.parse(execFileSync('cargo', ['metadata', '--no-deps', '--format-version', '1'], { cwd: root, encoding: 'utf8' }));
const output = join(root, 'examples/web/pkg');
mkdirSync(output, { recursive: true });
run('wasm-bindgen', ['--target', 'web', '--out-dir', output, join(metadata.target_directory, 'wasm32-unknown-unknown/release/velocore_web.wasm')]);

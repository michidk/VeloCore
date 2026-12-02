// Installs the pinned generators on the canonical Linux x86-64 generation host.
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { chmodSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

if (process.platform !== 'linux' || process.arch !== 'x64') throw new Error('Regenerate bindings on Linux x86-64, as CI does. Consuming them works on all supported native targets.');
const destination = fileURLToPath(new URL('../.codex/bindgen/', import.meta.url));
mkdirSync(destination, { recursive: true });
async function download(url, hash) {
	const response = await fetch(url);
	if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
	const bytes = Buffer.from(await response.arrayBuffer());
	if (createHash('sha256').update(bytes).digest('hex') !== hash) throw new Error(`Checksum mismatch: ${url}`);
	return bytes;
}
const cbindgen = await download('https://github.com/mozilla/cbindgen/releases/download/0.29.4/cbindgen-ubuntu22.04', '27ac237e2ad3ffaffc8ecce0c03e3caa1d1b09e691906c3cb0967367ff6d783d');
writeFileSync(join(destination, 'cbindgen'), cbindgen);
chmodSync(join(destination, 'cbindgen'), 0o755);
const temporary = mkdtempSync(join(tmpdir(), 'velocore-bindgen-'));
try {
	const archive = join(temporary, 'jextract.tar.gz');
	writeFileSync(archive, await download('https://download.java.net/java/early_access/jextract/25/2/openjdk-25-jextract+2-4_linux-x64_bin.tar.gz', 'd0cc481abc1adb16fb9514e1c5e0bfc08d38c29228bece667fb5054ceaffaa42'));
	execFileSync('tar', ['-xzf', archive, '-C', destination]);
} finally {
	rmSync(temporary, { recursive: true, force: true });
}
console.log(`Installed cbindgen 0.29.4 and jextract 25-jextract+2-4 in ${destination}`);

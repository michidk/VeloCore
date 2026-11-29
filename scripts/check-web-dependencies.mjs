import { execFileSync } from 'node:child_process';
const tree = execFileSync('cargo', ['tree', '--locked', '-p', 'velocore-web', '--target', 'wasm32-unknown-unknown', '-e', 'normal', '--prefix', 'none', '-f', '{p}'], { encoding: 'utf8' });
const forbidden = ['btleplug', 'mdns-sd', 'socket2', 'mio', 'dbus', 'windows'];
for (const line of tree.split('\n')) {
	if (forbidden.includes(line.split(' ')[0])) throw new Error(`Native dependency in browser package: ${line}`);
}
console.log('Browser package contains no native Bluetooth, socket or discovery dependencies.');

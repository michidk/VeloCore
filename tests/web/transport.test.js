import { test, expect, afterEach } from 'bun:test';
import * as ble from '../../crates/velocore-web/src/bluetooth.js';
import { installBrowser, MockDevice, FTMS, BIKE, CONTROL } from './mock-bluetooth.js';

const sessions = [];
afterEach(() => { for (const session of sessions.splice(0)) ble.dispose(session); });

test('device chooser runs synchronously with required and optional service permissions', async () => {
	const browser = installBrowser();
	const result = ble.requestDevice(FTMS, [FTMS]);
	expect(browser.requestCount).toBe(1);
	expect(browser.options).toEqual({ filters: [{ services: [FTMS] }], optionalServices: [FTMS] });
	expect((await result).id).toBe('browser-trainer');
});

test('unsupported and insecure browsers give actionable errors; cancellation propagates', async () => {
	const browser = installBrowser();
	globalThis.isSecureContext = false;
	expect(() => ble.requestDevice(FTMS, [])).toThrow('HTTPS');
	globalThis.isSecureContext = true;
	delete browser.adapter.requestDevice;
	expect(ble.support().bluetooth).toBe(false);
	expect(() => ble.requestDevice(FTMS, [])).toThrow('does not support');
	browser.adapter.requestDevice = () => Promise.reject(new DOMException('Chooser dismissed', 'NotFoundError'));
	await expect(ble.requestDevice(FTMS, [])).rejects.toThrow('Chooser dismissed');
});

test('notifications preserve DataView offsets and listeners are cleaned on loss and disposal', async () => {
	const device = new MockDevice(); installBrowser(device);
	const received = [];
	const session = ble.createSession(device, (...args) => received.push(args)); sessions.push(session);
	await ble.connect(session); await ble.subscribe(session, FTMS, BIKE); await ble.subscribe(session, FTMS, BIKE);
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(1);
	device.chars.get(BIKE).emit([1, 2, 3]);
	expect([...received[0][2]]).toEqual([1, 2, 3]);
	device.gatt.disconnect();
	expect(received.at(-1)[0]).toBe('disconnected');
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
	await ble.connect(session); await ble.subscribe(session, FTMS, BIKE);
	ble.dispose(session); ble.dispose(session);
	expect(device.listenerCount('gattserverdisconnected')).toBe(0);
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
});

test('failed and cancelled subscription attempts release their listener', async () => {
	const device = new MockDevice(); installBrowser(device);
	const session = ble.createSession(device, () => {}); sessions.push(session);
	device.chars.get(BIKE).failSubscribe = true;
	await expect(ble.subscribe(session, FTMS, BIKE)).rejects.toThrow('denied');
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
	device.chars.get(BIKE).failSubscribe = false;
	let finish;
	device.chars.get(BIKE).startNotifications = () => new Promise(resolve => { finish = resolve; });
	const pending = ble.subscribe(session, FTMS, BIKE);
	while (!finish) await Promise.resolve();
	ble.dispose(session); finish();
	await expect(pending).rejects.toThrow('disposed');
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
});

test('writes select response semantics and granted devices never open a chooser', async () => {
	const device = new MockDevice(), browser = installBrowser(device);
	const session = ble.createSession(device, () => {}); sessions.push(session);
	await ble.connect(session);
	await ble.write(session, FTMS, CONTROL, Uint8Array.of(0), true);
	await ble.write(session, FTMS, CONTROL, Uint8Array.of(7), false);
	expect(device.chars.get(CONTROL).writes).toEqual([[0], [7]]);
	expect(await ble.grantedDevices()).toEqual([device]); expect(browser.requestCount).toBe(0);
	delete browser.adapter.getDevices;
	expect(() => ble.grantedDevices()).toThrow('Select the device again');
});

test('write copies borrowed Wasm memory before yielding', async () => {
	const device = new MockDevice(); installBrowser(device);
	const session = ble.createSession(device, () => {}); sessions.push(session);
	await ble.connect(session);
	const memory = new WebAssembly.Memory({ initial: 1 });
	const borrowed = new Uint8Array(memory.buffer, 0, 3); borrowed.set([5, 200, 0]);
	const pending = ble.write(session, FTMS, CONTROL, borrowed, true);
	memory.grow(1);
	await pending;
	expect(device.chars.get(CONTROL).writes).toEqual([[5, 200, 0]]);
});

test('late connection completion after a deadline is disconnected', async () => {
	const device = new MockDevice(); installBrowser(device);
	const session = ble.createSession(device, () => {}); sessions.push(session);
	let finish;
	device.gatt.connect = () => new Promise(resolve => { finish = () => { device.gatt.connected = true; resolve(device.gatt); }; });
	const original = globalThis.setTimeout;
	globalThis.setTimeout = (callback, ms, ...args) => original(callback, ms === 30000 ? 5 : ms, ...args);
	try {
		await expect(ble.connect(session)).rejects.toThrow('timed out');
		finish(); await new Promise(resolve => original(resolve, 5));
		expect(device.gatt.connected).toBe(false);
	} finally { globalThis.setTimeout = original; }
});

test('GATT queue remains serialized after a deadline and invalidates delayed writes', async () => {
	const device = new MockDevice(); installBrowser(device);
	const session = ble.createSession(device, () => {}); sessions.push(session);
	await ble.connect(session);
	let finish, lookups = 0;
	const service = await device.gatt.getPrimaryService(FTMS);
	device.gatt.getPrimaryService = () => { lookups++; return new Promise(resolve => { finish = () => resolve(service); }); };
	const original = globalThis.setTimeout;
	globalThis.setTimeout = (callback, ms, ...args) => original(callback, ms === 12000 ? 10 : ms, ...args);
	try {
		await expect(ble.write(session, FTMS, CONTROL, Uint8Array.of(5, 200, 0), true)).rejects.toThrow('timed out');
		const next = ble.read(session, FTMS, BIKE);
		await Promise.resolve();
		expect(lookups).toBe(1);
		ble.dispose(session); finish();
		await expect(next).rejects.toThrow('disposed');
		expect(device.chars.get(CONTROL).writes).toEqual([]);
	} finally { globalThis.setTimeout = original; }
});

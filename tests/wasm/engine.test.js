import { test, expect, afterEach } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { installBrowser, MockDevice, until, CONTROL, BIKE, HEART, BUTTON, APP } from '../web/mock-bluetooth.js';

const pkg = resolve(import.meta.dir, '../../examples/web/pkg');
const { default: init, VeloCore, capabilities } = await import(pathToFileURL(`${pkg}/velocore_web.js`).href);
await init({ module_or_path: readFileSync(`${pkg}/velocore_web_bg.wasm`) });
let rig, pulse;
afterEach(async () => { clearInterval(pulse); if (rig) { await rig.dispose(); rig.free(); rig = undefined; } });
const road = gradient => ({ gradient, rolling_resistance: 0.004, slope_scale: 1, mass_kg: 85, drag_area_m2: 0.3 });
async function hardware(simulation = true, power = true) {
	const device = new MockDevice('browser-trainer', simulation, power), browser = installBrowser(device);
	rig = new VeloCore(false);
	const chosen = rig.requestDevice(0);
	expect(browser.requestCount).toBe(1);
	const ref = await chosen;
	await rig.connect(0, ref);
	pulse = setInterval(() => device.pulse(), 50);
	await until(() => rig.diagnostics()?.support !== 'initialising');
	return { device, browser, ref };
}

test('Wasm engine controls real Web Bluetooth binding workflow, dynamic ERG and workout ownership', async () => {
	const { device } = await hardware();
	rig.setGears(new Float64Array([0.8, 1.3, 2.0, 3.2]), 2);
	rig.setRide(road(0.03));
	await until(() => rig.diagnostics()?.active_mode === 'sim' && rig.snapshot().cadence_rpm === 90);
	expect(rig.snapshot().cadence_rpm).toBe(90);
	expect(device.chars.get(CONTROL).writes.slice(0, 2)).toEqual([[0], [7]]);
	rig.setMode('erg');
	await until(() => rig.diagnostics()?.active_mode === 'erg');
	const initial = rig.diagnostics().acknowledged_power;
	rig.shift(1);
	await until(() => rig.diagnostics().acknowledged_power > initial);
	const shifted = rig.diagnostics().acknowledged_power;
	device.cadence = 110;
	await until(() => rig.diagnostics().acknowledged_power > shifted);
	rig.setWorkoutPower(200);
	await until(() => rig.diagnostics()?.owner === 'workout' && rig.diagnostics()?.acknowledged_power === 200);
	rig.setRide(road(0.08));
	await new Promise(resolve => setTimeout(resolve, 500));
	expect(rig.diagnostics().acknowledged_power).toBe(200);
	rig.setWorkoutPower(undefined);
	await until(() => rig.diagnostics().owner === 'road' && rig.diagnostics().acknowledged_power !== 200);
	expect(rig.snapshot().gear).toBe(3);
	expect(device.chars.get(CONTROL).writes.some(bytes => bytes[0] === 5)).toBe(true);
}, 15000);

test('Wasm capability checks reject unsupported mode without displaying it as active', async () => {
	await hardware(true, false);
	rig.setRide(road(0.03));
	await until(() => rig.diagnostics()?.active_mode === 'sim');
	rig.setMode('erg');
	await until(() => rig.diagnostics()?.support === 'unsupported');
	expect(rig.diagnostics().selected_mode).toBe('erg');
	expect(rig.diagnostics().active_mode).toBeUndefined();
	expect(() => rig.setGears(new Float64Array([2, 1]), 1)).toThrow();
	expect(() => rig.setWorkoutPower(NaN)).toThrow();
	expect(() => rig.setMode('workout')).toThrow();
}, 10000);

test('sensor and controller roles share links, notify through Rust, reconnect and remove listeners', async () => {
	const { device, ref } = await hardware();
	await rig.connect(2, ref); await rig.connect(3, ref);
	await until(() => rig.snapshot().heart_rate_bpm === 72);
	expect(device.gatt.connections).toBe(1);
	await until(() => device.chars.get(APP).writes.length > 0);
	const before = rig.snapshot().gear;
	// OBC button state has a message type followed by button/value pairs.
	device.chars.get(BUTTON).emit([1, 1, 1]);
	await until(() => rig.snapshot().gear === before + 1);
	expect(rig.snapshot().roles[2].state).toBe(2);
	device.gatt.disconnect();
	await until(() => rig.snapshot().roles[0].state === 0);
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
	await rig.connect(0, ref);
	await until(() => rig.snapshot().roles[0].state === 2);
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(1);
	const disposal = rig.dispose();
	expect(rig.dispose()).toBe(disposal);
	await disposal;
	expect(device.listenerCount('gattserverdisconnected')).toBe(0);
	expect(device.chars.get(BIKE).listenerCount('characteristicvaluechanged')).toBe(0);
	expect(device.chars.get(HEART).listenerCount('characteristicvaluechanged')).toBe(0);
	expect(() => rig.snapshot()).toThrow('disposed');
}, 10000);

test('hiding the tab pauses workout load and requires explicit road resumption', async () => {
	const { device, browser } = await hardware();
	rig.setWorkoutPower(250);
	await until(() => rig.diagnostics()?.acknowledged_power === 250);
	browser.document.hidden = true;
	browser.document.dispatchEvent(new Event('visibilitychange'));
	await until(() => rig.diagnostics()?.owner === 'road' && rig.diagnostics()?.acknowledged_power !== 250);
	const writes = device.chars.get(CONTROL).writes;
	await until(() => writes.some(bytes => bytes[0] === 5 && bytes[1] === 0 && bytes[2] === 0));
	browser.document.hidden = false;
	browser.document.dispatchEvent(new Event('visibilitychange'));
	rig.setRide(road(0.02));
	await until(() => rig.diagnostics()?.active_mode === 'sim');
	expect(browser.document.listenerCount('visibilitychange')).toBe(1);
	await rig.dispose();
	expect(browser.document.listenerCount('visibilitychange')).toBe(0);
}, 10000);

test('permissions, chooser cancellation and unavailable network operations are explicit', async () => {
	const browser = installBrowser();
	rig = new VeloCore(false);
	browser.adapter.requestDevice = () => Promise.reject(new DOMException('User cancelled', 'NotFoundError'));
	await expect(rig.requestDevice(0)).rejects.toMatchObject({ code: 18 });
	expect(() => rig.connect(0, { transport: 'bluetooth', id: 'unapproved', name: '' })).toThrow('Select this device');
	expect(() => rig.connect(3, { transport: 'network', key: 'controller', host: 'localhost', port: 9000 })).toThrow('Raw TCP');
	const count = browser.requestCount;
	expect((await rig.restoreDevices())[0].id).toBe('browser-trainer');
	expect(browser.requestCount).toBe(count);
	expect(capabilities().networkDiscovery).toBe(false);
	delete browser.adapter.getDevices;
	expect(() => rig.restoreDevices()).toThrow('Select the device again');
}, 20000);

test('simulated devices run the shared actor in Wasm without Bluetooth support', async () => {
	installBrowser(); delete navigator.bluetooth;
	rig = new VeloCore(true);
	await rig.connect(0, { transport: 'bluetooth', id: 'trainer', name: 'Simulated trainer' });
	rig.setRide(road(0.03));
	await until(() => rig.diagnostics()?.active_mode === 'sim' && rig.snapshot().cadence_rpm === 90);
	expect(rig.snapshot().cadence_rpm).toBe(90);
}, 10000);


test('a scheduling gap invalidates old workout state and a new host road can resume', async () => {
 await hardware();
 rig.setWorkoutPower(250);
 await until(() => rig.diagnostics()?.acknowledged_power === 250);
 Bun.sleepSync(2100);
 rig.setRide(road(0.02));
 await until(() => rig.diagnostics()?.owner === 'road' && rig.diagnostics()?.active_mode === 'sim');
 expect(rig.diagnostics().acknowledged_power).toBeUndefined();
}, 10000);


test('wall time detects OS sleep even if the browser monotonic clock stops', async () => {
 await hardware();
 rig.setWorkoutPower(250);
 await until(() => rig.diagnostics()?.acknowledged_power === 250);
 const original = Date.now;
 Date.now = () => original() + 60000;
 try {
  rig.setRide(road(0.02));
  await until(() => rig.diagnostics()?.owner === 'road' && rig.diagnostics()?.active_mode === 'sim');
  expect(rig.diagnostics().acknowledged_power).toBeUndefined();
 } finally { Date.now = original; }
}, 10000);

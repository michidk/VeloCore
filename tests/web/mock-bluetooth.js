export const sig = short => `0000${short}-0000-1000-8000-00805f9b34fb`;
export const FTMS = sig('1826'), BIKE = sig('2ad2'), CONTROL = sig('2ad9'), FEATURE = sig('2acc'), RANGE = sig('2ad8');
export const HR = sig('180d'), HEART = sig('2a37');
export const OBC = 'd273f680-d548-419d-b9d1-fa0472345229';
export const BUTTON = 'd273f681-d548-419d-b9d1-fa0472345229';
export const APP = 'd273f683-d548-419d-b9d1-fa0472345229';

class TrackedTarget extends EventTarget {
	listeners = new Map();
	addEventListener(type, listener, ...args) {
		super.addEventListener(type, listener, ...args);
		if (!this.listeners.has(type)) this.listeners.set(type, new Set());
		this.listeners.get(type).add(listener);
	}
	removeEventListener(type, listener, ...args) {
		super.removeEventListener(type, listener, ...args);
		this.listeners.get(type)?.delete(listener);
	}
	listenerCount(type) { return this.listeners.get(type)?.size ?? 0; }
}

export class MockCharacteristic extends TrackedTarget {
	constructor(uuid, bytes = [], onWrite = () => {}) {
		super(); Object.assign(this, { uuid, bytes, onWrite, notifications: false, writes: [], failSubscribe: false });
	}
	async readValue() { return new DataView(Uint8Array.from(this.bytes).buffer); }
	async startNotifications() {
		if (this.failSubscribe) throw new DOMException('Subscription denied', 'SecurityError');
		this.notifications = true; return this;
	}
	async writeValueWithResponse(bytes) { this.writes.push([...bytes]); this.onWrite([...bytes]); }
	async writeValueWithoutResponse(bytes) { this.writes.push([...bytes]); this.onWrite([...bytes]); }
	emit(bytes) {
		// A sliced DataView catches incorrect buffer-offset handling in the adapter.
		const storage = Uint8Array.from([99, ...bytes, 88]);
		this.value = new DataView(storage.buffer, 1, bytes.length);
		this.dispatchEvent(new Event('characteristicvaluechanged'));
	}
}

export class MockDevice extends TrackedTarget {
	constructor(id = 'browser-trainer', simulation = true, power = true) {
		super(); this.id = id; this.name = 'Browser trainer'; this.cadence = 90; this.answer = true;
		const control = new MockCharacteristic(CONTROL, [], bytes => {
			if (this.answer) queueMicrotask(() => control.emit([0x80, bytes[0], 1]));
		});
		this.chars = new Map([
			[CONTROL, control], [FEATURE, new MockCharacteristic(FEATURE, [0, 0, 0, 0, power ? 8 : 0, simulation ? 0x20 : 0, 0, 0])],
			[RANGE, new MockCharacteristic(RANGE, [0, 0, 0xd0, 7, 1, 0])], [BIKE, new MockCharacteristic(BIKE)],
			[HEART, new MockCharacteristic(HEART)], [BUTTON, new MockCharacteristic(BUTTON)], [APP, new MockCharacteristic(APP)],
		]);
		const service = uuid => ({ uuid, getCharacteristic: async id => {
			if (!this.chars.has(id)) throw new DOMException('Missing characteristic', 'NotFoundError');
			return this.chars.get(id);
		} });
		this.gatt = {
			connected: false, connections: 0,
			connect: async () => { this.gatt.connected = true; this.gatt.connections++; return this.gatt; },
			disconnect: () => {
				if (!this.gatt.connected) return;
				this.gatt.connected = false;
				for (const value of this.chars.values()) value.notifications = false;
				this.dispatchEvent(new Event('gattserverdisconnected'));
			},
			getPrimaryServices: async () => [service(FTMS), service(HR), service(OBC)],
			getPrimaryService: async id => service(id),
		};
	}
	pulse() {
		const bike = new Uint8Array(9), view = new DataView(bike.buffer);
		view.setUint16(0, 0x244, true); view.setUint16(2, 3000, true); view.setUint16(4, this.cadence * 2, true);
		view.setInt16(6, 120, true); bike[8] = 85;
		if (this.chars.get(BIKE).notifications) this.chars.get(BIKE).emit(bike);
		if (this.chars.get(HEART).notifications) this.chars.get(HEART).emit([0, 72]);
	}
}

export function installBrowser(device = new MockDevice()) {
	const document = new TrackedTarget(); document.hidden = false;
	let requestCount = 0, options;
	const adapter = {
		requestDevice: value => { requestCount++; options = value; return Promise.resolve(device); },
		getDevices: () => Promise.resolve([device]),
	};
	Object.defineProperty(globalThis, 'navigator', { configurable: true, value: { bluetooth: adapter } });
	Object.defineProperty(globalThis, 'isSecureContext', { configurable: true, writable: true, value: true });
	Object.defineProperty(globalThis, 'document', { configurable: true, value: document });
	return { adapter, document, get requestCount() { return requestCount; }, get options() { return options; } };
}

export async function until(test, timeout = 5000) {
	const end = performance.now() + timeout;
	while (performance.now() < end) { if (test()) return; await new Promise(resolve => setTimeout(resolve, 20)); }
	throw new Error('Timed out waiting for browser engine state');
}

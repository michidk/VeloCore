// Browser objects and event listener lifetimes stay here; trainer behavior stays in Rust.
export function support() {
	return {
		secureContext: globalThis.isSecureContext === true,
		bluetooth: typeof globalThis.navigator?.bluetooth?.requestDevice === 'function',
		rememberedDevices: typeof globalThis.navigator?.bluetooth?.getDevices === 'function',
		networkDiscovery: false,
		rawTcp: false,
	};
}

function failure(code, message) {
	return Object.assign(new Error(message), { code });
}

function bluetooth() {
	const capabilities = support();
	if (!capabilities.secureContext) throw failure('unavailable', 'Web Bluetooth requires HTTPS or localhost.');
	if (!capabilities.bluetooth) throw failure('unavailable', 'This browser does not support Web Bluetooth. Use a supported browser and OS.');
	return navigator.bluetooth;
}

// Intentionally synchronous until requestDevice: user activation must survive the call from a click handler.
export function requestDevice(service, services) {
	return bluetooth().requestDevice({ filters: [{ services: [service] }], optionalServices: services });
}

export function grantedDevices() {
	const adapter = bluetooth();
	if (typeof adapter.getDevices !== 'function') throw failure('unsupported', 'This browser cannot list previously authorized devices. Select the device again.');
	return adapter.getDevices();
}

export function deviceInfo(device) { return { id: device.id, name: device.name ?? '' }; }

export function createSession(device, emit) {
	const session = { device, emit, characteristics: new Map(), subscriptions: new Map(), generation: 0, disposed: false, pending: Promise.resolve() };
	session.disconnected = () => {
		session.generation++;
		clearNotifications(session);
		emit('disconnected', '', new Uint8Array());
	};
	device.addEventListener('gattserverdisconnected', session.disconnected);
	return session;
}

function clearNotifications(session) {
	for (const { characteristic, listener } of session.subscriptions.values()) {
		characteristic.removeEventListener('characteristicvaluechanged', listener);
	}
	session.subscriptions.clear();
	session.characteristics.clear();
}

function active(session) {
	if (session.disposed) throw failure('closed', 'The Bluetooth session has been disposed.');
	if (!session.device.gatt) throw failure('unavailable', 'This device does not expose a GATT server.');
	return session.device.gatt;
}

function checkGeneration(session, generation) {
	active(session);
	if (generation !== session.generation) throw failure('closed', 'The Bluetooth connection changed.');
}

// Keep ownership until the actual browser Promise finishes. Dropping a Rust future does not cancel GATT work.
// The 12s operation and 60s subscription deadlines precede the engine's 15s and 65s deadlines.
function operation(session, action, timeout = 12000) {
	const generation = session.generation;
	const pending = session.pending.then(() => {
		checkGeneration(session, generation);
		return action(generation);
	});
	session.pending = pending.catch(() => {});
	let timer;
	const deadline = new Promise((_, reject) => {
		timer = setTimeout(() => {
			if (generation === session.generation) disconnect(session);
			reject(failure('timeout', 'Bluetooth operation timed out. Retry, or stop the session and reconnect the device.'));
		}, timeout);
	});
	return Promise.race([pending, deadline]).finally(() => clearTimeout(timer));
}

async function listServices(session, generation) {
	const list = await active(session).getPrimaryServices();
	checkGeneration(session, generation);
	return list.map(service => service.uuid);
}

export function connect(session) {
	return operation(session, async generation => {
		const gatt = active(session);
		try {
			await gatt.connect();
			if (session.disposed || generation !== session.generation) {
				gatt.disconnect();
				throw failure('closed', 'The connection was cancelled.');
			}
			return await listServices(session, generation);
		} catch (error) {
			if (generation === session.generation) disconnect(session);
			else gatt.disconnect();
			throw error;
		}
	}, 30000);
}

export function services(session) {
	return operation(session, generation => listServices(session, generation));
}

async function characteristic(session, service, uuid, generation) {
	checkGeneration(session, generation);
	const gatt = active(session);
	const key = `${service}/${uuid}`;
	if (session.characteristics.has(key)) return session.characteristics.get(key);
	const profile = await gatt.getPrimaryService(service);
	checkGeneration(session, generation);
	const value = await profile.getCharacteristic(uuid);
	checkGeneration(session, generation);
	session.characteristics.set(key, value);
	return value;
}

function bytes(value) {
	return new Uint8Array(value.buffer, value.byteOffset, value.byteLength).slice();
}

export function read(session, service, uuid) {
	return operation(session, async generation => {
		const value = await characteristic(session, service, uuid, generation);
		const result = await value.readValue();
		checkGeneration(session, generation);
		return bytes(result);
	});
}

export function write(session, service, uuid, data, response) {
	// wasm-bindgen lends a view into Wasm memory. Copy before yielding or queuing the operation.
	data = data.slice();
	return operation(session, async generation => {
		const value = await characteristic(session, service, uuid, generation);
		checkGeneration(session, generation);
		if (response) await value.writeValueWithResponse(data);
		else await value.writeValueWithoutResponse(data);
		checkGeneration(session, generation);
	});
}

export function subscribe(session, service, uuid) {
	return operation(session, async generation => {
		const key = `${service}/${uuid}`;
		if (session.subscriptions.has(key)) return;
		const value = await characteristic(session, service, uuid, generation);
		const listener = () => {
			if (!session.disposed && generation === session.generation && value.value) session.emit('notification', uuid, bytes(value.value));
		};
		value.addEventListener('characteristicvaluechanged', listener);
		session.subscriptions.set(key, { characteristic: value, listener });
		try {
			await value.startNotifications();
			checkGeneration(session, generation);
		} catch (error) {
			value.removeEventListener('characteristicvaluechanged', listener);
			if (session.subscriptions.get(key)?.listener === listener) session.subscriptions.delete(key);
			throw error;
		}
	}, 60000);
}

export function disconnect(session) {
	session.generation++;
	clearNotifications(session);
	if (session.device.gatt?.connected) session.device.gatt.disconnect();
}

export function dispose(session) {
	if (session.disposed) return;
	session.disposed = true;
	session.device.removeEventListener('gattserverdisconnected', session.disconnected);
	disconnect(session);
}

export function watchVisibility(pause) {
	if (!globalThis.document) return () => {};
	const listener = () => pause();
	document.addEventListener('visibilitychange', listener);
	return () => document.removeEventListener('visibilitychange', listener);
}

export function delay(ms) { return new Promise(resolve => setTimeout(resolve, ms)); }

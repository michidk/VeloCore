import init, { VeloCore, capabilities } from './pkg/velocore_web.js';
const $ = id => document.getElementById(id);
let rig;
const savedKey = 'velocore-example';
let saved;
try { saved = JSON.parse(localStorage.getItem(savedKey) || '{}'); } catch { saved = {}; }
const persist = () => localStorage.setItem(savedKey, JSON.stringify(saved));
const report = error => { $('message').textContent = `${error.message ?? error}${error.code ? ` (code ${error.code})` : ''}`; };
const act = operation => async () => { try { await operation(); } catch (error) { report(error); } };
function road() {
	rig.setRide({ gradient: Number($('grade').value) / 100, rolling_resistance: 0.004, slope_scale: 1, mass_kg: Number($('mass').value), drag_area_m2: 0.3 });
}
function applyGears() {
	const ratios = $('ratios').value.split(',').map(value => Number(value.trim()));
	rig.setGears(new Float64Array(ratios), Number($('gear').value));
	saved.ratios = ratios; saved.startingGear = Number($('gear').value); persist();
}
try {
	await init();
	const caps = capabilities();
	$('capabilities').textContent = `${caps.bluetooth && caps.secureContext ? 'Web Bluetooth available' : 'Web Bluetooth unavailable here; use HTTPS and a supported browser/OS, or try simulated devices'}. TCP and mDNS are unavailable in browser pages.`;
	if (saved.ratios) $('ratios').value = saved.ratios.join(', ');
	if (saved.startingGear) $('gear').value = saved.startingGear;
	if (saved.mode) $('mode').value = saved.mode;
	$('restore').disabled = !caps.rememberedDevices;
	$('start').onclick = act(async () => {
		$('start').disabled = true;
		rig = new VeloCore($('simulated').checked);
		try {
			rig.setApp('velocore-browser-example', '0.1.0');
			applyGears(); rig.setMode($('mode').value);
		} catch (error) {
			const failed = rig; rig = undefined;
			await failed.dispose(); failed.free(); $('start').disabled = false;
			throw error;
		}
		$('controls').disabled = $('road').disabled = false;
		$('start').disabled = $('simulated').disabled = true; $('stop').disabled = false;
		$('message').textContent = 'Session started. Connect devices and press Ride.';
	});
	for (const button of document.querySelectorAll('[data-role]')) {
		button.onclick = act(async () => {
			const role = Number(button.dataset.role);
			// requestDevice is called before the first await, preserving the click's user activation.
			const device = $('simulated').checked
				? { transport: 'bluetooth', id: ['trainer', 'pedals', 'strap', 'controller'][role], name: 'Simulated device' }
				: await rig.requestDevice(role);
			await rig.connect(role, device);
			if (!$('simulated').checked) { (saved.devices ??= {})[role] = device; persist(); }
			$('message').textContent = `${device.name} connected.`;
		});
	}
	$('restore').onclick = act(async () => {
		const allowed = await rig.restoreDevices();
		for (const [role, device] of Object.entries(saved.devices ?? {})) {
			if (allowed.some(item => item.id === device.id)) await rig.connect(Number(role), device);
		}
		$('message').textContent = 'Reconnected saved devices with existing permissions. Select any missing device again.';
	});
	$('mode').onchange = act(() => { rig.setMode($('mode').value); saved.mode = $('mode').value; persist(); });
	$('apply').onclick = act(applyGears);
	$('up').onclick = act(() => rig.shift(1)); $('down').onclick = act(() => rig.shift(-1));
	$('resume').onclick = act(road);
	$('grade').onchange = $('mass').onchange = act(road);
	$('pause').onclick = act(() => { rig.pause(); $('message').textContent = 'Paused. Press Ride to resume.'; });
	$('workout').onclick = act(() => rig.setWorkoutPower(Number($('watts').value)));
	$('release').onclick = act(() => { rig.setWorkoutPower(undefined); road(); });
	$('stop').onclick = act(async () => {
		const stopped = rig; rig = undefined;
		$('controls').disabled = $('road').disabled = true; $('stop').disabled = true;
		await stopped.dispose(); stopped.free();
		$('controls').disabled = $('road').disabled = true;
		$('start').disabled = $('simulated').disabled = false; $('stop').disabled = true;
		$('message').textContent = 'Session stopped and connections released.';
	});
	for (const role of [0, 1, 2, 3]) {
		const button = document.createElement('button'); button.textContent = `Disconnect ${['trainer', 'power meter', 'heart rate', 'controller'][role]}`;
		button.onclick = act(() => rig.disconnect(role)); $('connections').append(button);
	}
	setInterval(() => {
		if (!rig) return;
		$('status').textContent = JSON.stringify({ sensors: rig.snapshot(), control: rig.diagnostics() }, null, 2);
		let event;
		while ((event = rig.pollEvent()) != null) {
			if (event.detail) $('message').textContent = event.detail;
		}
	}, 200);
} catch (error) { report(error); }

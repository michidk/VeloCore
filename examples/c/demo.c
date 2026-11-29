/* Rides simulated hardware using the same ABI as a game or language binding. */
#include <stdio.h>
#include <stdlib.h>
#include <time.h>
#ifdef _WIN32
#include <windows.h>
#endif
#include "velocore.h"

static void sleep_ms(long ms) {
#ifdef _WIN32
	Sleep((DWORD)ms);
#else
	struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
	nanosleep(&t, NULL);
#endif
}
static int check(VcStatus status) {
	if (status == VC_OK) return 1;
	fprintf(stderr, "VeloCore: %s (%d)\n", vc_status_message(status), (int)status);
	return 0;
}
static int events(VcEngine *engine) {
	char *buffer = NULL;
	size_t capacity = 0;
	for (;;) {
		size_t required = 0;
		VcStatus status = vc_next_event(engine, buffer, capacity, &required);
		if (status == VC_NO_EVENT) { free(buffer); return 1; }
		if (status == VC_BUFFER_TOO_SMALL) {
			char *next = (char *)realloc(buffer, required);
			if (!next) { free(buffer); return 0; }
			buffer = next; capacity = required; continue;
		}
		if (!check(status)) { free(buffer); return 0; }
		printf("event %s\n", buffer);
	}
}
int main(void) {
	if (vc_abi_version() != VC_ABI_VERSION || vc_snapshot_size() != sizeof(VcSnapshot)) return 1;
	VcEngineOptions options;
	VcSettings settings;
	VcRide ride;
	VcSnapshot snapshot;
	VcEngine *engine = NULL;
	if (!check(vc_options_init(&options, sizeof options)) || !check(vc_settings_init(&settings, sizeof settings))
		|| !check(vc_ride_init(&ride, sizeof ride)) || !check(vc_snapshot_init(&snapshot, sizeof snapshot))) return 1;
	options.flags = VC_SIMULATED;
	if (!check(vc_create(&options, &engine))) return 1;
	int result = 1;
	double ratios[] = {0.8, 1.3, 2.0, 3.2};
	VcGearConfig gears = {sizeof(VcGearConfig), VC_ABI_VERSION, ratios, 4, 2};
	settings.grade_smoothing_s = 0;
	ride.gradient = 0.06;
	if (!check(vc_set_app(engine, "demo", "1.0")) || !check(vc_set_gears(engine, &gears))
		|| !check(vc_set_settings(engine, &settings)) || !check(vc_scan(engine, 1000))
		|| !check(vc_connect_bluetooth(engine, VC_ROLE_TRAINER, "trainer"))
		|| !check(vc_connect_bluetooth(engine, VC_ROLE_HEART_RATE, "strap"))) goto cleanup;
	for (int frame = 0; frame < 60; frame++) {
		if (frame == 30 && !check(vc_shift(engine, -1))) goto cleanup;
		if (!check(vc_set_ride(engine, &ride)) || !check(vc_snapshot(engine, &snapshot)) || !events(engine)) goto cleanup;
		if (frame % 10 == 9)
			printf("trainer=%d power=%.0f W cadence=%.0f rpm hr=%.0f gear=%d grade asked=%.2f %% acked=%.2f %%\n",
				snapshot.roles[VC_ROLE_TRAINER].state, snapshot.power_watts, snapshot.cadence_rpm, snapshot.heart_rate_bpm,
				snapshot.gear, snapshot.requested_grade_percent, snapshot.acknowledged_grade_percent);
		sleep_ms(50);
	}
	if (snapshot.roles[VC_ROLE_TRAINER].state != VC_CONNECTED || snapshot.cadence_rpm != 90) goto cleanup;
	result = 0;
cleanup:
	if (!check(vc_destroy(&engine))) result = 1;
	return result;
}

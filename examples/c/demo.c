/* Rides a simulated trainer up a hill and prints what a game would read each frame.
 * Build: cargo build -p velocore-ffi && cc examples/c/demo.c -Icrates/velocore-ffi/include -L<target>/debug -lvelocore */
#include <stdio.h>
#include <string.h>
#include <time.h>

#include "velocore.h"

static void sleep_ms(long ms) {
	struct timespec t = {ms / 1000, (ms % 1000) * 1000000L};
	nanosleep(&t, NULL);
}

int main(void) {
	if (vc_abi_version() != VC_ABI_VERSION || vc_snapshot_size() != sizeof(VcSnapshot)) {
		fprintf(stderr, "library and header do not match\n");
		return 1;
	}
	VcEngine *engine = vc_create(VC_SIMULATED);
	if (!engine) return 1;
	vc_set_app(engine, "demo", "1.0");
	VcSettings settings = {1, 1, 1, VC_MODE_SIM, 1.0, 0.0, 2.1};
	if (vc_set_gears(engine, "{\"ratios\":[0.8,1.3,2.0,3.2],\"starting_gear\":2}") != 0) { vc_destroy(engine); return 1; }
	vc_set_settings(engine, &settings);
	vc_connect(engine, VC_ROLE_TRAINER, "{\"transport\":\"bluetooth\",\"id\":\"trainer\"}");
	vc_connect(engine, VC_ROLE_HEART_RATE, "{\"transport\":\"bluetooth\",\"id\":\"strap\"}");

	VcRide ride = {0.06, 0.004, 1.0, 85.0, 0.0};
	char event[512];
	for (int frame = 0; frame < 60; frame++) {
		if (frame == 30) vc_shift(engine, -2);
		vc_set_ride(engine, &ride);
		VcSnapshot s;
		vc_snapshot(engine, &s);
		while (vc_next_event(engine, event, sizeof event) > 0) printf("event %s\n", event);
		if (frame % 10 == 9)
			printf("trainer=%d power=%.0f W cadence=%.0f rpm hr=%.0f gear=%d grade asked=%.2f %% acked=%.2f %%\n",
				s.roles[VC_ROLE_TRAINER].state, s.power_watts, s.cadence_rpm, s.heart_rate_bpm, s.gear,
				s.requested_grade_percent, s.acknowledged_grade_percent);
		sleep_ms(50);
	}
	vc_destroy(engine);
	return 0;
}

/* The layout the Rust side checks in its own tests. */
_Static_assert(sizeof(VcSnapshot) == 128, "VcSnapshot size");
_Static_assert(offsetof(VcSnapshot, roles) == 4, "roles offset");
_Static_assert(offsetof(VcSnapshot, power_watts) == 40, "power offset");
_Static_assert(offsetof(VcSnapshot, gear) == 72, "gear offset");
_Static_assert(offsetof(VcSnapshot, gear_ratio) == 80, "ratio offset");
_Static_assert(offsetof(VcSnapshot, acknowledged_grade_percent) == 120, "last field offset");

_Static_assert(sizeof(VcSettings) == 32, "VcSettings size");
_Static_assert(offsetof(VcSettings, control_mode) == 3, "mode offset");

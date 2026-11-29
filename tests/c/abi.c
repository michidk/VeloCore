/* Compile and run this file as both C11 and C++11 against the shared library. */
#include <assert.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "velocore.h"
#ifdef __cplusplus
#define ABI_ASSERT static_assert
#else
#define ABI_ASSERT _Static_assert
#endif
ABI_ASSERT(sizeof(void *) == 8, "supported targets use 64-bit pointers");
ABI_ASSERT(sizeof(VcEngineOptions) == 16, "options baseline");
ABI_ASSERT(sizeof(VcSettings) == 40, "settings baseline");
ABI_ASSERT(sizeof(VcRide) == 48, "ride baseline");
ABI_ASSERT(sizeof(VcGearConfig) == 24, "gear baseline");
ABI_ASSERT(sizeof(VcRoleStatus) == 8, "role baseline");
ABI_ASSERT(sizeof(VcSnapshot) == 136, "snapshot baseline");
ABI_ASSERT(offsetof(VcSnapshot, roles) == 12, "roles offset");
ABI_ASSERT(offsetof(VcSnapshot, power_watts) == 48, "power offset");
ABI_ASSERT(offsetof(VcSnapshot, gear) == 80, "gear offset");
ABI_ASSERT(offsetof(VcSnapshot, gear_ratio) == 88, "ratio offset");
ABI_ASSERT(offsetof(VcSnapshot, acknowledged_grade_percent) == 128, "last field");
ABI_ASSERT(offsetof(VcSettings, intensity) == 16, "settings doubles");
int main(void) {
	VcEngineOptions options;
	VcSnapshot snapshot;
	VcEngine *engine = NULL;
	assert(vc_abi_version() == VC_ABI_VERSION);
	assert(vc_json_version() == VC_JSON_VERSION);
	assert(vc_features() & VC_FEATURE_SIMULATED);
	assert(vc_options_init(&options, sizeof options) == VC_OK);
	assert(vc_snapshot_init(&snapshot, sizeof snapshot) == VC_OK);
	options.flags = VC_SIMULATED;
	assert(vc_create(&options, &engine) == VC_OK && engine != NULL);
	assert(vc_snapshot(engine, &snapshot) == VC_OK);
	assert(snapshot.struct_size == sizeof snapshot && snapshot.abi_version == VC_ABI_VERSION);
	assert(snapshot.reserved == 0 && snapshot.reserved_gear == 0);
	assert(vc_connect_bluetooth(engine, 99, "trainer") == VC_INVALID_ARGUMENT);
	assert(vc_set_workout_power(engine, -1) == VC_INVALID_ARGUMENT);
	size_t required = 123;
	assert(vc_devices(engine, NULL, 0, &required) == VC_BUFFER_TOO_SMALL && required >= 3);
	char small[] = {'X'};
	assert(vc_devices(engine, small, sizeof small, &required) == VC_BUFFER_TOO_SMALL && small[0] == 'X');
	char devices[8192];
	assert(vc_devices(engine, devices, sizeof devices, &required) == VC_OK);
	assert(devices[required - 1] == '\0' && devices[0] == '[');
	assert(vc_next_event(engine, NULL, 1, &required) == VC_INVALID_ARGUMENT);
	VcSettings settings;
	assert(vc_settings_init(&settings, sizeof settings) == VC_OK);
	settings.abi_version++;
	assert(vc_set_settings(engine, &settings) == VC_INCOMPATIBLE_ABI);
	settings.abi_version = VC_ABI_VERSION;
	settings.resistance_enabled = 2;
	assert(vc_set_settings(engine, &settings) == VC_INVALID_ARGUMENT);
	struct Extended { VcSnapshot snapshot; uint8_t tail[16]; } extended;
	memset(&extended, 0xa5, sizeof extended);
	assert(vc_snapshot_init(&extended.snapshot, sizeof extended) == VC_OK);
	assert(vc_snapshot(engine, &extended.snapshot) == VC_OK);
	for (size_t i = 0; i < sizeof extended.tail; i++) assert(extended.tail[i] == 0xa5);
	assert(strcmp(vc_status_message(VC_INVALID_ARGUMENT), "Invalid argument") == 0);
	assert(vc_destroy(&engine) == VC_OK && engine == NULL);
	assert(vc_destroy(&engine) == VC_OK);
	puts("VeloCore C/C++ ABI checks passed");
	return 0;
}

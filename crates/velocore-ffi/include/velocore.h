/* VeloCore native ABI. Full contract and JSON schema: docs/c-api.md.
 *
 * Native 64-bit Windows, macOS and Linux; C calling convention, native alignment.
 * Never pack these structures. All input is copied before a call returns.
 * Ordinary calls are thread-safe. Use one event consumer. vc_destroy requires
 * exclusive access: join callers first, destroy once, discard all handle copies.
 * No callbacks. Commands return submission status, not hardware acknowledgement.
 * Only vc_destroy waits for hardware cleanup, up to approximately six seconds.
 *
 * Pointers must be aligned, valid for their documented extent, and arguments
 * must not overlap. A non-NULL versioned structure must expose at least its
 * 8-byte header; its struct_size declares accessible bytes. Wrong-size or
 * wrong-version structures are rejected before reading the body. Larger
 * structures are accepted, and unknown output tails are untouched.
 *
 * Strings are borrowed NUL-terminated UTF-8. Never pass dangling handles or
 * race destruction. Invalid pointers, allocation failure and process abort
 * cannot be recovered as status codes. Unwinding Rust panics become INTERNAL.
 */
#ifndef VELOCORE_H
#define VELOCORE_H
#include <stddef.h>
#include <stdint.h>

#if defined(_WIN32) && defined(_M_IX86)
#define VC_CALL __cdecl
#else
#define VC_CALL
#endif
#ifdef __cplusplus
extern "C" {
#endif

#define VC_ABI_VERSION 4u
#define VC_JSON_VERSION 1u
#define VC_SIMULATED 1u
#define VC_FEATURE_BLE 1u
#define VC_FEATURE_NETWORK 2u
#define VC_FEATURE_SIMULATED 4u

typedef int32_t VcStatus;
#define VC_OK 0
#define VC_NO_EVENT 1
#define VC_BUFFER_TOO_SMALL 2
#define VC_INVALID_ARGUMENT (-1)
#define VC_INCOMPATIBLE_ABI (-2)
#define VC_CLOSED (-3)
#define VC_INTERNAL_ERROR (-4)
#define VC_UNSUPPORTED (-5)

/* Roles a device can take. One device may hold several over one shared link. */
#define VC_ROLE_TRAINER 0
#define VC_ROLE_POWER_METER 1
#define VC_ROLE_HEART_RATE 2
#define VC_ROLE_CONTROLLER 3

/* VcRoleStatus.state */
#define VC_DISCONNECTED 0
#define VC_CONNECTING 1
#define VC_CONNECTED 2

/* VcRoleStatus.error: why the last attempt ended. Hosts translate these for the player. */
#define VC_ERROR_NONE 0
#define VC_ERROR_FAILED 1
#define VC_ERROR_NOT_FOUND 2
#define VC_ERROR_NO_ANSWER 3
#define VC_ERROR_REFUSED 4
#define VC_ERROR_UNKNOWN_HOST 5
#define VC_ERROR_PAIRING_STALE 6 /* remove the pairing in the system settings and pair again */
#define VC_ERROR_PAIRING_TIMEOUT 7
#define VC_ERROR_PAIRING_REJECTED 8
#define VC_ERROR_PAIRING_FAILED 9
#define VC_ERROR_DISCOVERY_FAILED 10
#define VC_ERROR_AUTHENTICATION 11
#define VC_ERROR_MISSING_SERVICE 12 /* the device cannot take this role */
#define VC_ERROR_LOST 13
#define VC_ERROR_CLOSED 14
#define VC_ERROR_UNAVAILABLE 15 /* no usable Bluetooth adapter */
#define VC_ERROR_UNSUPPORTED 16
#define VC_ERROR_PERMISSION_DENIED 17
#define VC_ERROR_CANCELLED 18

/* VcSnapshot.trainer_control */
#define VC_MODE_SIM 0
#define VC_MODE_ERG 1

#define VC_CONTROL_NONE 0
#define VC_CONTROL_INITIALISING 1
#define VC_CONTROL_UNSUPPORTED 2
#define VC_CONTROL_SUPPORTED 3

typedef struct VcEngine VcEngine;

/* ABI 4 baseline sizes on supported 64-bit targets: options 16, settings 40,
 * ride 48, gears 24, role 8, snapshot 136. Use sizeof rather than hardcoding. */
typedef struct {
	uint32_t struct_size;
	uint32_t abi_version;
	uint32_t flags; /* VC_SIMULATED or 0 for native hardware */
	uint32_t reserved; /* must remain zero */
} VcEngineOptions;

typedef struct {
	uint32_t struct_size;
	uint32_t abi_version;
	uint8_t resistance_enabled; /* booleans must be 0 or 1 */
	uint8_t virtual_shifting;
	uint8_t auto_reconnect;
	uint8_t control_mode; /* VC_MODE_SIM default; VC_MODE_ERG is dynamic road power */
	uint32_t reserved;
	double intensity; /* 0..2 */
	double grade_smoothing_s; /* 0..5 seconds */
	double wheel_circumference_m; /* 1..3 metres */
} VcSettings;

typedef struct {
	uint32_t struct_size;
	uint32_t abi_version;
	double gradient; /* finite rise/run: 0.1 is 10%; outgoing trainer grade is clamped */
	double rolling_resistance; /* 0..0.0255 */
	double slope_scale; /* finite, nonnegative */
	double mass_kg; /* 40..200 */
	double drag_area_m2; /* 0..(2.55/1.225); zero uses the trainer wind coefficient */
} VcRide;

typedef struct {
	uint32_t struct_size;
	uint32_t abi_version;
	const double *ratios; /* copied before return; strictly increasing, each 0.1..100 */
	uint32_t count; /* 1..64 */
	uint32_t starting_gear; /* one-based, 1..count */
} VcGearConfig;

typedef struct {
	uint8_t state; /* VC_DISCONNECTED/CONNECTING/CONNECTED */
	uint8_t pairing;
	uint8_t reserved[2];
	int32_t error; /* VC_ERROR_*; distinct from synchronous VcStatus */
} VcRoleStatus;

typedef struct {
	uint32_t struct_size;
	uint32_t abi_version;
	uint8_t bluetooth; /* 0 opening, 1 available, 2 unavailable */
	uint8_t scanning;
	uint8_t network_discovery;
	uint8_t trainer_control; /* VC_CONTROL_* */
	VcRoleStatus roles[4]; /* indexed by VC_ROLE_* */
	uint32_t reserved;
	double power_watts; /* missing measurements are NaN, never stale zeroes */
	double cadence_rpm;
	double speed_kmh; /* measured trainer speed; virtual vehicle speed belongs to the host */
	double heart_rate_bpm;
	int32_t gear;
	uint32_t reserved_gear;
	double gear_ratio;
	double steering; /* -1 left..+1 right */
	double steering_angle_deg; /* positive right, NaN when unavailable */
	double brake; /* 0..1 */
	double requested_grade_percent;
	double acknowledged_grade_percent;
} VcSnapshot;

uint32_t VC_CALL vc_abi_version(void);
uint32_t VC_CALL vc_json_version(void);
uint32_t VC_CALL vc_features(void); /* build features, not a connected trainer's capabilities */
size_t VC_CALL vc_snapshot_size(void);
/* Static immutable library-owned text; never free or modify it. Valid until library unload. */
const char *VC_CALL vc_status_message(VcStatus status);

/* Fill defaults, including headers. sizeof(*out) must fit in uint32_t.
 * Initializers accept an uninitialized output allocation; all reserved fields become zero.
 * Reinitialize before reuse after changing the ABI/library. */
VcStatus VC_CALL vc_options_init(VcEngineOptions *out, uint32_t size);
VcStatus VC_CALL vc_settings_init(VcSettings *out, uint32_t size);
VcStatus VC_CALL vc_ride_init(VcRide *out, uint32_t size);
VcStatus VC_CALL vc_snapshot_init(VcSnapshot *out, uint32_t size);

/* *out must start NULL. Failure leaves it unchanged. */
VcStatus VC_CALL vc_create(const VcEngineOptions *options, VcEngine **out);
/* Clears *owner before freeing. A NULL *owner is a successful no-op. owner itself must be non-NULL. */
VcStatus VC_CALL vc_destroy(VcEngine **owner);
/* Initialize the output header before first use. Errors leave the snapshot untouched. */
VcStatus VC_CALL vc_snapshot(const VcEngine *engine, VcSnapshot *out);

/* required must be non-NULL. Size includes the terminal NUL. NULL buf with cap=0
 * is a non-consuming size query (BUFFER_TOO_SMALL when data exists). NULL with
 * nonzero cap is invalid. Short buffers are untouched. An empty event queue
 * returns NO_EVENT and required=0. Only a successful event copy consumes it.
 * Device/diagnostic sizes may grow between calls; retry BUFFER_TOO_SMALL. */
VcStatus VC_CALL vc_next_event(const VcEngine *engine, char *buf, size_t cap, size_t *required);
VcStatus VC_CALL vc_devices(const VcEngine *engine, char *buf, size_t cap, size_t *required);
VcStatus VC_CALL vc_diagnostics(const VcEngine *engine, char *buf, size_t cap, size_t *required);

VcStatus VC_CALL vc_scan(const VcEngine *engine, uint32_t duration_ms); /* nonzero */
VcStatus VC_CALL vc_stop_scan(const VcEngine *engine);
/* JSON device identity returned by discovery or previously saved by the host. */
VcStatus VC_CALL vc_connect(const VcEngine *engine, uint8_t role, const char *device_json);
VcStatus VC_CALL vc_connect_bluetooth(const VcEngine *engine, uint8_t role, const char *id);
/* OpenBikeControl TCP connects as the controller role. host must be nonempty, port nonzero. */
VcStatus VC_CALL vc_connect_tcp(const VcEngine *engine, const char *host, uint16_t port);
VcStatus VC_CALL vc_disconnect(const VcEngine *engine, uint8_t role);
/* NULL device_json explicitly forgets; malformed input never forgets. */
VcStatus VC_CALL vc_remember(const VcEngine *engine, uint8_t role, const char *device_json);
VcStatus VC_CALL vc_set_settings(const VcEngine *engine, const VcSettings *settings);
VcStatus VC_CALL vc_set_gears(const VcEngine *engine, const VcGearConfig *config);
/* Convenience for hosts already using {"ratios":[1,2,3],"starting_gear":2}. */
VcStatus VC_CALL vc_set_gears_json(const VcEngine *engine, const char *json);
/* 0..32767 W owns trainer ERG exclusively; NaN clears workout ownership. */
VcStatus VC_CALL vc_set_workout_power(const VcEngine *engine, double watts);
/* NULL ends the ride, neutralizing the trainer load. */
VcStatus VC_CALL vc_set_ride(const VcEngine *engine, const VcRide *ride);
/* 0 or NaN clears the external ratio; otherwise 0.1..100. */
VcStatus VC_CALL vc_set_external_ratio(const VcEngine *engine, double ratio);
VcStatus VC_CALL vc_shift(const VcEngine *engine, int32_t delta); /* -64..64, clamps at drivetrain ends */
VcStatus VC_CALL vc_set_gear(const VcEngine *engine, int32_t gear); /* 1..64, clamps to configured count */
VcStatus VC_CALL vc_network_discovery(const VcEngine *engine, uint8_t on); /* 0 or 1 */
VcStatus VC_CALL vc_set_app(const VcEngine *engine, const char *id, const char *version); /* nonempty */

#ifdef __cplusplus
}
#endif
#endif

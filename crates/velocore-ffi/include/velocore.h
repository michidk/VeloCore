/*
 * velocore: smart trainers, sensors and controllers for games.
 *
 * Every function returns at once and may be called from any thread; games normally call them from their main thread
 * once per frame: set the ride, read the snapshot, drain the events. Data that varies in size crosses as UTF-8 JSON.
 * Functions that write JSON return the size they need, NUL included, and write nothing when that exceeds `cap`.
 *
 * Check vc_abi_version() == VC_ABI_VERSION and vc_snapshot_size() == sizeof(VcSnapshot) after loading the library.
 */
#ifndef VELOCORE_H
#define VELOCORE_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VC_ABI_VERSION 3u

/* vc_create flags */
#define VC_SIMULATED 1u /* simulated devices "trainer", "strap", "pedals" and "controller" instead of Bluetooth */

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

typedef struct {
	uint8_t state;
	uint8_t pairing; /* 1 while the system shows a pairing prompt */
	int32_t error;
} VcRoleStatus;

/* Missing measurements are NaN, never stale zeroes. */
typedef struct {
	uint8_t bluetooth; /* 0 opening, 1 available, 2 unavailable */
	uint8_t scanning;
	uint8_t network_discovery;
	uint8_t trainer_control;
	VcRoleStatus roles[4]; /* indexed by VC_ROLE_* */
	double power_watts;    /* a fresh power meter's, otherwise the trainer's */
	double cadence_rpm;
	double speed_kmh;      /* the trainer's own speed; games compute their own */
	double heart_rate_bpm; /* a plausible strap value, otherwise the trainer's */
	int32_t gear;          /* virtual gear 1..configured count */
	double gear_ratio;
	double steering;           /* -1 left .. +1 right */
	double steering_angle_deg; /* calibrated handlebar angle, NaN when the controller has none */
	double brake;              /* 0 .. 1 */
	double requested_grade_percent;
	double acknowledged_grade_percent;
} VcSnapshot;

typedef struct {
	uint8_t resistance_enabled;
	uint8_t virtual_shifting;
	uint8_t auto_reconnect;
	uint8_t control_mode; /* VC_MODE_SIM or VC_MODE_ERG */
	double intensity;   /* 0 off, 1 as in the game, 2 doubled */
	double grade_smoothing_s;
	double wheel_circumference_m;
} VcSettings;

/* What the ridden vehicle feels. */
typedef struct {
	double gradient; /* rise over run, 0.1 = 10 % */
	double rolling_resistance;
	double slope_scale; /* how strongly the game's physics scale slopes */
	double mass_kg;
	double drag_area_m2; /* 0 when unknown */
} VcRide;

uint32_t vc_abi_version(void);
size_t vc_snapshot_size(void);

/* Returns NULL if the engine's threads could not start. */
VcEngine *vc_create(uint32_t flags);
/* Puts the trainer on a flat road, closes every link and frees the engine; blocks a few seconds at most. */
void vc_destroy(VcEngine *engine);

void vc_snapshot(const VcEngine *engine, VcSnapshot *out);
/* Next event as JSON, e.g. {"type":"gear","gear":7,"ratio":1.93,"delta":1}. Returns 0 when there is none. */
size_t vc_next_event(const VcEngine *engine, char *buf, size_t cap);
/* Devices found so far, as a JSON array of {"transport":"bluetooth","id":...,"name":...,"rssi":...,"roles":[...]}. */
size_t vc_devices(const VcEngine *engine, char *buf, size_t cap);
/* The trainer control point state as a JSON object, or null without a trainer. */
size_t vc_diagnostics(const VcEngine *engine, char *buf, size_t cap);

void vc_scan(const VcEngine *engine, uint32_t duration_ms);
void vc_stop_scan(const VcEngine *engine);
/* `device_json` is an entry of vc_devices, or {"transport":"network","key":"tcp:host:port","host":...,"port":...}.
 * Connecting remembers the device for reconnecting. Returns 0, or -1 for a bad role or device. */
int32_t vc_connect(const VcEngine *engine, uint8_t role, const char *device_json);
/* Stays disconnected until the next vc_connect. */
void vc_disconnect(const VcEngine *engine, uint8_t role);
/* Restores a device saved by the host, for background reconnecting; NULL forgets it. */
int32_t vc_remember(const VcEngine *engine, uint8_t role, const char *device_json);

/* Validated, copied configuration, e.g. {"ratios":[1,2,3],"starting_gear":2}. Returns -1 on invalid input.
 * 1..64 finite strictly increasing ratios in 0.1..100; starting gear is one-based. */
int32_t vc_set_gears(const VcEngine *engine, const char *json);
/* A workout exclusively owns ERG control until cleared with NaN. Returns -1 on invalid power.
 * This is separate from VC_MODE_ERG, which calculates power dynamically from virtual road and cadence. */
int32_t vc_set_workout_power(const VcEngine *engine, double watts);
void vc_set_settings(const VcEngine *engine, const VcSettings *settings);
/* NULL when nothing is ridden, which returns the trainer to a flat road. */
void vc_set_ride(const VcEngine *engine, const VcRide *ride);
/* A ratio from the game's own drivetrain instead of the virtual gear; 0 goes back to the virtual gear. */
void vc_set_external_ratio(const VcEngine *engine, double ratio);
void vc_shift(const VcEngine *engine, int32_t delta);
void vc_set_gear(const VcEngine *engine, int32_t gear);
void vc_network_discovery(const VcEngine *engine, uint8_t on);
int32_t vc_set_app(const VcEngine *engine, const char *id, const char *version);

#ifdef __cplusplus
}
#endif

#endif

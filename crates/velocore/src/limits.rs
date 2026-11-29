//! Every limit on what is sent to a trainer and on the trainer settings, in one place so the simulation, virtual
//! shifting and the host's settings screen cannot disagree.

/// Steepest downhill and uphill ever sent, in percent. Trainers refuse or misbehave far beyond this.
pub const MIN_GRADE_PERCENT: f64 = -10.0;
pub const MAX_GRADE_PERCENT: f64 = 15.0;

/// The FTMS rolling resistance field is a uint8 in units of 0.0001.
pub const CRR_RESOLUTION: f64 = 0.0001;
pub const MAX_CRR: f64 = 0.0255;
/// Rolling resistance of an ordinary road, sent when the game asks for nothing else.
pub const DEFAULT_CRR: f64 = 0.004;

/// The FTMS wind resistance field is a uint8 in units of 0.01 kg/m.
pub const WIND_RESOLUTION: f64 = 0.01;
pub const MAX_WIND_RESISTANCE: f64 = 2.55;
/// Wind resistance coefficient in kg/m; a typical road cyclist value.
pub const WIND_RESISTANCE: f64 = 0.51;

/// Resistance intensity setting: 0 turns the effect off, 1 matches the game, 2 doubles it.
pub const MIN_INTENSITY: f64 = 0.0;
pub const MAX_INTENSITY: f64 = 2.0;
pub const DEFAULT_INTENSITY: f64 = 1.0;

/// Time constant, in seconds, of the low-pass filter on the grade sent to the trainer. 0 passes every measurement on.
pub const MIN_GRADE_SMOOTHING_S: f64 = 0.0;
pub const MAX_GRADE_SMOOTHING_S: f64 = 5.0;
pub const DEFAULT_GRADE_SMOOTHING_S: f64 = 1.5;

/// Reference ratio for virtual gear six (50/20).
pub const DEFAULT_GEAR_RATIO: f64 = 2.5;

/// Virtual wheel circumference in metres, for virtual speed from measured cadence.
pub const MIN_WHEEL_CIRCUMFERENCE_M: f64 = 1.0;
pub const MAX_WHEEL_CIRCUMFERENCE_M: f64 = 3.0;
pub const DEFAULT_WHEEL_CIRCUMFERENCE_M: f64 = 2.1;

/// Clamps a finite value into the range; anything not finite becomes the fallback.
pub(crate) fn bounded(value: f64, min: f64, max: f64, fallback: f64) -> f64 {
	if value.is_finite() { value.clamp(min, max) } else { fallback }
}

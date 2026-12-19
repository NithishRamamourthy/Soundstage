//! Soundstage's own post-render processing: the room stage, the Soundstage EQ, stereo
//! tools, dynamics, a final safety limiter, meters and a spectrum tap, applied to the
//! binaural stereo that the renderer produces.
//!
//! Chain order (see docs/dsp-and-room.md):
//! room (modelled or impulse response) -> EQ preamp and bands -> bass management ->
//! crossfeed -> width -> balance -> mono -> loudness normaliser -> compressor ->
//! look-ahead limiter -> safety limiter (-0.3 dBFS, always on unless the chain is
//! bypassed) -> meters and spectrum tap.
//!
//! Threads: the control side (`FxHandle`, on the command thread) turns settings into
//! plain parameter structs for each running chain's sample rate and hands them over
//! through a triple buffer; the audio side (`FxChain`) picks them up at the start of a
//! block without locks or allocation. Impulse response engines are built on the control
//! side and passed through atomic pointers; replaced ones come back the same way to be
//! freed on the control side.

pub mod biquad;
pub mod crossfeed;
pub mod dynamics;
pub mod eq;
pub mod spectrum;
pub mod width;

// SPDX-License-Identifier: GPL-3.0-only
// Based on Midulive by midudev (https://github.com/midudev/midulive).
// See the repository LICENSE and NOTICE.md.

// Compile the production modules directly, not copies or mocked protocols.
// Keep the existing application module layout until the platform audit is complete.
#![forbid(unsafe_code)]

#[macro_use]
#[path = "../../../src/i18n.rs"]
pub mod i18n;
#[path = "../../../src/engine/flv.rs"]
pub mod flv;
#[path = "../../../src/engine/rtmp.rs"]
pub mod rtmp;

#[path = "../../../src/timing.rs"]
pub mod timing;

#[path = "../../../src/pixel_conversion.rs"]
pub mod pixel_conversion;

#[path = "../../../src/avc.rs"]
pub mod avc;

#[path = "../../../src/audio_timeline.rs"]
pub mod audio_timeline;

#[path = "../../../src/audio_mix.rs"]
pub mod audio_mix;
#[path = "../../../src/audio_resample.rs"]
pub mod audio_resample;
#[path = "../../../src/scene_compose.rs"]
pub mod scene_compose;
#[path = "../../../src/packet_interleave.rs"]
pub mod packet_interleave;

#[path = "../../../src/playback_clock.rs"]
pub mod playback_clock;

pub mod screencast;

pub mod screencast_session;

// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The warning of a loaded recording whose loudness is not the one of delivery
//! (WardBeckSystems/WBSps.ca-Site-building-tools#168). It warns only: nothing is refused, and the sound is not changed.
//!
//! The target is -24 LKFS (Loudness, K-weighted, relative to Full Scale) with 2 decibels to each side, as the
//! recommended practice A/85 of ATSC (Advanced Television Systems Committee) has it for a finished programme. Nobody of
//! the station has confirmed this target yet. The loudness is the stored one of the recording, with the gain of MATCH
//! when that is on: what the player gives.

/// The target loudness of delivery, LKFS.
pub(crate) const TARGET: f64 = -24.0;
/// How far from the target a recording may be, decibels.
pub(crate) const TOLERANCE: f64 = 2.0;

/// Gives the warning for a recording that plays at `loudness`. None: it is inside the tolerance, or its loudness is
/// not known (then the state of MATCH says why).
pub(crate) fn warning(loudness: Option<f64>) -> Option<String> {
    let loudness = loudness.filter(|loudness| loudness.is_finite())?;
    let distance = loudness - TARGET;
    if distance.abs() <= TOLERANCE {
        return None;
    }
    let way = if distance > 0.0 { "louder" } else { "quieter" };
    Some(format!("it plays at {loudness:.1} LKFS: {:.1} decibels {way} than the target of {TARGET:.0} LKFS (tolerance {TOLERANCE:.0})", distance.abs()))
}

#[cfg(test)]
mod tests {
    use super::warning;

    #[test]
    fn only_a_loudness_outside_the_tolerance_warns() {
        assert_eq!(warning(None), None, "not measured: MATCH says why");
        assert_eq!(warning(Some(-24.0)), None);
        assert_eq!(warning(Some(-22.0)), None);
        assert_eq!(warning(Some(-26.0)), None);
        assert_eq!(warning(Some(-16.3)).unwrap(), "it plays at -16.3 LKFS: 7.7 decibels louder than the target of -24 LKFS (tolerance 2)");
        assert_eq!(warning(Some(-31.0)).unwrap(), "it plays at -31.0 LKFS: 7.0 decibels quieter than the target of -24 LKFS (tolerance 2)");
    }
}

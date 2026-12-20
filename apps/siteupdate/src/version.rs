// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The compare of two XTM (Ward-Beck XTM console) versions ("26.12.12-14" is newer than "26.12.12-9" and than "26.12.11-30").
//!
//! Why a separate file: the compare is one job, and the daily check needs it.

/// Gives the numbers of a version: "26.12.12-14" is [26, 12, 12, 14]. Why: a compare of text puts 9 after 14.
fn numbers(version: &str) -> Vec<u64> {
    version.split(|character: char| !character.is_ascii_digit()).filter(|part| !part.is_empty()).filter_map(|part| part.parse().ok()).collect()
}

/// Tells if `latest` is newer than `current`. Text with no numbers is never newer.
/// Why: the prompt shows only for a newer site, never for the same or an older one.
pub fn newer(latest: &str, current: &str) -> bool {
    let (latest_numbers, current_numbers) = (numbers(latest), numbers(current));
    !latest_numbers.is_empty() && latest_numbers > current_numbers
}

#[cfg(test)]
mod tests {
    use super::newer;

    #[test]
    fn compares_numbers_not_text() {
        assert!(newer("26.12.12-14", "26.12.12-9"), "14 after 9");
        assert!(newer("26.12.12-1", "26.12.11-30"), "a later day");
        assert!(newer("27.1.1-1", "26.12.31-99"), "a later year");
        assert!(!newer("26.12.12-14", "26.12.12-14"), "the same");
        assert!(!newer("26.12.11-30", "26.12.12-1"), "older");
        assert!(!newer("", "26.12.12-1"), "no version");
        assert!(!newer("dev", "26.12.12-1"), "no numbers");
        assert!(newer("26.12.12-1", ""), "any version beats none");
    }
}

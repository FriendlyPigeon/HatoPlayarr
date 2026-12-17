//! Text helpers shared by providers and cross-provider matching.

use unicode_normalization::UnicodeNormalization;

/// Case-, accent- and punctuation-insensitive key, so "AC/DC" matches "ACDC" and "Björk"
/// matches "Bjork". Same rule as the Feishin Lidarr integration's `normalizeName`.
pub fn normalize_name(name: &str) -> String {
    name.nfd()
        .flat_map(char::to_lowercase)
        .filter(|c| c.is_alphanumeric())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::normalize_name;

    #[test]
    fn ignores_case_accents_and_punctuation() {
        assert_eq!(normalize_name("AC/DC"), normalize_name("acdc"));
        assert_eq!(normalize_name("Björk"), "bjork");
        assert_eq!(normalize_name("Sigur Rós"), "sigurros");
        assert_eq!(normalize_name("  "), "");
    }

    #[test]
    fn keeps_non_latin_letters() {
        assert_eq!(normalize_name("坂本 龍一"), "坂本龍一");
    }
}

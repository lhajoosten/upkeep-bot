//! Release-age boundary and evidence tests.
use upkeep_registry::age::{ReleaseAge::*, assess};

#[test]
fn uses_elapsed_days_and_all_available_uploads() -> Result<(), jiff::Error> {
    let now = "2024-03-11T00:00:00Z".parse()?;
    let boundary = Some("2024-03-09T19:00:00-05:00");
    let young = Some("2024-03-10T00:00:00.000000001Z");
    assert_eq!(assess([boundary], now, 1), Eligible);
    assert_eq!(assess([boundary, young], now, 1), TooRecent);
    assert_eq!(assess([None, young], now, 1), TooRecent);
    assert_eq!(assess([Some("unknown"), boundary], now, 1), Unknown);
    assert_eq!(assess([None], now, 0), Unknown);
    assert_eq!(assess([], now, 0), Unknown);
    assert_eq!(assess([Some("2025-01-01T00:00:00Z")], now, 0), TooRecent);
    Ok(())
}

// SPDX-FileCopyrightText: 2026 Erich Seifert <dev@erichseifert.de>
// SPDX-License-Identifier: AGPL-3.0-or-later
//! Limits on how many of something an account can make within 24 hours.

use time::{Duration, OffsetDateTime};

use crate::error::{Result, ServiceError};

/// Refuses one more than `n`, given when the `n`th newest was made, and says
/// when there's room again.
pub(crate) fn check(nth_newest: Option<OffsetDateTime>) -> Result<()> {
    let Some(made) = nth_newest else {
        return Ok(());
    };
    let left = made + Duration::DAY - OffsetDateTime::now_utc();
    if !left.is_positive() {
        return Ok(());
    }
    let retry_after = u64::try_from(left.whole_seconds()).unwrap_or(0).max(1);
    Err(ServiceError::RateLimited { retry_after })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_comes_back_after_a_day() {
        let ago = |hours| Some(OffsetDateTime::now_utc() - Duration::hours(hours));
        assert!(check(None).is_ok());
        assert!(check(ago(25)).is_ok());
        match check(ago(23)) {
            Err(ServiceError::RateLimited { retry_after }) => {
                assert!((3500..=3600).contains(&retry_after), "{retry_after}");
            }
            other => panic!("{other:?}"),
        }
    }
}
